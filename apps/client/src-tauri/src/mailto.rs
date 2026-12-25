//! `mailto:` link handling.
//!
//! macOS hands the app a URL when the user clicks a mail link and OpenMayl is the
//! chosen mail handler (`RunEvent::Opened`). The URL comes from outside the
//! app, so it is treated as untrusted: only the fields a composer can show
//! (to, cc, bcc, subject, body) are kept, recipients must look like plain
//! addresses, control characters are stripped (no header injection), and
//! everything is length-capped. The result only ever pre-fills a composer;
//! nothing here sends mail.

use serde::Serialize;
use std::sync::Mutex;
use tauri::{AppHandle, Emitter, Url};

const MAX_RECIPIENTS: usize = 50;
const MAX_ADDRESS: usize = 254;
const MAX_SUBJECT: usize = 300;
const MAX_BODY: usize = 20_000;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct MailtoDraft {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub subject: String,
    /// Plain text. The webview escapes it before it reaches the editor.
    pub body: String,
}

/// Links opened before the webview is listening (cold start) wait here.
static PENDING: Mutex<Vec<MailtoDraft>> = Mutex::new(Vec::new());

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok();
            if let Some(value) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(value);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn strip_controls(value: &str, keep_newlines: bool) -> String {
    value
        .replace("\r\n", "\n")
        .chars()
        .filter(|c| !c.is_control() || (keep_newlines && (*c == '\n' || *c == '\t')))
        .collect()
}

fn plain_address(candidate: &str) -> Option<String> {
    let value = candidate.trim();
    if value.is_empty() || value.len() > MAX_ADDRESS {
        return None;
    }
    let bad = |c: char| {
        c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"' | '(' | ')' | '[' | ']' | '\\' | ',' | ';' | ':')
    };
    if value.chars().any(bad) {
        return None;
    }
    let (local, domain) = value.split_once('@')?;
    if local.is_empty() || domain.contains('@') || !domain.contains('.') {
        return None;
    }
    if domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return None;
    }
    Some(value.to_string())
}

fn addresses(list: &str, into: &mut Vec<String>) {
    for part in list.split([',', ';']) {
        if into.len() >= MAX_RECIPIENTS {
            return;
        }
        if let Some(address) = plain_address(&percent_decode(part)) {
            if !into.iter().any(|a| a.eq_ignore_ascii_case(&address)) {
                into.push(address);
            }
        }
    }
}

fn cap(value: String, max: usize) -> String {
    value.chars().take(max).collect()
}

/// Parses a `mailto:` URL into a safe, pre-fill-only draft. Returns `None`
/// for any other scheme.
pub fn parse_mailto(raw: &str) -> Option<MailtoDraft> {
    if raw.len() > 100_000 {
        return None;
    }
    let url = Url::parse(raw.trim()).ok()?;
    if !url.scheme().eq_ignore_ascii_case("mailto") {
        return None;
    }
    let mut draft = MailtoDraft::default();
    addresses(url.path(), &mut draft.to);
    // RFC 6068: '+' is a literal plus in mailto query values, only %XX decodes.
    for pair in url.query().unwrap_or("").split('&') {
        let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
        match name.to_ascii_lowercase().as_str() {
            "to" => addresses(value, &mut draft.to),
            "cc" => addresses(value, &mut draft.cc),
            "bcc" => addresses(value, &mut draft.bcc),
            "subject" if draft.subject.is_empty() => {
                draft.subject = cap(strip_controls(&percent_decode(value), false).trim().to_string(), MAX_SUBJECT);
            }
            "body" if draft.body.is_empty() => {
                draft.body = cap(strip_controls(&percent_decode(value), true), MAX_BODY);
            }
            // attach, in-reply-to, references, x-* and anything else are dropped.
            _ => {}
        }
    }
    Some(draft)
}

/// Handles URLs the OS opened with this app: parses every `mailto:`, queues
/// it for the webview and notifies a window that is already listening.
pub fn handle_opened(app: &AppHandle, urls: &[Url]) {
    for url in urls {
        let Some(draft) = parse_mailto(url.as_str()) else {
            continue;
        };
        if let Ok(mut pending) = PENDING.lock() {
            pending.push(draft);
        }
        let _ = app.emit("app:mailto", ());
    }
}

/// The webview drains queued links on mount and whenever `app:mailto` fires.
#[tauri::command]
pub fn take_pending_mailto() -> Vec<MailtoDraft> {
    PENDING
        .lock()
        .map(|mut pending| std::mem::take(&mut *pending))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(raw: &str) -> MailtoDraft {
        parse_mailto(raw).expect("mailto parses")
    }

    #[test]
    fn fills_recipients_subject_and_body() {
        let d = parse("mailto:a@example.com,b@example.org?cc=c@example.com&bcc=d@example.com&subject=Hello%20there&body=Line1%0D%0ALine2");
        assert_eq!(d.to, ["a@example.com", "b@example.org"]);
        assert_eq!(d.cc, ["c@example.com"]);
        assert_eq!(d.bcc, ["d@example.com"]);
        assert_eq!(d.subject, "Hello there");
        assert_eq!(d.body, "Line1\nLine2");
    }

    #[test]
    fn keeps_plus_literal_and_decodes_percent() {
        let d = parse("mailto:a%2Bb@example.com?subject=1+1%3D2");
        assert_eq!(d.to, ["a+b@example.com"]);
        assert_eq!(d.subject, "1+1=2");
    }

    #[test]
    fn merges_to_param_dedupes_and_ignores_case_of_names() {
        let d = parse("mailto:a@example.com?TO=A@EXAMPLE.COM,b@example.com&Subject=Hi");
        assert_eq!(d.to, ["a@example.com", "b@example.com"]);
        assert_eq!(d.subject, "Hi");
    }

    #[test]
    fn rejects_other_schemes() {
        for raw in ["https://example.com", "javascript:alert(1)", "file:///etc/hosts", "tel:+1555", "not a url"] {
            assert!(parse_mailto(raw).is_none(), "{raw}");
        }
    }

    #[test]
    fn drops_hostile_recipients_and_unknown_fields() {
        let d = parse("mailto:ok@example.com,%22evil%22%20%3Cx@y.com%3E,no-at,a@b,x@y.com%0D%0ABcc:z@z.com?attach=/etc/passwd&in-reply-to=%3Cid%3E&x-foo=1");
        assert_eq!(d.to, ["ok@example.com"]);
        assert!(d.cc.is_empty() && d.bcc.is_empty());
        assert_eq!(d.subject, "");
        assert_eq!(d.body, "");
    }

    #[test]
    fn strips_header_injection_from_subject() {
        let d = parse("mailto:a@example.com?subject=Hi%0D%0ABcc:%20evil@example.com");
        assert!(!d.subject.contains('\n') && !d.subject.contains('\r'));
        assert!(d.bcc.is_empty());
    }

    #[test]
    fn caps_sizes() {
        let many: String = (0..80).map(|i| format!("u{i}@example.com")).collect::<Vec<_>>().join(",");
        assert_eq!(parse(&format!("mailto:{many}")).to.len(), MAX_RECIPIENTS);
        let long = "a".repeat(MAX_SUBJECT * 2);
        assert_eq!(parse(&format!("mailto:a@example.com?subject={long}")).subject.chars().count(), MAX_SUBJECT);
        let body = "b".repeat(MAX_BODY + 5);
        assert_eq!(parse(&format!("mailto:a@example.com?body={body}")).body.chars().count(), MAX_BODY);
    }

    #[test]
    fn empty_mailto_opens_a_blank_draft() {
        assert_eq!(parse("mailto:"), MailtoDraft::default());
    }

    #[test]
    fn keeps_html_as_inert_text() {
        let d = parse("mailto:a@example.com?body=%3Cscript%3Ealert(1)%3C%2Fscript%3E");
        assert_eq!(d.body, "<script>alert(1)</script>");
    }
}
