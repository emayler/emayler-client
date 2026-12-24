//! IMAP keyword labels -- direct port of upstream keywords.ts.
//!
//! Tag labels live as IMAP flag keywords (atoms), with label ids
//! K_<base64url(keyword)>. App-created keywords are Emayl_<slug> (NFKD
//! ASCII-fied, 40 chars max), with a short fnv1a hash suffix on empty
//! slugs or collisions. Reserved keywords are never surfaced as labels.
//! Keywords created under the legacy app prefix remain valid user
//! labels; their display names strip that prefix (see
//! `keyword_display_name`).

use crate::folders::{from_base64url, to_base64url};
use std::sync::OnceLock;
use unicode_normalization::UnicodeNormalization;

/// Label id prefix for keyword-backed labels.
pub const KEYWORD_LABEL_PREFIX: &str = "K_";
/// Prefix for keywords created by the app itself.
pub const APP_KEYWORD_PREFIX: &str = "Emayl_";
/// Legacy prefix for keywords created by earlier app versions.
///
/// Pre-existing server keywords with this prefix are still real user
/// labels; only their display names have the prefix stripped.
const LEGACY_APP_KEYWORD_PREFIX: &str = "Zero_";

/// Label id for a keyword.
pub fn keyword_label_id(keyword: &str) -> String {
    format!("{}{}", KEYWORD_LABEL_PREFIX, to_base64url(keyword))
}

/// Keyword encoded in a label id. Returns None when the id is not a
/// keyword label or the decoded value is not a valid keyword atom.
pub fn keyword_from_label_id(label_id: &str) -> Option<String> {
    let rest = label_id.strip_prefix(KEYWORD_LABEL_PREFIX)?;
    let keyword = from_base64url(rest).ok()?;
    if is_keyword_atom(&keyword) {
        Some(keyword)
    } else {
        None
    }
}

/// Whether the label id denotes a keyword-backed label.
pub fn is_keyword_label(label_id: &str) -> bool {
    keyword_from_label_id(label_id).is_some()
}

/// A valid flag keyword: 1..=64 printable ASCII chars (0x21..=0x7E),
/// excluding the atom specials ( ) { % * " \ ].
pub fn is_keyword_atom(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= 64
        && value.bytes().all(|b| (0x21..=0x7e).contains(&b))
        && !value
            .bytes()
            .any(|b| matches!(b, b'(' | b')' | b'{' | b'%' | b'*' | b'"' | b'\\' | b']'))
}

fn reserved_regex() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)^(\$(Important|Forwarded|MDNSent|Junk|NotJunk|Phishing|Label[1-5]|Submit(ted|Pending)|MailFlagBit\d|HasAttachment|HasNoAttachment|Muted|Unsubscribed|AutoSent)|Junk|NonJunk|NotJunk|\$Fwd|Forwarded|Redirected)$")
            .expect("reserved keyword regex is valid")
    })
}

/// Whether a keyword is reserved/internal and must never surface as a label.
pub fn is_reserved_keyword(keyword: &str) -> bool {
    keyword.starts_with('\\') || reserved_regex().is_match(keyword)
}

/// FNV-1a (32-bit) over the string's code points, rendered in base 36.
/// Faithful port of upstream fnv1a: JS iterates code points and XORs the
/// full code point (not UTF-8 bytes), multiplying by the FNV prime with
/// Math.imul semantics (wrapping 32-bit).
fn fnv1a_base36(value: &str) -> String {
    let mut hash: u32 = 0x811c_9dc5;
    for ch in value.chars() {
        hash ^= ch as u32;
        hash = hash.wrapping_mul(0x0100_0193);
    }
    to_base36(hash)
}

fn to_base36(mut value: u32) -> String {
    if value == 0 {
        return "0".to_string();
    }
    let mut digits = Vec::new();
    while value > 0 {
        let digit = value % 36;
        digits.push(if digit < 10 {
            (b'0' + digit as u8) as char
        } else {
            (b'a' + (digit - 10) as u8) as char
        });
        value /= 36;
    }
    digits.iter().rev().collect()
}

/// The keyword for a new tag label named "name" (upstream keywordForName).
/// "taken" reports whether a candidate keyword is already in use.
pub fn keyword_for_name<F: Fn(&str) -> bool>(name: &str, taken: F) -> String {
    // NFKD-decompose, drop combining marks (U+0300..=U+036F), collapse runs
    // of non-alphanumerics to "_", trim "_"s, cap at 40 chars.
    let decomposed: String = name.nfkd().collect();
    let mut slug = String::new();
    let mut last_was_underscore = false;
    for ch in decomposed.chars() {
        let cp = ch as u32;
        if (0x0300..=0x036f).contains(&cp) {
            continue;
        }
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
            last_was_underscore = false;
        } else if !slug.is_empty() && !last_was_underscore {
            slug.push('_');
            last_was_underscore = true;
        }
    }
    let slug_trimmed = slug.trim_end_matches('_');
    let slug: String = slug_trimmed.chars().take(40).collect();
    let base = format!(
        "{}{}",
        APP_KEYWORD_PREFIX,
        if slug.is_empty() { "label" } else { &slug }
    );
    if !slug.is_empty() && !taken(&base) {
        return base;
    }
    let mut attempt: u32 = 0;
    loop {
        let input = format!("{}\n{}", name, attempt);
        let suffix: String = fnv1a_base36(&input).chars().take(6).collect();
        let candidate = format!("{}_{}", base, suffix);
        if !taken(&candidate) {
            return candidate;
        }
        attempt += 1;
    }
}

/// Whether a mailbox accepts a keyword permanently: PERMANENTFLAGS lists
/// \* (any keyword) or the keyword itself. An empty list means the server
/// did not say; treat as unsupported so the label stays app-side.
pub fn can_store_keyword(permanent_flags: &[String], keyword: &str) -> bool {
    permanent_flags
        .iter()
        .any(|flag| flag == "\\*" || flag.eq_ignore_ascii_case(keyword))
}

/// Display name for a keyword nobody registered.
///
/// A leading `$` is stripped, as is the app keyword prefix
/// (`APP_KEYWORD_PREFIX` or its legacy predecessor), so labels created
/// under either prefix display by their bare slug.
pub fn keyword_display_name(keyword: &str) -> &str {
    let without_dollar = keyword.strip_prefix('$').unwrap_or(keyword);
    without_dollar
        .strip_prefix(APP_KEYWORD_PREFIX)
        .or_else(|| without_dollar.strip_prefix(LEGACY_APP_KEYWORD_PREFIX))
        .unwrap_or(without_dollar)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn label_id_round_trip_and_validation() {
        let id = keyword_label_id("Emayl_work");
        assert!(id.starts_with("K_"));
        assert_eq!(keyword_from_label_id(&id), Some("Emayl_work".to_string()));
        assert!(is_keyword_label(&id));
        assert_eq!(keyword_from_label_id("INBOX"), None);
        assert_eq!(keyword_from_label_id("F_dGVzdA"), None);
        let bad = keyword_label_id("has space");
        assert_eq!(keyword_from_label_id(&bad), None);
    }

    #[test]
    fn atom_rules() {
        assert!(is_keyword_atom("Emayl_ok-1"));
        assert!(is_keyword_atom(&"a".repeat(64)));
        assert!(!is_keyword_atom(&"a".repeat(65)));
        assert!(!is_keyword_atom(""));
        assert!(!is_keyword_atom("has space"));
        assert!(!is_keyword_atom(r"bad\name"));
        assert!(!is_keyword_atom("a(b"));
        assert!(!is_keyword_atom("a%b"));
        assert!(!is_keyword_atom("a*b"));
        assert!(!is_keyword_atom("café"));
    }

    #[test]
    fn reserved_keywords() {
        for reserved in [
            "$Important",
            "$Forwarded",
            "$Junk",
            "$NotJunk",
            "$Phishing",
            "$Label1",
            "$Label5",
            "$Submitted",
            "$SubmitPending",
            "$HasAttachment",
            "$Muted",
            "$Unsubscribed",
            "$AutoSent",
            "$Fwd",
            "Junk",
            "NonJunk",
            "NotJunk",
            "Forwarded",
            "Redirected",
            "\\Seen",
            "$important",
        ] {
            assert!(
                is_reserved_keyword(reserved),
                "{} must be reserved",
                reserved
            );
        }
        for allowed in ["Emayl_work", "$CustomTag", "MyTag", "$Label6", "JunkMail"] {
            assert!(!is_reserved_keyword(allowed), "{} must be allowed", allowed);
        }
    }

    #[test]
    fn keyword_for_name_slug_and_collision() {
        assert_eq!(
            keyword_for_name("Work Stuff!", |_| false),
            "Emayl_Work_Stuff"
        );
        assert_eq!(
            keyword_for_name("café notes", |_| false),
            "Emayl_cafe_notes"
        );
        assert_eq!(
            keyword_for_name("  --Hello--World--  ", |_| false),
            "Emayl_Hello_World"
        );
        let long = keyword_for_name(&"a".repeat(100), |_| false);
        assert_eq!(long, format!("Emayl_{}", "a".repeat(40)));
        let cjk = keyword_for_name("日本語", |_| false);
        assert!(cjk.starts_with("Emayl_label_"), "{}", cjk);
        assert_eq!(cjk.len(), "Emayl_label_".len() + 6);
        let collided = keyword_for_name("Hello", |kw| kw == "Emayl_Hello");
        assert!(collided.starts_with("Emayl_Hello_"), "{}", collided);
        assert_ne!(collided, "Emayl_Hello");
        assert_eq!(
            collided,
            keyword_for_name("Hello", |kw| kw == "Emayl_Hello")
        );
    }

    #[test]
    fn fnv1a_base36_known_vectors() {
        assert_eq!(fnv1a_base36(""), to_base36(0x811c9dc5));
        assert_eq!(to_base36(0), "0");
        assert_eq!(to_base36(35), "z");
        assert_eq!(to_base36(36), "10");
    }

    #[test]
    fn can_store_keyword_permanentflags() {
        assert!(can_store_keyword(
            &["\\Seen".to_string(), "\\*".to_string()],
            "AnyThing"
        ));
        assert!(can_store_keyword(&["emayl_work".to_string()], "Emayl_Work"));
        assert!(!can_store_keyword(&["\\Seen".to_string()], "Emayl_Work"));
        assert!(!can_store_keyword(&[], "Emayl_Work"));
    }

    #[test]
    fn display_name_strips_dollar() {
        assert_eq!(keyword_display_name("$Custom"), "Custom");
        assert_eq!(keyword_display_name("Plain"), "Plain");
        assert_eq!(keyword_display_name("Emayl_Work"), "Work");
    }

    #[test]
    fn emayl_prefix_and_legacy_display() {
        assert_eq!(keyword_for_name("Work", |_| false), "Emayl_Work");
        assert_eq!(keyword_display_name("Emayl_Work"), "Work");
        assert_eq!(keyword_display_name("Zero_Work"), "Work");
        assert!(!is_reserved_keyword("Zero_Work"));
    }
}
