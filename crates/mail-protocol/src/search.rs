//! Gmail-style search translation -- direct port of upstream search.ts.
//!
//! Translates app queries (from:/to:/subject:/is:unread/has:attachment/
//! after:/before:/in:/label:/-term/NOT/a OR b) into an IMAP SEARCH
//! criteria string. Operators with no IMAP equivalent are ignored rather
//! than failing the search (they are answered by the local index overlay).

use chrono::{DateTime, Datelike, TimeZone, Utc};

/// Folder label selected by an in:/label: term (for example "INBOX").
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranslatedSearch {
    /// Folder label from in:/label:, when one was selected.
    pub folder: Option<String>,
    /// IMAP SEARCH criteria string ready for UID SEARCH.
    pub criteria: String,
    /// True when the query only had unsupported operators.
    pub empty: bool,
}

/// One IMAP search token: a bare atom, a quoted string, or a parenthesised
/// list. Renders to the wire form used by UID SEARCH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandArg {
    /// Bare atom, for example FROM or UNSEEN.
    Atom(String),
    /// Quoted string (quoted value on the wire).
    Quoted(String),
    /// Parenthesised argument list.
    List(Vec<CommandArg>),
}

impl CommandArg {
    /// Renders the argument for the wire, quoting strings as needed.
    pub fn render(&self) -> String {
        match self {
            CommandArg::Atom(atom) => atom.clone(),
            CommandArg::Quoted(value) => {
                // CR/LF/NUL are not allowed in an IMAP quoted string; a raw
                // CRLF would end the command line and start a new one.
                let cleaned: String = value
                    .chars()
                    .map(|c| {
                        if matches!(c, '\r' | '\n' | '\0') {
                            ' '
                        } else {
                            c
                        }
                    })
                    .collect();
                format!("\"{}\"", cleaned.replace('\\', "\\\\").replace('"', "\\\""))
            }
            CommandArg::List(items) => {
                let inner: Vec<String> = items.iter().map(|i| i.render()).collect();
                format!("({})", inner.join(" "))
            }
        }
    }
}

/// Renders `value` as an IMAP quoted string (RFC 3501 `quoted`), or
/// None when it cannot be one: empty, non-ASCII, or containing CR, LF or
/// NUL. Use this for any server- or sender-controlled value interpolated
/// into a raw command such as `UID SEARCH HEADER ...`.
pub fn imap_quoted(value: &str) -> Option<String> {
    if value.is_empty()
        || !value.is_ascii()
        || value.chars().any(|c| matches!(c, '\r' | '\n' | '\0'))
    {
        return None;
    }
    Some(format!(
        "\"{}\"",
        value.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

fn atom(text: &str) -> CommandArg {
    CommandArg::Atom(text.to_string())
}

fn quoted(text: &str) -> CommandArg {
    CommandArg::Quoted(text.to_string())
}

/// Formats a date for IMAP SEARCH (upstream formatSearchDate: d-Mon-yyyy).
pub fn format_search_date(date: &DateTime<Utc>) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{}-{}-{}",
        date.day(),
        MONTHS[(date.month() - 1) as usize],
        date.year()
    )
}

fn tokenize(query: &str) -> Vec<String> {
    let cleaned: String = query
        .chars()
        .map(|c| if c == '(' || c == ')' { ' ' } else { c })
        .collect();
    let re = regex::Regex::new(r#"(-?)(\w+:)?("([^"]*)"|\S+)"#).expect("tokenize regex is valid");
    re.captures_iter(&cleaned)
        .map(|cap| cap[0].to_string())
        .collect()
}

fn parse_date(value: &str) -> Option<DateTime<Utc>> {
    let normalized = value.replace('/', "-");
    // Accept YYYY-M-D (padded at T00:00:00Z upstream) and full ISO strings.
    if let Ok(date) = chrono::NaiveDate::parse_from_str(&normalized, "%Y-%m-%d") {
        return date
            .and_hms_opt(0, 0, 0)
            .map(|dt| Utc.from_utc_datetime(&dt));
    }
    DateTime::parse_from_rfc3339(&normalized)
        .ok()
        .map(|dt| dt.with_timezone(&Utc))
}

fn relative_date(value: &str) -> Option<DateTime<Utc>> {
    let re = regex::Regex::new(r"(?i)^(\d+)([dmy])$").ok()?;
    let cap = re.captures(value)?;
    let amount: i64 = cap[1].parse().ok()?;
    let days = match cap[2].to_lowercase().as_str() {
        "d" => amount,
        "m" => amount * 30,
        _ => amount * 365,
    };
    Some(Utc::now() - chrono::Duration::days(days))
}

fn unquote(value: &str) -> &str {
    value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .unwrap_or(value)
}

/// One query term -> IMAP criteria (None when unsupported and not a folder).
fn term_criteria(term: &str, folder: &mut Option<String>) -> Option<Vec<CommandArg>> {
    let colon = term.find(':');
    if let Some(colon) = colon {
        if colon > 0 && !term.starts_with('"') {
            let operator = term[..colon].to_lowercase();
            let value = unquote(&term[colon + 1..]);
            if value.is_empty() {
                return None;
            }
            return match operator.as_str() {
                "from" | "to" | "cc" | "bcc" | "subject" => {
                    Some(vec![atom(&operator.to_uppercase()), quoted(value)])
                }
                "is" => match value.to_lowercase().as_str() {
                    "unread" => Some(vec![atom("UNSEEN")]),
                    "read" => Some(vec![atom("SEEN")]),
                    "starred" => Some(vec![atom("FLAGGED")]),
                    "unstarred" => Some(vec![atom("UNFLAGGED")]),
                    "important" => Some(vec![atom("KEYWORD"), quoted("$Important")]),
                    "draft" => Some(vec![atom("DRAFT")]),
                    "inbox" => {
                        *folder = Some("INBOX".to_string());
                        Some(Vec::new())
                    }
                    _ => None,
                },
                "has" => {
                    if value.eq_ignore_ascii_case("attachment") {
                        Some(vec![
                            atom("HEADER"),
                            quoted("Content-Type"),
                            quoted("multipart/mixed"),
                        ])
                    } else {
                        None
                    }
                }
                "after" => {
                    parse_date(value).map(|d| vec![atom("SINCE"), quoted(&format_search_date(&d))])
                }
                "before" => {
                    parse_date(value).map(|d| vec![atom("BEFORE"), quoted(&format_search_date(&d))])
                }
                "newer_than" => relative_date(value)
                    .map(|d| vec![atom("SINCE"), quoted(&format_search_date(&d))]),
                "older_than" => relative_date(value)
                    .map(|d| vec![atom("BEFORE"), quoted(&format_search_date(&d))]),
                "in" | "label" => {
                    *folder = Some(folder_alias(value));
                    Some(Vec::new())
                }
                _ => None,
            };
        }
    }
    let text = unquote(term);
    if text.is_empty() {
        None
    } else {
        Some(vec![atom("TEXT"), quoted(text)])
    }
}

fn folder_alias(value: &str) -> String {
    match value.to_lowercase().as_str() {
        "inbox" => "INBOX".to_string(),
        "sent" => "SENT".to_string(),
        "draft" | "drafts" => "DRAFT".to_string(),
        "spam" | "junk" => "SPAM".to_string(),
        "trash" | "bin" => "TRASH".to_string(),
        "archive" => "ARCHIVE".to_string(),
        _ => value.to_string(),
    }
}

/// Translates a Gmail-style query into IMAP SEARCH criteria (upstream
/// translateSearch). Left-associative OR pairing and the negated-folder
/// guard are preserved.
pub fn translate_search(query: &str) -> TranslatedSearch {
    let mut folder: Option<String> = None;
    let mut criteria: Vec<CommandArg> = Vec::new();
    let tokens = tokenize(query);
    let mut negate_next = false;
    let mut i = 0usize;
    while i < tokens.len() {
        let mut token = tokens[i].clone();
        i += 1;
        if token == "AND" {
            continue;
        }
        if token == "NOT" {
            negate_next = true;
            continue;
        }
        let mut negate = negate_next;
        negate_next = false;
        if token.starts_with('-') && token.len() > 1 {
            negate = !negate;
            token = token[1..].to_string();
        }
        let folder_before = folder.clone();
        let mut term = term_criteria(&token, &mut folder);
        // -in:spam / NOT is:inbox cannot pick a folder; ignore the term.
        if negate && folder != folder_before {
            folder = folder_before;
            continue;
        }
        // "a OR b" (left-associative pairs).
        while i + 1 < tokens.len() && tokens[i] == "OR" {
            let (right_token, consumed) = (tokens[i + 1].clone(), 2usize);
            let right = term_criteria(&right_token, &mut folder);
            i += consumed;
            term = match (term, right) {
                (Some(left), Some(right)) if !left.is_empty() && !right.is_empty() => Some(vec![
                    atom("OR"),
                    CommandArg::List(left),
                    CommandArg::List(right),
                ]),
                (Some(left), _) if !left.is_empty() => Some(left),
                (_, right) => right,
            };
        }
        let Some(term) = term else { continue };
        if term.is_empty() {
            continue;
        }
        if negate {
            criteria.push(atom("NOT"));
            if term.len() == 1 {
                criteria.push(term.into_iter().next().expect("single term"));
            } else {
                criteria.push(CommandArg::List(term));
            }
        } else {
            criteria.extend(term);
        }
    }
    let empty = criteria.is_empty();
    let criteria_string = if empty {
        "ALL".to_string()
    } else {
        criteria
            .iter()
            .map(|c| c.render())
            .collect::<Vec<_>>()
            .join(" ")
    };
    TranslatedSearch {
        folder,
        criteria: criteria_string,
        empty,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imap_quoted_escapes_and_rejects_unsafe_values() {
        assert_eq!(imap_quoted("<a@b>").as_deref(), Some("\"<a@b>\""));
        assert_eq!(
            imap_quoted("<a\"b\\c{5}@x>").as_deref(),
            Some("\"<a\\\"b\\\\c{5}@x>\"")
        );
        assert_eq!(imap_quoted(""), None);
        assert_eq!(imap_quoted("<a@b>\r\nA1 LOGOUT"), None);
        assert_eq!(imap_quoted("<ü@b>"), None);
        assert_eq!(
            CommandArg::Quoted("x\r\nA1 LOGOUT".into()).render(),
            "\"x  A1 LOGOUT\""
        );
    }

    #[test]
    fn maps_operators_phrases_and_negation() {
        let result = translate_search("from:alice \"quarterly report\" -is:read");
        assert_eq!(result.folder, None);
        assert_eq!(
            result.criteria,
            "FROM \"alice\" TEXT \"quarterly report\" NOT SEEN"
        );
        assert!(!result.empty);
    }

    #[test]
    fn handles_or_folders_and_ignores_unsupported() {
        let result = translate_search("in:sent (to:bob OR to:carol) category:promotions");
        assert_eq!(result.folder, Some("SENT".to_string()));
        assert_eq!(result.criteria, "OR (TO \"bob\") (TO \"carol\")");
    }

    #[test]
    fn never_inverts_negated_folder_terms() {
        let result = translate_search("NOT is:draft from:a");
        assert_eq!(result.folder, None);
        assert_eq!(result.criteria, "NOT DRAFT FROM \"a\"");
        assert_eq!(translate_search("-in:spam subject:x").folder, None);
    }

    #[test]
    fn returns_all_for_empty_or_unsupported_only() {
        let result = translate_search("");
        assert_eq!(result.criteria, "ALL");
        assert!(result.empty);
        assert!(translate_search("is:personal category:updates").empty);
    }

    #[test]
    fn important_maps_to_keyword() {
        assert_eq!(
            translate_search("is:important").criteria,
            "KEYWORD \"$Important\""
        );
    }

    #[test]
    fn converts_dates() {
        let result = translate_search("after:2026/01/05 before:2026-02-01");
        assert_eq!(
            result.criteria,
            "SINCE \"5-Jan-2026\" BEFORE \"1-Feb-2026\""
        );
    }
}
