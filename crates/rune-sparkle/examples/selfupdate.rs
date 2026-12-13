//! A tiny app that updates itself, for trying rune-sparkle end to end.
//!
//! ```sh
//! DEMO_VERSION=1.0 cargo build --example selfupdate
//! selfupdate <feed-url> <public-key> [marker-file]
//! ```
//!
//! It prints its version, writes it to the marker file when given, and, if
//! the feed has something newer, installs it and quits so the new version
//! starts.

use rune_sparkle::download::CancelToken;
use rune_sparkle::install::{InstallOptions, Installed};
use rune_sparkle::{CheckKind, Config, Outcome, Updater};

const VERSION: &str = match option_env!("DEMO_VERSION") {
    Some(v) => v,
    None => "1.0",
};

fn main() {
    rune_sparkle::run_helper_if_requested();
    let args: Vec<String> = std::env::args().collect();
    let (Some(feed), Some(key)) = (args.get(1), args.get(2)) else {
        eprintln!("usage: selfupdate <feed-url> <public-key> [marker-file]");
        std::process::exit(2);
    };
    println!("selfupdate {VERSION}");
    if let Some(marker) = args.get(3) {
        std::fs::write(marker, VERSION).expect("write marker");
    }
    if let Err(e) = run(feed, key, &args[1..]) {
        eprintln!("update failed: {e}");
        std::process::exit(1);
    }
}

fn run(feed: &str, key: &str, relaunch_args: &[String]) -> rune_sparkle::Result<()> {
    let state = std::env::temp_dir().join(format!("selfupdate-state-{}.json", std::process::id()));
    let config = Config::new(feed, key, VERSION, "dev.rune-sparkle.selfupdate")?.state_path(state);
    let updater = Updater::new(config)?;
    println!("installed as {:?}", updater.host().installation);
    match updater.check(CheckKind::UserInitiated)? {
        Outcome::UpToDate { .. } => println!("up to date"),
        Outcome::Available(update) => {
            println!("updating to {}", update.display_version());
            let downloaded = updater.download(&update, |_| {}, &CancelToken::new())?;
            let options =
                InstallOptions { relaunch_args: relaunch_args.iter().map(Into::into).collect(), ..Default::default() };
            if updater.install(&downloaded, &options)? == Installed::QuitToFinish {
                println!("installed; quitting so the new version starts");
            }
        }
    }
    Ok(())
}
