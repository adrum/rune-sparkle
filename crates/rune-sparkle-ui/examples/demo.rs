//! The update window in each of its states.
//!
//! ```sh
//! cargo run --example demo -- --list-scenes
//! cargo run --example demo -- --snap available.png --scene available --settle
//! ```

use rune::AppSpec;
use rune_sparkle::appcast::Appcast;
use rune_sparkle::select::{Host, choose};
use rune_sparkle::{Arch, Installation, Os, Outcome, Platform, ReleaseNotes};
use rune_sparkle_ui::{HasUpdater, Phase, UpdaterUi};

#[derive(Default)]
struct State {
    updates: UpdaterUi,
}

impl HasUpdater for State {
    fn updater_ui(&self) -> &UpdaterUi {
        &self.updates
    }
    fn updater_ui_mut(&mut self) -> &mut UpdaterUi {
        &mut self.updates
    }
}

const FEED: &str = r#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
  <title>0.4.0</title><sparkle:version>0.4.0</sparkle:version>
  <description><![CDATA[<h2>What's new</h2>
<ul>
  <li>Scans are <strong>twice as fast</strong> on large folders.</li>
  <li>The Filter field is a toolbar item, so you can move or remove it.</li>
  <li>Fixes a crash on launch on macOS 26.</li>
</ul>
<p>See the <a href="https://example.com/notes">full release notes</a>.</p>]]></description>
  <enclosure url="https://example.com/App-0.4.0.zip" length="24123451" sparkle:edSignature="AAAA"/>
</item></channel></rss>"#;

fn sample_update() -> Box<rune_sparkle::Update> {
    let feed = Appcast::parse(FEED.as_bytes()).expect("sample feed");
    let host = Host {
        version: "0.3.2".into(),
        platform: Platform::new(Os::MacOs, Arch::Arm64),
        os_version: Some("15.2".into()),
        installation: Installation::MacBundle { bundle: "/Applications/Demo.app".into() },
        channels: vec![],
        translated: false,
    };
    match choose(&feed, &host, None) {
        Outcome::Available(update) => update,
        _ => unreachable!("the sample feed has an update"),
    }
}

fn init() -> State {
    let mut s = State::default();
    s.updates.app_name = "Demo".into();
    s.updates.current_version = "0.3.2".into();
    available(&mut s);
    s
}

fn available(s: &mut State) {
    let update = sample_update();
    let notes = update.item.description.as_ref().map(|d| ReleaseNotes { content: d.content.clone(), format: d.format });
    s.updates.phase = Phase::Available { update, notes };
}

fn main() {
    rune_sparkle::run_helper_if_requested();
    rune::run(AppSpec::<State> {
        scenes: &[
            ("available", available),
            ("checking", |s| s.updates.phase = Phase::Checking),
            ("up-to-date", |s| s.updates.phase = Phase::UpToDate { latest: Some("0.3.2".into()) }),
            ("downloading", |s| s.updates.phase = Phase::Downloading { update: sample_update(), fraction: Some(0.42) }),
            ("installing", |s| s.updates.phase = Phase::Installing),
            ("failed", |s| {
                s.updates.phase =
                    Phase::Failed("the update's signature didn't verify: the signature doesn't match the file".into())
            }),
            ("unavailable", |s| s.updates.phase = Phase::Unavailable("This copy is updated by Flatpak.".into())),
        ],
        ..AppSpec::new("Software Update", (560.0, 440.0), init, rune_sparkle_ui::view::<State>)
    });
}
