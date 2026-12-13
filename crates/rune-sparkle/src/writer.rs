//! Writing appcasts, for tools that publish them. Everything the parser
//! reads is written back, so a feed survives a read and write.

use std::fmt::Write as _;

use crate::appcast::{Appcast, DescriptionFormat, Enclosure, Item, SPARKLE_NS};

impl Appcast {
    /// Serializes the appcast as RSS 2.0 with Sparkle's namespace.
    pub fn to_xml(&self) -> String {
        let mut out = String::new();
        out.push_str("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n");
        let _ = writeln!(out, "<rss version=\"2.0\" xmlns:sparkle=\"{SPARKLE_NS}\">");
        out.push_str("  <channel>\n");
        element(&mut out, 4, "title", self.title.as_deref());
        element(&mut out, 4, "link", self.link.as_deref());
        element(&mut out, 4, "description", self.description.as_deref());
        element(&mut out, 4, "language", self.language.as_deref());
        for id in &self.bundle_identifiers {
            element(&mut out, 4, "sparkle:bundleIdentifier", Some(id));
        }
        for item in &self.items {
            write_item(&mut out, item);
        }
        out.push_str("  </channel>\n</rss>\n");
        out
    }
}

fn write_item(out: &mut String, item: &Item) {
    out.push_str("    <item>\n");
    let i = 6;
    element(out, i, "title", item.title.as_deref());
    element(out, i, "pubDate", item.pub_date.as_deref());
    element(out, i, "sparkle:version", Some(&item.version));
    element(out, i, "sparkle:shortVersionString", item.short_version.as_deref());
    element(out, i, "link", item.info_url.as_deref());
    element(out, i, "sparkle:channel", item.channel.as_deref());
    element(out, i, "sparkle:minimumSystemVersion", item.minimum_system_version.as_deref());
    element(out, i, "sparkle:maximumSystemVersion", item.maximum_system_version.as_deref());
    element(out, i, "sparkle:minimumAutoupdateVersion", item.minimum_autoupdate_version.as_deref());
    element(out, i, "sparkle:ignoreSkippedUpgradesBelowVersion", item.ignore_skipped_upgrades_below_version.as_deref());
    element(out, i, "sparkle:minimumUpdateVersion", item.minimum_update_version.as_deref());
    if !item.hardware_requirements.is_empty() {
        element(out, i, "sparkle:hardwareRequirements", Some(&item.hardware_requirements.join(",")));
    }
    if let Some(interval) = item.phased_rollout_interval {
        element(out, i, "sparkle:phasedRolloutInterval", Some(&interval.to_string()));
    }
    if let Some(critical) = &item.critical_update {
        indent(out, i);
        match &critical.version {
            Some(v) => {
                let _ = writeln!(out, "<sparkle:criticalUpdate sparkle:version=\"{}\"/>", escape(v));
            }
            None => out.push_str("<sparkle:criticalUpdate/>\n"),
        }
    }
    if let Some(info) = &item.informational_update {
        indent(out, i);
        if info.versions.is_empty() && info.below_versions.is_empty() {
            out.push_str("<sparkle:informationalUpdate/>\n");
        } else {
            out.push_str("<sparkle:informationalUpdate>\n");
            for v in &info.versions {
                element(out, i + 2, "sparkle:version", Some(v));
            }
            for v in &info.below_versions {
                element(out, i + 2, "sparkle:belowVersion", Some(v));
            }
            indent(out, i);
            out.push_str("</sparkle:informationalUpdate>\n");
        }
    }
    if let Some(notes) = &item.release_notes {
        indent(out, i);
        out.push_str("<sparkle:releaseNotesLink");
        attr(out, "sparkle:edSignature", notes.ed_signature.as_deref());
        attr(out, "sparkle:length", notes.length.map(|l| l.to_string()).as_deref());
        let _ = writeln!(out, ">{}</sparkle:releaseNotesLink>", escape(&notes.url));
    }
    element(out, i, "sparkle:fullReleaseNotesLink", item.full_release_notes.as_deref());
    if let Some(d) = &item.description {
        indent(out, i);
        out.push_str("<description");
        match d.format {
            DescriptionFormat::Html => {}
            DescriptionFormat::Markdown => out.push_str(" sparkle:format=\"markdown\""),
            DescriptionFormat::PlainText => out.push_str(" sparkle:format=\"plain-text\""),
        }
        let _ = writeln!(out, "><![CDATA[{}]]></description>", d.content.replace("]]>", "]]]]><![CDATA[>"));
    }
    for (name, value) in &item.extra {
        element(out, i, name, Some(value));
    }
    for e in &item.enclosures {
        write_enclosure(out, i, e);
    }
    if !item.deltas.is_empty() {
        indent(out, i);
        out.push_str("<sparkle:deltas>\n");
        for e in &item.deltas {
            write_enclosure(out, i + 2, e);
        }
        indent(out, i);
        out.push_str("</sparkle:deltas>\n");
    }
    out.push_str("    </item>\n");
}

fn write_enclosure(out: &mut String, i: usize, e: &Enclosure) {
    indent(out, i);
    out.push_str("<enclosure");
    attr(out, "url", Some(&e.url));
    attr(out, "length", Some(&e.length.to_string()));
    attr(out, "type", Some(e.mime_type.as_deref().unwrap_or("application/octet-stream")));
    attr(out, "sparkle:os", e.os.as_deref());
    attr(out, "sparkle:installerArguments", e.installer_arguments.as_deref());
    attr(out, "sparkle:installationType", e.installation_type.as_deref());
    attr(out, "sparkle:deltaFrom", e.delta_from.as_deref());
    attr(out, "sparkle:edSignature", e.ed_signature.as_deref());
    attr(out, "sparkle:dsaSignature", e.dsa_signature.as_deref());
    out.push_str("/>\n");
}

fn indent(out: &mut String, n: usize) {
    out.extend(std::iter::repeat_n(' ', n));
}

fn element(out: &mut String, i: usize, name: &str, value: Option<&str>) {
    if let Some(v) = value {
        indent(out, i);
        let _ = writeln!(out, "<{name}>{}</{name}>", escape(v));
    }
}

fn attr(out: &mut String, name: &str, value: Option<&str>) {
    if let Some(v) = value {
        let _ = write!(out, " {name}=\"{}\"", escape(v));
    }
}

fn escape(s: &str) -> String {
    quick_xml::escape::escape(s).into_owned()
}

#[cfg(test)]
mod tests {
    use crate::appcast::{Appcast, ParseOptions};

    #[test]
    fn round_trips_every_fixture() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures");
        let mut files = vec![];
        for sub in ["", "sparkle", "real", "winsparkle"] {
            for entry in std::fs::read_dir(format!("{dir}/{sub}")).unwrap().flatten() {
                if entry.path().extension().is_some_and(|e| e == "xml") {
                    files.push(entry.path());
                }
            }
        }
        assert!(files.len() > 10);
        let opts = ParseOptions {
            languages: vec!["en".into()],
            base_url: Some("https://example.com/feed/appcast.xml".parse().unwrap()),
        };
        for path in files {
            let feed = Appcast::parse_with(&std::fs::read(&path).unwrap(), &opts).unwrap();
            let again = Appcast::parse_with(feed.to_xml().as_bytes(), &opts)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            // Localized variants collapse to the chosen one; versions taken
            // from enclosure attributes are written as elements.
            let normalize = |mut f: Appcast| {
                for item in &mut f.items {
                    for e in item.enclosures.iter_mut().chain(item.deltas.iter_mut()) {
                        e.version = None;
                        e.short_version = None;
                        e.mime_type.get_or_insert_with(|| "application/octet-stream".into());
                    }
                }
                f
            };
            assert_eq!(normalize(again), normalize(feed), "{}", path.display());
        }
    }
}
