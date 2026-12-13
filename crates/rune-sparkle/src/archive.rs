//! Unpacking update archives.

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};
use crate::package::PackageKind;

/// Unpacks `archive` into the existing folder `dest`.
pub fn extract(archive: &Path, kind: PackageKind, dest: &Path) -> Result<()> {
    match kind {
        // ditto keeps what macOS bundles need (symlinks inside frameworks,
        // extended attributes, code signatures) exactly as Sparkle does.
        PackageKind::Zip if cfg!(target_os = "macos") => {
            run(Command::new("/usr/bin/ditto").arg("-x").arg("-k").arg(archive).arg(dest), "ditto")
        }
        PackageKind::Zip => extract_zip(archive, dest),
        PackageKind::TarGz => unpack_tar(flate2::read::GzDecoder::new(open(archive)?), dest),
        PackageKind::TarBz2 => unpack_tar(bzip2::read::BzDecoder::new(open(archive)?), dest),
        PackageKind::Tar => unpack_tar(open(archive)?, dest),
        // xz: the system tar (bsdtar on macOS and Windows 10+, GNU tar on
        // Linux) reads it.
        PackageKind::TarXz => run(Command::new("tar").arg("-xf").arg(archive).arg("-C").arg(dest), "tar"),
        #[cfg(target_os = "macos")]
        PackageKind::Dmg => extract_dmg(archive, dest),
        other => Err(Error::Unsupported(format!("can't unpack a .{} here", other.extension()))),
    }
}

fn open(path: &Path) -> Result<BufReader<File>> {
    File::open(path).map(BufReader::new).map_err(Error::io("opening the update", path))
}

fn run(cmd: &mut Command, what: &str) -> Result<()> {
    let out = cmd.output().map_err(|e| Error::Install(format!("couldn't run {what}: {e}")))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(Error::Install(format!("{what} failed: {}", String::from_utf8_lossy(&out.stderr).trim())))
    }
}

fn extract_zip(archive: &Path, dest: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(open(archive)?).map_err(|e| Error::Install(format!("not a valid zip: {e}")))?;
    // Refuses entries that would land outside dest, and restores Unix
    // permissions and symlinks.
    zip.extract(dest).map_err(|e| Error::Install(format!("couldn't unpack the zip: {e}")))
}

fn unpack_tar(reader: impl std::io::Read, dest: &Path) -> Result<()> {
    let mut tar = tar::Archive::new(reader);
    tar.set_preserve_permissions(true);
    tar.set_overwrite(true);
    // unpack() skips entries with `..` or absolute paths.
    tar.unpack(dest).map_err(|e| Error::Install(format!("couldn't unpack the tarball: {e}")))
}

#[cfg(target_os = "macos")]
fn extract_dmg(dmg: &Path, dest: &Path) -> Result<()> {
    let mount = tempfile::Builder::new()
        .prefix("rune-sparkle-dmg")
        .tempdir()
        .map_err(Error::io("mounting the disk image", dmg))?;
    let mut attach = Command::new("/usr/bin/hdiutil");
    attach
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-noverify", "-mountpoint"])
        .arg(mount.path())
        .arg(dmg);
    // Images with a license agreement ask on stdin.
    attach
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped());
    let mut child = attach.spawn().map_err(|e| Error::Install(format!("couldn't run hdiutil: {e}")))?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        let _ = stdin.write_all(b"Y\n");
    }
    let out = child.wait_with_output().map_err(|e| Error::Install(e.to_string()))?;
    if !out.status.success() {
        return Err(Error::Install(format!(
            "couldn't mount the disk image: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    let copied = (|| {
        for entry in
            std::fs::read_dir(mount.path()).map_err(Error::io("reading the disk image", mount.path()))?.flatten()
        {
            let path = entry.path();
            if path.extension().is_some_and(|e| e == "app") {
                let target = dest.join(entry.file_name());
                run(Command::new("/usr/bin/ditto").arg(&path).arg(&target), "ditto")?;
            }
        }
        Ok(())
    })();
    let _ = Command::new("/usr/bin/hdiutil").args(["detach", "-force"]).arg(mount.path()).output();
    copied
}

/// Finds the `.app` bundle in an unpacked folder: the one named like
/// `preferred_name` if there are several.
pub fn find_app_bundle(dir: &Path, preferred_name: Option<&std::ffi::OsStr>) -> Option<PathBuf> {
    let mut found = Vec::new();
    collect_bundles(dir, 0, &mut found);
    if let Some(name) = preferred_name
        && let Some(hit) = found.iter().find(|p| p.file_name() == Some(name))
    {
        return Some(hit.clone());
    }
    (found.len() == 1).then(|| found.remove(0))
}

fn collect_bundles(dir: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if name == "__MACOSX" || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")) {
            found.push(path);
        } else if depth < 2 {
            collect_bundles(&path, depth + 1, found);
        }
    }
}

/// The folder an archive's contents live in: its single top-level folder,
/// if that's all it holds, else `dir` itself.
pub fn content_root(dir: &Path) -> PathBuf {
    let entries: Vec<_> =
        std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_name() != "__MACOSX").collect();
    match entries.as_slice() {
        [only] if only.file_type().is_ok_and(|t| t.is_dir()) => only.path(),
        _ => dir.to_path_buf(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn make_tar_gz(path: &Path, files: &[(&str, &[u8], u32)]) {
        let file = File::create(path).unwrap();
        let gz = flate2::write::GzEncoder::new(file, flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        for (name, data, mode) in files {
            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(*mode);
            header.set_cksum();
            tar.append_data(&mut header, name, *data).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    #[test]
    fn tarball_with_top_folder() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("app.tar.gz");
        make_tar_gz(&archive, &[("App-2.0/app", b"#!/bin/sh\n", 0o755), ("App-2.0/lib/data.txt", b"x", 0o644)]);
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        extract(&archive, PackageKind::TarGz, &out).unwrap();
        let root = content_root(&out);
        assert_eq!(root, out.join("App-2.0"));
        assert_eq!(std::fs::read(root.join("lib/data.txt")).unwrap(), b"x");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(root.join("app")).unwrap().permissions().mode() & 0o777, 0o755);
        }
    }

    #[test]
    fn zip_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("App.zip");
        {
            let mut zip = zip::ZipWriter::new(File::create(&archive).unwrap());
            let opts = zip::write::SimpleFileOptions::default();
            zip.add_directory("My App.app/Contents/MacOS/", opts).unwrap();
            zip.start_file("My App.app/Contents/MacOS/my-app", opts.unix_permissions(0o755)).unwrap();
            zip.write_all(b"bin").unwrap();
            zip.start_file("My App.app/Contents/Info.plist", opts).unwrap();
            zip.write_all(b"<plist/>").unwrap();
            zip.finish().unwrap();
        }
        let out = dir.path().join("out");
        std::fs::create_dir(&out).unwrap();
        extract(&archive, PackageKind::Zip, &out).unwrap();
        let bundle = find_app_bundle(&out, None).unwrap();
        assert_eq!(bundle, out.join("My App.app"));
        assert_eq!(std::fs::read(bundle.join("Contents/MacOS/my-app")).unwrap(), b"bin");
    }

    #[test]
    fn prefers_the_matching_bundle() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Helper.app", "Main.app"] {
            std::fs::create_dir_all(dir.path().join(name).join("Contents")).unwrap();
        }
        assert_eq!(find_app_bundle(dir.path(), Some("Main.app".as_ref())), Some(dir.path().join("Main.app")));
        assert_eq!(find_app_bundle(dir.path(), None), None);
    }
}
