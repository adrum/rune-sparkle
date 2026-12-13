//! Version comparison, the same as Sparkle's `SUStandardVersionComparator`.
//!
//! A version string is split into runs of digits, runs of other characters
//! and separators (`.`, punctuation, whitespace). Numbers compare as numbers,
//! strings compare as text, and a number beats a string at the same position,
//! so `1.0` > `1.0b2` > `1.0b1` > `1.0a3`. Everything from the first `-`
//! after the start is ignored (`1.2-beta` equals `1.2`). Missing trailing
//! numeric parts count as zero (`1.0` equals `1.0.0`).
//!
//! WinSparkle's comparator gives the same answer for every version a feed
//! normally holds; Sparkle's is used for both so one feed means one ordering.

use std::cmp::Ordering;

/// Compares two versions the way Sparkle does.
///
/// ```
/// use std::cmp::Ordering;
/// use rune_sparkle::version::compare;
///
/// assert_eq!(compare("1.10", "1.9"), Ordering::Greater);
/// assert_eq!(compare("1.0", "1.0.0"), Ordering::Equal);
/// assert_eq!(compare("1.0b1", "1.0"), Ordering::Less);
/// ```
pub fn compare(a: &str, b: &str) -> Ordering {
    let mut parts_a = split(a);
    let mut parts_b = split(b);
    balance(&mut parts_a, &mut parts_b);

    let n = parts_a.len().min(parts_b.len());
    for i in 0..n {
        let (pa, pb) = (&parts_a[i], &parts_b[i]);
        let (ta, tb) = (kind_of(pa), kind_of(pb));
        if same_class(ta, tb) {
            match ta {
                Kind::Number => match number(pa).cmp(&number(pb)) {
                    Ordering::Equal => {}
                    other => return other,
                },
                Kind::String => match pa.cmp(pb) {
                    Ordering::Equal => {}
                    other => return other,
                },
                _ => {}
            }
        } else if ta != Kind::String && tb == Kind::String {
            return Ordering::Greater;
        } else if ta == Kind::String && tb != Kind::String {
            return Ordering::Less;
        } else {
            // A number against a separator: the separator is the odd one out.
            return if ta == Kind::Number { Ordering::Greater } else { Ordering::Less };
        }
    }

    if parts_a.len() != parts_b.len() {
        let (missing, shorter_wins, longer_wins) = if parts_a.len() > parts_b.len() {
            (&parts_a[n], Ordering::Less, Ordering::Greater)
        } else {
            (&parts_b[n], Ordering::Greater, Ordering::Less)
        };
        return if kind_of(missing) == Kind::String { shorter_wins } else { longer_wins };
    }
    Ordering::Equal
}

/// Whether `candidate` is newer than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    compare(candidate, current) == Ordering::Greater
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Number,
    String,
    Period,
    Punctuation,
    Whitespace,
    Dash,
}

fn kind_of_char(c: char) -> Kind {
    if c == '.' {
        Kind::Period
    } else if c == '-' {
        Kind::Dash
    } else if c.is_ascii_digit() {
        Kind::Number
    } else if c.is_whitespace() {
        Kind::Whitespace
    } else if is_punctuation(c) {
        Kind::Punctuation
    } else {
        Kind::String
    }
}

/// Foundation's `punctuationCharacterSet` is Unicode's P* categories. For
/// ASCII that's these; symbols such as `+`, `$` and `~` aren't punctuation.
fn is_punctuation(c: char) -> bool {
    matches!(
        c,
        '!' | '"' | '#' | '%' | '&' | '\'' | '(' | ')' | '*' | ',' | '/' | ':' | ';' | '?' | '@'
            | '[' | '\\' | ']' | '_' | '{' | '}'
            | '\u{00A1}' | '\u{00A7}' | '\u{00AB}' | '\u{00B6}' | '\u{00B7}' | '\u{00BB}' | '\u{00BF}'
            | '\u{2010}'..='\u{2027}'
            | '\u{2030}'..='\u{205E}'
            | '\u{3001}'..='\u{3003}'
    )
}

fn kind_of(part: &str) -> Kind {
    part.chars().next().map_or(Kind::String, kind_of_char)
}

fn is_separator(k: Kind) -> bool {
    matches!(k, Kind::Period | Kind::Punctuation | Kind::Whitespace)
}

fn same_class(a: Kind, b: Kind) -> bool {
    if is_separator(a) { is_separator(b) } else { a == b }
}

fn split(version: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut chars = version.chars();
    let Some(first) = chars.next() else { return parts };
    let mut current = String::from(first);
    let mut old = kind_of_char(first);
    for c in chars {
        let new = kind_of_char(c);
        if new == Kind::Dash {
            break;
        }
        if old != new || is_separator(old) {
            parts.push(std::mem::take(&mut current));
        }
        current.push(c);
        old = new;
    }
    parts.push(current);
    parts
}

fn leading_numeric_parts(parts: &[String]) -> usize {
    parts.iter().take_while(|p| matches!(kind_of(p), Kind::Number | Kind::Period)).count()
}

/// Pads the shorter leading number-and-period run with `.0`s, so `1.1`
/// against `1.0.0` compares as `1.1.0`.
fn balance(a: &mut Vec<String>, b: &mut Vec<String>) {
    let (ca, cb) = (leading_numeric_parts(a), leading_numeric_parts(b));
    let (to, to_count, from, from_count) = match ca.cmp(&cb) {
        Ordering::Greater => (b, cb, &*a, ca),
        Ordering::Less => (a, ca, &*b, cb),
        Ordering::Equal => return,
    };
    for (index, part) in from.iter().enumerate().take(from_count).skip(to_count) {
        let filler = if kind_of(part) == Kind::Period { "." } else { "0" };
        to.insert(index, filler.to_string());
    }
}

/// `-[NSString longLongValue]`: leading digits, saturating.
fn number(part: &str) -> i64 {
    part.bytes()
        .take_while(u8::is_ascii_digit)
        .fold(0i64, |n, d| n.saturating_mul(10).saturating_add(i64::from(d - b'0')))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Ordering::*;

    fn check(a: &str, b: &str, expected: Ordering) {
        assert_eq!(compare(a, b), expected, "{a} vs {b}");
        assert_eq!(compare(b, a), expected.reverse(), "{b} vs {a}");
    }

    // Cases from Sparkle's SUVersionComparisonTest.m.
    #[test]
    fn numbers() {
        check("1.0", "1.1", Less);
        check("1.0", "1.0", Equal);
        check("2.0", "1.1", Greater);
        check("0.1", "0.0.1", Greater);
        check("0.1", "0.1.2", Less);
        check("1.0", "1.0.0", Equal);
        check("10.0", "9.0", Greater);
        check("1.10", "1.9", Greater);
    }

    #[test]
    fn git_suffixes() {
        check("1.5.5-335d3e2", "1.5.6-b252311", Less);
        check("1.5.5-335d3e2", "1.5.5-a655360", Equal);
        check("1.5-335d3e2", "1.5.0-335d3e2", Equal);
    }

    #[test]
    fn prereleases() {
        check("1.5.5", "1.5.6a1", Less);
        check("1.1.0b1", "1.1.0b2", Less);
        check("1.1.1b2", "1.1.2b1", Less);
        check("1.1.1b2", "1.1.2a1", Less);
        check("1.0a1", "1.0b1", Less);
        check("1.0b1", "1.0", Less);
        check("0.9", "1.0a1", Less);
        check("1.0b", "1.0b2", Less);
        check("1.0b10", "1.0b11", Less);
        check("1.0b9", "1.0b10", Less);
        check("1.0rc", "1.0", Less);
        check("1.0b", "1.0", Less);
        check("1.0pre1", "1.0", Less);
        check("1.0pre1", "1.0.0pre1", Equal);
    }

    #[test]
    fn versions_with_builds() {
        check("1.0 (1234)", "1.0 (1235)", Less);
        check("1.0b1 (1234)", "1.0 (1234)", Less);
        check("1.0b5 (1234)", "1.0b5 (1235)", Less);
        check("1.0b5 (1234)", "1.0.1b5 (1234)", Less);
        check("1.0.1b5 (1234)", "1.0.1b6 (1234)", Less);
        check("2.0.0.2429", "2.0.0.2430", Less);
        check("1.1.1.1818", "2.0.0.2430", Less);
        check("3.3 (5847)", "3.3.1b1 (5902)", Less);
        check("3.3 (5847)", "3.3.0 (5847)", Equal);
        check("1.1.1.1818", "1.1.1.1818.0", Equal);
        check("3.3b1 (5902)", "3.3.0b1 (5902)", Equal);
    }

    #[test]
    fn dates_and_builds() {
        check("201210251627", "201211051041", Less);
        check("201210251627.0", "201210251627", Equal);
        check("387", "386", Greater);
        check("8121", "7962", Greater);
    }

    #[test]
    fn empty() {
        check("", "", Equal);
        check("", "1", Less);
    }

    #[test]
    fn huge_numbers_saturate() {
        check("99999999999999999999999", "99999999999999999999998", Equal);
        check("99999999999999999999999", "1", Greater);
    }
}
