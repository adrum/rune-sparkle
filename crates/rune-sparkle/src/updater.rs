//! The high-level API: check, download, install, skip, remind later.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use url::Url;

use crate::appcast::{Appcast, DescriptionFormat, MAX_FEED_BYTES, ParseOptions};
use crate::download::{self, CancelToken, Fetch, Progress};
use crate::error::{Error, Result};
use crate::install::{self, Downloaded, InstallOptions, Installed};
use crate::package::Installation;
use crate::select::{self, Background, Host, Outcome, SkippedUpdate, Update};
use crate::signature::{FeedSigning, PublicKey};
use crate::state::{RemindLater, State, StateStore, secs};

/// How an app's updates are set up.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Config {
    /// The appcast's URL.
    pub feed_url: Url,
    /// The EdDSA public key updates are signed with (`SUPublicEDKey`).
    pub public_key: PublicKey,
    /// The running version, compared with `sparkle:version`.
    pub version: String,
    /// A stable identifier, such as `dev.getbutler.fs`, naming the folders
    /// for settings and downloads.
    pub app_id: String,
    /// Channels besides the default one to take updates from (`beta`…).
    pub channels: Vec<String>,
    pub feed_signing: FeedSigning,
    /// Overrides installation detection.
    pub installation: Option<Installation>,
    /// Overrides where settings are kept.
    pub state_path: Option<PathBuf>,
    /// Overrides where downloads go (emptied before each download).
    pub download_dir: Option<PathBuf>,
    /// Preferred languages for localized release notes; the system's by default.
    pub languages: Vec<String>,
    pub user_agent: Option<String>,
}

impl Config {
    pub fn new(
        feed_url: &str,
        public_key: &str,
        version: impl Into<String>,
        app_id: impl Into<String>,
    ) -> Result<Config> {
        Ok(Config {
            feed_url: Url::parse(feed_url).map_err(|e| Error::Feed(format!("bad feed URL {feed_url:?}: {e}")))?,
            public_key: PublicKey::from_base64(public_key)?,
            version: version.into(),
            app_id: app_id.into(),
            channels: Vec::new(),
            feed_signing: FeedSigning::default(),
            installation: None,
            state_path: None,
            download_dir: None,
            languages: Vec::new(),
            user_agent: None,
        })
    }

    pub fn channels(mut self, channels: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.channels = channels.into_iter().map(Into::into).collect();
        self
    }

    pub fn feed_signing(mut self, policy: FeedSigning) -> Self {
        self.feed_signing = policy;
        self
    }

    pub fn installation(mut self, installation: Installation) -> Self {
        self.installation = Some(installation);
        self
    }

    pub fn state_path(mut self, path: impl Into<PathBuf>) -> Self {
        self.state_path = Some(path.into());
        self
    }

    pub fn download_dir(mut self, path: impl Into<PathBuf>) -> Self {
        self.download_dir = Some(path.into());
        self
    }

    pub fn languages(mut self, languages: impl IntoIterator<Item = impl Into<String>>) -> Self {
        self.languages = languages.into_iter().map(Into::into).collect();
        self
    }

    pub fn user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = Some(user_agent.into());
        self
    }
}

/// Whether the person asked for this check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckKind {
    /// "Check for Updates…": shows everything newer, ignoring phased
    /// rollouts, skipped versions and "remind me later".
    UserInitiated,
    /// An automatic check: respects all three.
    Background,
}

/// Release notes ready to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseNotes {
    pub content: String,
    pub format: DescriptionFormat,
}

/// Checks for, downloads and installs updates for one app.
///
/// Every method blocks; call them off the UI thread.
#[derive(Clone)]
pub struct Updater {
    config: Config,
    host: Host,
    store: StateStore,
    fetch: Arc<dyn Fetch>,
}

impl std::fmt::Debug for Updater {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Updater").field("config", &self.config).field("host", &self.host).finish_non_exhaustive()
    }
}

impl Updater {
    /// An updater using the built-in HTTPS client.
    #[cfg(feature = "http")]
    pub fn new(config: Config) -> Result<Updater> {
        let agent = config
            .user_agent
            .clone()
            .unwrap_or_else(|| format!("{} rune-sparkle/{}", config.app_id, env!("CARGO_PKG_VERSION")));
        Self::with_fetch(config, Arc::new(download::HttpFetch::new(&agent)))
    }

    /// An updater using your own transport.
    pub fn with_fetch(config: Config, fetch: Arc<dyn Fetch>) -> Result<Updater> {
        let mut host = Host::current(config.version.clone());
        host.channels = config.channels.clone();
        if let Some(installation) = &config.installation {
            host.installation = installation.clone();
        }
        let store = match &config.state_path {
            Some(path) => StateStore::new(path),
            None => StateStore::for_app(&config.app_id)?,
        };
        Ok(Updater { config, host, store, fetch })
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    /// What's running: version, platform, how it was installed.
    pub fn host(&self) -> &Host {
        &self.host
    }

    /// Replaces what's running, for tests and previews.
    pub fn set_host(&mut self, host: Host) {
        self.host = host;
    }

    pub fn state(&self) -> State {
        self.store.load()
    }

    /// Whether this copy can update itself at all.
    pub fn can_update(&self) -> bool {
        !matches!(self.host.installation, Installation::Managed { .. })
    }

    /// Downloads, verifies and parses the appcast.
    pub fn fetch_appcast(&self) -> Result<Appcast> {
        let data = download::get_bytes(self.fetch.as_ref(), self.config.feed_url.as_str(), MAX_FEED_BYTES)?;
        let content = crate::signature::verify_feed(&data, &self.config.public_key, self.config.feed_signing)?;
        let options =
            ParseOptions { base_url: Some(self.config.feed_url.clone()), languages: self.config.languages.clone() };
        Appcast::parse_with(content, &options)
    }

    /// Looks for an update.
    pub fn check(&self, kind: CheckKind) -> Result<Outcome> {
        let appcast = self.fetch_appcast()?;
        let now = SystemTime::now();
        let outcome = match kind {
            CheckKind::UserInitiated => select::choose(&appcast, &self.host, None),
            CheckKind::Background => {
                let mut state = self.store.load();
                let background =
                    Background { rollout_group: state.rollout_group(), skipped: state.skipped.clone(), now };
                let _ = self.store.save(&state);
                match select::choose(&appcast, &self.host, Some(&background)) {
                    Outcome::Available(u) if !u.critical && state.is_snoozed(&u.item.version, now) => {
                        Outcome::UpToDate { latest: Some(Box::new(u.item.clone())) }
                    }
                    other => other,
                }
            }
        };
        let _ = self.store.update(|s| s.last_check = Some(secs(now)));
        Ok(outcome)
    }

    /// Whether an automatic check is due, `interval` after the last one.
    pub fn is_check_due(&self, interval: Duration) -> bool {
        self.store
            .load()
            .last_check_time()
            .is_none_or(|last| SystemTime::now().duration_since(last).map_or(true, |since| since >= interval))
    }

    /// Fetches the update's release notes: the `releaseNotesLink` (checked
    /// against its `sparkle:edSignature` when it has one), else the inline
    /// description.
    pub fn release_notes(&self, update: &Update) -> Result<Option<ReleaseNotes>> {
        if let Some(link) = &update.item.release_notes {
            let data = download::get_bytes(self.fetch.as_ref(), &link.url, 4 * 1024 * 1024)?;
            if let Some(sig) = &link.ed_signature {
                self.config.public_key.verify(&data, sig)?;
            }
            let text = String::from_utf8_lossy(strip_sign_warning(&data)).into_owned();
            let lower = link.url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
            let format = if lower.ends_with(".md") || lower.ends_with(".markdown") {
                DescriptionFormat::Markdown
            } else if lower.ends_with(".txt") {
                DescriptionFormat::PlainText
            } else {
                DescriptionFormat::Html
            };
            return Ok(Some(ReleaseNotes { content: text, format }));
        }
        Ok(update.item.description.as_ref().map(|d| ReleaseNotes { content: d.content.clone(), format: d.format }))
    }

    /// Where downloads for this app go.
    pub fn download_dir(&self) -> Result<PathBuf> {
        if let Some(dir) = &self.config.download_dir {
            return Ok(dir.clone());
        }
        let base = crate::state::cache_dir().unwrap_or_else(std::env::temp_dir);
        Ok(base.join(&self.config.app_id).join("rune-sparkle"))
    }

    /// Downloads the update and verifies its EdDSA signature.
    pub fn download(
        &self,
        update: &Update,
        mut progress: impl FnMut(Progress),
        cancel: &CancelToken,
    ) -> Result<Downloaded> {
        let (Some(enclosure), Some(package)) = (&update.enclosure, update.package) else {
            return Err(Error::Unsupported("this update is downloaded from its web page".into()));
        };
        let Some(signature) = enclosure.ed_signature.as_deref() else {
            return Err(Error::Signature(if enclosure.dsa_signature.is_some() {
                "the update only has a DSA signature; EdDSA (sparkle:edSignature) is required".into()
            } else {
                "the update isn't signed (no sparkle:edSignature)".into()
            }));
        };
        let dir = self.download_dir()?;
        // Clear out earlier downloads first.
        let _ = std::fs::remove_dir_all(&dir);
        let name = download::file_name_for(&enclosure.url, package.extension());
        let path = download::download_verified(
            self.fetch.as_ref(),
            &enclosure.url,
            enclosure.length,
            signature,
            &self.config.public_key,
            &dir,
            &name,
            &mut progress,
            cancel,
        )?;
        Ok(Downloaded { update: update.clone(), path, package })
    }

    /// Installs a download. On [`Installed::QuitToFinish`], quit the app
    /// promptly.
    pub fn install(&self, downloaded: &Downloaded, options: &InstallOptions) -> Result<Installed> {
        install::install(downloaded, &self.host.installation, options)
    }

    /// "Skip This Version": background checks won't offer it again.
    pub fn skip(&self, update: &Update) -> Result<()> {
        self.store.update(|s| s.skipped = Some(SkippedUpdate::for_update(update, s.skipped.as_ref())))
    }

    /// "Remind Me Later": background checks won't offer this version for `delay`.
    pub fn remind_later(&self, update: &Update, delay: Duration) -> Result<()> {
        let until = secs(SystemTime::now() + delay);
        self.store.update(|s| s.remind_later = Some(RemindLater { version: update.item.version.clone(), until }))
    }

    /// Whether to check automatically; `None` if nobody has decided yet.
    pub fn automatic_checks(&self) -> Option<bool> {
        self.store.load().automatic_checks
    }

    pub fn set_automatic_checks(&self, enabled: bool) -> Result<()> {
        self.store.update(|s| s.automatic_checks = Some(enabled))
    }
}

/// Drops the `<!-- sparkle-sign-warning: … -->` comment Sparkle puts at the
/// top of signed release notes.
fn strip_sign_warning(data: &[u8]) -> &[u8] {
    const PREFIX: &[u8] = b"<!-- sparkle-sign-warning:";
    if !data.starts_with(PREFIX) {
        return data;
    }
    let Some(end) = data.windows(3).position(|w| w == b"-->") else { return data };
    let mut rest = &data[end + 3..];
    if rest.first() == Some(&b'\n') {
        rest = &rest[1..];
    }
    rest
}

#[cfg(all(test, feature = "sign"))]
mod tests {
    use super::*;
    use crate::download::tests::MemoryFetch;
    use crate::signature::PrivateKey;
    use crate::{Arch, Os, Platform};

    struct Fixture {
        updater: Updater,
        _dir: tempfile::TempDir,
    }

    fn fixture(feed: &str, files: &[(&str, &[u8])], key: &PrivateKey, sign_feed: bool) -> Fixture {
        fixture_trusting(feed, files, key, &key.public_key(), sign_feed)
    }

    fn fixture_trusting(
        feed: &str,
        files: &[(&str, &[u8])],
        key: &PrivateKey,
        trusted: &PublicKey,
        sign_feed: bool,
    ) -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let mut fetch = MemoryFetch::default();
        let feed_bytes = if sign_feed { key.sign_feed(feed.as_bytes()) } else { feed.as_bytes().to_vec() };
        fetch.0.insert("https://x/appcast.xml".into(), feed_bytes);
        for (url, body) in files {
            fetch.0.insert(url.to_string(), body.to_vec());
        }
        let config = Config::new("https://x/appcast.xml", &trusted.to_base64(), "1.0", "test.app")
            .unwrap()
            .state_path(dir.path().join("state.json"))
            .download_dir(dir.path().join("downloads"))
            .languages(["en"]);
        let mut updater = Updater::with_fetch(config, Arc::new(fetch)).unwrap();
        updater.set_host(Host {
            version: "1.0".into(),
            platform: Platform::new(Os::Linux, Arch::X64),
            os_version: Some("6.8".into()),
            installation: Installation::AppImage { path: dir.path().join("App.AppImage") },
            channels: vec![],
            translated: false,
        });
        Fixture { updater, _dir: dir }
    }

    fn feed_for(body: &[u8], key: &PrivateKey) -> String {
        format!(
            r#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
            <sparkle:version>2.0</sparkle:version><description sparkle:format="markdown">- new</description>
            <enclosure url="https://x/App-2.0-x86_64.AppImage" sparkle:os="linux-x64" length="{}" sparkle:edSignature="{}"/>
            </item></channel></rss>"#,
            body.len(),
            key.sign(body)
        )
    }

    #[test]
    fn check_download_skip_and_snooze() {
        let key = PrivateKey::generate().unwrap();
        let body = b"new appimage";
        let fx = fixture(&feed_for(body, &key), &[("https://x/App-2.0-x86_64.AppImage", body)], &key, true);
        let u = &fx.updater;

        let Outcome::Available(update) = u.check(CheckKind::Background).unwrap() else { panic!() };
        assert_eq!(update.version(), "2.0");
        assert!(u.state().last_check.is_some());
        let notes = u.release_notes(&update).unwrap().unwrap();
        assert_eq!(notes.format, DescriptionFormat::Markdown);

        let downloaded = u.download(&update, |_| {}, &CancelToken::new()).unwrap();
        assert_eq!(std::fs::read(&downloaded.path).unwrap(), body);

        u.remind_later(&update, Duration::from_secs(3600)).unwrap();
        assert!(matches!(u.check(CheckKind::Background).unwrap(), Outcome::UpToDate { .. }));
        assert!(matches!(u.check(CheckKind::UserInitiated).unwrap(), Outcome::Available(_)));

        u.skip(&update).unwrap();
        assert_eq!(u.state().skipped.unwrap().minor_version.as_deref(), Some("2.0"));
    }

    #[test]
    fn rejects_tampered_downloads_and_feeds() {
        let key = PrivateKey::generate().unwrap();
        let fx = fixture(&feed_for(b"real", &key), &[("https://x/App-2.0-x86_64.AppImage", b"evil")], &key, false);
        let Outcome::Available(update) = fx.updater.check(CheckKind::UserInitiated).unwrap() else { panic!() };
        assert!(fx.updater.download(&update, |_| {}, &CancelToken::new()).is_err());

        let other = PrivateKey::generate().unwrap();
        // The feed is signed with a different key than the app trusts.
        let fx = fixture_trusting(&feed_for(b"real", &key), &[], &other, &key.public_key(), true);
        assert!(matches!(fx.updater.fetch_appcast(), Err(Error::FeedSignature(_))));
    }

    #[test]
    fn unsigned_enclosures_are_refused() {
        let key = PrivateKey::generate().unwrap();
        let feed = r#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
            <sparkle:version>2.0</sparkle:version>
            <enclosure url="https://x/App.AppImage" sparkle:dsaSignature="MC0CFQ"/></item></channel></rss>"#;
        let fx = fixture(feed, &[("https://x/App.AppImage", b"x")], &key, false);
        let Outcome::Available(update) = fx.updater.check(CheckKind::UserInitiated).unwrap() else { panic!() };
        let err = fx.updater.download(&update, |_| {}, &CancelToken::new()).unwrap_err();
        assert!(err.to_string().contains("DSA"), "{err}");
    }

    #[test]
    fn strips_release_note_warnings() {
        assert_eq!(strip_sign_warning(b"<!-- sparkle-sign-warning:\nx\n-->\n<p>hi</p>"), b"<p>hi</p>");
        assert_eq!(strip_sign_warning(b"<p>hi</p>"), b"<p>hi</p>");
    }
}
