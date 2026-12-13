# rune-sparkle

Self-updates for desktop apps on Windows, Linux and macOS, read from the same appcasts [Sparkle](https://sparkle-project.org) and [WinSparkle](https://winsparkle.org) use. Built for [Rune](https://github.com/anomalyco/rune) apps, but the core has no UI and works in any Rust app.

- **One feed, one key, every platform.** rune-sparkle reads Sparkle 2 and WinSparkle appcasts unchanged and verifies the same EdDSA (Ed25519) signatures. Keys from Sparkle's `generate_keys` work, and so do signatures from `sign_update` and signed feeds from `generate_appcast`. Its own CLI's output works with them in turn.
- **Every OS and architecture.** Windows x86, x64 and arm64; Linux x64, arm64 and anything else Rust targets; macOS Apple silicon, Intel and universal.
- **Updates in the form the app was installed.** An AppImage updates to the new AppImage, a `.deb` install to the new `.deb`, an installed Windows app through its installer, and a macOS `.app` by swapping the bundle.

## Crates

| Crate | What it is |
| --- | --- |
| [`rune-sparkle`](crates/rune-sparkle) | The library: parse, choose, verify, download, install. No UI. |
| [`rune-sparkle-cli`](crates/rune-sparkle-cli) | The `rune-sparkle` tool: generate keys, sign updates and feeds, add releases to an appcast. |
| [`rune-sparkle-ui`](crates/rune-sparkle-ui) | An optional Rune update window: release notes, **Install and Relaunch**, **Skip This Version**, **Remind Me Later**, progress, errors, and a "Check for Updates…" menu item. |

## Using it

```rust
use rune_sparkle::{CheckKind, Config, Outcome, Updater};
use rune_sparkle::download::CancelToken;
use rune_sparkle::install::{InstallOptions, Installed};

fn main() -> rune_sparkle::Result<()> {
    // On Windows, a copy of the app finishes the install after the app has
    // quit. Call this first; it returns at once in a normal launch.
    rune_sparkle::run_helper_if_requested();

    let config = Config::new(
        "https://downloads.example.com/app/appcast.xml",
        "G67rL6eZhgVbnl1nnphlrq7M3RuVXvaxqTqEexPcYAE=", // your SUPublicEDKey
        env!("CARGO_PKG_VERSION"),
        "com.example.app",
    )?;
    let updater = Updater::new(config)?; // every call blocks: use a background thread

    if let Outcome::Available(update) = updater.check(CheckKind::UserInitiated)? {
        println!("{} is available", update.display_version());
        let notes = updater.release_notes(&update)?;
        let download = updater.download(&update, |p| println!("{:?}", p.fraction()), &CancelToken::new())?;
        if updater.install(&download, &InstallOptions::default())? == Installed::QuitToFinish {
            std::process::exit(0); // the new version starts once this one exits
        }
    }
    Ok(())
}
```

### Networking

The default `http` feature fetches over HTTPS with [ureq](https://crates.io/crates/ureq) and rustls on ring. It needs no C toolchain or cmake, so it cross-compiles cleanly. To reuse your own HTTP client, proxy settings or TLS stack, turn off default features and implement `rune_sparkle::download::Fetch`:

```rust
use std::io::Read;
use rune_sparkle::download::Fetch;

struct MyFetch;
impl Fetch for MyFetch {
    fn get(&self, url: &str) -> rune_sparkle::Result<(Option<u64>, Box<dyn Read + Send>)> {
        // Return the body's length if known, and a reader over it.
        todo!()
    }
}

let updater = rune_sparkle::Updater::with_fetch(config, std::sync::Arc::new(MyFetch))?;
```

Download progress is reported at most about 20 times a second, so the callback can wake a UI directly.

For automatic checks use `CheckKind::Background`. It respects phased rollouts, skipped versions and "Remind Me Later" (`Updater::skip`, `Updater::remind_later`); `Updater::is_check_due` tells when one is due.

## The Rune update window

![The update window](https://raw.githubusercontent.com/adrum/rune-sparkle/main/docs/update-window.png)

Keep an `UpdaterUi` in your app's state and attach an `Updater` once the app is running:

```rust
use rune_sparkle_ui::{HasUpdater, Options, UpdaterUi};

#[derive(Default)]
struct State { updates: UpdaterUi }

impl HasUpdater for State {
    fn updater_ui(&self) -> &UpdaterUi { &self.updates }
    fn updater_ui_mut(&mut self) -> &mut UpdaterUi { &mut self.updates }
}

fn main() {
    rune_sparkle::run_helper_if_requested();
    let app = rune::App::new(spec).menu_item(rune_sparkle_ui::menu_item::<State>());
    let handle = app.handle();
    app.on_ready(move |_| {
        let updater = rune_sparkle::Updater::new(config).expect("updater");
        rune_sparkle_ui::attach(handle.clone(), updater, Options { app_name: "My App".into(), ..Options::default() });
    })
    .run();
}
```

`attach` checks once a day in the background and opens the window when there's an update. "Check for Updates…" opens it right away. To show the panel inside a window of your own, such as a Settings page, use `rune_sparkle_ui::view` with `Options { open_window: false, .. }` and send it `Action`s. Linux has no native menu bar, so give Linux users a button that sends `Action::CheckNow`.

`rune-sparkle-ui` targets Rune's latest `dev` revision. Rune's `[patch.crates-io]` entries don't carry over from a git dependency, so your workspace needs them at the same revision. See [Rune's instructions](https://github.com/anomalyco/rune/blob/dev/crates/rune/README.md#depending-on-rune) and this crate's `Cargo.toml`. To see every state of the window:

```sh
cd crates/rune-sparkle-ui
cargo run --example demo -- --snap available.png --scene available --settle
```

## How updates are installed

| Installed as | Update | What happens |
| --- | --- | --- |
| macOS `.app` | `.zip`, `.tar.gz`/`.xz`/`.bz2`, `.dmg` | Unpacked beside the app. The bundle ID and code-signing team must match. The two bundles are swapped atomically, then the app relaunches. An administrator prompt appears only if the app's folder isn't writable. |
| macOS `.app` | `.pkg` | Opened in Installer. |
| Linux AppImage | `.AppImage` | Written beside `$APPIMAGE` and renamed over it, then the app relaunches. |
| Linux `.deb` / `.rpm` | the same | Installed with `pkexec` and apt, dnf, zypper or rpm, then the app relaunches. |
| Portable folder (Linux, Windows) | `.tar.*`, `.zip` | Unpacked beside the folder and swapped with it, then the app relaunches. |
| Windows installer | `.exe`, `.msi` | After the app quits, the installer runs with `sparkle:installerArguments`, elevated only if it asks. Then the app relaunches. |
| Windows | `.msix` | Opened in App Installer. |
| Flatpak, Snap, Mac App Store, Microsoft Store | | Never updated: the store does that. |

**Windows apps need a manifest with `<requestedExecutionLevel level="asInvoker"/>`.** The helper that finishes a Windows install is a temporary copy of the app (named `<app>-relaunch-helper.exe`). Without an execution level, Windows' installer detection can demand administrator rights to start it, or to start the app itself. If the app's own name contains "update", "setup", "install" or "patch", it needs `asInvoker` even to start normally. Call `rune_sparkle::run_helper_if_requested()` first in `main`.

Every download is checked against the appcast's `length` and its `sparkle:edSignature` before anything is unpacked or run. Updates with only a legacy DSA signature are refused.

## The appcast

A normal Sparkle appcast, with `sparkle:os` on each enclosure to say what it's for. Sparkle knows `macos`; WinSparkle adds `windows`, `windows-x86`, `windows-x64` and `windows-arm64`. rune-sparkle reads those and extends the pattern: `linux-x64`, `linux-arm64`, `macos-arm64`, `macos-universal`, and so on. An enclosure for this exact architecture wins over a universal one, which wins over an OS-only one.

Give each platform its own `<item>`. Sparkle reads only the first enclosure of an item, and it skips items for other OSes, so the feed stays valid for Sparkle and WinSparkle apps too. One exception: a Linux AppImage and `.deb` for the same architecture belong together in one item, and the file type picks between them.

```xml
<item>
  <title>2.0</title>
  <sparkle:version>2.0</sparkle:version>
  <pubDate>Fri, 11 Dec 2026 12:00:00 +0000</pubDate>
  <enclosure url="https://example.com/App-2.0-x64-setup.exe" length="12345678"
             type="application/octet-stream" sparkle:os="windows-x64"
             sparkle:installerArguments="/S" sparkle:edSignature="…"/>
</item>
<item>
  <title>2.0</title>
  <sparkle:version>2.0</sparkle:version>
  <pubDate>Fri, 11 Dec 2026 12:00:00 +0000</pubDate>
  <enclosure url="https://example.com/App-2.0-x86_64.AppImage" length="…" sparkle:os="linux-x64" sparkle:edSignature="…"/>
  <enclosure url="https://example.com/app_2.0_amd64.deb" length="…" sparkle:os="linux-x64" sparkle:edSignature="…"/>
</item>
```

Also supported: channels, phased rollouts, critical updates (optionally only below a version), minimum and maximum system versions, `minimumAutoupdateVersion` and `ignoreSkippedUpgradesBelowVersion`, `minimumUpdateVersion`, informational and web-only updates, `hardwareRequirements`, localized release notes (`xml:lang`), inline descriptions in HTML, Markdown or plain text, and Sparkle 2.9's signed feeds. On Windows, `minimumSystemVersion` is the Windows version (`10.0.22000` for Windows 11). WinSparkle's `10.0-22000` form works too. On Linux it's the kernel version.

## The CLI

```sh
cargo install --path crates/rune-sparkle-cli

rune-sparkle generate-keys -x private-key.txt     # prints the public key
rune-sparkle sign App.zip --ed-key-file private-key.txt
# sparkle:edSignature="…" length="…"   (the same line sign_update prints)

rune-sparkle add appcast.xml --file App-2.0-x64-setup.exe \
  --url https://example.com/App-2.0-x64-setup.exe \
  --version 2.0 --os windows-x64 --installer-arguments /S \
  --description-file notes.md --description-format markdown \
  --max-versions 5 --sign-feed --ed-key-file private-key.txt

rune-sparkle verify-feed appcast.xml --public-key G67rL6eZ…
```

The private key can also come from `SPARKLE_PRIVATE_KEY` or `--ed-key-stdin`, which suits CI.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

The test fixtures in `crates/rune-sparkle/tests/fixtures/sparkle` come from Sparkle, under [its license](crates/rune-sparkle/tests/fixtures/sparkle/LICENSE). The version comparison, the appcast rules and the EdDSA test vectors follow Sparkle and WinSparkle.
