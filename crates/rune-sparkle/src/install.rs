//! Installing a verified download.
//!
//! | Installation | Update | How |
//! | --- | --- | --- |
//! | macOS `.app` | `.zip`, `.tar.*`, `.dmg` | Unpack beside the app, check the bundle ID and code signing team match, swap the two bundles atomically (`renamex_np` with `RENAME_SWAP`), relaunch. Asks for an administrator password only when the app's folder isn't writable. |
//! | macOS `.app` | `.pkg` | Open it in Installer. |
//! | Linux AppImage | `.AppImage` | Write it beside the old one and rename it over `$APPIMAGE`, relaunch. |
//! | Linux `.deb` / `.rpm` | the same | Install through the package manager (`pkexec` + apt, dnf, zypper or rpm), relaunch. |
//! | Linux portable folder | `.tar.*`, `.zip` | Unpack beside the folder and swap them, relaunch. |
//! | Windows installer | `.exe`, `.msi` | After the app quits, run the installer with `sparkle:installerArguments` (elevating if it asks to), then relaunch. |
//! | Windows portable folder | `.zip` | After the app quits, swap the folder, relaunch. |
//! | Windows | `.msix` | Open it in App Installer. |
//!
//! On macOS and Linux a running program's files can be replaced, so the
//! swap happens before the app quits and a failure leaves the old version
//! in place. Windows locks running executables, so a copy of the app runs
//! in helper mode to finish after it exits: call [`run_helper_if_requested`]
//! first thing in `main`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::package::{Installation, PackageKind};
use crate::select::Update;

/// A verified download, ready to install.
#[derive(Clone, Debug)]
pub struct Downloaded {
    pub update: Update,
    pub path: PathBuf,
    pub package: PackageKind,
}

/// What the app should do after [`install`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[must_use]
pub enum Installed {
    /// Quit now. The update is in place (or will be once the app exits) and
    /// the new version starts after the app quits, if relaunch was asked.
    QuitToFinish,
    /// Another program (Installer, App Installer) has taken over; the app
    /// can keep running or quit as it likes.
    HandedOff,
}

/// Options for [`install`].
#[derive(Clone, Debug)]
pub struct InstallOptions {
    /// Start the new version after the app quits.
    pub relaunch: bool,
    /// Arguments for the relaunched app.
    pub relaunch_args: Vec<OsString>,
    /// The process to wait for before relaunching; the current one by default.
    pub wait_for_pid: u32,
}

impl Default for InstallOptions {
    fn default() -> Self {
        InstallOptions { relaunch: true, relaunch_args: Vec::new(), wait_for_pid: std::process::id() }
    }
}

/// Installs `downloaded` over `installation`.
pub fn install(downloaded: &Downloaded, installation: &Installation, options: &InstallOptions) -> Result<Installed> {
    use PackageKind::*;
    let file = &downloaded.path;
    match (installation, downloaded.package) {
        (Installation::Managed { by }, _) => Err(Error::Unsupported(format!("this copy is updated by {by}"))),

        #[cfg(target_os = "macos")]
        (Installation::MacBundle { bundle }, Zip | TarGz | TarBz2 | TarXz | Tar | Dmg) => {
            macos::replace_bundle(file, downloaded.package, bundle)?;
            if options.relaunch {
                let mut args: Vec<OsString> = vec!["-n".into(), bundle.into()];
                if !options.relaunch_args.is_empty() {
                    args.push("--args".into());
                    args.extend(options.relaunch_args.iter().cloned());
                }
                relaunch_after_exit(options.wait_for_pid, Path::new("/usr/bin/open"), &args)?;
            }
            Ok(Installed::QuitToFinish)
        }
        #[cfg(target_os = "macos")]
        (Installation::MacBundle { .. }, Pkg) => {
            spawn_detached(Command::new("/usr/bin/open").arg(file))?;
            Ok(Installed::HandedOff)
        }

        #[cfg(all(unix, not(target_os = "macos")))]
        (Installation::AppImage { path }, AppImage) => {
            linux::replace_file(file, path)?;
            if options.relaunch {
                relaunch_after_exit(options.wait_for_pid, path, &options.relaunch_args)?;
            }
            Ok(Installed::QuitToFinish)
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        (Installation::Deb, Deb) | (Installation::Rpm, Rpm) => {
            // Resolve it first: once the package manager replaces the file,
            // the kernel reports the running one as "… (deleted)".
            let exe = current_exe()?;
            linux::install_package(file, downloaded.package)?;
            if options.relaunch {
                relaunch_after_exit(options.wait_for_pid, &exe, &options.relaunch_args)?;
            }
            Ok(Installed::QuitToFinish)
        }
        #[cfg(unix)]
        (Installation::Portable { root }, Zip | TarGz | TarBz2 | TarXz | Tar) => {
            let exe = current_exe()?;
            let relative = exe
                .strip_prefix(root)
                .map(Path::to_path_buf)
                .map_err(|_| Error::Install("the app isn't inside its folder".into()))?;
            replace_folder(file, downloaded.package, root)?;
            if options.relaunch {
                relaunch_after_exit(options.wait_for_pid, &root.join(relative), &options.relaunch_args)?;
            }
            Ok(Installed::QuitToFinish)
        }

        #[cfg(windows)]
        (Installation::WindowsInstaller | Installation::Unknown, Msix) => {
            windows::shell_open(file)?;
            Ok(Installed::HandedOff)
        }
        #[cfg(windows)]
        (Installation::WindowsInstaller | Installation::Unknown, Exe | Msi) | (Installation::Portable { .. }, Zip) => {
            let plan = HelperPlan {
                wait_for_pid: options.wait_for_pid,
                package: downloaded.package,
                file: file.clone(),
                installer_arguments: downloaded.update.enclosure.as_ref().and_then(|e| e.installer_arguments.clone()),
                portable_root: match installation {
                    Installation::Portable { root } => Some(root.clone()),
                    _ => None,
                },
                relaunch: options.relaunch.then(|| current_exe()).transpose()?,
                relaunch_args: options.relaunch_args.iter().map(|a| a.to_string_lossy().into_owned()).collect(),
            };
            windows::start_helper(&plan)?;
            Ok(Installed::QuitToFinish)
        }

        (installation, kind) => {
            let _ = (file, options);
            Err(Error::Unsupported(format!("can't install a .{} over this copy ({installation:?})", kind.extension())))
        }
    }
}

#[allow(dead_code)]
fn current_exe() -> Result<PathBuf> {
    let exe = std::env::current_exe().map_err(|e| Error::Install(format!("can't find the running app: {e}")))?;
    let exe = exe.canonicalize().unwrap_or(exe);
    Ok(plain_path(exe))
}

/// Undoes what canonicalize adds that other programs trip on: Windows'
/// verbatim `\\?\` prefix, and the " (deleted)" Linux appends to a
/// replaced executable.
fn plain_path(path: PathBuf) -> PathBuf {
    let Some(s) = path.to_str() else { return path };
    let s = s.strip_suffix(" (deleted)").unwrap_or(s);
    let s = match s.strip_prefix(r"\\?\") {
        Some(rest) if rest.starts_with(r"UNC\") => format!(r"\\{}", &rest[4..]),
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.to_string(),
        _ => s.to_string(),
    };
    PathBuf::from(s)
}

/// `app.exe` → `app-relaunch-helper.exe`. Windows' installer detection
/// demands elevation for an executable without a manifest execution level
/// whose name contains "update", "setup", "install" or "patch", so the name
/// avoids all four.
#[allow(dead_code)]
fn helper_file_name(exe: &Path) -> std::ffi::OsString {
    let stem = exe.file_stem().map_or_else(|| "app".into(), |s| s.to_string_lossy().into_owned());
    let ext = exe.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    format!("{stem}-relaunch-helper{ext}").into()
}

/// Starts `program args…` once `pid` has exited.
#[cfg(unix)]
pub fn relaunch_after_exit(pid: u32, program: &Path, args: &[OsString]) -> Result<()> {
    // A zombie (exited, not yet reaped by its parent) still answers
    // `kill -0`, so it counts as gone. /proc where there is one, ps elsewhere.
    let script = r#"pid="$1"; shift
alive() {
  kill -0 "$1" 2>/dev/null || return 1
  if [ -r "/proc/$1/stat" ]; then
    st=$(sed 's/.*) //' "/proc/$1/stat" 2>/dev/null | cut -c1)
  else
    st=$(ps -o stat= -p "$1" 2>/dev/null)
  fi
  case "$st" in Z*) return 1 ;; esac
  return 0
}
n=0; while alive "$pid" && [ $n -lt 1500 ]; do sleep 0.2; n=$((n+1)); done
exec "$@""#;
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c").arg(script).arg("rune-sparkle-relaunch").arg(pid.to_string()).arg(program).args(args);
    spawn_detached(&mut cmd)
}

#[cfg(unix)]
fn spawn_detached(cmd: &mut Command) -> Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::Stdio;
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    cmd.spawn().map(drop).map_err(|e| Error::Install(format!("couldn't start {:?}: {e}", cmd.get_program())))
}

#[cfg(windows)]
#[allow(dead_code)]
fn spawn_detached(cmd: &mut Command) -> Result<()> {
    use std::os::windows::process::CommandExt;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    cmd.spawn().map(drop).map_err(|e| Error::Install(format!("couldn't start {:?}: {e}", cmd.get_program())))
}

/// Replaces the contents of `root` with an archive's: unpacked beside it,
/// then swapped in, so a failure leaves the old folder whole.
pub fn replace_folder(archive: &Path, kind: PackageKind, root: &Path) -> Result<()> {
    let parent = root.parent().ok_or_else(|| Error::Install("the app's folder has no parent".into()))?;
    let staging = tempfile::Builder::new()
        .prefix(".rune-sparkle-")
        .tempdir_in(parent)
        .map_err(Error::io("making room beside the app", parent))?;
    let unpacked = staging.path().join("new");
    std::fs::create_dir(&unpacked).map_err(Error::io("unpacking the update", &unpacked))?;
    crate::archive::extract(archive, kind, &unpacked)?;
    let new_root = crate::archive::content_root(&unpacked);
    let old = staging.path().join("old");
    std::fs::rename(root, &old).map_err(Error::io("moving the old version aside", root))?;
    if let Err(e) = std::fs::rename(&new_root, root) {
        let _ = std::fs::rename(&old, root);
        return Err(Error::io("moving the new version in", root)(e));
    }
    // staging (with the old version) is deleted on drop.
    Ok(())
}

// ---------------------------------------------------------------------------
// The Windows helper. Kept platform-neutral so the plan format is tested
// everywhere.

/// Set to the plan's path when the app is started as its own update helper.
pub const HELPER_ENV: &str = "RUNE_SPARKLE_HELPER";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct HelperPlan {
    pub wait_for_pid: u32,
    pub package: PackageKind,
    pub file: PathBuf,
    pub installer_arguments: Option<String>,
    pub portable_root: Option<PathBuf>,
    pub relaunch: Option<PathBuf>,
    pub relaunch_args: Vec<String>,
}

/// If this process was started as an update helper, finishes the update
/// and exits; otherwise returns at once. Call it first thing in `main`.
///
/// ```no_run
/// fn main() {
///     rune_sparkle::run_helper_if_requested();
///     // …the app…
/// }
/// ```
pub fn run_helper_if_requested() {
    let Some(plan_path) = std::env::var_os(HELPER_ENV) else { return };
    // SAFETY: called at the very start of main, before other threads.
    unsafe { std::env::remove_var(HELPER_ENV) };
    let code = match run_helper(Path::new(&plan_path)) {
        Ok(()) => 0,
        Err(e) => {
            log_helper(Path::new(&plan_path), &format!("update failed: {e}"));
            1
        }
    };
    std::process::exit(code);
}

fn log_helper(plan_path: &Path, message: &str) {
    use std::io::Write;
    let log = plan_path.with_extension("log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(log) {
        let _ = writeln!(f, "{message}");
    }
}

fn run_helper(plan_path: &Path) -> Result<()> {
    let data = std::fs::read(plan_path).map_err(Error::io("reading the update plan", plan_path))?;
    let plan: HelperPlan =
        serde_json::from_slice(&data).map_err(|e| Error::Install(format!("bad update plan: {e}")))?;
    log_helper(plan_path, &format!("waiting for {} to quit", plan.wait_for_pid));
    #[cfg(windows)]
    {
        windows::wait_for_exit(plan.wait_for_pid);
        windows::apply(&plan, &|m| log_helper(plan_path, m))
    }
    #[cfg(not(windows))]
    {
        let _ = plan;
        Err(Error::Unsupported("the update helper only runs on Windows".into()))
    }
}

#[cfg(target_os = "macos")]
mod macos {
    use super::*;

    /// Unpacks `archive` and swaps its app bundle in for `bundle`.
    pub fn replace_bundle(archive: &Path, kind: PackageKind, bundle: &Path) -> Result<()> {
        let parent = bundle.parent().ok_or_else(|| Error::Install("the app has no parent folder".into()))?;
        // Unpack on the same volume, so the swap is a rename.
        match tempfile::Builder::new().prefix(".rune-sparkle-").tempdir_in(parent) {
            Ok(staging) => {
                let new = unpack(archive, kind, staging.path(), bundle)?;
                swap(&new, bundle)?;
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                let staging = tempfile::Builder::new()
                    .prefix("rune-sparkle-")
                    .tempdir()
                    .map_err(Error::io("unpacking the update", archive))?;
                let new = unpack(archive, kind, staging.path(), bundle)?;
                swap_as_admin(&new, bundle)
            }
            Err(e) => Err(Error::io("making room beside the app", parent)(e)),
        }
    }

    fn unpack(archive: &Path, kind: PackageKind, staging: &Path, bundle: &Path) -> Result<PathBuf> {
        crate::archive::extract(archive, kind, staging)?;
        let new = crate::archive::find_app_bundle(staging, bundle.file_name())
            .ok_or_else(|| Error::Install("the update has no app in it".into()))?;
        check_same_app(&new, bundle)?;
        Ok(new)
    }

    fn plist_value(bundle: &Path, key: &str) -> Option<String> {
        let out = Command::new("/usr/libexec/PlistBuddy")
            .arg("-c")
            .arg(format!("Print :{key}"))
            .arg(bundle.join("Contents/Info.plist"))
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    }

    fn team_id(bundle: &Path) -> Option<String> {
        let out = Command::new("/usr/bin/codesign").args(["-dv", "--verbose=2"]).arg(bundle).output().ok()?;
        let text = String::from_utf8_lossy(&out.stderr);
        text.lines()
            .find_map(|l| l.strip_prefix("TeamIdentifier="))
            .map(str::trim)
            .filter(|t| *t != "not set")
            .map(str::to_string)
    }

    /// The new bundle must be the same app, signed by the same team when the
    /// old one is signed by one.
    fn check_same_app(new: &Path, old: &Path) -> Result<()> {
        let (new_id, old_id) = (plist_value(new, "CFBundleIdentifier"), plist_value(old, "CFBundleIdentifier"));
        if let (Some(n), Some(o)) = (&new_id, &old_id)
            && n != o
        {
            return Err(Error::Install(format!("the update is a different app ({n}, not {o})")));
        }
        if let Some(team) = team_id(old) {
            let verified = Command::new("/usr/bin/codesign")
                .args(["--verify", "--deep", "--strict"])
                .arg(new)
                .output()
                .is_ok_and(|o| o.status.success());
            if !verified {
                return Err(Error::Install("the update's code signature isn't valid".into()));
            }
            if team_id(new).as_deref() != Some(team.as_str()) {
                return Err(Error::Install(format!("the update isn't signed by the same team ({team})")));
            }
        }
        Ok(())
    }

    /// Atomically exchanges `new` and `old`; `new` then holds the old app.
    fn swap(new: &Path, old: &Path) -> Result<()> {
        use std::os::unix::ffi::OsStrExt;
        let c = |p: &Path| {
            std::ffi::CString::new(p.as_os_str().as_bytes()).map_err(|_| Error::Install("path has a NUL".into()))
        };
        let (from, to) = (c(new)?, c(old)?);
        // SAFETY: both are valid NUL-terminated paths.
        let rc = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_SWAP) };
        if rc == 0 {
            touch(old);
            return Ok(());
        }
        // Volumes without RENAME_SWAP: two renames, undone on failure.
        let aside = new.with_extension("old-app");
        std::fs::rename(old, &aside).map_err(Error::io("moving the old version aside", old))?;
        if let Err(e) = std::fs::rename(new, old) {
            let _ = std::fs::rename(&aside, old);
            return Err(Error::io("moving the new version in", old)(e));
        }
        touch(old);
        Ok(())
    }

    fn touch(bundle: &Path) {
        // Tells Launch Services and Finder the bundle changed.
        let _ = Command::new("/usr/bin/touch").arg(bundle).status();
    }

    fn sh_quote(p: &Path) -> String {
        format!("'{}'", p.to_string_lossy().replace('\'', r"'\''"))
    }

    /// For apps in folders the user can't write to: one administrator
    /// prompt, then the same move-aside swap as root, keeping the old
    /// bundle's owner.
    fn swap_as_admin(new: &Path, old: &Path) -> Result<()> {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(old).map_err(Error::io("reading the app", old))?;
        let aside = old.with_extension("rune-sparkle-old");
        let script = format!(
            "/usr/sbin/chown -R {uid}:{gid} {new} && /bin/rm -rf {aside} && /bin/mv {old} {aside} && (/bin/mv {new} {old} || (/bin/mv {aside} {old}; exit 1)) && /bin/rm -rf {aside} && /usr/bin/touch {old}",
            uid = meta.uid(),
            gid = meta.gid(),
            new = sh_quote(new),
            old = sh_quote(old),
            aside = sh_quote(&aside),
        );
        let applescript = format!(
            "do shell script \"{}\" with administrator privileges",
            script.replace('\\', "\\\\").replace('"', "\\\"")
        );
        let out = Command::new("/usr/bin/osascript")
            .arg("-e")
            .arg(applescript)
            .output()
            .map_err(|e| Error::Install(e.to_string()))?;
        if out.status.success() {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            if err.contains("-128") {
                Err(Error::Cancelled)
            } else {
                Err(Error::Install(format!("couldn't replace the app as administrator: {}", err.trim())))
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn fake_bundle(path: &Path, id: &str, marker: &str) {
            std::fs::create_dir_all(path.join("Contents/MacOS")).unwrap();
            std::fs::write(
                path.join("Contents/Info.plist"),
                format!(r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict><key>CFBundleIdentifier</key><string>{id}</string></dict></plist>"#),
            )
            .unwrap();
            std::fs::write(path.join("Contents/MacOS/app"), marker).unwrap();
        }

        fn zip_dir(src_parent: &Path, name: &str, out: &Path) {
            let ok = Command::new("/usr/bin/ditto")
                .args(["-c", "-k", "--keepParent"])
                .arg(src_parent.join(name))
                .arg(out)
                .status()
                .unwrap();
            assert!(ok.success());
        }

        #[test]
        fn swaps_bundles() {
            let dir = tempfile::tempdir().unwrap();
            let apps = dir.path().join("Applications");
            fake_bundle(&apps.join("Test.app"), "dev.example.test", "old");
            let build = dir.path().join("build");
            fake_bundle(&build.join("Test.app"), "dev.example.test", "new");
            let zip = dir.path().join("Test.zip");
            zip_dir(&build, "Test.app", &zip);

            replace_bundle(&zip, PackageKind::Zip, &apps.join("Test.app")).unwrap();
            assert_eq!(std::fs::read_to_string(apps.join("Test.app/Contents/MacOS/app")).unwrap(), "new");
            // Nothing left over beside the app.
            let left: Vec<_> = std::fs::read_dir(&apps).unwrap().flatten().map(|e| e.file_name()).collect();
            assert_eq!(left, vec![std::ffi::OsString::from("Test.app")]);
        }

        #[test]
        fn refuses_a_different_app() {
            let dir = tempfile::tempdir().unwrap();
            let apps = dir.path().join("Applications");
            fake_bundle(&apps.join("Test.app"), "dev.example.test", "old");
            let build = dir.path().join("build");
            fake_bundle(&build.join("Test.app"), "dev.example.other", "new");
            let zip = dir.path().join("Test.zip");
            zip_dir(&build, "Test.app", &zip);
            let err = replace_bundle(&zip, PackageKind::Zip, &apps.join("Test.app")).unwrap_err();
            assert!(err.to_string().contains("different app"), "{err}");
            assert_eq!(std::fs::read_to_string(apps.join("Test.app/Contents/MacOS/app")).unwrap(), "old");
        }
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod linux {
    use super::*;

    /// Puts `new` at `target` atomically: copied beside it, then renamed.
    pub fn replace_file(new: &Path, target: &Path) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let dir = target.parent().ok_or_else(|| Error::Install("the AppImage has no folder".into()))?;
        let tmp = tempfile::Builder::new()
            .prefix(".rune-sparkle-")
            .tempfile_in(dir)
            .map_err(Error::io("writing beside the AppImage", dir))?;
        std::fs::copy(new, tmp.path()).map_err(Error::io("copying the new AppImage", tmp.path()))?;
        let mode = std::fs::metadata(target).map(|m| m.permissions().mode()).unwrap_or(0o755) | 0o111;
        std::fs::set_permissions(tmp.path(), std::fs::Permissions::from_mode(mode))
            .map_err(Error::io("making the AppImage executable", tmp.path()))?;
        tmp.persist(target).map_err(|e| Error::io("replacing the AppImage", target)(e.error))?;
        Ok(())
    }

    fn has(program: &str) -> bool {
        std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|p| p.join(program).is_file()))
    }

    /// Installs a `.deb` or `.rpm` through the system's package manager,
    /// with `pkexec` asking for permission.
    pub fn install_package(file: &Path, kind: PackageKind) -> Result<()> {
        let as_root = |args: &[&std::ffi::OsStr]| -> Option<Command> {
            // SAFETY: geteuid has no preconditions.
            if unsafe { libc::geteuid() } == 0 {
                let mut c = Command::new(args[0]);
                c.args(&args[1..]);
                Some(c)
            } else if has("pkexec") {
                let mut c = Command::new("pkexec");
                c.args(args);
                Some(c)
            } else {
                None
            }
        };
        let f = file.as_os_str();
        let candidates: Vec<Vec<&std::ffi::OsStr>> = match kind {
            PackageKind::Deb if has("apt-get") => {
                vec![vec!["apt-get".as_ref(), "install".as_ref(), "-y".as_ref(), "--allow-downgrades".as_ref(), f]]
            }
            PackageKind::Deb => vec![vec!["dpkg".as_ref(), "-i".as_ref(), f]],
            PackageKind::Rpm if has("dnf") => vec![vec!["dnf".as_ref(), "install".as_ref(), "-y".as_ref(), f]],
            PackageKind::Rpm if has("zypper") => vec![vec![
                "zypper".as_ref(),
                "--non-interactive".as_ref(),
                "install".as_ref(),
                "--allow-unsigned-rpm".as_ref(),
                f,
            ]],
            PackageKind::Rpm => vec![vec!["rpm".as_ref(), "-U".as_ref(), f]],
            _ => return Err(Error::Unsupported("not a system package".into())),
        };
        let Some(mut cmd) = candidates.first().and_then(|args| as_root(args)) else {
            // No way to ask for root: hand the file to the desktop's software installer.
            spawn_detached(Command::new("xdg-open").arg(file))?;
            return Err(Error::Unsupported(
                "opened the package in the system's software installer; finish the update there".into(),
            ));
        };
        let out = cmd.output().map_err(|e| Error::Install(format!("couldn't run pkexec: {e}")))?;
        match out.status.code() {
            Some(0) => Ok(()),
            // pkexec: 126 = dismissed, 127 = not authorized.
            Some(126) | Some(127) => Err(Error::Cancelled),
            _ => Err(Error::Install(String::from_utf8_lossy(&out.stderr).trim().to_string())),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn replaces_appimage_in_place() {
            use std::os::unix::fs::PermissionsExt;
            let dir = tempfile::tempdir().unwrap();
            let target = dir.path().join("App.AppImage");
            std::fs::write(&target, "old").unwrap();
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o750)).unwrap();
            let new = dir.path().join("download");
            std::fs::write(&new, "new").unwrap();
            replace_file(&new, &target).unwrap();
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "new");
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o751);
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, INFINITE, OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::Shell::{
        SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW,
    };

    fn wide(s: &std::ffi::OsStr) -> Vec<u16> {
        s.encode_wide().chain(std::iter::once(0)).collect()
    }

    pub fn wait_for_exit(pid: u32) {
        // SAFETY: plain Win32 calls on a handle we own.
        unsafe {
            let handle = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
            if !handle.is_null() {
                WaitForSingleObject(handle, 5 * 60 * 1000);
                CloseHandle(handle);
            }
        }
    }

    /// ShellExecuteEx with a verb, waiting for the process when `wait`.
    fn shell_execute(verb: Option<&str>, file: &Path, params: Option<&str>, wait: bool) -> Result<u32> {
        let verb_w = verb.map(|v| wide(v.as_ref()));
        let file_w = wide(file.as_os_str());
        let params_w = params.map(|p| wide(p.as_ref()));
        let mut info: SHELLEXECUTEINFOW = unsafe { std::mem::zeroed() };
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        info.lpFile = file_w.as_ptr();
        info.lpParameters = params_w.as_ref().map_or(std::ptr::null(), |p| p.as_ptr());
        info.nShow = 1; // SW_SHOWNORMAL
        // SAFETY: info points at valid, NUL-terminated strings for the call.
        if unsafe { ShellExecuteExW(&mut info) } == 0 {
            return Err(Error::Install(format!(
                "couldn't start {}: {}",
                file.display(),
                std::io::Error::last_os_error()
            )));
        }
        let mut code = 0u32;
        if !info.hProcess.is_null() {
            // SAFETY: hProcess is ours to wait on and close.
            unsafe {
                if wait && WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0 {
                    GetExitCodeProcess(info.hProcess, &mut code);
                }
                CloseHandle(info.hProcess);
            }
        }
        Ok(code)
    }

    pub fn shell_open(file: &Path) -> Result<()> {
        shell_execute(None, file, None, false).map(drop)
    }

    /// Copies the running app (and DLLs beside it) to a temporary folder and
    /// starts the copy as the helper.
    pub fn start_helper(plan: &HelperPlan) -> Result<()> {
        let exe = current_exe()?;
        let base = std::env::temp_dir();
        let dir = tempfile::Builder::new()
            .prefix("rune-sparkle-helper-")
            .tempdir_in(&base)
            .map_err(Error::io("preparing the update", &base))?
            .keep();
        // A name of its own, so an installer that quits the app by image
        // name (`taskkill /IM app.exe`) doesn't kill the helper too.
        let helper = dir.join(helper_file_name(&exe));
        std::fs::copy(&exe, &helper).map_err(Error::io("preparing the update helper", &helper))?;
        if let Some(app_dir) = exe.parent() {
            for entry in std::fs::read_dir(app_dir).into_iter().flatten().flatten() {
                if entry.path().extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) {
                    let _ = std::fs::copy(entry.path(), dir.join(entry.file_name()));
                }
            }
        }
        let plan_path = dir.join("plan.json");
        std::fs::write(&plan_path, serde_json::to_vec_pretty(plan).expect("plan serializes"))
            .map_err(Error::io("writing the update plan", &plan_path))?;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        Command::new(&helper)
            .env(HELPER_ENV, &plan_path)
            .current_dir(&dir)
            .creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP)
            .spawn()
            .map(drop)
            .map_err(|e| match e.raw_os_error() {
                // ERROR_ELEVATION_REQUIRED for a copy of the app itself.
                Some(740) => Error::Install(
                    "couldn't start the update helper: Windows asks for elevation to run this app. \
                     Declare <requestedExecutionLevel level=\"asInvoker\"/> in the app's manifest"
                        .into(),
                ),
                _ => Error::Install(format!("couldn't start the update helper: {e}")),
            })
    }

    fn run_installer(program: &Path, args: &str, log: &dyn Fn(&str)) -> Result<()> {
        log(&format!("running {} {args}", program.display()));
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
        // Out of the helper's job, so whatever ends the helper's job doesn't
        // end the installer with it. A job that forbids breaking away
        // refuses with ERROR_ACCESS_DENIED; then stay in it.
        let spawn = |flags: u32| Command::new(program).raw_arg(args).creation_flags(flags).spawn();
        let child = match spawn(CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB) {
            Err(e) if e.raw_os_error() == Some(5) => spawn(CREATE_NEW_PROCESS_GROUP),
            other => other,
        };
        let status = child.and_then(|mut c| c.wait());
        let code = match status {
            Ok(s) => s.code().unwrap_or(1) as u32,
            // ERROR_ELEVATION_REQUIRED: the installer's manifest asks for admin.
            Err(e) if e.raw_os_error() == Some(740) => {
                log("elevating");
                shell_execute(Some("runas"), program, Some(args), true)?
            }
            Err(e) => return Err(Error::Install(format!("couldn't run the installer: {e}"))),
        };
        log(&format!("the installer exited with code {code}"));
        // 0 = success; 3010 = success, reboot required (msiexec).
        match code {
            0 | 3010 => Ok(()),
            1602 | 1223 => Err(Error::Cancelled),
            other => Err(Error::Install(format!("the installer exited with code {other}"))),
        }
    }

    pub fn apply(plan: &HelperPlan, log: &dyn Fn(&str)) -> Result<()> {
        let args = plan.installer_arguments.clone().unwrap_or_default();
        match plan.package {
            PackageKind::Exe => run_installer(&plan.file, &args, log)?,
            PackageKind::Msi => {
                let msiexec = std::env::var_os("SystemRoot")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
                    .join(r"System32\msiexec.exe");
                run_installer(&msiexec, &format!("/i \"{}\" {args}", plan.file.display()), log)?
            }
            PackageKind::Zip => {
                let root = plan.portable_root.as_ref().ok_or_else(|| Error::Install("no folder to update".into()))?;
                replace_folder(&plan.file, PackageKind::Zip, root)?
            }
            other => return Err(Error::Unsupported(format!(".{} isn't installed by the helper", other.extension()))),
        }
        log("installed");
        if let Some(app) = &plan.relaunch {
            if app.exists() {
                log(&format!("relaunching {}", app.display()));
                match spawn_detached(Command::new(app).args(&plan.relaunch_args)) {
                    Ok(()) => log("relaunched"),
                    Err(e) => {
                        log(&format!("couldn't relaunch: {e}"));
                        return Err(e);
                    }
                }
            } else {
                log(&format!("not relaunching: {} is gone", app.display()));
            }
        }
        let _ = std::fs::remove_file(&plan.file);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn helper_plan_round_trips() {
        let plan = HelperPlan {
            wait_for_pid: 42,
            package: PackageKind::Exe,
            file: "C:/Temp/setup.exe".into(),
            installer_arguments: Some("/S".into()),
            portable_root: None,
            relaunch: Some("C:/App/app.exe".into()),
            relaunch_args: vec!["--updated".into()],
        };
        let json = serde_json::to_vec(&plan).unwrap();
        assert_eq!(serde_json::from_slice::<HelperPlan>(&json).unwrap(), plan);
    }

    #[test]
    fn helper_has_its_own_name() {
        assert_eq!(helper_file_name(Path::new("butlerfs-gui.exe")), "butlerfs-gui-relaunch-helper.exe");
        assert_eq!(helper_file_name(Path::new("/opt/app/app")), "app-relaunch-helper");
        for word in ["update", "setup", "install", "patch"] {
            assert!(!helper_file_name(Path::new("app.exe")).to_string_lossy().contains(word));
        }
    }

    #[test]
    fn plain_paths() {
        assert_eq!(plain_path(r"\\?\C:\Users\a\app.exe".into()), PathBuf::from(r"C:\Users\a\app.exe"));
        assert_eq!(plain_path(r"\\?\UNC\server\share\app.exe".into()), PathBuf::from(r"\\server\share\app.exe"));
        assert_eq!(plain_path("/usr/bin/app (deleted)".into()), PathBuf::from("/usr/bin/app"));
        assert_eq!(plain_path("/usr/bin/app".into()), PathBuf::from("/usr/bin/app"));
    }

    #[test]
    fn helper_is_a_no_op_normally() {
        // Without the variable this returns instead of exiting the test.
        if std::env::var_os(HELPER_ENV).is_none() {
            run_helper_if_requested();
        }
    }

    #[cfg(unix)]
    #[test]
    fn replaces_portable_folders() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("App");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("app"), "old").unwrap();
        std::fs::write(root.join("stale.txt"), "remove me").unwrap();

        let archive = dir.path().join("App-2.tar.gz");
        {
            let gz =
                flate2::write::GzEncoder::new(std::fs::File::create(&archive).unwrap(), flate2::Compression::fast());
            let mut tar = tar::Builder::new(gz);
            let mut h = tar::Header::new_gnu();
            h.set_size(3);
            h.set_mode(0o755);
            h.set_cksum();
            tar.append_data(&mut h, "App-2/app", &b"new"[..]).unwrap();
            tar.into_inner().unwrap().finish().unwrap();
        }
        replace_folder(&archive, PackageKind::TarGz, &root).unwrap();
        assert_eq!(std::fs::read_to_string(root.join("app")).unwrap(), "new");
        assert!(!root.join("stale.txt").exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2); // App and the archive
    }

    #[cfg(unix)]
    #[test]
    fn relauncher_waits_for_exit() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("relaunched");
        let mut sleeper = Command::new("/bin/sleep").arg("1").spawn().unwrap();
        let started = std::time::Instant::now();
        relaunch_after_exit(sleeper.id(), Path::new("/usr/bin/touch"), &[marker.clone().into()]).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(!marker.exists(), "relaunched before the process quit");
        sleeper.wait().unwrap();
        while !marker.exists() && started.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(marker.exists());
    }

    #[cfg(unix)]
    #[test]
    fn relauncher_treats_zombies_as_gone() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("relaunched");
        // Exits at once and stays a zombie: this test never waits on it.
        let mut child = Command::new("/bin/sh").arg("-c").arg("exit 0").spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let started = std::time::Instant::now();
        relaunch_after_exit(child.id(), Path::new("/usr/bin/touch"), &[marker.clone().into()]).unwrap();
        while !marker.exists() && started.elapsed().as_secs() < 10 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        assert!(marker.exists(), "waited on a zombie");
        assert!(started.elapsed().as_secs() < 5);
        child.wait().unwrap();
    }
}
