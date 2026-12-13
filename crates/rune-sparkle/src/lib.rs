//! Self-updates for desktop apps on Windows, Linux and macOS, from the same
//! appcasts Sparkle and WinSparkle read.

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
pub mod version;
mod writer;

pub use appcast::{Appcast, Enclosure, Item};
pub use error::{Error, Result};
pub use install::run_helper_if_requested;
pub use package::{Installation, PackageKind};
pub use platform::{Arch, Os, Platform};
pub use select::{Host, Outcome, Update};
pub use signature::{FeedSigning, PublicKey};
