//! Header-based inbox categories -- direct port of upstream categorize.ts.
//!
//! Deterministic Personal / Promotions / Updates classification from
//! message headers (the counterpart of Gmail's inbox tabs).

use std::collections::HashMap;
use std::sync::OnceLock;

/// The three IMAP mailbox categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MailCategory {
    /// Mail from people.
    Personal,
    /// Marketing / bulk promotional mail.
    Promotions,
    /// Automated / transactional / list mail.
    Updates,
}

impl MailCategory {
    /// Upstream wire string ("personal" | "promotions" | "updates").
    pub fn as_str(&self) -> &'static str {
        match self {
            MailCategory::Personal => "personal",
            MailCategory::Promotions => "promotions",
            MailCategory::Updates => "updates",
        }
    }

    /// Label id used in message tags (upstream CATEGORY_LABELS).
    pub fn label_id(&self) -> &'static str {
        match self {
            MailCategory::Personal => "CATEGORY_PERSONAL",
            MailCategory::Promotions => "CATEGORY_PROMOTIONS",
            MailCategory::Updates => "CATEGORY_UPDATES",
        }
    }

    /// Maps onto the mail-core Category.
    pub fn to_core(&self) -> mail_core::Category {
        match self {
            MailCategory::Personal => mail_core::Category::Personal,
            MailCategory::Promotions => mail_core::Category::Promotions,
            MailCategory::Updates => mail_core::Category::Updates,
        }
    }
}

impl std::str::FromStr for MailCategory {
    type Err = String;
    fn from_str(value: &str) -> Result<Self, String> {
        match value {
            "personal" => Ok(MailCategory::Personal),
            "promotions" => Ok(MailCategory::Promotions),
            "updates" => Ok(MailCategory::Updates),
            other => Err(format!("unknown mail category: {}", other)),
        }
    }
}

/// Headers the classifier reads; the sync fetches them with the threading
/// headers (upstream CATEGORY_HEADER_FIELDS).
pub const CATEGORY_HEADER_FIELDS: &str =
    "FROM TO CC LIST-ID LIST-UNSUBSCRIBE PRECEDENCE AUTO-SUBMITTED FEEDBACK-ID X-AUTO-RESPONSE-SUPPRESS X-CAMPAIGN";

fn automated_sender_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)^(no-?reply|do-?not-?reply|donotreply|notifications?|notify|alerts?|mailer-daemon|postmaster|bounces?|automated|system|accounts?|security|billing|receipts?|orders?|shipping|support|service|updates?)([+._-].*)?@")
            .expect("automated sender regex is valid")
    })
}

fn marketing_sender_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"(?i)^(news(letters?)?|marketing|promo(tions?)?|offers?|deals?|sales|hello|hi|team|info|digest)([+._-].*)?@")
            .expect("marketing sender regex is valid")
    })
}

fn angle_address_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r"<([^<>\s]+@[^<>\s]+)>").expect("angle address regex is valid")
    })
}

fn bare_address_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"([^\s<>",;]+@[^\s<>",;]+)"#).expect("bare address regex is valid")
    })
}

fn list_address_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(r#"([^\s<>",;:]+@[^\s<>",;]+)"#).expect("list address regex is valid")
    })
}

/// "Alice <a@x.com>" -> "a@x.com" (lowercase). Upstream emailAddress.
pub fn email_address(value: Option<&str>) -> Option<String> {
    let value = value?;
    if value.is_empty() {
        return None;
    }
    if let Some(cap) = angle_address_re().captures(value) {
        return Some(cap[1].to_lowercase());
    }
    bare_address_re()
        .captures(value)
        .map(|cap| cap[1].to_lowercase())
}

/// Every address in address-list headers (To, Cc). Upstream emailAddresses.
pub fn email_addresses(values: Option<&[String]>) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(values) = values {
        for value in values {
            for cap in list_address_re().captures_iter(value) {
                out.push(cap[1].to_lowercase());
            }
        }
    }
    out
}

fn first<'a>(headers: &'a HashMap<String, Vec<String>>, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.first())
        .map(|s| s.as_str())
}

/// Classifies a message from its headers (upstream classifyMessage).
/// Header keys must be lowercase (as produced by parse_header_block).
pub fn classify(headers: &HashMap<String, Vec<String>>, known_contact: bool) -> MailCategory {
    let sender = email_address(first(headers, "from")).unwrap_or_default();
    let list_unsubscribe = headers.contains_key("list-unsubscribe");
    let list_id = headers.contains_key("list-id");
    let precedence = first(headers, "precedence").unwrap_or("").to_lowercase();
    let bulk = precedence == "bulk" || precedence == "junk";
    let auto_submitted = first(headers, "auto-submitted")
        .unwrap_or("no")
        .to_lowercase()
        != "no";
    let campaign = headers.contains_key("feedback-id") || headers.contains_key("x-campaign");

    // People the user corresponds with stay personal unless mass mailing.
    if known_contact && !list_unsubscribe && !bulk {
        return MailCategory::Personal;
    }
    // Discussion lists are updates.
    if precedence == "list" && !campaign && !marketing_sender_re().is_match(&sender) {
        return MailCategory::Updates;
    }
    if list_unsubscribe || bulk {
        // Transactional mail sometimes carries List-Unsubscribe; automated
        // senders without campaign markers are updates, not promotions.
        if !campaign
            && !bulk
            && automated_sender_re().is_match(&sender)
            && !marketing_sender_re().is_match(&sender)
        {
            return MailCategory::Updates;
        }
        return MailCategory::Promotions;
    }
    if list_id {
        return MailCategory::Updates;
    }
    if auto_submitted || headers.contains_key("x-auto-response-suppress") {
        return MailCategory::Updates;
    }
    if automated_sender_re().is_match(&sender) {
        return MailCategory::Updates;
    }
    // A marketing-looking address alone is often a real person; only ESP
    // campaign markers make unlisted mail a promotion.
    if campaign {
        return MailCategory::Promotions;
    }
    MailCategory::Personal
}

/// Unfolds and parses an RFC 5322 header block into lowercase name -> values
/// (upstream parseHeaderBlock in imap-store.ts).
pub fn parse_header_block(block: &str) -> HashMap<String, Vec<String>> {
    let unfolded = block
        .replace("\r\n ", " ")
        .replace("\r\n\t", " ")
        .replace("\n ", " ")
        .replace("\n\t", " ");
    let mut headers: HashMap<String, Vec<String>> = HashMap::new();
    for line in unfolded.lines() {
        let Some(colon) = line.find(':') else {
            continue;
        };
        if colon == 0 {
            continue;
        }
        let name = line[..colon].trim().to_lowercase();
        let value = line[colon + 1..].trim().to_string();
        headers.entry(name).or_default().push(value);
    }
    headers
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classify_lines(lines: &[&str], known_contact: bool) -> MailCategory {
        let block = lines.join("\r\n");
        classify(&parse_header_block(&block), known_contact)
    }

    #[test]
    fn upstream_ladder_cases() {
        assert_eq!(
            classify_lines(&["From: Alice <alice@example.com>"], false),
            MailCategory::Personal
        );
        assert_eq!(
            classify_lines(&["From: info@smallbiz.com"], false),
            MailCategory::Personal
        );
        assert_eq!(
            classify_lines(
                &[
                    "From: Shop <news@shop.com>",
                    "List-Unsubscribe: <https://shop.com/u>"
                ],
                false
            ),
            MailCategory::Promotions
        );
        assert_eq!(
            classify_lines(&["From: deals@shop.com", "Precedence: bulk"], false),
            MailCategory::Promotions
        );
        assert_eq!(
            classify_lines(&["From: x@esp.com", "Feedback-ID: 1:2:3:esp"], false),
            MailCategory::Promotions
        );
        assert_eq!(
            classify_lines(
                &[
                    "From: no-reply@bank.com",
                    "List-Unsubscribe: <mailto:u@bank.com>"
                ],
                false
            ),
            MailCategory::Updates
        );
        assert_eq!(
            classify_lines(&["From: GitHub <notifications@github.com>"], false),
            MailCategory::Updates
        );
        assert_eq!(
            classify_lines(
                &["From: robot@ci.dev", "Auto-Submitted: auto-generated"],
                false
            ),
            MailCategory::Updates
        );
        assert_eq!(
            classify_lines(&["From: bob@lists.dev", "List-Id: <dev.lists.dev>"], false),
            MailCategory::Updates
        );
        assert_eq!(
            classify_lines(
                &[
                    "From: bob@lists.dev",
                    "List-Id: <dev.lists.dev>",
                    "Precedence: list",
                    "List-Unsubscribe: <x>",
                ],
                false
            ),
            MailCategory::Updates
        );
    }

    #[test]
    fn known_contact_stays_personal_unless_mass_mailing() {
        assert_eq!(
            classify_lines(&["From: support@vendor.com"], true),
            MailCategory::Personal
        );
        assert_eq!(
            classify_lines(&["From: news@vendor.com", "List-Unsubscribe: <x>"], true),
            MailCategory::Promotions
        );
    }

    #[test]
    fn address_parsing() {
        assert_eq!(
            email_address(Some(r#""Alice A." <Alice@Example.com>"#)),
            Some("alice@example.com".to_string())
        );
        assert_eq!(email_address(None), None);
        assert_eq!(email_address(Some("")), None);
        let values = vec![
            "a@x.com, \"B\" <b@y.com>".to_string(),
            "c@z.com".to_string(),
        ];
        assert_eq!(
            email_addresses(Some(&values)),
            vec!["a@x.com", "b@y.com", "c@z.com"]
        );
        assert!(email_addresses(None).is_empty());
    }

    #[test]
    fn category_wire_strings() {
        assert_eq!(MailCategory::Personal.as_str(), "personal");
        assert_eq!(MailCategory::Promotions.label_id(), "CATEGORY_PROMOTIONS");
        assert_eq!("updates".parse::<MailCategory>(), Ok(MailCategory::Updates));
        assert_eq!(
            MailCategory::Updates.to_core(),
            mail_core::Category::Updates
        );
    }
}
