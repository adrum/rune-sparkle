//! Choosing the update for this copy of the app from an appcast.
//!
//! The rules follow Sparkle 2's (`SUAppcastDriver`,
//! `SPUAppcastItemStateResolver`) and WinSparkle's (`Appcast::Load`):
//!
//! 1. Items whose enclosures are all for other platforms, or in a form this
//!    installation can't use, are skipped, as are items on channels the app
//!    hasn't opted into and items whose `minimumUpdateVersion` is above the
//!    running version.
//! 2. Items outside `minimumSystemVersion`..`maximumSystemVersion`, or that
//!    need Apple silicon on an Intel Mac, are skipped.
//! 3. In background checks, items still in their phased rollout for this
//!    copy's group, and items the person skipped, are skipped. Critical
//!    updates ignore phased rollout.
//! 4. Updates the app can install quietly are preferred; a major upgrade
//!    (the running version is below `minimumAutoupdateVersion`) is offered
//!    only when nothing else is newer.
//! 5. The newest remaining item wins (the first, among equal versions).

use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::appcast::{Appcast, Enclosure, Item};
use crate::package::{Installation, PackageKind};
use crate::platform::{Arch, Fit, Os, Platform};
use crate::version::{compare, is_newer};

/// Phased rollouts split copies into this many groups (as Sparkle does).
pub const ROLLOUT_GROUPS: u32 = 7;

/// What's running, as far as choosing an update goes.
#[derive(Clone, Debug)]
pub struct Host {
    /// The machine-comparable version (what `sparkle:version` holds).
    pub version: String,
    pub platform: Platform,
    /// For `minimumSystemVersion` and `maximumSystemVersion`.
    pub os_version: Option<String>,
    pub installation: Installation,
    /// Channels beyond the default one that this copy takes updates from.
    pub channels: Vec<String>,
    /// An x64 build running under Rosetta on Apple silicon.
    pub translated: bool,
}

impl Host {
    /// The running copy, with `version` as its version.
    pub fn current(version: impl Into<String>) -> Host {
        Host {
            version: version.into(),
            platform: Platform::current(),
            os_version: crate::platform::os_version(),
            installation: Installation::detect(),
            channels: Vec::new(),
            translated: crate::platform::is_translated(),
        }
    }
}

/// Things that only apply to checks the person didn't ask for.
#[derive(Clone, Debug)]
pub struct Background {
    /// This copy's phased rollout group, `0..ROLLOUT_GROUPS`.
    pub rollout_group: u32,
    pub skipped: Option<SkippedUpdate>,
    pub now: SystemTime,
}

/// A version the person chose to skip, as Sparkle records it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkippedUpdate {
    /// Skip this version and anything older.
    pub minor_version: Option<String>,
    /// Skip major upgrades whose `minimumAutoupdateVersion` is at most this.
    pub major_version: Option<String>,
    /// The version that was skipped with `major_version`, checked against
    /// `ignoreSkippedUpgradesBelowVersion`.
    pub major_subrelease_version: Option<String>,
}

impl SkippedUpdate {
    /// What skipping `update` records.
    pub fn for_update(update: &Update, previous: Option<&SkippedUpdate>) -> SkippedUpdate {
        let mut skipped = previous.cloned().unwrap_or_default();
        match (&update.item.minimum_autoupdate_version, update.major_upgrade) {
            (Some(min), true) => {
                skipped.major_version = Some(min.clone());
                skipped.major_subrelease_version = Some(update.item.version.clone());
            }
            _ => skipped.minor_version = Some(update.item.version.clone()),
        }
        skipped
    }

    fn skips(&self, item: &Item, host_version: &str) -> bool {
        let host_passes_major = self.major_version.as_deref().is_none_or(|m| compare(host_version, m).is_ge());
        if !host_passes_major
            && let (Some(major), Some(item_min)) = (&self.major_version, &item.minimum_autoupdate_version)
            && compare(major, item_min).is_ge()
        {
            let subrelease_ok = match (&item.ignore_skipped_upgrades_below_version, &self.major_subrelease_version) {
                (None, _) => true,
                (Some(below), Some(sub)) => compare(sub, below).is_ge(),
                (Some(_), None) => false,
            };
            if subrelease_ok {
                return true;
            }
        }
        self.minor_version.as_deref().is_some_and(|minor| compare(minor, &item.version).is_ge())
    }
}

/// An update to offer.
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct Update {
    pub item: Item,
    /// The file to install, or `None` for a web-only or informational
    /// update (open [`Update::web_url`] instead).
    pub enclosure: Option<Enclosure>,
    pub package: Option<PackageKind>,
    /// Install promptly; don't offer "Skip This Version".
    pub critical: bool,
    /// Only tells people about the release.
    pub informational: bool,
    /// The running version is below the item's `minimumAutoupdateVersion`:
    /// ask before installing, never install silently.
    pub major_upgrade: bool,
}

impl Update {
    pub fn version(&self) -> &str {
        &self.item.version
    }

    pub fn display_version(&self) -> &str {
        self.item.display_version()
    }

    /// Where to send the person when the update can't be installed here.
    pub fn web_url(&self) -> Option<&str> {
        self.item.info_url.as_deref()
    }
}

/// The result of choosing.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome {
    Available(Box<Update>),
    /// Nothing newer that this copy can take. `latest` is the newest item
    /// for this platform, even one this OS is too old for.
    UpToDate {
        latest: Option<Box<Item>>,
    },
}

/// Chooses the update for `host` from `appcast`. Pass `background` for
/// automatic checks so phased rollouts and skipped versions apply.
pub fn choose(appcast: &Appcast, host: &Host, background: Option<&Background>) -> Outcome {
    let candidates: Vec<Update> = appcast
        .items
        .iter()
        .filter(|item| item_on_allowed_channel(item, host))
        .filter_map(|item| candidate(item, host))
        .collect();

    let supported = |c: &&Update, test_system: bool, test_major: bool| {
        (!test_system || (os_version_ok(&c.item, host) && hardware_ok(&c.item, host)))
            && (!test_major || !c.major_upgrade)
            && background.is_none_or(|bg| {
                rollout_ok(c, bg) && !bg.skipped.as_ref().is_some_and(|s| s.skips(&c.item, &host.version))
            })
    };
    let newest = |test_system: bool, test_major: bool| {
        candidates.iter().filter(|c| supported(c, test_system, test_major)).fold(
            None::<&Update>,
            |best, c| match best {
                Some(b) if compare(&b.item.version, &c.item.version).is_ge() => Some(b),
                _ => Some(c),
            },
        )
    };

    let pick = newest(true, true).filter(|u| is_newer(&u.item.version, &host.version)).or_else(|| newest(true, false));
    if let Some(update) = pick.filter(|u| is_newer(&u.item.version, &host.version)) {
        return Outcome::Available(Box::new(update.clone()));
    }
    Outcome::UpToDate { latest: newest(false, false).map(|u| Box::new(u.item.clone())) }
}

fn item_on_allowed_channel(item: &Item, host: &Host) -> bool {
    let min_update_ok = item.minimum_update_version.as_deref().is_none_or(|min| compare(min, &host.version).is_le());
    let channel_ok = item.channel.as_ref().is_none_or(|c| host.channels.iter().any(|h| h == c));
    min_update_ok && channel_ok
}

/// Builds the update an item offers this host, or `None` if it's for
/// another platform or a form this installation can't use.
fn candidate(item: &Item, host: &Host) -> Option<Update> {
    let critical =
        item.critical_update.as_ref().is_some_and(|c| c.version.as_deref().is_none_or(|v| is_newer(v, &host.version)));
    let major_upgrade = item.minimum_autoupdate_version.as_deref().is_some_and(|min| is_newer(min, &host.version));
    let base =
        Update { item: item.clone(), enclosure: None, package: None, critical, informational: false, major_upgrade };

    if item.enclosures.is_empty() {
        // Web-only: the person downloads it from the item's link.
        return item.info_url.as_ref().map(|_| Update { informational: true, ..base });
    }

    let (enclosure, package) = best_enclosure(&item.enclosures, host)?;
    if item.informational_update.as_ref().is_some_and(|i| i.applies_to(&host.version)) {
        return item.info_url.as_ref().map(|_| Update { informational: true, ..base });
    }
    Some(Update { enclosure: Some(enclosure.clone()), package: Some(package), ..base })
}

/// The best enclosure for this platform and installation, if any.
pub fn best_enclosure<'a>(enclosures: &'a [Enclosure], host: &Host) -> Option<(&'a Enclosure, PackageKind)> {
    let os = host.platform.os;
    enclosures
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.url.is_empty() && e.delta_from.is_none())
        .filter_map(|(index, e)| {
            let fit = host.platform.fit(e.os.as_deref())?;
            let kind = PackageKind::detect(&e.url, e.mime_type.as_deref()).or_else(|| {
                // A WinSparkle feed may point at a URL with no extension;
                // on Windows that's an installer.
                (fit > Fit::Unspecified && os == Os::Windows).then_some(PackageKind::Exe)
            })?;
            let preference = host.installation.preference(os, kind)?;
            Some((fit, preference, index, e, kind))
        })
        // Best fit, then the preferred form, then feed order.
        .min_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)))
        .map(|(_, _, _, e, kind)| (e, kind))
}

fn os_version_ok(item: &Item, host: &Host) -> bool {
    let Some(current) = host.os_version.as_deref() else { return true };
    let normalize = |v: &str| normalize_system_version(v, host.platform.os);
    let min_ok = item
        .minimum_system_version
        .as_deref()
        .filter(|v| !v.is_empty())
        .is_none_or(|min| compare(&normalize(min), current).is_le());
    let max_ok = item
        .maximum_system_version
        .as_deref()
        .filter(|v| !v.is_empty())
        .is_none_or(|max| compare(&normalize(max), current).is_ge());
    min_ok && max_ok
}

/// WinSparkle reads `major.minor-build` as `major.minor.build`, and a third
/// component under 100 as a service pack, which Windows 10 and later don't
/// have; both are normalized so the standard comparison works.
fn normalize_system_version(v: &str, os: Os) -> String {
    let v = v.trim();
    if os != Os::Windows {
        return v.to_string();
    }
    let v = match v.split_once('-') {
        Some((head, build)) if head.matches('.').count() == 1 => format!("{head}.{build}"),
        _ => v.to_string(),
    };
    let parts: Vec<&str> = v.split('.').collect();
    if parts.len() == 3 && parts[2].parse::<u32>().is_ok_and(|b| b < 100) {
        return format!("{}.{}", parts[0], parts[1]);
    }
    v
}

fn hardware_ok(item: &Item, host: &Host) -> bool {
    if host.platform != Platform::new(Os::MacOs, Arch::X64) {
        return true;
    }
    // macOS 27 drops Intel Macs, so requiring it means requiring Apple silicon.
    let needs_arm64 = item.hardware_requirements.iter().any(|r| r == "arm64")
        || item.minimum_system_version.as_deref().is_some_and(|min| compare(min, "27.0").is_ge());
    !needs_arm64 || host.translated
}

fn rollout_ok(update: &Update, bg: &Background) -> bool {
    if update.critical {
        return true;
    }
    let (Some(interval), Some(released)) = (update.item.phased_rollout_interval, update.item.date()) else {
        return true;
    };
    let wait = Duration::from_secs(interval.saturating_mul(u64::from(bg.rollout_group % ROLLOUT_GROUPS)));
    bg.now.duration_since(released).is_ok_and(|since| since >= wait) || wait.is_zero()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::appcast::{CriticalUpdate, InformationalUpdate};

    fn enc(url: &str, os: Option<&str>) -> Enclosure {
        Enclosure { url: url.into(), os: os.map(Into::into), ..Default::default() }
    }

    fn item(version: &str, enclosures: Vec<Enclosure>) -> Item {
        Item { version: version.into(), enclosures, ..Default::default() }
    }

    fn host(os: Os, arch: Arch, installation: Installation, version: &str) -> Host {
        Host {
            version: version.into(),
            platform: Platform::new(os, arch),
            os_version: Some(match os {
                Os::Windows => "10.0.22631".into(),
                Os::MacOs => "15.2".into(),
                _ => "6.8.0".into(),
            }),
            installation,
            channels: vec![],
            translated: false,
        }
    }

    fn win(version: &str) -> Host {
        host(Os::Windows, Arch::X64, Installation::WindowsInstaller, version)
    }

    fn feed(items: Vec<Item>) -> Appcast {
        Appcast { items, ..Default::default() }
    }

    fn available(outcome: Outcome) -> Update {
        match outcome {
            Outcome::Available(u) => *u,
            other => panic!("expected an update, got {other:?}"),
        }
    }

    #[test]
    fn picks_newest_for_platform() {
        let f = feed(vec![
            item("3", vec![enc("https://x/a-3.dmg", Some("macos"))]),
            item("2", vec![enc("https://x/a-2-setup.exe", Some("windows-x64"))]),
            item("1", vec![enc("https://x/a-1-setup.exe", Some("windows"))]),
        ]);
        let u = available(choose(&f, &win("1"), None));
        assert_eq!(u.version(), "2");
        assert_eq!(u.package, Some(PackageKind::Exe));
        assert!(matches!(choose(&f, &win("2"), None), Outcome::UpToDate { .. }));
    }

    #[test]
    fn winsparkle_multi_enclosure_items() {
        let f = feed(vec![item(
            "2",
            vec![
                enc("https://x/a-x86.exe", Some("windows-x86")),
                enc("https://x/a-arm64.exe", Some("windows-arm64")),
                enc("https://x/a.exe", Some("windows")),
                enc("https://x/a-x64.exe", Some("windows-x64")),
            ],
        )]);
        let pick = |arch| {
            available(choose(&f, &host(Os::Windows, arch, Installation::WindowsInstaller, "1"), None))
                .enclosure
                .unwrap()
                .url
        };
        assert_eq!(pick(Arch::X64), "https://x/a-x64.exe");
        assert_eq!(pick(Arch::Arm64), "https://x/a-arm64.exe");
        assert_eq!(pick(Arch::X86), "https://x/a-x86.exe");
    }

    #[test]
    fn linux_package_follows_installation() {
        let f = feed(vec![item(
            "2",
            vec![
                enc("https://x/app_2_amd64.deb", Some("linux-x64")),
                enc("https://x/App-2-x86_64.AppImage", Some("linux-x64")),
                enc("https://x/App-2-aarch64.AppImage", Some("linux-arm64")),
                enc("https://x/app-2.x86_64.rpm", Some("linux-x64")),
            ],
        )]);
        let pick = |arch, inst| available(choose(&f, &host(Os::Linux, arch, inst, "1"), None)).enclosure.unwrap().url;
        assert_eq!(pick(Arch::X64, Installation::AppImage { path: "/a".into() }), "https://x/App-2-x86_64.AppImage");
        assert_eq!(pick(Arch::Arm64, Installation::AppImage { path: "/a".into() }), "https://x/App-2-aarch64.AppImage");
        assert_eq!(pick(Arch::X64, Installation::Deb), "https://x/app_2_amd64.deb");
        assert_eq!(pick(Arch::X64, Installation::Rpm), "https://x/app-2.x86_64.rpm");
        // No arm64 .deb in the feed: nothing to offer.
        assert!(matches!(
            choose(&f, &host(Os::Linux, Arch::Arm64, Installation::Deb, "1"), None),
            Outcome::UpToDate { .. }
        ));
    }

    #[test]
    fn unspecified_os_needs_an_installable_file() {
        // A plain Sparkle macOS feed has no sparkle:os; Windows mustn't take
        // its zip, and macOS must.
        let f = feed(vec![item("2", vec![enc("https://x/App-2.zip", None)])]);
        assert!(matches!(choose(&f, &win("1"), None), Outcome::UpToDate { .. }));
        let mac = host(Os::MacOs, Arch::Arm64, Installation::MacBundle { bundle: "/A.app".into() }, "1");
        assert_eq!(available(choose(&f, &mac, None)).package, Some(PackageKind::Zip));
    }

    #[test]
    fn arch_specific_beats_universal() {
        let f = feed(vec![item(
            "2",
            vec![
                enc("https://x/u.zip", Some("macos-universal")),
                enc("https://x/arm.zip", Some("macos-arm64")),
                enc("https://x/m.zip", Some("macos")),
            ],
        )]);
        let mac = host(Os::MacOs, Arch::Arm64, Installation::MacBundle { bundle: "/A.app".into() }, "1");
        assert_eq!(available(choose(&f, &mac, None)).enclosure.unwrap().url, "https://x/arm.zip");
        let intel = host(Os::MacOs, Arch::X64, Installation::MacBundle { bundle: "/A.app".into() }, "1");
        assert_eq!(available(choose(&f, &intel, None)).enclosure.unwrap().url, "https://x/u.zip");
    }

    #[test]
    fn channels() {
        let mut beta = item("3", vec![enc("https://x/b.exe", None)]);
        beta.channel = Some("beta".into());
        let f = feed(vec![beta, item("2", vec![enc("https://x/s.exe", None)])]);
        assert_eq!(available(choose(&f, &win("1"), None)).version(), "2");
        let mut h = win("1");
        h.channels = vec!["beta".into()];
        assert_eq!(available(choose(&f, &h, None)).version(), "3");
    }

    #[test]
    fn system_versions() {
        let mut too_new = item("3", vec![enc("https://x/3.exe", None)]);
        too_new.minimum_system_version = Some("10.0.99999".into());
        let mut ok = item("2", vec![enc("https://x/2.exe", None)]);
        ok.minimum_system_version = Some("10.0".into());
        let f = feed(vec![too_new, ok]);
        assert_eq!(available(choose(&f, &win("1"), None)).version(), "2");
        // Up to date, but the newest for this platform is still reported.
        match choose(&f, &win("2"), None) {
            Outcome::UpToDate { latest } => assert_eq!(latest.unwrap().version, "3"),
            _ => panic!(),
        }

        let mut capped = item("4", vec![enc("https://x/4.exe", None)]);
        capped.maximum_system_version = Some("6.3".into());
        assert!(matches!(choose(&feed(vec![capped]), &win("1"), None), Outcome::UpToDate { .. }));
    }

    #[test]
    fn winsparkle_system_version_forms() {
        assert_eq!(normalize_system_version("10.0-22000", Os::Windows), "10.0.22000");
        assert_eq!(normalize_system_version("6.1.1", Os::Windows), "6.1");
        assert_eq!(normalize_system_version("10.0.22000", Os::Windows), "10.0.22000");
        assert_eq!(normalize_system_version("10.0-22000", Os::MacOs), "10.0-22000");
    }

    #[test]
    fn minimum_update_version() {
        let mut needs_stepping_stone = item("3", vec![enc("https://x/3.exe", None)]);
        needs_stepping_stone.minimum_update_version = Some("2".into());
        let f = feed(vec![needs_stepping_stone, item("2", vec![enc("https://x/2.exe", None)])]);
        assert_eq!(available(choose(&f, &win("1"), None)).version(), "2");
        assert_eq!(available(choose(&f, &win("2"), None)).version(), "3");
    }

    #[test]
    fn major_upgrades_come_last() {
        let mut major = item("3", vec![enc("https://x/3.exe", None)]);
        major.minimum_autoupdate_version = Some("3".into());
        let f = feed(vec![major.clone(), item("2.1", vec![enc("https://x/21.exe", None)])]);
        let u = available(choose(&f, &win("2"), None));
        assert_eq!(u.version(), "2.1");
        assert!(!u.major_upgrade);
        let u = available(choose(&feed(vec![major]), &win("2.1"), None));
        assert!(u.major_upgrade);
    }

    #[test]
    fn critical_updates() {
        let mut c = item("3", vec![enc("https://x/3.exe", None)]);
        c.critical_update = Some(CriticalUpdate { version: Some("2".into()) });
        let f = feed(vec![c]);
        assert!(available(choose(&f, &win("1"), None)).critical);
        assert!(!available(choose(&f, &win("2"), None)).critical);
    }

    #[test]
    fn informational_and_web_only() {
        let mut info = item("3", vec![enc("https://x/3.exe", None)]);
        info.info_url = Some("https://x/download".into());
        info.informational_update = Some(InformationalUpdate { versions: vec![], below_versions: vec!["2".into()] });
        let f = feed(vec![info]);
        let u = available(choose(&f, &win("1"), None));
        assert!(u.informational && u.enclosure.is_none());
        let u = available(choose(&f, &win("2"), None));
        assert!(!u.informational && u.enclosure.is_some());

        let mut web = item("4", vec![]);
        web.info_url = Some("https://x/get".into());
        let u = available(choose(&feed(vec![web]), &win("1"), None));
        assert_eq!(u.web_url(), Some("https://x/get"));
    }

    #[test]
    fn phased_rollout() {
        let mut phased = item("2", vec![enc("https://x/2.exe", None)]);
        phased.pub_date = Some("Sat, 26 Jul 2014 15:20:11 +0000".into());
        phased.phased_rollout_interval = Some(86_400);
        let released = phased.date().unwrap();
        let f = feed(vec![phased.clone()]);
        let bg = |group, days: u64| Background {
            rollout_group: group,
            skipped: None,
            now: released + Duration::from_secs(days * 86_400 + 1),
        };
        assert!(matches!(choose(&f, &win("1"), Some(&bg(0, 0))), Outcome::Available(_)));
        assert!(matches!(choose(&f, &win("1"), Some(&bg(3, 2))), Outcome::UpToDate { .. }));
        assert!(matches!(choose(&f, &win("1"), Some(&bg(3, 3))), Outcome::Available(_)));
        // A check the person asked for ignores the rollout.
        assert!(matches!(choose(&f, &win("1"), None), Outcome::Available(_)));
        // So does a critical update.
        phased.critical_update = Some(CriticalUpdate::default());
        assert!(matches!(choose(&feed(vec![phased]), &win("1"), Some(&bg(6, 0))), Outcome::Available(_)));
    }

    #[test]
    fn skipping() {
        let f = feed(vec![item("2", vec![enc("https://x/2.exe", None)])]);
        let u = available(choose(&f, &win("1"), None));
        let skipped = SkippedUpdate::for_update(&u, None);
        let bg = Background { rollout_group: 0, skipped: Some(skipped.clone()), now: SystemTime::now() };
        assert!(matches!(choose(&f, &win("1"), Some(&bg)), Outcome::UpToDate { .. }));
        // A newer release isn't covered by the skip.
        let f3 = feed(vec![item("3", vec![enc("https://x/3.exe", None)])]);
        assert!(matches!(choose(&f3, &win("1"), Some(&bg)), Outcome::Available(_)));
        // And a manual check shows it anyway.
        assert!(matches!(choose(&f, &win("1"), None), Outcome::Available(_)));
    }

    #[test]
    fn skipping_major_upgrades() {
        let mut major = item("3", vec![enc("https://x/3.exe", None)]);
        major.minimum_autoupdate_version = Some("3".into());
        let f = feed(vec![major.clone()]);
        let u = available(choose(&f, &win("2"), None));
        let skipped = SkippedUpdate::for_update(&u, None);
        assert_eq!(skipped.major_version.as_deref(), Some("3"));
        let bg = Background { rollout_group: 0, skipped: Some(skipped), now: SystemTime::now() };
        // 3.1 is the same major upgrade: still skipped.
        let mut next = major.clone();
        next.version = "3.1".into();
        assert!(matches!(choose(&feed(vec![next.clone()]), &win("2"), Some(&bg)), Outcome::UpToDate { .. }));
        // Unless it says skips below 3.1 don't count.
        next.ignore_skipped_upgrades_below_version = Some("3.1".into());
        assert!(matches!(choose(&feed(vec![next]), &win("2"), Some(&bg)), Outcome::Available(_)));
    }

    #[test]
    fn apple_silicon_only() {
        let mut arm_only = item("2", vec![enc("https://x/2.zip", None)]);
        arm_only.hardware_requirements = vec!["arm64".into()];
        let f = feed(vec![arm_only]);
        let mut intel = host(Os::MacOs, Arch::X64, Installation::MacBundle { bundle: "/A.app".into() }, "1");
        assert!(matches!(choose(&f, &intel, None), Outcome::UpToDate { .. }));
        intel.translated = true;
        assert!(matches!(choose(&f, &intel, None), Outcome::Available(_)));
        let arm = host(Os::MacOs, Arch::Arm64, Installation::MacBundle { bundle: "/A.app".into() }, "1");
        assert!(matches!(choose(&f, &arm, None), Outcome::Available(_)));
    }

    #[test]
    fn managed_installs_never_update() {
        let f = feed(vec![item("2", vec![enc("https://x/2.AppImage", None), enc("https://x/2.deb", None)])]);
        let flatpak = host(Os::Linux, Arch::X64, Installation::Managed { by: "Flatpak".into() }, "1");
        assert!(matches!(choose(&f, &flatpak, None), Outcome::UpToDate { .. }));
    }
}
