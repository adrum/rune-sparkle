//! Real and reference feeds in both formats: Sparkle's own test appcasts,
//! live feeds written for Sparkle and for WinSparkle, ButlerFS's
//! `generate_appcast` output, and a unified feed for every platform.

use std::time::Duration;

use rune_sparkle::appcast::{Appcast, DescriptionFormat, ParseOptions};
use rune_sparkle::select::{Background, Host, Outcome, choose};
use rune_sparkle::{Arch, Installation, Os, PackageKind, Platform};

fn load(path: &str) -> Appcast {
    let data = std::fs::read(format!("{}/tests/fixtures/{path}", env!("CARGO_MANIFEST_DIR"))).unwrap();
    let options = ParseOptions {
        base_url: Some("https://downloads.example.com/feeds/appcast.xml".parse().unwrap()),
        languages: vec!["en".into()],
    };
    Appcast::parse_with(&data, &options).unwrap_or_else(|e| panic!("{path}: {e}"))
}

fn host(os: Os, arch: Arch, installation: Installation, version: &str, os_version: &str) -> Host {
    Host {
        version: version.into(),
        platform: Platform::new(os, arch),
        os_version: Some(os_version.into()),
        installation,
        channels: vec![],
        translated: false,
    }
}

fn mac(version: &str) -> Host {
    host(Os::MacOs, Arch::Arm64, Installation::MacBundle { bundle: "/Applications/App.app".into() }, version, "15.2")
}

fn win(arch: Arch, version: &str) -> Host {
    host(Os::Windows, arch, Installation::WindowsInstaller, version, "10.0.22631")
}

fn version_of(outcome: Outcome) -> Option<String> {
    match outcome {
        Outcome::Available(u) => Some(u.item.version.clone()),
        Outcome::UpToDate { .. } => None,
    }
}

#[test]
fn sparkle_reference_appcast() {
    let feed = load("sparkle/testappcast.xml");
    assert_eq!(feed.items.len(), 4);
    let v2 = &feed.items[0];
    assert_eq!(v2.version, "2.0"); // from the enclosure attribute
    assert_eq!(v2.description.as_ref().unwrap().format, DescriptionFormat::PlainText);
    assert_eq!(v2.critical_update.as_ref().unwrap().version.as_deref(), Some("1.5"));
    let v3 = &feed.items[1];
    assert!(v3.critical_update.is_some()); // legacy <sparkle:tags>
    assert_eq!(v3.phased_rollout_interval, Some(86_400));
    assert_eq!(v3.deltas.len(), 2);
    assert_eq!(v3.deltas[0].delta_from.as_deref(), Some("2.0"));
    assert_eq!(feed.items[2].minimum_system_version.as_deref(), Some("9999.0.0"));
    assert_eq!(feed.items[3].maximum_system_version.as_deref(), Some("2.0.0"));

    // Sparkle's SUAppcastTest expects 3.0: 4.0 needs macOS 9999 and 5.0
    // tops out at macOS 2.
    assert_eq!(version_of(choose(&feed, &mac("1.0"), None)).as_deref(), Some("3.0"));
}

#[test]
fn sparkle_channels() {
    let feed = load("sparkle/testappcast_channels.xml");
    // Default channel: 2.0, 3.0 (empty channel name), and the delta and
    // Windows items never count on macOS.
    assert_eq!(version_of(choose(&feed, &mac("1.0"), None)).as_deref(), Some("3.0"));
    let mut beta = mac("1.0");
    beta.channels = vec!["beta".into()];
    assert_eq!(version_of(choose(&feed, &beta, None)).as_deref(), Some("4.0"));
    beta.channels.push("nightly".into());
    assert_eq!(version_of(choose(&feed, &beta, None)).as_deref(), Some("5.0"));
    // The Windows item is the one Windows takes, but its file is a zip and
    // this copy came from an installer.
    assert_eq!(version_of(choose(&feed, &win(Arch::X64, "1.0"), None)), None);
}

#[test]
fn sparkle_phased_rollout() {
    let feed = load("sparkle/testappcast_phasedRollout.xml");
    let released = feed.items[1].date().unwrap();
    let bg = |group| Background { rollout_group: group, skipped: None, now: released + Duration::from_secs(3600) };
    // 3.0 is critical so skips the rollout, but it's a major upgrade from
    // 1.0 (minimumAutoupdateVersion 2.0); 2.0 is phased.
    assert_eq!(version_of(choose(&feed, &mac("1.0"), Some(&bg(0)))).as_deref(), Some("2.0"));
    assert_eq!(version_of(choose(&feed, &mac("1.0"), Some(&bg(4)))).as_deref(), Some("3.0"));
    assert_eq!(version_of(choose(&feed, &mac("2.0"), Some(&bg(4)))).as_deref(), Some("3.0"));
}

#[test]
fn sparkle_informational_updates() {
    let feed = load("sparkle/testappcast_info_updates.xml");
    let outcome = choose(&feed, &mac("2.4"), None);
    let Outcome::Available(update) = outcome else { panic!() };
    assert_eq!(update.item.version, "5.0");
    assert!(update.informational);
    assert_eq!(update.web_url(), Some("http://sparkle-project.org/"));
    let info3 = &feed.items[1].informational_update.as_ref().unwrap();
    assert!(info3.applies_to("2.5") && info3.applies_to("0.4") && !info3.applies_to("2.6"));
}

#[test]
fn sparkle_minimum_autoupdate_version() {
    let feed = load("sparkle/testappcast_minimumAutoupdateVersion.xml");
    let Outcome::Available(u) = choose(&feed, &mac("1.0"), None) else { panic!() };
    assert_eq!((u.item.version.as_str(), u.major_upgrade), ("2.0", false));
    let Outcome::Available(u) = choose(&feed, &mac("2.0"), None) else { panic!() };
    assert_eq!((u.item.version.as_str(), u.major_upgrade), ("3.0", false));
    let Outcome::Available(u) = choose(&feed, &mac("1.5"), None) else { panic!() };
    assert_eq!(u.item.version, "2.0");
}

#[test]
fn sparkle_localized_release_notes() {
    let data = std::fs::read(format!(
        "{}/tests/fixtures/sparkle/testlocalizedreleasenotesappcast.xml",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    for (langs, expected) in
        [(vec!["es".to_string()], "es"), (vec!["en".to_string()], "en"), (vec!["fr".to_string()], "en")]
    {
        let feed = Appcast::parse_with(&data, &ParseOptions { languages: langs, ..Default::default() }).unwrap();
        for item in &feed.items {
            assert_eq!(
                item.release_notes.as_ref().unwrap().url,
                format!("https://sparkle-project.org/notes.{expected}.html")
            );
        }
    }
}

#[test]
fn sparkle_custom_namespace_prefix() {
    let feed = load("sparkle/testnamespaces.xml");
    assert_eq!(feed.items[0].version, "3.0");
    assert_eq!(feed.items[0].release_notes.as_ref().unwrap().url, "https://sparkle-project.org/#works");
}

#[test]
fn sparkle_relative_urls_and_bundle_ids() {
    let feed = load("sparkle/test-relative-urls.xml");
    for item in &feed.items {
        for e in &item.enclosures {
            assert!(e.url.starts_with("https://") || e.url.starts_with("http://"), "{}", e.url);
        }
    }
    let feed = load("sparkle/testappcast_bundleIdentifiers.xml");
    assert!(!feed.bundle_identifiers.is_empty());
}

#[test]
fn sparkle_every_reference_feed_parses() {
    let dir = format!("{}/tests/fixtures/sparkle", env!("CARGO_MANIFEST_DIR"));
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.ends_with(".xml") {
            let feed = load(&format!("sparkle/{name}"));
            assert!(!feed.items.is_empty(), "{name}");
        }
    }
}

#[test]
fn real_winsparkle_feed() {
    let feed = load("real/poedit-windows-winsparkle.xml");
    let latest = &feed.items[0];
    assert_eq!((latest.version.as_str(), latest.display_version()), ("8121", "3.10"));
    let e = &latest.enclosures[0];
    assert_eq!(e.installer_arguments.as_deref(), Some("/SP- /silent /noicons"));
    assert!(e.ed_signature.is_some() && e.dsa_signature.is_some());
    assert_eq!(e.length, 19_743_568);

    let Outcome::Available(u) = choose(&feed, &win(Arch::X64, "7962"), None) else { panic!() };
    assert_eq!(u.display_version(), "3.10");
    assert_eq!(u.package, Some(PackageKind::Exe));
    assert_eq!(version_of(choose(&feed, &win(Arch::Arm64, "8121"), None)), None);
    // Windows 7 is below minimumSystemVersion 10.0.
    let old = host(Os::Windows, Arch::X64, Installation::WindowsInstaller, "7000", "6.1.7601");
    assert_eq!(version_of(choose(&feed, &old, None)), None);
    // macOS doesn't take a setup.exe.
    assert_eq!(version_of(choose(&feed, &mac("1"), None)), None);
}

#[test]
fn real_sparkle_feeds() {
    let feed = load("real/poedit-macos-sparkle.xml");
    let Outcome::Available(u) = choose(&feed, &mac("7962"), None) else { panic!() };
    assert_eq!(u.package, Some(PackageKind::TarXz));
    assert_eq!(u.item.release_notes.as_ref().unwrap().url, "https://poedit.com/updates_v2/osx/relnotes");

    let feed = load("real/butlerfs-macos-generate-appcast.xml");
    let item = &feed.items[0];
    assert_eq!((item.version.as_str(), item.display_version()), ("387", "0.3.2"));
    assert!(item.description.as_ref().unwrap().content.contains("<li>"));
    let Outcome::Available(u) = choose(&feed, &mac("386"), None) else { panic!() };
    assert_eq!(u.package, Some(PackageKind::Zip));
    let old_mac = host(Os::MacOs, Arch::Arm64, Installation::MacBundle { bundle: "/A.app".into() }, "386", "13.6");
    assert_eq!(version_of(choose(&feed, &old_mac, None)), None);
}

#[test]
fn winsparkle_multi_arch_feed() {
    let feed = load("winsparkle/multi-arch.xml");
    for (arch, file) in [(Arch::X86, "setup-x86.exe"), (Arch::X64, "setup-x64.exe"), (Arch::Arm64, "setup-arm64.exe")] {
        let Outcome::Available(u) = choose(&feed, &win(arch, "1.0"), None) else { panic!("{arch}") };
        let e = u.enclosure.unwrap();
        assert!(e.url.ends_with(file), "{arch}: {}", e.url);
        assert_eq!(e.installer_arguments.as_deref(), Some("/S"));
        assert!(u.critical);
    }
    // minimumSystemVersion "10.0-17763" is build 17763.
    let rs4 = host(Os::Windows, Arch::X64, Installation::WindowsInstaller, "1.0", "10.0.17134");
    assert_eq!(version_of(choose(&feed, &rs4, None)).as_deref(), Some("1.4"));
    // The macOS enclosure in the same item serves macOS.
    let Outcome::Available(u) = choose(&feed, &mac("1.0"), None) else { panic!() };
    assert!(u.enclosure.unwrap().url.ends_with(".zip"));
}

#[test]
fn unified_feed_for_every_platform() {
    let feed = load("unified-all-platforms.xml");
    let linux = |arch, inst| host(Os::Linux, arch, inst, "0.3.2", "6.8.0");
    let cases: Vec<(Host, &str)> = vec![
        (win(Arch::X64, "0.3.2"), "desktop/windows-x86_64/ButlerFS-0.4.0-x64-setup.exe"),
        (win(Arch::Arm64, "0.3.2"), "desktop/windows-arm64/ButlerFS-0.4.0-arm64-setup.exe"),
        (
            linux(Arch::X64, Installation::AppImage { path: "/a".into() }),
            "desktop/linux-x86_64/ButlerFS-0.4.0-x86_64.AppImage",
        ),
        (linux(Arch::X64, Installation::Deb), "desktop/linux-x86_64/butlerfs_0.4.0_amd64.deb"),
        (
            linux(Arch::Arm64, Installation::AppImage { path: "/a".into() }),
            "desktop/linux-arm64/ButlerFS-0.4.0-aarch64.AppImage",
        ),
        (linux(Arch::Arm64, Installation::Deb), "desktop/linux-arm64/butlerfs_0.4.0_arm64.deb"),
        (mac("0.3.2"), "app/ButlerFS-0.4.0.zip"),
    ];
    for (h, suffix) in cases {
        let Outcome::Available(u) = choose(&feed, &h, None) else { panic!("{}", h.platform) };
        let url = u.enclosure.unwrap().url;
        assert_eq!(url, format!("https://downloads.example.com/feeds/{suffix}"), "{}", h.platform);
    }
    // Platforms the feed doesn't serve get nothing.
    let x86 = win(Arch::X86, "0.3.2");
    assert_eq!(version_of(choose(&feed, &x86, None)), None);
    let rpm = linux(Arch::X64, Installation::Rpm);
    assert_eq!(version_of(choose(&feed, &rpm, None)), None);
}
