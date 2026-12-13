//! Picking the best of several `xml:lang` variants.

/// The user's preferred languages, best first, as BCP 47 tags (`en-US`).
pub fn preferred_languages() -> Vec<String> {
    let mut langs = Vec::new();
    // GNU LANGUAGE is a colon-separated priority list; the others hold one.
    if let Ok(list) = std::env::var("LANGUAGE") {
        langs.extend(list.split(':').filter_map(normalize));
    }
    for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Some(tag) = std::env::var(var).ok().as_deref().and_then(normalize) {
            langs.push(tag);
        }
    }
    langs.extend(system_languages());
    if langs.is_empty() {
        langs.push("en".into());
    }
    let mut seen = std::collections::HashSet::new();
    langs.retain(|l| seen.insert(l.clone()));
    langs
}

/// `en_US.UTF-8` → `en-us`; `C` and `POSIX` → none.
fn normalize(raw: &str) -> Option<String> {
    let base = raw.split(['.', '@']).next()?.trim();
    if base.is_empty() || base == "C" || base == "POSIX" {
        return None;
    }
    Some(base.replace('_', "-").to_ascii_lowercase())
}

#[cfg(windows)]
fn system_languages() -> Vec<String> {
    use windows_sys::Win32::Globalization::GetUserDefaultLocaleName;
    let mut buf = [0u16; 85];
    // SAFETY: buf is LOCALE_NAME_MAX_LENGTH wide characters.
    let len = unsafe { GetUserDefaultLocaleName(buf.as_mut_ptr(), buf.len() as i32) };
    if len <= 1 {
        return Vec::new();
    }
    normalize(&String::from_utf16_lossy(&buf[..len as usize - 1])).into_iter().collect()
}

#[cfg(target_os = "macos")]
fn system_languages() -> Vec<String> {
    // AppleLanguages, without linking CoreFoundation: `defaults` prints a
    // plist array such as ( "en-US", "de-DE" ).
    let Ok(out) = std::process::Command::new("/usr/bin/defaults").args(["read", "-g", "AppleLanguages"]).output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .split([',', '(', ')', '\n'])
        .map(|s| s.trim().trim_matches('"'))
        .filter_map(normalize)
        .collect()
}

#[cfg(not(any(windows, target_os = "macos")))]
fn system_languages() -> Vec<String> {
    Vec::new()
}

/// The index of the best `available` language for `preferred`: an exact
/// tag first, then the same primary language (`de-AT` takes `de`), then
/// English.
pub fn best_match(preferred: &[String], available: &[String]) -> Option<usize> {
    let available: Vec<String> = available.iter().map(|a| a.replace('_', "-").to_ascii_lowercase()).collect();
    let primary = |tag: &str| tag.split('-').next().unwrap_or(tag).to_string();
    for want in preferred {
        let want = want.replace('_', "-").to_ascii_lowercase();
        if let Some(i) = available.iter().position(|a| *a == want) {
            return Some(i);
        }
        if let Some(i) = available.iter().position(|a| primary(a) == primary(&want)) {
            return Some(i);
        }
    }
    available.iter().position(|a| primary(a) == "en")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn matching() {
        assert_eq!(best_match(&s(&["de-AT"]), &s(&["en", "de"])), Some(1));
        assert_eq!(best_match(&s(&["pt-BR"]), &s(&["pt-PT", "pt-BR"])), Some(1));
        assert_eq!(best_match(&s(&["fr"]), &s(&["de", "en"])), Some(1));
        assert_eq!(best_match(&s(&["fr"]), &s(&["de", "ja"])), None);
        assert_eq!(best_match(&s(&["zh_Hant"]), &s(&["zh-hant"])), Some(0));
    }

    #[test]
    fn normalizes_posix_locales() {
        assert_eq!(normalize("en_US.UTF-8").as_deref(), Some("en-us"));
        assert_eq!(normalize("C"), None);
        assert_eq!(normalize("sr_RS@latin").as_deref(), Some("sr-rs"));
    }
}
