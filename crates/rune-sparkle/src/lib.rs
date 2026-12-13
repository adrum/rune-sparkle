//! Self-updates for desktop apps on Windows, Linux and macOS, from the same
//! appcasts Sparkle and WinSparkle read.
//!
//! ```no_run
//! use rune_sparkle::{CheckKind, Config, Outcome, Updater};
//! use rune_sparkle::download::CancelToken;
//! use rune_sparkle::install::{InstallOptions, Installed};
//!
//! fn main() -> rune_sparkle::Result<()> {
//!     // Finishes an update on Windows when the app was started as its own
//!     // helper; returns at once otherwise.
//!     rune_sparkle::run_helper_if_requested();
//!
//!     let config = Config::new(
//!         "https://downloads.example.com/app/appcast.xml",
//!         "G67rL6eZhgVbnl1nnphlrq7M3RuVXvaxqTqEexPcYAE=", // SUPublicEDKey
//!         env!("CARGO_PKG_VERSION"),
//!         "com.example.app",
//!     )?;
//!     let updater = Updater::new(config)?;
//!     if let Outcome::Available(update) = updater.check(CheckKind::UserInitiated)? {
//!         let downloaded = updater.download(&update, |p| eprintln!("{:?}", p.fraction()), &CancelToken::new())?;
//!         if updater.install(&downloaded, &InstallOptions::default())? == Installed::QuitToFinish {
//!             std::process::exit(0);
//!         }
//!     }
//!     Ok(())
//! }
//! ```

// The docs show `fn main` on purpose: run_helper_if_requested belongs first in it.
#![allow(clippy::needless_doctest_main)]

pub mod appcast;
pub mod archive;
pub mod download;
pub mod error;
pub mod install;
pub mod locale;
pub mod package;
pub mod platform;
pub mod select;
pub mod signature;
pub mod state;
pub mod updater;
pub mod version;
mod writer;

pub use appcast::{Appcast, Enclosure, Item};
pub use error::{Error, Result};
pub use install::run_helper_if_requested;
pub use package::{Installation, PackageKind};
pub use platform::{Arch, Os, Platform};
pub use select::{Host, Outcome, Update};
pub use signature::{FeedSigning, PublicKey};
pub use updater::{CheckKind, Config, ReleaseNotes, Updater};
