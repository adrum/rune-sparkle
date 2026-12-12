//! Self-updates for desktop apps on Windows, Linux and macOS, from the same
//! appcasts Sparkle and WinSparkle read.

pub mod error;
pub mod package;
pub mod platform;
pub mod version;

pub use error::{Error, Result};
pub use package::{Installation, PackageKind};
pub use platform::{Arch, Os, Platform};
