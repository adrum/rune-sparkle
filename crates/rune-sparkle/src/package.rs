//! What kind of file an enclosure is, and how the running copy was
//! installed, so an update comes in the same form.
//!
//! A Linux build is often published as both a `.deb` and an `.AppImage`. An
//! AppImage copy should update to the new AppImage and a `.deb` install to
//! the new `.deb`. The kind comes from the enclosure URL's extension, or
//! from its MIME `type` when the URL has none.

use std::path::{Path, PathBuf};

use crate::platform::Os;

/// The kind of file an enclosure points at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
#[non_exhaustive]
pub enum PackageKind {
    /// A Windows installer executable (NSIS, Inno Setup, WiX burn…).
    Exe,
    /// A Windows Installer package, run through `msiexec`.
    Msi,
    /// An MSIX or AppX package, opened with App Installer.
    Msix,
    /// A Linux AppImage, replaced in place.
    AppImage,
    /// A Debian package, installed by the system package manager.
    Deb,
    /// An RPM package, installed by the system package manager.
    Rpm,
    /// A zip archive: a macOS app bundle, or a portable app folder.
    Zip,
    /// A gzip-compressed tarball.
    TarGz,
    /// A bzip2-compressed tarball.
    TarBz2,
    /// An xz-compressed tarball.
    TarXz,
    /// An uncompressed tarball.
    Tar,
    /// A macOS disk image holding the app bundle.
    Dmg,
    /// A macOS installer package.
    Pkg,
}

impl PackageKind {
    /// Works out the kind from a URL or file name, falling back on the MIME
    /// type.
    pub fn detect(url_or_name: &str, mime: Option<&str>) -> Option<PackageKind> {
        let path = url_or_name.split(['?', '#']).next().unwrap_or("");
        let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
        Self::from_name(&name).or_else(|| mime.and_then(Self::from_mime))
    }

    fn from_name(name: &str) -> Option<PackageKind> {
        use PackageKind::*;
        const SUFFIXES: &[(&str, PackageKind)] = &[
            (".tar.gz", TarGz),
            (".tgz", TarGz),
            (".tar.bz2", TarBz2),
            (".tbz2", TarBz2),
            (".tbz", TarBz2),
            (".tar.xz", TarXz),
            (".txz", TarXz),
            (".tar", Tar),
            (".appimage", AppImage),
            (".exe", Exe),
            (".msi", Msi),
            (".msix", Msix),
            (".msixbundle", Msix),
            (".appx", Msix),
            (".appxbundle", Msix),
            (".deb", Deb),
            (".rpm", Rpm),
            (".zip", Zip),
            (".dmg", Dmg),
            (".pkg", Pkg),
            (".mpkg", Pkg),
        ];
        SUFFIXES.iter().find(|(suffix, _)| name.ends_with(suffix)).map(|&(_, kind)| kind)
    }

    fn from_mime(mime: &str) -> Option<PackageKind> {
        use PackageKind::*;
        let mime = mime.split(';').next()?.trim().to_ascii_lowercase();
        Some(match mime.as_str() {
            "application/x-msi" | "application/x-ms-installer" | "application/x-msdownload+msi" => Msi,
            "application/vnd.microsoft.portable-executable" | "application/x-msdownload" | "application/x-dosexec" => {
                Exe
            }
            "application/msix" | "application/appx" => Msix,
            "application/vnd.appimage" | "application/x-appimage" | "application/x-iso9660-appimage" => AppImage,
            "application/vnd.debian.binary-package" | "application/x-debian-package" => Deb,
            "application/x-rpm" | "application/x-redhat-package-manager" => Rpm,
            "application/zip" | "application/x-zip-compressed" => Zip,
            "application/gzip" | "application/x-gzip" | "application/x-gtar" | "application/x-compressed-tar" => TarGz,
            "application/x-bzip2" | "application/x-bzip-compressed-tar" => TarBz2,
            "application/x-xz" | "application/x-xz-compressed-tar" => TarXz,
            "application/x-tar" => Tar,
            "application/x-apple-diskimage" => Dmg,
            "application/x-newton-compatible-pkg" | "application/vnd.apple.installer+xml" => Pkg,
            _ => return None,
        })
    }

    /// The usual file extension, without a dot.
    pub fn extension(self) -> &'static str {
        use PackageKind::*;
        match self {
            Exe => "exe",
            Msi => "msi",
            Msix => "msix",
            AppImage => "AppImage",
            Deb => "deb",
            Rpm => "rpm",
            Zip => "zip",
            TarGz => "tar.gz",
            TarBz2 => "tar.bz2",
            TarXz => "tar.xz",
            Tar => "tar",
            Dmg => "dmg",
            Pkg => "pkg",
        }
    }

    pub fn is_archive(self) -> bool {
        use PackageKind::*;
        matches!(self, Zip | TarGz | TarBz2 | TarXz | Tar)
    }
}

/// How the running copy of the app was installed. It decides which
/// enclosures can update it, and how.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Installation {
    /// Windows, installed by an installer (`.exe` or `.msi`). Updated by
    /// running the new installer.
    WindowsInstaller,
    /// Windows or Linux, unpacked from an archive into its own folder.
    /// Updated by replacing the folder's contents.
    Portable { root: PathBuf },
    /// macOS, an `.app` bundle. Updated by swapping in the new bundle.
    MacBundle { bundle: PathBuf },
    /// Linux, an AppImage file. Updated by replacing the file.
    AppImage { path: PathBuf },
    /// Linux, installed from a `.deb`.
    Deb,
    /// Linux, installed from an `.rpm`.
    Rpm,
    /// Managed by a store or sandbox (Flatpak, Snap, the Microsoft Store,
    /// the Mac App Store): it updates the app, not us.
    Managed { by: String },
    /// Couldn't tell. Only enclosures that don't need to know are used.
    Unknown,
}

impl Installation {
    /// Detects how the current executable was installed.
    pub fn detect() -> Installation {
        let exe = std::env::current_exe().ok().and_then(|p| p.canonicalize().ok());
        Self::detect_for(Os::current(), exe.as_deref(), &|name| std::env::var_os(name).map(PathBuf::from))
    }

    pub(crate) fn detect_for(os: Os, exe: Option<&Path>, env: &dyn Fn(&str) -> Option<PathBuf>) -> Installation {
        match os {
            Os::MacOs => {
                let Some(exe) = exe else { return Installation::Unknown };
                if let Some(bundle) = bundle_of(exe) {
                    if bundle.join("Contents/_MASReceipt/receipt").exists() {
                        return Installation::Managed { by: "the Mac App Store".into() };
                    }
                    return Installation::MacBundle { bundle };
                }
                Installation::Unknown
            }
            Os::Windows => {
                let Some(exe) = exe else { return Installation::Unknown };
                let text = exe.to_string_lossy().to_ascii_lowercase();
                if text.contains(r"\windowsapps\") {
                    return Installation::Managed { by: "the Microsoft Store".into() };
                }
                if let Some(dir) = exe.parent() {
                    // Installers leave an uninstaller beside the app; a
                    // portable zip doesn't.
                    let has_uninstaller = std::fs::read_dir(dir).ok().into_iter().flatten().flatten().any(|e| {
                        let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                        name.starts_with("unins") && name.ends_with(".exe")
                    });
                    if !has_uninstaller && dir.join(".portable").exists() {
                        return Installation::Portable { root: dir.to_path_buf() };
                    }
                }
                Installation::WindowsInstaller
            }
            _ => {
                if env("FLATPAK_ID").is_some() {
                    return Installation::Managed { by: "Flatpak".into() };
                }
                if env("SNAP").is_some() {
                    return Installation::Managed { by: "Snap".into() };
                }
                if let Some(path) = env("APPIMAGE") {
                    return Installation::AppImage { path };
                }
                let Some(exe) = exe else { return Installation::Unknown };
                if owned_by_dpkg(exe) {
                    return Installation::Deb;
                }
                if owned_by_rpm(exe) {
                    return Installation::Rpm;
                }
                if let Some(dir) = exe.parent()
                    && is_writable_dir(dir)
                {
                    return Installation::Portable { root: dir.to_path_buf() };
                }
                Installation::Unknown
            }
        }
    }

    /// The package kinds that can update this installation, best first.
    pub fn accepts(&self, os: Os) -> &'static [PackageKind] {
        use PackageKind::*;
        match (self, os) {
            (Installation::Managed { .. }, _) => &[],
            (Installation::WindowsInstaller, _) => &[Exe, Msi, Msix],
            (Installation::MacBundle { .. }, _) => &[Zip, Dmg, TarXz, TarGz, TarBz2, Tar, Pkg],
            (Installation::AppImage { .. }, _) => &[AppImage],
            (Installation::Deb, _) => &[Deb],
            (Installation::Rpm, _) => &[Rpm],
            (Installation::Portable { .. }, _) => &[Zip, TarGz, TarXz, TarBz2, Tar],
            (Installation::Unknown, Os::Windows) => &[Exe, Msi, Msix, Zip],
            (Installation::Unknown, Os::MacOs) => &[Zip, Dmg, TarXz, TarGz, TarBz2, Tar, Pkg],
            (Installation::Unknown, _) => &[AppImage, Deb, Rpm, TarGz, TarXz, Zip],
        }
    }

    /// Where 0 is best; `None` when the kind can't update this copy.
    pub fn preference(&self, os: Os, kind: PackageKind) -> Option<usize> {
        self.accepts(os).iter().position(|&k| k == kind)
    }
}

/// The `.app` folder an executable lives in, if any.
pub(crate) fn bundle_of(exe: &Path) -> Option<PathBuf> {
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) && p.join("Contents").is_dir())
        .map(Path::to_path_buf)
}

fn owned_by_dpkg(exe: &Path) -> bool {
    let target = exe.to_string_lossy();
    let Ok(entries) = std::fs::read_dir("/var/lib/dpkg/info") else { return false };
    entries.flatten().any(|entry| {
        let path = entry.path();
        path.extension().is_some_and(|e| e == "list")
            && std::fs::read_to_string(&path).is_ok_and(|list| list.lines().any(|line| line == target))
    })
}

fn owned_by_rpm(exe: &Path) -> bool {
    if !Path::new("/var/lib/rpm").exists() && !Path::new("/usr/lib/sysimage/rpm").exists() {
        return false;
    }
    std::process::Command::new("rpm")
        .arg("-qf")
        .arg(exe)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn is_writable_dir(dir: &Path) -> bool {
    tempfile::Builder::new().prefix(".rune-sparkle-probe").tempfile_in(dir).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use PackageKind::*;

    #[test]
    fn detects_by_extension() {
        assert_eq!(PackageKind::detect("https://x/ButlerFS-0.3.2-setup.exe", None), Some(Exe));
        assert_eq!(PackageKind::detect("https://x/App-1.0-x86_64.AppImage", None), Some(AppImage));
        assert_eq!(PackageKind::detect("https://x/app_1.0_arm64.deb?token=1", None), Some(Deb));
        assert_eq!(PackageKind::detect("https://x/App.tar.gz#frag", None), Some(TarGz));
        assert_eq!(PackageKind::detect("https://x/App.tar.xz", None), Some(TarXz));
        assert_eq!(PackageKind::detect("https://x/App.ZIP", None), Some(Zip));
        assert_eq!(PackageKind::detect("https://x/App.dmg", None), Some(Dmg));
        assert_eq!(PackageKind::detect("https://x/App.msi", None), Some(Msi));
        assert_eq!(PackageKind::detect("App.pkg", None), Some(Pkg));
    }

    #[test]
    fn falls_back_on_mime() {
        assert_eq!(
            PackageKind::detect("https://x/download?id=4", Some("application/vnd.debian.binary-package")),
            Some(Deb)
        );
        assert_eq!(PackageKind::detect("https://x/latest", Some("application/octet-stream")), None);
        assert_eq!(PackageKind::detect("https://x/latest", None), None);
    }

    #[test]
    fn linux_detection() {
        let env = |name: &str| match name {
            "APPIMAGE" => Some(PathBuf::from("/home/u/Apps/App.AppImage")),
            _ => None,
        };
        assert_eq!(
            Installation::detect_for(Os::Linux, Some(Path::new("/tmp/.mount_App/usr/bin/app")), &env),
            Installation::AppImage { path: PathBuf::from("/home/u/Apps/App.AppImage") }
        );
        let flatpak = |name: &str| (name == "FLATPAK_ID").then(|| PathBuf::from("dev.app"));
        assert!(matches!(Installation::detect_for(Os::Linux, None, &flatpak), Installation::Managed { .. }));
    }

    #[test]
    fn preferences() {
        let appimage = Installation::AppImage { path: "/a".into() };
        assert_eq!(appimage.preference(Os::Linux, AppImage), Some(0));
        assert_eq!(appimage.preference(Os::Linux, Deb), None);
        assert_eq!(Installation::WindowsInstaller.preference(Os::Windows, Exe), Some(0));
        assert_eq!(Installation::WindowsInstaller.preference(Os::Windows, Zip), None);
        let mac = Installation::MacBundle { bundle: "/Applications/A.app".into() };
        assert_eq!(mac.preference(Os::MacOs, Zip), Some(0));
        assert!(mac.preference(Os::MacOs, Exe).is_none());
    }

    #[test]
    fn finds_bundle() {
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("My App.app/Contents/MacOS/my-app");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        assert_eq!(bundle_of(&exe), Some(dir.path().join("My App.app")));
        assert_eq!(bundle_of(Path::new("/usr/bin/true")), None);
    }
}
