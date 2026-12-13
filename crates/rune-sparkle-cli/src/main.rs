//! `rune-sparkle`: keys, signatures and appcasts for every platform, in the
//! formats Sparkle's `generate_keys`, `sign_update` and `generate_appcast`
//! use, so one key and one feed serve Sparkle, WinSparkle and rune-sparkle.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Args, Parser, Subcommand};
use rune_sparkle::appcast::{
    Appcast, CriticalUpdate, Description, DescriptionFormat, Enclosure, Item, ParseOptions, ReleaseNotesLink,
};
use rune_sparkle::signature::{FeedSigning, PrivateKey, verify_feed};
use rune_sparkle::{PackageKind, PublicKey};

#[derive(Parser)]
#[command(
    name = "rune-sparkle",
    version,
    about = "Keys, signatures and appcasts for Sparkle, WinSparkle and rune-sparkle updates"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Command {
    /// Make a new EdDSA key pair. Writes the private key (base64 seed, the
    /// format `generate_keys -x` exports) to a file and prints the public key.
    GenerateKeys {
        /// Where to write the private key. It must not exist yet.
        #[arg(short = 'x', long = "export", value_name = "FILE")]
        output: PathBuf,
    },
    /// Print the public key (SUPublicEDKey) of a private key.
    PublicKey(#[command(flatten)] KeyArgs),
    /// Sign an update file. Prints the attributes for its enclosure, as
    /// `sign_update` does.
    Sign {
        file: PathBuf,
        /// Print only the signature.
        #[arg(short = 'p', long)]
        print_only: bool,
        #[command(flatten)]
        key: KeyArgs,
    },
    /// Sign an appcast in place, appending a `sparkle-signatures` block
    /// (Sparkle 2.9's signed feeds); any earlier block is replaced.
    SignFeed {
        appcast: PathBuf,
        #[command(flatten)]
        key: KeyArgs,
    },
    /// Check a file's signature.
    Verify {
        file: PathBuf,
        signature: String,
        #[arg(long, value_name = "BASE64")]
        public_key: String,
    },
    /// Check a signed appcast's signature.
    VerifyFeed {
        appcast: PathBuf,
        #[arg(long, value_name = "BASE64")]
        public_key: String,
    },
    /// Sign a file and add it to an appcast (made if missing). Files with the
    /// same version and `--os` share an item, so a Linux AppImage and .deb
    /// for one architecture sit together; other platforms get items of their
    /// own, which Sparkle and WinSparkle both read.
    Add(AddArgs),
}

#[derive(Args)]
struct KeyArgs {
    /// A file holding the private key (base64).
    #[arg(long = "ed-key-file", value_name = "FILE", conflicts_with = "ed_key_stdin")]
    ed_key_file: Option<PathBuf>,
    /// Read the private key from standard input.
    #[arg(long = "ed-key-stdin")]
    ed_key_stdin: bool,
}

impl KeyArgs {
    /// The key from --ed-key-file, --ed-key-stdin, or SPARKLE_PRIVATE_KEY.
    fn load(&self) -> Result<PrivateKey, String> {
        let text = if let Some(path) = &self.ed_key_file {
            std::fs::read_to_string(path).map_err(|e| format!("can't read {}: {e}", path.display()))?
        } else if self.ed_key_stdin {
            let mut s = String::new();
            std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
            s
        } else if let Ok(key) = std::env::var("SPARKLE_PRIVATE_KEY") {
            key
        } else {
            return Err("give the private key with --ed-key-file, --ed-key-stdin or SPARKLE_PRIVATE_KEY".into());
        };
        PrivateKey::from_base64(&text).map_err(|e| e.to_string())
    }
}

#[derive(Args)]
struct AddArgs {
    /// The appcast to update.
    appcast: PathBuf,
    /// The update file to sign and list.
    #[arg(long)]
    file: PathBuf,
    /// Its download URL, absolute or relative to the appcast.
    #[arg(long)]
    url: String,
    /// The machine version (sparkle:version).
    #[arg(long)]
    version: String,
    /// The version to show (sparkle:shortVersionString).
    #[arg(long)]
    short_version: Option<String>,
    /// The platform: macos, windows, windows-x64, windows-arm64, windows-x86,
    /// linux-x64, linux-arm64, macos-arm64, macos-universal…
    #[arg(long)]
    os: Option<String>,
    /// sparkle:installerArguments, such as /S for NSIS or /passive for MSI.
    #[arg(long, allow_hyphen_values = true)]
    installer_arguments: Option<String>,
    /// The item title; the short version by default.
    #[arg(long)]
    title: Option<String>,
    /// The channel title, for a new appcast.
    #[arg(long)]
    feed_title: Option<String>,
    /// pubDate (RFC 822); now by default.
    #[arg(long)]
    pub_date: Option<String>,
    #[arg(long)]
    release_notes_link: Option<String>,
    /// A file with the release notes to inline as the description.
    #[arg(long)]
    description_file: Option<PathBuf>,
    /// html, markdown or plain-text.
    #[arg(long, default_value = "html")]
    description_format: String,
    #[arg(long)]
    minimum_system_version: Option<String>,
    #[arg(long)]
    maximum_system_version: Option<String>,
    #[arg(long)]
    minimum_autoupdate_version: Option<String>,
    #[arg(long)]
    channel: Option<String>,
    /// Mark critical; with a version, only for copies older than it.
    #[arg(long, num_args = 0..=1, default_missing_value = "")]
    critical: Option<String>,
    /// Seconds between phased rollout groups.
    #[arg(long)]
    phased_rollout_interval: Option<u64>,
    /// Keep only this many newest versions per platform.
    #[arg(long)]
    max_versions: Option<usize>,
    /// Sign the appcast afterward.
    #[arg(long)]
    sign_feed: bool,
    #[command(flatten)]
    key: KeyArgs,
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Command::GenerateKeys { output } => {
            let key = PrivateKey::generate().map_err(|e| e.to_string())?;
            write_new_secret(&output, &key.seed_base64().expect("new keys have a seed"))?;
            println!("Wrote the private key to {}. Keep it secret.", output.display());
            println!("Public key (SUPublicEDKey):\n{}", key.public_key().to_base64());
            Ok(())
        }
        Command::PublicKey(key) => {
            println!("{}", key.load()?.public_key().to_base64());
            Ok(())
        }
        Command::Sign { file, print_only, key } => {
            let key = key.load()?;
            let (signature, length) = key.sign_file(&file).map_err(|e| e.to_string())?;
            if print_only {
                println!("{signature}");
            } else {
                println!("sparkle:edSignature=\"{signature}\" length=\"{length}\"");
            }
            Ok(())
        }
        Command::SignFeed { appcast, key } => {
            let key = key.load()?;
            let data = read(&appcast)?;
            Appcast::parse(&data).map_err(|e| format!("{}: {e}", appcast.display()))?;
            write(&appcast, &key.sign_feed(&data))
        }
        Command::Verify { file, signature, public_key } => {
            let key = PublicKey::from_base64(&public_key).map_err(|e| e.to_string())?;
            key.verify_file(&file, &signature).map_err(|e| e.to_string())?;
            println!("OK");
            Ok(())
        }
        Command::VerifyFeed { appcast, public_key } => {
            let key = PublicKey::from_base64(&public_key).map_err(|e| e.to_string())?;
            verify_feed(&read(&appcast)?, &key, FeedSigning::Require).map_err(|e| e.to_string())?;
            println!("OK");
            Ok(())
        }
        Command::Add(args) => add(args),
    }
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))
}

fn write(path: &Path, data: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("rune-sparkle-tmp");
    std::fs::write(&tmp, data)
        .and_then(|()| std::fs::rename(&tmp, path))
        .map_err(|e| format!("can't write {}: {e}", path.display()))
}

fn write_new_secret(path: &Path, secret: &str) -> Result<(), String> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    use std::io::Write;
    let mut file = options.open(path).map_err(|e| format!("can't create {}: {e}", path.display()))?;
    writeln!(file, "{secret}").map_err(|e| e.to_string())
}

fn add(a: AddArgs) -> Result<(), String> {
    let key = a.key.load()?;
    let mut feed = if a.appcast.exists() {
        let data = read(&a.appcast)?;
        let content = rune_sparkle::signature::split_signed_feed(&data).map_or(&data[..], |f| f.content).to_vec();
        Appcast::parse_with(&content, &ParseOptions { languages: vec!["en".into()], ..Default::default() })
            .map_err(|e| format!("{}: {e}", a.appcast.display()))?
    } else {
        let mut feed = Appcast::default();
        feed.title = a.feed_title.clone();
        feed
    };

    if PackageKind::detect(&a.url, None).is_none() {
        eprintln!(
            "warning: {} has no extension rune-sparkle recognizes; apps will guess its type from sparkle:os",
            a.url
        );
    }
    let (signature, length) = key.sign_file(&a.file).map_err(|e| e.to_string())?;
    let mut enclosure = Enclosure::default();
    enclosure.url = a.url.clone();
    enclosure.length = length;
    enclosure.mime_type = Some("application/octet-stream".into());
    enclosure.ed_signature = Some(signature);
    enclosure.os = a.os.clone();
    enclosure.installer_arguments = a.installer_arguments.clone();

    let same_platform = |item: &Item| item.enclosures.first().map(|e| e.os.as_deref()) == Some(a.os.as_deref());
    let index = feed.items.iter().position(|item| item.version == a.version && same_platform(item));
    let item = match index {
        Some(i) => &mut feed.items[i],
        None => {
            // Release notes given for this version on another platform carry over.
            let sibling = feed.items.iter().find(|i| i.version == a.version);
            let mut new = Item::default();
            if let Some(s) = sibling {
                new.description = s.description.clone();
                new.release_notes = s.release_notes.clone();
                new.short_version = s.short_version.clone();
                new.title = s.title.clone();
            }
            feed.items.insert(0, new);
            &mut feed.items[0]
        }
    };
    item.version = a.version.clone();
    if a.short_version.is_some() {
        item.short_version = a.short_version.clone();
    }
    item.title = a
        .title
        .clone()
        .or_else(|| item.title.clone())
        .or_else(|| Some(a.short_version.clone().unwrap_or_else(|| a.version.clone())));
    item.pub_date = a.pub_date.clone().or_else(|| item.pub_date.clone()).or_else(|| Some(httpdate_now()));
    if let Some(link) = &a.release_notes_link {
        item.release_notes = Some(ReleaseNotesLink { url: link.clone(), ed_signature: None, length: None });
    }
    if let Some(path) = &a.description_file {
        let content = String::from_utf8(read(path)?).map_err(|_| format!("{} isn't UTF-8", path.display()))?;
        let format = match a.description_format.as_str() {
            "markdown" => DescriptionFormat::Markdown,
            "plain-text" => DescriptionFormat::PlainText,
            "html" => DescriptionFormat::Html,
            other => return Err(format!("unknown description format {other:?}")),
        };
        item.description = Some(Description { content, format });
    }
    macro_rules! set {
        ($field:ident) => {
            if a.$field.is_some() {
                item.$field = a.$field.clone();
            }
        };
    }
    set!(minimum_system_version);
    set!(maximum_system_version);
    set!(minimum_autoupdate_version);
    set!(channel);
    set!(phased_rollout_interval);
    if let Some(v) = &a.critical {
        item.critical_update = Some(CriticalUpdate { version: (!v.is_empty()).then(|| v.clone()) });
    }
    item.enclosures.retain(|e| e.url != enclosure.url);
    item.enclosures.push(enclosure);

    if let Some(keep) = a.max_versions {
        prune(&mut feed, a.os.as_deref(), keep);
    }

    let xml = feed.to_xml();
    let out = if a.sign_feed { key.sign_feed(xml.as_bytes()) } else { xml.into_bytes() };
    write(&a.appcast, &out)?;
    println!("Added {} {} to {}", a.os.as_deref().unwrap_or("(any platform)"), a.version, a.appcast.display());
    Ok(())
}

/// Keeps the `keep` newest versions of one platform's items.
fn prune(feed: &mut Appcast, os: Option<&str>, keep: usize) {
    let mut versions: Vec<String> = feed
        .items
        .iter()
        .filter(|i| i.enclosures.first().map(|e| e.os.as_deref()) == Some(os))
        .map(|i| i.version.clone())
        .collect();
    versions.sort_by(|a, b| rune_sparkle::version::compare(b, a));
    versions.dedup();
    let drop: Vec<String> = versions.into_iter().skip(keep).collect();
    feed.items.retain(|i| !(i.enclosures.first().map(|e| e.os.as_deref()) == Some(os) && drop.contains(&i.version)));
}

fn httpdate_now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, rem % 3600 / 60, rem % 60);
    // civil_from_days (Howard Hinnant)
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    let weekday = ["Thu", "Fri", "Sat", "Sun", "Mon", "Tue", "Wed"][days.rem_euclid(7) as usize];
    let mon =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][(month - 1) as usize];
    format!("{weekday}, {d:02} {mon} {year} {h:02}:{m:02}:{s:02} +0000")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_parse_back() {
        let now = httpdate_now();
        let parsed = rune_sparkle::appcast::parse_rfc822(&now).unwrap();
        let diff = std::time::SystemTime::now().duration_since(parsed).unwrap();
        assert!(diff.as_secs() < 5, "{now}");
    }
}
