//! Reading appcasts: RSS 2.0 with Sparkle's extensions, as written for
//! Sparkle 2 on macOS and for WinSparkle on Windows.
//!
//! Everything both projects read is kept, under the names they use:
//!
//! | Element or attribute | Sparkle | WinSparkle |
//! | --- | --- | --- |
//! | `sparkle:version`, `sparkle:shortVersionString` (element, or enclosure attribute) | ✓ | ✓ |
//! | `enclosure` `url`, `length`, `type` | ✓ | ✓ |
//! | `sparkle:edSignature` (EdDSA, Ed25519) | ✓ | ✓ 0.9+ |
//! | `sparkle:dsaSignature` (legacy DSA, parsed but never trusted) | legacy | ✓ |
//! | `sparkle:os` | `macos` | `windows`, `windows-x86`, `windows-x64`, `windows-arm64` |
//! | several enclosures per item, one per platform | first only | ✓ 0.8.2+ |
//! | `sparkle:installerArguments` | | ✓ |
//! | `sparkle:installationType` | ✓ | |
//! | `sparkle:minimumSystemVersion`, `sparkle:maximumSystemVersion` | ✓ | min only |
//! | `sparkle:criticalUpdate` (with optional `sparkle:version`), legacy `sparkle:tags` | ✓ | ✓ |
//! | `sparkle:channel` | ✓ | |
//! | `sparkle:phasedRolloutInterval` | ✓ | |
//! | `sparkle:minimumAutoupdateVersion`, `sparkle:ignoreSkippedUpgradesBelowVersion` | ✓ | |
//! | `sparkle:minimumUpdateVersion` | ✓ | |
//! | `sparkle:informationalUpdate` (`sparkle:version`, `sparkle:belowVersion`) | ✓ | |
//! | `sparkle:hardwareRequirements` | ✓ | |
//! | `sparkle:releaseNotesLink`, `sparkle:fullReleaseNotesLink`, with `xml:lang` | ✓ | ✓ |
//! | `description` with `sparkle:format` (`html`, `markdown`, `plain-text`) | ✓ | html |
//! | `link` (more-info page, or a web-only update) | ✓ | ✓ |
//! | `sparkle:deltas` (binary deltas for macOS bundles; parsed, not applied) | ✓ | |
//! | `sparkle:bundleIdentifier` on the channel | ✓ | |
//! | a feed signature (`<!-- sparkle-signatures: … -->`) | ✓ 2.9+ | |

use std::collections::BTreeMap;

use quick_xml::NsReader;
use quick_xml::events::{BytesStart, Event};
use quick_xml::name::{Namespace, ResolveResult};
use url::Url;

use crate::error::{Error, Result};

/// The Sparkle namespace. Its URI must match exactly (Sparkle compares it
/// byte for byte, `http://` included).
pub const SPARKLE_NS: &str = "http://www.andymatuschak.org/xml-namespaces/sparkle";

/// The biggest appcast we'll parse.
pub const MAX_FEED_BYTES: usize = 16 * 1024 * 1024;

/// A parsed appcast.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Appcast {
    pub title: Option<String>,
    pub link: Option<String>,
    pub description: Option<String>,
    pub language: Option<String>,
    /// `<sparkle:bundleIdentifier>` elements on the channel.
    pub bundle_identifiers: Vec<String>,
    /// Items in feed order.
    pub items: Vec<Item>,
}

/// One `<item>`: a release.
#[derive(Clone, Debug, Default, PartialEq)]
#[non_exhaustive]
pub struct Item {
    pub title: Option<String>,
    /// The machine version (`sparkle:version`, `CFBundleVersion` on macOS),
    /// compared to decide what's newer.
    pub version: String,
    /// The version shown to people (`sparkle:shortVersionString`).
    pub short_version: Option<String>,
    /// `pubDate`, as written.
    pub pub_date: Option<String>,
    pub description: Option<Description>,
    pub release_notes: Option<ReleaseNotesLink>,
    pub full_release_notes: Option<String>,
    /// `<link>`: a page about the release. With no enclosure, the update is
    /// web-only: the person downloads it from this page.
    pub info_url: Option<String>,
    pub minimum_system_version: Option<String>,
    pub maximum_system_version: Option<String>,
    pub minimum_autoupdate_version: Option<String>,
    pub ignore_skipped_upgrades_below_version: Option<String>,
    pub minimum_update_version: Option<String>,
    /// Lowercased, from a comma- or space-separated list, such as `arm64`.
    pub hardware_requirements: Vec<String>,
    pub critical_update: Option<CriticalUpdate>,
    pub informational_update: Option<InformationalUpdate>,
    pub channel: Option<String>,
    /// Seconds between rollout groups.
    pub phased_rollout_interval: Option<u64>,
    /// Every enclosure, in feed order (Sparkle uses one; WinSparkle allows
    /// one per platform).
    pub enclosures: Vec<Enclosure>,
    pub deltas: Vec<Enclosure>,
    /// Every other child element's text, by name (`sparkle:` prefixed for
    /// Sparkle's namespace), for apps with their own extensions.
    pub extra: BTreeMap<String, String>,
}

impl Item {
    /// The version to show: `shortVersionString`, else `version`.
    pub fn display_version(&self) -> &str {
        self.short_version.as_deref().unwrap_or(&self.version)
    }

    /// The release date, if `pubDate` parses.
    pub fn date(&self) -> Option<std::time::SystemTime> {
        parse_rfc822(self.pub_date.as_deref()?)
    }
}

/// `<description>`, with its `sparkle:format`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Description {
    pub content: String,
    pub format: DescriptionFormat,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DescriptionFormat {
    Html,
    Markdown,
    PlainText,
}

/// `<sparkle:releaseNotesLink>`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseNotesLink {
    pub url: String,
    /// Sparkle 2.9 can sign release notes too.
    pub ed_signature: Option<String>,
    pub length: Option<u64>,
}

/// `<sparkle:criticalUpdate>`: critical for everyone, or only for copies
/// older than `version`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CriticalUpdate {
    pub version: Option<String>,
}

/// `<sparkle:informationalUpdate>`: the item only tells people about the
/// release (they get it from its `<link>`), for every copy or only for the
/// versions listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct InformationalUpdate {
    /// Exact versions it's informational for.
    pub versions: Vec<String>,
    /// Informational for versions below these.
    pub below_versions: Vec<String>,
}

impl InformationalUpdate {
    pub fn applies_to(&self, host_version: &str) -> bool {
        (self.versions.is_empty() && self.below_versions.is_empty())
            || self.versions.iter().any(|v| v == host_version)
            || self.below_versions.iter().any(|v| crate::version::is_newer(v, host_version))
    }
}

/// An `<enclosure>`: one downloadable file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Enclosure {
    /// Resolved against the feed URL when relative.
    pub url: String,
    /// 0 when unknown.
    pub length: u64,
    pub mime_type: Option<String>,
    pub ed_signature: Option<String>,
    pub dsa_signature: Option<String>,
    pub os: Option<String>,
    pub installer_arguments: Option<String>,
    pub installation_type: Option<String>,
    /// Only in `<sparkle:deltas>`.
    pub delta_from: Option<String>,
    /// The legacy place for the version, on the enclosure.
    pub version: Option<String>,
    pub short_version: Option<String>,
}

/// Options for [`Appcast::parse_with`].
#[derive(Clone, Debug, Default)]
pub struct ParseOptions {
    /// The feed's URL, to resolve relative links.
    pub base_url: Option<Url>,
    /// Preferred languages (`en`, `de-AT`…), best first, for elements given
    /// once per `xml:lang`. Defaults to the system's.
    pub languages: Vec<String>,
}

impl Appcast {
    /// Parses an appcast. A trailing signature block is ignored; see
    /// [`crate::signature::split_signed_feed`] to verify it.
    pub fn parse(xml: &[u8]) -> Result<Appcast> {
        Self::parse_with(xml, &ParseOptions::default())
    }

    pub fn parse_with(xml: &[u8], options: &ParseOptions) -> Result<Appcast> {
        if xml.len() > MAX_FEED_BYTES {
            return Err(Error::Feed(format!("the appcast is larger than {MAX_FEED_BYTES} bytes")));
        }
        let root = parse_tree(xml)?;
        let languages =
            if options.languages.is_empty() { crate::locale::preferred_languages() } else { options.languages.clone() };
        let ctx = Ctx { base: options.base_url.as_ref(), languages: &languages };

        if root.name != "rss" {
            return Err(Error::Feed(format!("expected <rss>, found <{}>", root.name)));
        }
        let channel = root.child("channel").ok_or_else(|| Error::Feed("no <channel>".into()))?;

        let mut appcast = Appcast {
            title: channel.child("title").map(Node::text_trimmed),
            link: channel.child("link").map(Node::text_trimmed),
            description: channel.child("description").map(Node::text_trimmed),
            language: channel.child("language").map(Node::text_trimmed),
            bundle_identifiers: channel
                .children_named("sparkle:bundleIdentifier")
                .map(Node::text_trimmed)
                .filter(|s| !s.is_empty())
                .collect(),
            items: Vec::new(),
        };
        for item in channel.children_named("item") {
            if let Some(item) = parse_item(item, &ctx)? {
                appcast.items.push(item);
            }
        }
        Ok(appcast)
    }
}

struct Ctx<'a> {
    base: Option<&'a Url>,
    languages: &'a [String],
}

impl Ctx<'_> {
    fn resolve(&self, raw: &str) -> String {
        // Sparkle forgives spaces in URLs; so do we.
        let raw = raw.trim().replace(' ', "%20");
        match self.base {
            Some(base) => base.join(&raw).map(String::from).unwrap_or(raw),
            None => raw,
        }
    }

    /// Of several same-named elements, the one in the best language.
    fn best<'n>(&self, nodes: &[&'n Node]) -> Option<&'n Node> {
        match nodes {
            [] => None,
            [only] => Some(only),
            _ => {
                let langs: Vec<String> =
                    nodes.iter().map(|n| n.attr("xml:lang").unwrap_or("en").to_ascii_lowercase()).collect();
                let index = crate::locale::best_match(self.languages, &langs).unwrap_or(0);
                Some(nodes[index])
            }
        }
    }
}

fn parse_item(node: &Node, ctx: &Ctx) -> Result<Option<Item>> {
    // Group children by name, as Sparkle does, to pick localized ones.
    let mut groups: BTreeMap<&str, Vec<&Node>> = BTreeMap::new();
    for child in &node.children {
        groups.entry(child.name.as_str()).or_default().push(child);
    }
    let one = |name: &str| groups.get(name).and_then(|nodes| ctx.best(nodes));
    let text = |name: &str| one(name).map(Node::text_trimmed).filter(|s| !s.is_empty());

    let enclosures: Vec<Enclosure> =
        groups.get("enclosure").into_iter().flatten().map(|n| parse_enclosure(n, ctx)).collect();
    let first_enclosure = enclosures.first();

    // Version: enclosure attribute, then element, then the
    // "App_1.2.zip" file name convention Sparkle still honors.
    let version = first_enclosure.and_then(|e| e.version.clone()).or_else(|| text("sparkle:version")).or_else(|| {
        let url = first_enclosure?.url.split(['?', '#']).next()?;
        let file = url.rsplit('/').next()?;
        let (_, tail) = file.rsplit_once('_')?;
        let stem = tail.rsplit_once('.').map_or(tail, |(stem, _)| stem);
        (!stem.is_empty()).then(|| stem.to_string())
    });
    let short_version =
        first_enclosure.and_then(|e| e.short_version.clone()).or_else(|| text("sparkle:shortVersionString"));

    let title = one("title").map(Node::text_trimmed);
    let info_url = text("link").map(|l| ctx.resolve(&l)).filter(|u| is_http(u));

    let Some(version) = version else {
        return Err(Error::Feed(format!(
            "item {:?} has no sparkle:version, and none could be read from its enclosure's file name",
            title.as_deref().unwrap_or("(untitled)")
        )));
    };
    if enclosures.is_empty() && info_url.is_none() {
        return Err(Error::Feed(format!("item {version} has neither an enclosure nor a link")));
    }

    let description = one("description").map(|n| Description {
        content: n.text(),
        format: match n.attr("sparkle:format").map(str::to_ascii_lowercase).as_deref() {
            Some("markdown") => DescriptionFormat::Markdown,
            Some("plain-text") => DescriptionFormat::PlainText,
            _ => DescriptionFormat::Html,
        },
    });

    let release_notes = one("sparkle:releaseNotesLink")
        .map(|n| ReleaseNotesLink {
            url: ctx.resolve(&n.text_trimmed()),
            ed_signature: n.attr("sparkle:edSignature").map(str::to_string),
            length: n.attr("sparkle:length").and_then(|l| l.trim().parse().ok()),
        })
        .filter(|l| is_http(&l.url))
        .or_else(|| {
            // A description that's only a URL is a release notes link.
            let d = description.as_ref()?.content.trim();
            (d.starts_with("http://") || d.starts_with("https://")).then(|| ReleaseNotesLink {
                url: d.to_string(),
                ed_signature: None,
                length: None,
            })
        });

    let critical_update = one("sparkle:criticalUpdate")
        .map(|n| CriticalUpdate { version: n.attr("sparkle:version").map(str::to_string) })
        .or_else(|| {
            one("sparkle:tags")?
                .children
                .iter()
                .any(|c| c.name == "sparkle:criticalUpdate")
                .then(CriticalUpdate::default)
        });

    let informational_update = one("sparkle:informationalUpdate").map(|n| InformationalUpdate {
        versions: n.children_named("sparkle:version").map(Node::text_trimmed).collect(),
        below_versions: n.children_named("sparkle:belowVersion").map(Node::text_trimmed).collect(),
    });

    let channel =
        text("sparkle:channel").filter(|c| c.chars().all(|ch| ch.is_ascii_alphanumeric() || "_.-".contains(ch)));

    let hardware_requirements = text("sparkle:hardwareRequirements")
        .map(|s| s.split([',', ' ', '\t', '\n']).filter(|p| !p.is_empty()).map(str::to_ascii_lowercase).collect())
        .unwrap_or_default();

    let deltas = one("sparkle:deltas")
        .map(|n| n.children_named("enclosure").map(|e| parse_enclosure(e, ctx)).collect())
        .unwrap_or_default();

    const KNOWN: &[&str] = &[
        "title",
        "link",
        "description",
        "pubDate",
        "enclosure",
        "sparkle:version",
        "sparkle:shortVersionString",
        "sparkle:releaseNotesLink",
        "sparkle:fullReleaseNotesLink",
        "sparkle:minimumSystemVersion",
        "sparkle:maximumSystemVersion",
        "sparkle:minimumAutoupdateVersion",
        "sparkle:ignoreSkippedUpgradesBelowVersion",
        "sparkle:minimumUpdateVersion",
        "sparkle:hardwareRequirements",
        "sparkle:criticalUpdate",
        "sparkle:tags",
        "sparkle:informationalUpdate",
        "sparkle:channel",
        "sparkle:phasedRolloutInterval",
        "sparkle:deltas",
    ];
    let extra = groups
        .iter()
        .filter(|(name, _)| !KNOWN.contains(name))
        .filter_map(|(name, nodes)| Some((name.to_string(), ctx.best(nodes)?.text_trimmed())))
        .collect();

    Ok(Some(Item {
        title,
        version,
        short_version,
        pub_date: text("pubDate"),
        description,
        release_notes,
        full_release_notes: text("sparkle:fullReleaseNotesLink").map(|l| ctx.resolve(&l)).filter(|u| is_http(u)),
        info_url,
        minimum_system_version: text("sparkle:minimumSystemVersion"),
        maximum_system_version: text("sparkle:maximumSystemVersion"),
        minimum_autoupdate_version: text("sparkle:minimumAutoupdateVersion"),
        ignore_skipped_upgrades_below_version: text("sparkle:ignoreSkippedUpgradesBelowVersion"),
        minimum_update_version: text("sparkle:minimumUpdateVersion"),
        hardware_requirements,
        critical_update,
        informational_update,
        channel,
        phased_rollout_interval: text("sparkle:phasedRolloutInterval").and_then(|s| s.parse().ok()),
        enclosures,
        deltas,
        extra,
    }))
}

fn parse_enclosure(node: &Node, ctx: &Ctx) -> Enclosure {
    let attr = |name: &str| node.attr(name).map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    Enclosure {
        url: attr("url").map(|u| ctx.resolve(&u)).unwrap_or_default(),
        length: attr("length").or_else(|| attr("sparkle:length")).and_then(|l| l.parse().ok()).unwrap_or(0),
        mime_type: attr("type"),
        ed_signature: attr("sparkle:edSignature"),
        dsa_signature: attr("sparkle:dsaSignature"),
        os: attr("sparkle:os"),
        installer_arguments: node
            .attr("sparkle:installerArguments")
            .map(str::to_string)
            .filter(|s| !s.trim().is_empty()),
        installation_type: attr("sparkle:installationType"),
        delta_from: attr("sparkle:deltaFrom"),
        version: attr("sparkle:version"),
        short_version: attr("sparkle:shortVersionString"),
    }
}

pub(crate) fn is_http(url: &str) -> bool {
    let lower = url.trim_start().to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://")
}

/// Parses an RFC 822 date as RSS uses it: `Sat, 26 Jul 2014 15:20:11 +0000`.
pub fn parse_rfc822(s: &str) -> Option<std::time::SystemTime> {
    let s = s.trim();
    let s = s.split_once(',').map_or(s, |(_, rest)| rest).trim();
    let mut parts = s.split_whitespace();
    let day: u32 = parts.next()?.parse().ok()?;
    let month = match parts.next()?.get(..3)?.to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let mut year: i64 = parts.next()?.parse().ok()?;
    if year < 100 {
        year += if year < 50 { 2000 } else { 1900 };
    }
    let mut hms = parts.next()?.split(':');
    let hour: i64 = hms.next()?.parse().ok()?;
    let minute: i64 = hms.next()?.parse().ok()?;
    let second: i64 = hms.next().map_or(Some(0), |s| s.parse().ok())?;
    let offset_minutes: i64 = match parts.next() {
        None => 0,
        Some(zone) => match zone.to_ascii_uppercase().as_str() {
            "GMT" | "UT" | "UTC" | "Z" => 0,
            "EST" => -300,
            "EDT" => -240,
            "CST" => -360,
            "CDT" => -300,
            "MST" => -420,
            "MDT" => -360,
            "PST" => -480,
            "PDT" => -420,
            z if (z.starts_with('+') || z.starts_with('-')) && z.len() == 5 => {
                let sign = if z.starts_with('-') { -1 } else { 1 };
                let hh: i64 = z[1..3].parse().ok()?;
                let mm: i64 = z[3..5].parse().ok()?;
                sign * (hh * 60 + mm)
            }
            _ => 0,
        },
    };
    let days = days_from_civil(year, month, day);
    let secs = days * 86_400 + hour * 3600 + minute * 60 + second - offset_minutes * 60;
    let secs = u64::try_from(secs).ok()?;
    Some(std::time::UNIX_EPOCH + std::time::Duration::from_secs(secs))
}

/// Days since 1970-01-01 (Howard Hinnant's algorithm).
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

// ---------------------------------------------------------------------------
// A small element tree. Names in Sparkle's namespace become "sparkle:<local>"
// whatever prefix the feed uses; other names stay as written, which is what
// Sparkle does too.

#[derive(Debug, Default)]
struct Node {
    name: String,
    attrs: Vec<(String, String)>,
    children: Vec<Node>,
    text: String,
}

impl Node {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str())
    }

    fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    fn children_named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> + 'a {
        self.children.iter().filter(move |c| c.name == name)
    }

    fn text(&self) -> String {
        self.text.clone()
    }

    fn text_trimmed(&self) -> String {
        self.text.trim().to_string()
    }
}

fn qualified(resolve: ResolveResult<'_>, local: &[u8], raw: &[u8]) -> String {
    match resolve {
        ResolveResult::Bound(Namespace(ns)) if ns == SPARKLE_NS.as_bytes() => {
            format!("sparkle:{}", String::from_utf8_lossy(local))
        }
        _ => String::from_utf8_lossy(raw).into_owned(),
    }
}

fn start_node(reader: &NsReader<&[u8]>, e: &BytesStart<'_>) -> Result<Node> {
    let (resolve, local) = reader.resolver().resolve_element(e.name());
    let mut node = Node { name: qualified(resolve, local.as_ref(), e.name().as_ref()), ..Node::default() };
    for attr in e.attributes() {
        let attr = attr.map_err(|err| Error::Feed(err.to_string()))?;
        let key = attr.key;
        if key.as_ref().starts_with(b"xmlns") {
            continue;
        }
        let (resolve, local) = reader.resolver().resolve_attribute(key);
        let name = qualified(resolve, local.as_ref(), key.as_ref());
        let value = attr.unescape_value().map_err(|err| Error::Feed(err.to_string()))?.into_owned();
        node.attrs.push((name, value));
    }
    Ok(node)
}

fn parse_tree(xml: &[u8]) -> Result<Node> {
    let mut reader = NsReader::from_reader(xml);
    reader.config_mut().expand_empty_elements = false;
    let mut stack: Vec<Node> = Vec::new();
    let mut root: Option<Node> = None;
    let err = |e: quick_xml::Error, pos: u64| Error::Feed(format!("XML error at byte {pos}: {e}"));

    loop {
        let event = reader.read_event().map_err(|e| err(e, reader.buffer_position()))?;
        match event {
            Event::Start(e) => {
                let node = start_node(&reader, &e)?;
                if stack.len() > 64 {
                    return Err(Error::Feed("the appcast nests too deeply".into()));
                }
                stack.push(node);
            }
            Event::Empty(e) => {
                let node = start_node(&reader, &e)?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => root = Some(node),
                }
            }
            Event::End(_) => {
                let node = stack.pop().ok_or_else(|| Error::Feed("unbalanced end tag".into()))?;
                match stack.last_mut() {
                    Some(parent) => parent.children.push(node),
                    None => root = Some(node),
                }
            }
            Event::Text(t) => {
                if let Some(node) = stack.last_mut() {
                    let s = t.xml10_content().map_err(|e| Error::Feed(e.to_string()))?;
                    node.text.push_str(&s);
                }
            }
            Event::CData(t) => {
                if let Some(node) = stack.last_mut() {
                    node.text.push_str(&String::from_utf8_lossy(&t));
                }
            }
            Event::GeneralRef(r) => {
                if let Some(node) = stack.last_mut() {
                    if let Some(c) = r.resolve_char_ref().map_err(|e| err(e, reader.buffer_position()))? {
                        node.text.push(c);
                    } else {
                        let name = r.decode().map_err(|e| Error::Feed(e.to_string()))?;
                        match quick_xml::escape::resolve_predefined_entity(&name) {
                            Some(s) => node.text.push_str(s),
                            // Unknown entities (no DTD is ever loaded) stay as written.
                            None => {
                                node.text.push('&');
                                node.text.push_str(&name);
                                node.text.push(';');
                            }
                        }
                    }
                }
            }
            Event::Eof => break,
            // Declarations, comments, processing instructions and DTDs
            // are skipped; external entities are never loaded.
            _ => {}
        }
    }
    if !stack.is_empty() {
        return Err(Error::Feed("the appcast ends before its elements close".into()));
    }
    root.ok_or_else(|| Error::Feed("the appcast is empty".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc822_dates() {
        let t = parse_rfc822("Sat, 26 Jul 2014 15:20:11 +0000").unwrap();
        assert_eq!(t.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(), 1_406_388_011);
        let t2 = parse_rfc822("Sat, 26 Jul 2014 17:20:11 +0200").unwrap();
        assert_eq!(t, t2);
        assert!(parse_rfc822("26 Jul 2014 15:20 GMT").is_some());
        assert!(parse_rfc822("not a date").is_none());
    }

    #[test]
    fn prefixes_dont_matter() {
        let xml = br#"<rss xmlns:sp="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
            <sp:version>2</sp:version><enclosure url="https://x/a.zip" sp:edSignature="sig"/></item></channel></rss>"#;
        let feed = Appcast::parse(xml).unwrap();
        assert_eq!(feed.items[0].version, "2");
        assert_eq!(feed.items[0].enclosures[0].ed_signature.as_deref(), Some("sig"));
    }

    #[test]
    fn entities_and_cdata() {
        let xml = br#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
            <title>A &amp; B &#x2014; C</title><sparkle:version>1</sparkle:version>
            <description><![CDATA[<p>x</p>]]></description>
            <enclosure url="https://x/a.zip?a=1&amp;b=2"/></item></channel></rss>"#;
        let item = &Appcast::parse(xml).unwrap().items[0];
        assert_eq!(item.title.as_deref(), Some("A & B \u{2014} C"));
        assert_eq!(item.description.as_ref().unwrap().content, "<p>x</p>");
        assert_eq!(item.enclosures[0].url, "https://x/a.zip?a=1&b=2");
    }

    #[test]
    fn version_from_file_name() {
        let xml = br#"<rss><channel><item><enclosure url="https://x/MyApp_1.4.2.zip"/></item></channel></rss>"#;
        assert_eq!(Appcast::parse(xml).unwrap().items[0].version, "1.4.2");
        let xml = br#"<rss><channel><item><enclosure url="https://x/MyApp_142.zip"/></item></channel></rss>"#;
        assert_eq!(Appcast::parse(xml).unwrap().items[0].version, "142");
    }

    #[test]
    fn relative_urls() {
        let xml = br#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
            <sparkle:version>1</sparkle:version><sparkle:releaseNotesLink>notes/1.html</sparkle:releaseNotesLink>
            <enclosure url="../files/App 1.zip"/></item></channel></rss>"#;
        let opts = ParseOptions {
            base_url: Some(Url::parse("https://example.com/app/feed/appcast.xml").unwrap()),
            languages: vec!["en".into()],
        };
        let item = &Appcast::parse_with(xml, &opts).unwrap().items[0];
        assert_eq!(item.enclosures[0].url, "https://example.com/app/files/App%201.zip");
        assert_eq!(item.release_notes.as_ref().unwrap().url, "https://example.com/app/feed/notes/1.html");
    }

    #[test]
    fn localized_release_notes() {
        let xml = br#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
            <sparkle:version>1</sparkle:version>
            <sparkle:releaseNotesLink>https://x/en.html</sparkle:releaseNotesLink>
            <sparkle:releaseNotesLink xml:lang="de">https://x/de.html</sparkle:releaseNotesLink>
            <enclosure url="https://x/a.zip"/></item></channel></rss>"#;
        let de = ParseOptions { languages: vec!["de-AT".into(), "en".into()], ..Default::default() };
        assert_eq!(
            Appcast::parse_with(xml, &de).unwrap().items[0].release_notes.as_ref().unwrap().url,
            "https://x/de.html"
        );
        let fr = ParseOptions { languages: vec!["fr".into()], ..Default::default() };
        assert_eq!(
            Appcast::parse_with(xml, &fr).unwrap().items[0].release_notes.as_ref().unwrap().url,
            "https://x/en.html"
        );
    }

    #[test]
    fn rejects_garbage() {
        assert!(Appcast::parse(b"").is_err());
        assert!(Appcast::parse(b"<html></html>").is_err());
        assert!(Appcast::parse(b"<rss><channel><item>").is_err());
        assert!(Appcast::parse(br#"<rss><channel><item><title>x</title></item></channel></rss>"#).is_err());
    }

    #[test]
    fn web_only_update() {
        let xml = br#"<rss xmlns:sparkle="http://www.andymatuschak.org/xml-namespaces/sparkle"><channel><item>
            <sparkle:version>9</sparkle:version><link>https://example.com/download</link></item></channel></rss>"#;
        let item = &Appcast::parse(xml).unwrap().items[0];
        assert!(item.enclosures.is_empty());
        assert_eq!(item.info_url.as_deref(), Some("https://example.com/download"));
    }
}
