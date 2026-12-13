//! Which OS and CPU this build is for, and how appcasts name them.
//!
//! Enclosures say what they're for with `sparkle:os`. Sparkle knows
//! `macos`; WinSparkle adds `windows`, `windows-x86`, `windows-x64` and
//! `windows-arm64`. rune-sparkle reads both and extends the pattern to every
//! OS and architecture: `<os>` or `<os>-<arch>`, such as `linux-x64`,
//! `linux-arm64`, `macos-arm64` or `macos-universal`.
//!
//! Like WinSparkle, the architecture is the one this binary was built for,
//! not the machine's: an x64 build running under emulation on an ARM64 PC
//! updates to the x64 build.

use std::fmt;

/// An operating system, as appcasts name it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Os {
    Windows,
    MacOs,
    Linux,
    FreeBsd,
    OpenBsd,
    NetBsd,
    Other,
}

impl Os {
    pub const fn current() -> Os {
        if cfg!(target_os = "windows") {
            Os::Windows
        } else if cfg!(target_os = "macos") {
            Os::MacOs
        } else if cfg!(target_os = "linux") {
            Os::Linux
        } else if cfg!(target_os = "freebsd") {
            Os::FreeBsd
        } else if cfg!(target_os = "openbsd") {
            Os::OpenBsd
        } else if cfg!(target_os = "netbsd") {
            Os::NetBsd
        } else {
            Os::Other
        }
    }

    /// The name used in `sparkle:os`.
    pub const fn marker(self) -> &'static str {
        match self {
            Os::Windows => "windows",
            Os::MacOs => "macos",
            Os::Linux => "linux",
            Os::FreeBsd => "freebsd",
            Os::OpenBsd => "openbsd",
            Os::NetBsd => "netbsd",
            Os::Other => "other",
        }
    }

    fn parse(s: &str) -> Option<Os> {
        Some(match s {
            "windows" | "win" | "win32" | "win64" => Os::Windows,
            "macos" | "osx" | "macosx" | "darwin" | "mac" => Os::MacOs,
            "linux" => Os::Linux,
            "freebsd" => Os::FreeBsd,
            "openbsd" => Os::OpenBsd,
            "netbsd" => Os::NetBsd,
            _ => return None,
        })
    }
}

impl fmt::Display for Os {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.marker())
    }
}

/// A CPU architecture, named the way WinSparkle names them where it does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Arch {
    X86,
    X64,
    Arm64,
    Arm,
    RiscV64,
    PowerPc64,
    PowerPc64Le,
    S390x,
    LoongArch64,
    Other,
}

impl Arch {
    pub const fn current() -> Arch {
        if cfg!(target_arch = "x86") {
            Arch::X86
        } else if cfg!(target_arch = "x86_64") {
            Arch::X64
        } else if cfg!(target_arch = "aarch64") {
            Arch::Arm64
        } else if cfg!(target_arch = "arm") {
            Arch::Arm
        } else if cfg!(target_arch = "riscv64") {
            Arch::RiscV64
        } else if cfg!(all(target_arch = "powerpc64", target_endian = "little")) {
            Arch::PowerPc64Le
        } else if cfg!(target_arch = "powerpc64") {
            Arch::PowerPc64
        } else if cfg!(target_arch = "s390x") {
            Arch::S390x
        } else if cfg!(target_arch = "loongarch64") {
            Arch::LoongArch64
        } else {
            Arch::Other
        }
    }

    /// The name used after the dash in `sparkle:os`.
    pub const fn marker(self) -> &'static str {
        match self {
            Arch::X86 => "x86",
            Arch::X64 => "x64",
            Arch::Arm64 => "arm64",
            Arch::Arm => "arm",
            Arch::RiscV64 => "riscv64",
            Arch::PowerPc64 => "ppc64",
            Arch::PowerPc64Le => "ppc64le",
            Arch::S390x => "s390x",
            Arch::LoongArch64 => "loongarch64",
            Arch::Other => "other",
        }
    }

    fn parse(s: &str) -> Option<Arch> {
        Some(match s {
            "x86" | "i386" | "i486" | "i586" | "i686" | "ia32" | "32" => Arch::X86,
            "x64" | "x86_64" | "x86-64" | "amd64" | "intel" | "64" => Arch::X64,
            "arm64" | "aarch64" | "arm64e" => Arch::Arm64,
            "arm" | "armv7" | "armv7l" | "armhf" | "armel" => Arch::Arm,
            "riscv64" | "riscv64gc" => Arch::RiscV64,
            "ppc64" | "powerpc64" => Arch::PowerPc64,
            "ppc64le" | "ppc64el" | "powerpc64le" => Arch::PowerPc64Le,
            "s390x" => Arch::S390x,
            "loongarch64" | "loong64" => Arch::LoongArch64,
            _ => return None,
        })
    }
}

impl fmt::Display for Arch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.marker())
    }
}

/// An OS and architecture pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Platform {
    pub os: Os,
    pub arch: Arch,
}

impl Platform {
    /// The platform this binary was built for.
    pub const fn current() -> Platform {
        Platform { os: Os::current(), arch: Arch::current() }
    }

    pub const fn new(os: Os, arch: Arch) -> Platform {
        Platform { os, arch }
    }

    /// The most specific `sparkle:os` value for this platform, such as
    /// `windows-x64` or `linux-arm64`.
    pub fn marker(&self) -> String {
        format!("{}-{}", self.os.marker(), self.arch.marker())
    }

    /// How well an enclosure's `sparkle:os` fits this platform, or `None`
    /// when it's for another OS or architecture.
    pub fn fit(&self, sparkle_os: Option<&str>) -> Option<Fit> {
        let Some(raw) = sparkle_os.map(str::trim).filter(|s| !s.is_empty()) else {
            return Some(Fit::Unspecified);
        };
        let value = raw.to_ascii_lowercase();
        let (os_part, arch_part) = match value.split_once(['-', '_']) {
            // "x86_64" has an underscore of its own: split on the first
            // separator only when what precedes it is an OS name.
            Some((os, arch)) if Os::parse(os).is_some() => (os, Some(arch)),
            _ => (value.as_str(), None),
        };
        let os = Os::parse(os_part)?;
        if os != self.os {
            return None;
        }
        match arch_part {
            None => Some(Fit::Os),
            Some("universal" | "universal2" | "any" | "all") => Some(Fit::Universal),
            Some(arch) => (Arch::parse(arch)? == self.arch).then_some(Fit::Exact),
        }
    }
}

impl Default for Platform {
    fn default() -> Self {
        Platform::current()
    }
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}-{}", self.os, self.arch)
    }
}

/// How specifically an enclosure targets this platform. Better fits sort
/// higher, so an arch-specific download wins over a generic one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Fit {
    /// No `sparkle:os`: any platform, if the file is one it can install.
    Unspecified,
    /// The OS without an architecture, like `windows` or `macos`.
    Os,
    /// A universal build, like `macos-universal`.
    Universal,
    /// This OS and architecture, like `windows-arm64`.
    Exact,
}

/// The version of the running OS, compared against
/// `sparkle:minimumSystemVersion` and `sparkle:maximumSystemVersion`.
///
/// - macOS: the product version, such as `15.2`.
/// - Windows: `major.minor.build`, such as `10.0.22631` (Windows 11).
/// - Linux and the BSDs: the kernel release, such as `6.8.0`.
pub fn os_version() -> Option<String> {
    imp::os_version()
}

/// Whether this process is an x64 build running under Rosetta.
pub fn is_translated() -> bool {
    #[cfg(target_os = "macos")]
    {
        let mut value: libc::c_int = 0;
        let mut len = std::mem::size_of::<libc::c_int>();
        let name = c"sysctl.proc_translated";
        // SAFETY: value and len describe a writable c_int.
        let rc =
            unsafe { libc::sysctlbyname(name.as_ptr(), (&raw mut value).cast(), &mut len, std::ptr::null_mut(), 0) };
        rc == 0 && value == 1
    }
    #[cfg(not(target_os = "macos"))]
    {
        false
    }
}

#[cfg(target_os = "macos")]
mod imp {
    pub fn os_version() -> Option<String> {
        let mut buf = [0u8; 64];
        let mut len = buf.len();
        let name = c"kern.osproductversion";
        // SAFETY: buf and len describe a valid writable buffer.
        let rc =
            unsafe { libc::sysctlbyname(name.as_ptr(), buf.as_mut_ptr().cast(), &mut len, std::ptr::null_mut(), 0) };
        if rc != 0 || len == 0 {
            return None;
        }
        let s = std::str::from_utf8(&buf[..len]).ok()?.trim_end_matches('\0').trim();
        (!s.is_empty()).then(|| s.to_string())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod imp {
    pub fn os_version() -> Option<String> {
        // SAFETY: utsname is plain old data and uname fills it in.
        let mut uts: libc::utsname = unsafe { std::mem::zeroed() };
        if unsafe { libc::uname(&mut uts) } != 0 {
            return None;
        }
        // SAFETY: uname NUL-terminates release.
        let release = unsafe { std::ffi::CStr::from_ptr(uts.release.as_ptr()) }.to_string_lossy().into_owned();
        // "6.8.0-45-generic" -> "6.8.0"
        let numeric: String = release.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        let numeric = numeric.trim_end_matches('.');
        (!numeric.is_empty()).then(|| numeric.to_string())
    }
}

#[cfg(windows)]
mod imp {
    use windows_sys::Win32::System::Registry::{HKEY_LOCAL_MACHINE, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegGetValueW};

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    const KEY: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion";

    fn dword(name: &str) -> Option<u32> {
        let (key, name) = (wide(KEY), wide(name));
        let mut value = 0u32;
        let mut size = 4u32;
        // SAFETY: value and size describe a 4-byte buffer.
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_DWORD,
                std::ptr::null_mut(),
                (&raw mut value).cast(),
                &mut size,
            )
        };
        (rc == 0).then_some(value)
    }

    fn string(name: &str) -> Option<String> {
        let (key, name) = (wide(KEY), wide(name));
        let mut buf = [0u16; 64];
        let mut size = (buf.len() * 2) as u32;
        // SAFETY: buf and size describe a writable buffer.
        let rc = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                key.as_ptr(),
                name.as_ptr(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if rc != 0 {
            return None;
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..len]))
    }

    pub fn os_version() -> Option<String> {
        // CurrentMajorVersionNumber exists from Windows 10 on; before that
        // CurrentVersion holds "6.3" and friends.
        let build = string("CurrentBuildNumber").unwrap_or_else(|| "0".into());
        match (dword("CurrentMajorVersionNumber"), dword("CurrentMinorVersionNumber")) {
            (Some(major), Some(minor)) => Some(format!("{major}.{minor}.{build}")),
            _ => string("CurrentVersion").map(|v| format!("{v}.{build}")),
        }
    }
}

#[cfg(not(any(unix, windows)))]
mod imp {
    pub fn os_version() -> Option<String> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIN_X64: Platform = Platform::new(Os::Windows, Arch::X64);
    const WIN_ARM: Platform = Platform::new(Os::Windows, Arch::Arm64);
    const WIN_X86: Platform = Platform::new(Os::Windows, Arch::X86);
    const MAC_ARM: Platform = Platform::new(Os::MacOs, Arch::Arm64);
    const LINUX_ARM: Platform = Platform::new(Os::Linux, Arch::Arm64);

    #[test]
    fn winsparkle_markers() {
        assert_eq!(WIN_X64.fit(Some("windows-x64")), Some(Fit::Exact));
        assert_eq!(WIN_X64.fit(Some("windows-arm64")), None);
        assert_eq!(WIN_X64.fit(Some("windows-x86")), None);
        assert_eq!(WIN_ARM.fit(Some("windows-arm64")), Some(Fit::Exact));
        assert_eq!(WIN_X86.fit(Some("windows-x86")), Some(Fit::Exact));
        assert_eq!(WIN_X86.fit(Some("windows")), Some(Fit::Os));
        assert_eq!(WIN_X64.fit(Some("macos")), None);
        assert_eq!(WIN_X64.fit(None), Some(Fit::Unspecified));
        assert_eq!(WIN_X64.fit(Some("")), Some(Fit::Unspecified));
    }

    #[test]
    fn sparkle_markers() {
        assert_eq!(MAC_ARM.fit(Some("macos")), Some(Fit::Os));
        assert_eq!(MAC_ARM.fit(Some("windows")), None);
        assert_eq!(MAC_ARM.fit(Some("macos-universal")), Some(Fit::Universal));
        assert_eq!(MAC_ARM.fit(Some("macos-arm64")), Some(Fit::Exact));
        assert_eq!(MAC_ARM.fit(Some("macos-x64")), None);
    }

    #[test]
    fn aliases_and_case() {
        assert_eq!(LINUX_ARM.fit(Some("linux-aarch64")), Some(Fit::Exact));
        assert_eq!(LINUX_ARM.fit(Some("Linux-ARM64")), Some(Fit::Exact));
        assert_eq!(WIN_X64.fit(Some("windows-x86_64")), Some(Fit::Exact));
        assert_eq!(WIN_X64.fit(Some("windows_amd64")), Some(Fit::Exact));
        assert_eq!(LINUX_ARM.fit(Some("linux-x64")), None);
        assert_eq!(LINUX_ARM.fit(Some("haiku")), None);
        assert_eq!(LINUX_ARM.fit(Some("linux-sparc")), None);
    }

    #[test]
    fn fit_ordering() {
        assert!(Fit::Exact > Fit::Universal && Fit::Universal > Fit::Os && Fit::Os > Fit::Unspecified);
    }

    #[test]
    fn current_has_a_version() {
        if cfg!(any(target_os = "macos", target_os = "linux", windows)) {
            let v = os_version().expect("OS version");
            assert!(v.chars().next().unwrap().is_ascii_digit(), "{v}");
        }
    }
}
