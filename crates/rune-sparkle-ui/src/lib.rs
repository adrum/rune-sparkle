//! A Rune update window for [rune-sparkle](rune_sparkle): what's new, then
//! **Install and Relaunch**, **Skip This Version** and **Remind Me Later**,
//! with download progress and errors in the same window.
//!
//! Keep an [`UpdaterUi`] in your app's state, implement [`HasUpdater`],
//! [`attach`] an [`Updater`] once the app runs, and add the
//! [`menu_item`]:
//!
//! ```ignore
//! use rune_sparkle_ui::{HasUpdater, UpdaterUi};
//!
//! #[derive(Default)]
//! struct State { updates: UpdaterUi /* , … */ }
//!
//! impl HasUpdater for State {
//!     fn updater_ui(&self) -> &UpdaterUi { &self.updates }
//!     fn updater_ui_mut(&mut self) -> &mut UpdaterUi { &mut self.updates }
//! }
//!
//! fn main() {
//!     rune_sparkle::run_helper_if_requested();
//!     let app = rune::App::new(spec).menu_item(rune_sparkle_ui::menu_item::<State>());
//!     let handle = app.handle();
//!     app.on_ready(move |_| {
//!         let updater = rune_sparkle::Updater::new(config).unwrap();
//!         rune_sparkle_ui::attach(handle.clone(), updater, rune_sparkle_ui::Options::default());
//!     }).run();
//! }
//! ```
//!
//! [`view`] renders the same panel inside a window of your own (a Settings
//! page, say) instead of the standalone [`window`].

use std::sync::{Arc, Mutex};
use std::time::Duration;

use rune::{AppHandle, CloseResponse, Cx, El, MenuItem, SharedWindowSpec, Tx, WindowHandle, col, row, text};
use rune_kit::{Button, ButtonVariant, Kit, Markdown, Progress};
use rune_sparkle::appcast::DescriptionFormat;
use rune_sparkle::download::CancelToken;
use rune_sparkle::install::{InstallOptions, Installed};
use rune_sparkle::{CheckKind, Outcome, ReleaseNotes, Update, Updater};

/// The key of the standalone update window.
pub const WINDOW_KEY: &str = "rune-sparkle-update";

/// Lets the update UI find its state inside your app's state.
pub trait HasUpdater: Send + 'static {
    fn updater_ui(&self) -> &UpdaterUi;
    fn updater_ui_mut(&mut self) -> &mut UpdaterUi;
}

/// Where the updater is.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    /// Nothing to show.
    #[default]
    Idle,
    Checking,
    UpToDate {
        /// The newest version the feed has for this platform.
        latest: Option<String>,
    },
    Available {
        update: Box<Update>,
        notes: Option<ReleaseNotes>,
    },
    Downloading {
        update: Box<Update>,
        /// 0.0–1.0, when the size is known.
        fraction: Option<f64>,
    },
    Installing,
    /// The app is about to quit so the new version can start.
    Relaunching,
    Failed(String),
    /// This copy is updated by a store or package manager, not by us.
    Unavailable(String),
}

/// The update UI's state. Keep one in your app's state.
#[derive(Clone, Default)]
pub struct UpdaterUi {
    pub phase: Phase,
    /// The running version, for "You're up to date" lines.
    pub current_version: String,
    /// The app's name for headings ("A new version of {app_name}…").
    pub app_name: String,
    driver: Option<Driver>,
    window: Option<WindowHandle>,
}

impl std::fmt::Debug for UpdaterUi {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("UpdaterUi").field("phase", &self.phase).field("attached", &self.driver.is_some()).finish()
    }
}

impl PartialEq for UpdaterUi {
    fn eq(&self, other: &Self) -> bool {
        self.phase == other.phase && self.current_version == other.current_version && self.app_name == other.app_name
    }
}

impl UpdaterUi {
    /// Whether an [`Updater`] has been attached.
    pub fn is_attached(&self) -> bool {
        self.driver.is_some()
    }

    /// Asks for an action; ignored until [`attach`] has run.
    pub fn send(&self, action: Action) {
        if let Some(driver) = &self.driver {
            (driver.0)(action);
        }
    }
}

/// What the person asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// "Check for Updates…": opens the window and checks.
    CheckNow,
    /// An automatic check: opens the window only when there's an update.
    CheckInBackground,
    InstallAndRelaunch,
    Skip,
    RemindLater,
    /// Opens a web-only update's page.
    OpenDownloadPage,
    CancelDownload,
    Close,
}

#[derive(Clone)]
struct Driver(Arc<dyn Fn(Action) + Send + Sync>);

/// Settings for [`attach`].
#[derive(Clone, Debug)]
pub struct Options {
    /// Check this often in the background; `None` to only check on request.
    pub check_interval: Option<Duration>,
    /// The app's name for headings.
    pub app_name: String,
    /// How long "Remind Me Later" waits.
    pub remind_later: Duration,
    /// Open the standalone window when an update turns up or the person
    /// checks. Turn off to show [`view`] in a window of your own.
    pub open_window: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            check_interval: Some(Duration::from_secs(24 * 60 * 60)),
            app_name: String::new(),
            remind_later: Duration::from_secs(24 * 60 * 60),
            open_window: true,
        }
    }
}

/// Connects `updater` to the UI and starts automatic checks when they're due.
pub fn attach<S: HasUpdater>(handle: AppHandle<S>, updater: Updater, options: Options) {
    let updater = Arc::new(updater);
    let cancel: Arc<Mutex<Option<CancelToken>>> = Arc::default();
    let version = updater.config().version.clone();
    let app_name = if options.app_name.is_empty() { updater.config().app_id.clone() } else { options.app_name.clone() };

    let driver = {
        let handle = handle.clone();
        let updater = updater.clone();
        let options = options.clone();
        Driver(Arc::new(move |action| run(action, &handle, &updater, &options, &cancel)))
    };
    let unavailable = match &updater.host().installation {
        rune_sparkle::Installation::Managed { by } => Some(format!("This copy is updated by {by}.")),
        _ => None,
    };
    {
        let driver = driver.clone();
        handle.update(move |s, _| {
            let ui = s.updater_ui_mut();
            ui.driver = Some(driver);
            ui.current_version = version;
            ui.app_name = app_name;
            if let Some(reason) = unavailable {
                ui.phase = Phase::Unavailable(reason);
            }
        });
    }

    if let Some(interval) = options.check_interval {
        if updater.can_update() && updater.automatic_checks() != Some(false) {
            let driver = driver.clone();
            let updater = updater.clone();
            spawn("rune-sparkle schedule", move || {
                loop {
                    if updater.is_check_due(interval) {
                        (driver.0)(Action::CheckInBackground);
                    }
                    std::thread::sleep(interval.min(Duration::from_secs(60 * 60)));
                }
            });
        }
    }
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    let _ = std::thread::Builder::new().name(name.into()).spawn(f);
}

fn set<S: HasUpdater>(handle: &AppHandle<S>, phase: Phase) {
    handle.update(move |s, _| s.updater_ui_mut().phase = phase);
}

fn open_window<S: HasUpdater>(handle: &AppHandle<S>, options: &Options) {
    if options.open_window {
        handle.update(|s, tx| show_window(s, tx));
    }
}

fn show_window<S: HasUpdater>(s: &mut S, tx: &mut Tx) {
    match &s.updater_ui().window {
        Some(window) => {
            window.show();
            window.focus();
        }
        None => {
            let window = tx.open_shared_window(window::<S>());
            s.updater_ui_mut().window = Some(window);
        }
    }
}

fn close_window<S: HasUpdater>(s: &mut S) {
    if let Some(window) = s.updater_ui_mut().window.take() {
        window.close();
    }
}

fn run<S: HasUpdater>(
    action: Action,
    handle: &AppHandle<S>,
    updater: &Arc<Updater>,
    options: &Options,
    cancel: &Arc<Mutex<Option<CancelToken>>>,
) {
    match action {
        Action::CheckNow | Action::CheckInBackground => {
            let background = action == Action::CheckInBackground;
            if !updater.can_update() {
                return;
            }
            if !background {
                set(handle, Phase::Checking);
                open_window(handle, options);
            }
            let (handle, updater, options) = (handle.clone(), updater.clone(), options.clone());
            spawn("rune-sparkle check", move || {
                let kind = if background { CheckKind::Background } else { CheckKind::UserInitiated };
                let phase = match updater.check(kind) {
                    Ok(Outcome::Available(update)) => {
                        let notes = updater.release_notes(&update).ok().flatten();
                        Phase::Available { update, notes }
                    }
                    Ok(Outcome::UpToDate { latest }) => {
                        Phase::UpToDate { latest: latest.map(|i| i.display_version().to_string()) }
                    }
                    Err(e) => Phase::Failed(e.to_string()),
                };
                let show = !background || matches!(phase, Phase::Available { .. });
                if background && !show {
                    return;
                }
                set(&handle, phase);
                if show {
                    open_window(&handle, &options);
                }
            });
        }
        Action::InstallAndRelaunch => {
            let handle = handle.clone();
            let updater = updater.clone();
            let token = CancelToken::new();
            *cancel.lock().unwrap() = Some(token.clone());
            handle.update({
                let handle = handle.clone();
                move |s, _| {
                    let Phase::Available { update, .. } = &s.updater_ui().phase else { return };
                    let update = update.clone();
                    s.updater_ui_mut().phase = Phase::Downloading { update: update.clone(), fraction: None };
                    spawn("rune-sparkle install", move || install(&handle, &updater, &update, &token));
                }
            });
        }
        Action::CancelDownload => {
            if let Some(token) = cancel.lock().unwrap().take() {
                token.cancel();
            }
        }
        Action::Skip | Action::RemindLater => {
            let (updater, delay) = (updater.clone(), options.remind_later);
            handle.update(move |s, _| {
                if let Phase::Available { update, .. } = &s.updater_ui().phase {
                    let _ =
                        if action == Action::Skip { updater.skip(update) } else { updater.remind_later(update, delay) };
                }
                s.updater_ui_mut().phase = Phase::Idle;
                close_window(s);
            });
        }
        Action::OpenDownloadPage => {
            handle.update(|s, tx| {
                if let Phase::Available { update, .. } = &s.updater_ui().phase {
                    if let Some(url) = update.web_url() {
                        let _ = tx.open_url(url);
                    }
                }
            });
        }
        Action::Close => {
            handle.update(|s, _| {
                let ui = s.updater_ui_mut();
                if !matches!(
                    ui.phase,
                    Phase::Downloading { .. } | Phase::Installing | Phase::Relaunching | Phase::Unavailable(_)
                ) {
                    ui.phase = Phase::Idle;
                }
                close_window(s);
            });
        }
    }
}

fn install<S: HasUpdater>(handle: &AppHandle<S>, updater: &Updater, update: &Update, token: &CancelToken) {
    let progress_handle = handle.clone();
    let boxed = Box::new(update.clone());
    let downloaded = updater.download(
        update,
        move |p| {
            let fraction = p.fraction();
            let update = boxed.clone();
            progress_handle.update(move |s, _| s.updater_ui_mut().phase = Phase::Downloading { update, fraction });
        },
        token,
    );
    let downloaded = match downloaded {
        Ok(d) => d,
        Err(rune_sparkle::Error::Cancelled) => {
            let update = Box::new(update.clone());
            let notes = updater.release_notes(&update).ok().flatten();
            return set(handle, Phase::Available { update, notes });
        }
        Err(e) => return set(handle, Phase::Failed(e.to_string())),
    };
    set(handle, Phase::Installing);
    match updater.install(&downloaded, &InstallOptions::default()) {
        Ok(Installed::QuitToFinish) => handle.update(|s, tx| {
            s.updater_ui_mut().phase = Phase::Relaunching;
            tx.quit();
        }),
        Ok(Installed::HandedOff) => handle.update(|s, _| {
            s.updater_ui_mut().phase = Phase::Idle;
            close_window(s);
        }),
        Err(rune_sparkle::Error::Cancelled) => {
            let update = Box::new(update.clone());
            set(handle, Phase::Available { update, notes: None })
        }
        Err(e) => set(handle, Phase::Failed(e.to_string())),
    }
}

/// A "Check for Updates…" menu item (in the app menu on macOS; give it a
/// `.menu("Help")` for the Windows menu bar). Linux has no native menu bar:
/// put a button that sends [`Action::CheckNow`] in your UI instead.
pub fn menu_item<S: HasUpdater>() -> MenuItem<S> {
    MenuItem::new("Check for Updates…", check_now::<S>).id("rune-sparkle-check").after("about")
}

fn check_now<S: HasUpdater>(s: &mut S, _: &mut Tx) {
    s.updater_ui().send(Action::CheckNow);
}

/// The standalone update window.
pub fn window<S: HasUpdater>() -> SharedWindowSpec<S> {
    SharedWindowSpec::new(WINDOW_KEY, "Software Update", (560.0, 440.0), view::<S>)
        .min_size((440.0, 260.0))
        .on_close_request(close_requested::<S> as fn(&mut S, &mut Tx) -> CloseResponse)
}

fn close_requested<S: HasUpdater>(s: &mut S, _: &mut Tx) -> CloseResponse {
    let ui = s.updater_ui_mut();
    ui.window = None;
    if !matches!(ui.phase, Phase::Downloading { .. } | Phase::Installing | Phase::Relaunching | Phase::Unavailable(_)) {
        ui.phase = Phase::Idle;
    }
    CloseResponse::Close
}

/// The update panel, for any window.
pub fn view<S: HasUpdater>(s: &S, cx: &mut Cx<S>) -> El {
    let k = Kit::neutral(cx.system_dark());
    let ui = s.updater_ui();
    let name = if ui.app_name.is_empty() { "this app" } else { ui.app_name.as_str() };
    let heading =
        |t: String| text(t).font(rune::TextStyle::new(17.0, 700.0)).color(k.c.text_base).role("heading").level(1);
    let body = |t: String| text(t).color(k.c.text_muted).wrap();

    let button = |label: &str, variant: ButtonVariant, action: Action| {
        Button::new(label).variant(variant).on_press(move |s: &mut S| s.updater_ui().send(action)).build(&k)
    };

    let content: Vec<El> = match &ui.phase {
        Phase::Idle | Phase::Checking => vec![heading("Checking for updates…".into()), Progress::new(None).build(&k)],
        Phase::UpToDate { .. } => vec![
            heading("You're up to date".into()),
            body(format!("{name} {} is the newest version available.", ui.current_version)),
            row().justify_end().w_full().child(button("OK", ButtonVariant::Contrast, Action::Close)),
        ],
        Phase::Available { update, notes } => {
            let mut items = vec![
                heading(if update.informational {
                    format!("{name} {} is available", update.display_version())
                } else {
                    format!("A new version of {name} is available")
                }),
                body(format!(
                    "{name} {} is available. You have {}.{}",
                    update.display_version(),
                    ui.current_version,
                    if update.critical { " This is an important update." } else { "" }
                )),
            ];
            if let Some(notes) = notes {
                items.push(notes_view(notes, &k));
            }
            let mut buttons = row().gap(8.0).w_full();
            if !update.critical {
                buttons = buttons.child(button("Skip This Version", ButtonVariant::Ghost, Action::Skip));
            }
            buttons = buttons.child(col().grow(1.0));
            if !update.critical {
                buttons = buttons.child(button("Remind Me Later", ButtonVariant::Neutral, Action::RemindLater));
            }
            buttons = if update.informational {
                buttons.child(button("Download…", ButtonVariant::Contrast, Action::OpenDownloadPage))
            } else {
                buttons.child(button("Install and Relaunch", ButtonVariant::Contrast, Action::InstallAndRelaunch))
            };
            items.push(buttons);
            items
        }
        Phase::Downloading { update, fraction } => vec![
            heading(format!("Downloading {name} {}…", update.display_version())),
            Progress::new(fraction.map(|f| f as f32)).show_value().build(&k),
            row().justify_end().w_full().child(button("Cancel", ButtonVariant::Neutral, Action::CancelDownload)),
        ],
        Phase::Installing => vec![heading("Installing…".into()), Progress::new(None).build(&k)],
        Phase::Relaunching => vec![heading(format!("Restarting {name}…"))],
        Phase::Failed(message) => vec![
            heading("The update didn't work".into()),
            body(message.clone()),
            row()
                .gap(8.0)
                .justify_end()
                .w_full()
                .child(button("Close", ButtonVariant::Neutral, Action::Close))
                .child(button("Try Again", ButtonVariant::Contrast, Action::CheckNow)),
        ],
        Phase::Unavailable(reason) => vec![
            heading("Updates come from elsewhere".into()),
            body(reason.clone()),
            row().justify_end().w_full().child(button("OK", ButtonVariant::Contrast, Action::Close)),
        ],
    };

    let mut panel = col().w_full().h_full().gap(14.0).padding(24.0).fill(k.c.bg_base);
    for item in content {
        panel = panel.child(item);
    }
    panel
}

fn notes_view(notes: &ReleaseNotes, k: &Kit) -> El {
    let markdown = match notes.format {
        DescriptionFormat::Markdown => notes.content.clone(),
        DescriptionFormat::Html => html_to_markdown(&notes.content),
        DescriptionFormat::PlainText => notes.content.lines().map(|l| format!("{l}  ")).collect::<Vec<_>>().join("\n"),
    };
    col()
        .w_full()
        .grow(1.0)
        .padding(12.0)
        .radius(8.0)
        .fill(k.c.layer_01)
        .scroll(rune::ScrollSpec::default())
        .child(Markdown::new(markdown).build(k))
}

/// Release notes are usually simple HTML (`<h2>`, `<p>`, `<ul><li>`, links,
/// emphasis). Turns that into Markdown for Rune's renderer; anything else
/// is reduced to its text.
pub fn html_to_markdown(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    let mut href: Option<String> = None;
    let mut link_start = 0;
    while let Some(lt) = rest.find('<') {
        out.push_str(&decode_entities(&collapse_ws(&rest[..lt])));
        let Some(gt) = rest[lt..].find('>') else {
            rest = &rest[lt..];
            break;
        };
        let tag = &rest[lt + 1..lt + gt];
        rest = &rest[lt + gt + 1..];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect::<String>()
            .to_ascii_lowercase();
        match (name.as_str(), closing) {
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6", false) => {
                let level = name[1..].parse::<usize>().unwrap_or(2).min(4);
                out.push_str(&format!("\n\n{} ", "#".repeat(level)));
            }
            ("h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "div" | "ul" | "ol", _) => out.push_str("\n\n"),
            ("br", _) => out.push_str("  \n"),
            ("li", false) => out.push_str("\n- "),
            ("strong" | "b", _) => out.push_str("**"),
            ("em" | "i", _) => out.push('*'),
            ("code", _) => out.push('`'),
            ("a", false) => {
                href = attr_value(tag, "href");
                link_start = out.len();
                if href.is_some() {
                    out.push('[');
                }
            }
            ("a", true) => {
                if let Some(url) = href.take() {
                    if out.len() > link_start {
                        out.push_str(&format!("]({url})"));
                    }
                }
            }
            ("script" | "style", false) => {
                let end = format!("</{name}");
                rest = rest.find(&end).map_or("", |i| &rest[i..]);
            }
            _ => {}
        }
    }
    out.push_str(&decode_entities(&collapse_ws(rest)));
    // Tidy blank runs.
    let mut tidy = String::new();
    let mut blank = 0;
    for line in out.lines() {
        let line = line.trim_end_matches(' ').to_string() + if line.ends_with("  ") { "  " } else { "" };
        if line.trim().is_empty() {
            blank += 1;
            if blank > 1 {
                continue;
            }
        } else {
            blank = 0;
        }
        tidy.push_str(line.trim_start());
        tidy.push('\n');
    }
    tidy.trim().to_string()
}

fn collapse_ws(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut space = false;
    for c in s.chars() {
        if c.is_whitespace() {
            if !space {
                out.push(' ');
            }
            space = true;
        } else {
            out.push(c);
            space = false;
        }
    }
    out
}

fn attr_value(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let at = lower.find(&format!("{name}="))? + name.len() + 1;
    let rest = &tag[at..];
    let (quote, rest) = match rest.chars().next()? {
        q @ ('"' | '\'') => (q, &rest[1..]),
        _ => (' ', rest),
    };
    let end = rest.find(quote).unwrap_or(rest.len());
    Some(decode_entities(&rest[..end]))
}

fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::new();
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let after = &rest[amp + 1..];
        let Some(semi) = after.find(';').filter(|&i| i <= 10) else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" | "#39" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "hellip" => Some('…'),
            e if e.starts_with("#x") || e.starts_with("#X") => {
                u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32)
            }
            e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(c) => out.push(c),
            None => {
                out.push('&');
                out.push_str(entity);
                out.push(';');
            }
        }
        rest = &after[semi + 1..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn html_notes_become_markdown() {
        let html = "<h2>What&#8217;s new</h2>\n<p>Fixes a crash on <strong>launch</strong>.</p>\n<ul>\n  <li>Filter is a toolbar item &amp; movable.</li>\n  <li>See <a href=\"https://x/notes\">notes</a></li>\n</ul>";
        let md = html_to_markdown(html);
        assert_eq!(
            md,
            "## What\u{2019}s new\n\nFixes a crash on **launch**.\n\n- Filter is a toolbar item & movable.\n- See [notes](https://x/notes)"
        );
    }

    #[test]
    fn scripts_are_dropped() {
        assert_eq!(html_to_markdown("<p>a</p><script>alert(1)</script><p>b</p>"), "a\n\nb");
    }
}
