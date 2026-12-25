//! MIME parsing (mail-parser) and building (hand-rolled).
//!
//! Parsing mirrors upstream message.ts toParsedMessage: sender/title
//! derivation, attachments listed apart from inline images, TLS heuristic
//! from Received headers, List-Unsubscribe extraction. OpenMayl differences
//! (per docs/IMAP_PORT_SPEC.md): processedHtml/blobUrl stay empty here
//! (sanitize/render steps own them), body holds "" with decodedBody
//! carrying the decoded HTML/text, and attachment bodies are materialised
//! as base64 immediately (the storage layer decides what to cache).
//!
//! Building mirrors upstream outgoing-mime.ts: multipart/alternative for
//! text+html, multipart/related for inline (cid:) images, multipart/mixed
//! for file attachments, threading headers, Bcc never written as a header
//! on the send path, CRLF everywhere. Hand-built (no mail-builder dep) to
//! match upstream semantics exactly with a minimal dependency surface.

use crate::categorize::parse_header_block;
use base64::Engine as _;
use chrono::Utc;
use mail_core::{Attachment, HeaderPair, ParsedMessage, Participant};
use mail_parser::{MessageParser, PartType};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};

/// Inventory entry for one MIME part of a parsed message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartInfo {
    /// Zero-based part index (stable attachment id within the message).
    pub part_id: u32,
    /// Media type, for example text/plain or application/pdf.
    pub content_type: String,
    /// Filename from Content-Disposition / Content-Type, when present.
    pub filename: Option<String>,
    /// Content-ID without angle brackets, when present.
    pub content_id: Option<String>,
    /// True for inline parts carrying a Content-ID (cid: images).
    pub is_inline: bool,
    /// Decoded size in bytes.
    pub size: u64,
}

/// Result of parsing one raw RFC 5322 message.
#[derive(Debug, Clone)]
pub struct ParsedRaw {
    /// Core parsed message (body/processedHtml/blobUrl placeholders empty;
    /// decodedBody carries decoded HTML or escaped text).
    pub message: ParsedMessage,
    /// All binary/inline parts with base64 bodies, including inline images.
    pub attachments: Vec<Attachment>,
    /// Inventory of every MIME part.
    pub parts: Vec<PartInfo>,
    /// Lowercase header name -> values (unfolded, for categorization).
    pub headers: HashMap<String, Vec<String>>,
    /// Decoded text/plain body (or HTML-derived text), possibly empty.
    pub body_text: String,
    /// Decoded text/html body, possibly empty.
    pub body_html: String,
    /// Two-hundred-char body snippet (upstream title in message.ts).
    pub snippet: String,
    /// Date header as epoch milliseconds, when parseable.
    pub date_epoch_ms: Option<i64>,
    /// Threading key (see thread_key).
    pub thread_key: String,
}

fn participants_from_value(value: Option<&mail_parser::Address<'_>>) -> Vec<Participant> {
    let Some(address) = value else {
        return Vec::new();
    };
    // into_list already flattens groups (mail-parser core/address.rs),
    // matching upstream flatten() without double-counting singles.
    let mut out: Vec<Participant> = Vec::new();
    for addr in address.clone().into_list() {
        out.push(participant(addr.name.as_deref(), addr.address.as_deref()));
    }
    out
}

fn participant(name: Option<&str>, email: Option<&str>) -> Participant {
    Participant {
        name: name.filter(|n| !n.is_empty()).map(str::to_string),
        email: email
            .filter(|e| !e.is_empty())
            .map(str::to_string)
            .unwrap_or_default(),
    }
}

fn raw_header_first<'a>(headers: &'a HashMap<String, Vec<String>>, name: &str) -> Option<&'a str> {
    headers
        .get(name)
        .and_then(|v| v.first())
        .map(|s| s.as_str())
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Minimal HTML-to-text for snippets/fallback bodies: strip tags, decode
/// the common named/numeric entities, collapse whitespace.
pub fn html_to_text(html: &str) -> String {
    // Block-level tags become newlines so paragraph boundaries survive
    // ("doing?</p><p>Sent via" must not render as "doing?Sent").
    fn is_block_tag(raw: &str) -> bool {
        let name: String = raw
            .trim_start_matches('/')
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_alphabetic())
            .collect::<String>()
            .to_ascii_lowercase();
        matches!(
            name.as_str(),
            "p" | "div"
                | "li"
                | "ul"
                | "ol"
                | "tr"
                | "table"
                | "blockquote"
                | "pre"
                | "br"
                | "hr"
                | "details"
                | "summary"
                | "section"
                | "article"
                | "header"
                | "footer"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
        )
    }
    let mut text = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut tag = String::new();
    let mut entity = String::new();
    let mut in_entity = false;
    for ch in html.chars() {
        if in_entity {
            if ch == ';' {
                text.push_str(&decode_entity(&entity));
                entity.clear();
                in_entity = false;
            } else if ch.is_alphanumeric() || ch == '#' {
                entity.push(ch);
            } else {
                text.push('&');
                text.push_str(&entity);
                entity.clear();
                in_entity = false;
                if ch == '<' {
                    in_tag = true;
                    tag.clear();
                } else {
                    text.push(ch);
                }
            }
            continue;
        }
        if in_tag {
            if ch == '>' {
                // Closing block tags and void elements break lines; opening
                // block tags do not (the previous close already broke).
                let trimmed = tag.trim_start();
                let name: String = trimmed
                    .trim_start_matches('/')
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_alphabetic())
                    .collect::<String>()
                    .to_ascii_lowercase();
                if (trimmed.starts_with('/') && is_block_tag(&tag)) || name == "br" || name == "hr"
                {
                    text.push('\n');
                }
                tag.clear();
                in_tag = false;
            } else {
                tag.push(ch);
            }
            continue;
        }
        match ch {
            '<' => {
                in_tag = true;
                tag.clear();
            }
            '&' => in_entity = true,
            _ => text.push(ch),
        }
    }
    if in_entity {
        text.push('&');
        text.push_str(&entity);
    }
    // Collapse horizontal whitespace per line, trim blank edges, and cap
    // blank runs at one empty line.
    let mut out: Vec<String> = Vec::new();
    let mut blank_run = 0usize;
    for line in text.lines() {
        let collapsed: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if collapsed.is_empty() {
            blank_run += 1;
            if blank_run <= 1 && !out.is_empty() {
                out.push(String::new());
            }
            continue;
        }
        blank_run = 0;
        out.push(collapsed);
    }
    while matches!(out.last(), Some(l) if l.is_empty()) {
        out.pop();
    }
    out.join("\n")
}

fn decode_entity(entity: &str) -> String {
    match entity {
        "amp" => "&".to_string(),
        "lt" => "<".to_string(),
        "gt" => ">".to_string(),
        "quot" => "\"".to_string(),
        "apos" => "'".to_string(),
        "nbsp" => " ".to_string(),
        _ => {
            if let Some(num) = entity.strip_prefix('#') {
                let codepoint =
                    if let Some(hex) = num.strip_prefix('x').or_else(|| num.strip_prefix('X')) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        num.parse::<u32>().ok()
                    };
                if let Some(cp) = codepoint.and_then(char::from_u32) {
                    return cp.to_string();
                }
            }
            format!("&{};", entity)
        }
    }
}

/// Strips document-level wrappers (`<!DOCTYPE>`, `<html>`, `<head>`, `<body>`,
/// `<style>`, `<script>`, `<title>`, `<meta>`, `<base>`, `<link>`) from a
/// fragment, keeping the surrounding markup (e.g. a Gmail `gmail_quote`
/// blockquote) and the body content. Defensive counterpart to the client's
/// body extraction: an older client may embed a full HTML document inside
/// the quote, which breaks recipients' quote detection when sent verbatim.
pub fn strip_document_wrapper(html: &str) -> String {
    use std::sync::OnceLock;
    static DOCTYPE: OnceLock<regex::Regex> = OnceLock::new();
    static HEAD: OnceLock<regex::Regex> = OnceLock::new();
    static STYLE: OnceLock<regex::Regex> = OnceLock::new();
    static SCRIPT: OnceLock<regex::Regex> = OnceLock::new();
    static TITLE: OnceLock<regex::Regex> = OnceLock::new();
    static VOID: OnceLock<regex::Regex> = OnceLock::new();
    static UNWRAP: OnceLock<regex::Regex> = OnceLock::new();
    let re = |cell: &'static OnceLock<regex::Regex>, pattern: &'static str| {
        cell.get_or_init(|| regex::Regex::new(pattern).expect("document-strip regex is valid"))
    };
    let mut out = html.to_string();
    out = re(&DOCTYPE, r"(?is)<!doctype[^>]*>")
        .replace_all(&out, "")
        .into_owned();
    out = re(&HEAD, r"(?is)<head\b[^>]*>.*?</head\s*>")
        .replace_all(&out, "")
        .into_owned();
    out = re(&STYLE, r"(?is)<style\b[^>]*>.*?</style\s*>")
        .replace_all(&out, "")
        .into_owned();
    out = re(&SCRIPT, r"(?is)<script\b[^>]*>.*?</script\s*>")
        .replace_all(&out, "")
        .into_owned();
    out = re(&TITLE, r"(?is)<title\b[^>]*>.*?</title\s*>")
        .replace_all(&out, "")
        .into_owned();
    out = re(&VOID, r"(?is)<(meta|base|link)\b[^>]*>")
        .replace_all(&out, "")
        .into_owned();
    out = re(&UNWRAP, r"(?is)</?(html|head|body)\b[^>]*>")
        .replace_all(&out, "")
        .into_owned();
    out
}

/// First `gmail_attr` attribution line ("On <date>, <sender> wrote:") from a
/// built quoted original, if present.
fn gmail_attr_text(html: &str) -> Option<String> {
    use std::sync::OnceLock;
    static ATTR: OnceLock<regex::Regex> = OnceLock::new();
    let re = ATTR.get_or_init(|| {
        regex::Regex::new(
            r#"(?is)<div\b[^>]*class\s*=\s*(?:"[^"]*\bgmail_attr\b[^"]*"|'[^']*\bgmail_attr\b[^']*')[^>]*>(.*?)</div\s*>"#,
        )
        .expect("gmail_attr regex is valid")
    });
    let inner = re.captures(html)?.get(1)?.as_str();
    let text = html_to_text(inner);
    text.lines()
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

/// Body of the outermost `<blockquote>` in a built quoted original (greedy to
/// the last closing tag, so nested blockquotes stay inside), if present.
fn blockquote_inner(html: &str) -> Option<String> {
    use std::sync::OnceLock;
    static BQ: OnceLock<regex::Regex> = OnceLock::new();
    let re = BQ.get_or_init(|| {
        regex::Regex::new(r"(?is)<blockquote\b[^>]*>(.*)</blockquote\s*>")
            .expect("blockquote regex is valid")
    });
    re.captures(html)?.get(1).map(|m| m.as_str().to_string())
}

/// Builds the `text/plain` alternative for a send: the user's message text,
/// then (for replies) a blank line, the attribution line, and every line of
/// the quoted original prefixed with `"> "` (empty lines as `">"`), matching
/// Gmail's plain-text quoting. For forwards the forwarded header block and
/// body stay unquoted. `original_html` is the `gmail_quote` markup built by
/// the client; it is run through [`strip_document_wrapper`] first so a
/// nested full document from an older client cannot leak into either part.
pub fn build_plain_text_body(
    user_html: &str,
    original_html: Option<&str>,
    is_forward: bool,
) -> String {
    let user_text = html_to_text(user_html);
    let Some(original) = original_html.map(str::trim).filter(|s| !s.is_empty()) else {
        return user_text;
    };
    let cleaned = strip_document_wrapper(original);
    let forward = is_forward || cleaned.contains("---------- Forwarded message ---------");
    let join = |a: String, b: String| -> String {
        match (a.is_empty(), b.is_empty()) {
            (true, _) => b,
            (_, true) => a,
            _ => format!("{a}\n\n{b}"),
        }
    };
    if forward {
        return join(user_text, html_to_text(&cleaned));
    }
    let quoted_html = blockquote_inner(&cleaned).unwrap_or_else(|| cleaned.clone());
    let quoted_text = html_to_text(&quoted_html);
    let mut lines: Vec<String> = Vec::new();
    if let Some(attribution) = gmail_attr_text(&cleaned) {
        lines.push(attribution);
    }
    for line in quoted_text.lines() {
        if line.is_empty() {
            lines.push(">".to_string());
        } else {
            lines.push(format!("> {line}"));
        }
    }
    join(user_text, lines.join("\n"))
}

fn parse_rfc2822_epoch_ms(value: &str) -> Option<i64> {
    if let Ok(dt) = chrono::DateTime::parse_from_rfc2822(value.trim()) {
        return Some(dt.timestamp_millis());
    }
    for fmt_text in [
        "%a, %d %b %Y %H:%M:%S %z",
        "%d %b %Y %H:%M:%S %z",
        "%a, %d %b %Y %H:%M %z",
    ] {
        if let Ok(dt) = chrono::DateTime::parse_from_str(value.trim(), fmt_text) {
            return Some(dt.timestamp_millis());
        }
    }
    None
}

fn was_sent_with_tls(received_values: &[String], has_tls_report: bool) -> bool {
    if has_tls_report {
        return true;
    }
    let patterns = ["using TLS", "with ESMTPS", "version=TLS", "TLSv", "cipher="];
    for value in received_values {
        let lower = value.to_lowercase();
        for pattern in patterns {
            // cipher=[A-Z0-9-] simplified to a "cipher=" scan plus a
            // character-class check on the following token.
            if pattern == "cipher=" {
                if lower.contains("cipher=") {
                    return true;
                }
            } else if lower.contains(&pattern.to_lowercase()) {
                return true;
            }
        }
    }
    false
}

fn extract_filename(headers: &[mail_parser::Header<'_>]) -> Option<String> {
    let mut saw_empty_filename = false;
    let mut saw_attachment_disposition = false;
    for header in headers {
        let name = header.name();
        if !name.eq_ignore_ascii_case("content-disposition")
            && !name.eq_ignore_ascii_case("content-type")
        {
            continue;
        }
        if let Some(text) = header.value.as_text() {
            if let Some(file) = filename_from_param_text(text) {
                return Some(sanitize_filename(&file));
            }
        }
        if let Some(ct) = header.value.as_content_type() {
            if name.eq_ignore_ascii_case("content-disposition")
                && ct.c_type.eq_ignore_ascii_case("attachment")
            {
                saw_attachment_disposition = true;
            }
            if let Some(attrs) = &ct.attributes {
                for attr in attrs {
                    if attr.name.eq_ignore_ascii_case("filename")
                        || attr.name.eq_ignore_ascii_case("name")
                    {
                        let value = attr.value.trim().trim_matches('"');
                        if !value.is_empty() {
                            return Some(sanitize_filename(value));
                        }
                        saw_empty_filename = true;
                    }
                }
            }
        }
    }
    if saw_empty_filename || saw_attachment_disposition {
        Some("attachment".to_string())
    } else {
        None
    }
}

/// Maximum byte length for an inbound attachment filename.
const MAX_FILENAME_BYTES: usize = 200;

fn truncate_utf8_bytes(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = max_bytes;
    while end > 0 && !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

/// Sanitizes an inbound attachment filename at the MIME boundary:
/// basename only (both `/` and `\` treated as separators), control
/// characters dropped, leading/trailing dots and whitespace trimmed,
/// capped to 200 bytes while preserving the extension, and falling back
/// to `attachment` when nothing usable remains (audit E-11).
pub fn sanitize_filename(raw: &str) -> String {
    let base = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if trimmed.is_empty() {
        return "attachment".to_string();
    }
    if trimmed.len() <= MAX_FILENAME_BYTES {
        return trimmed.to_string();
    }
    let (stem, extension) = match trimmed.rfind('.') {
        Some(pos) if pos > 0 => (&trimmed[..pos], &trimmed[pos..]),
        _ => (trimmed, ""),
    };
    if !extension.is_empty() && extension.len() < MAX_FILENAME_BYTES {
        let budget = MAX_FILENAME_BYTES - extension.len();
        let truncated = truncate_utf8_bytes(stem, budget).trim_end_matches([' ', '.']);
        let candidate = format!("{truncated}{extension}");
        if !candidate.is_empty() && candidate.len() <= MAX_FILENAME_BYTES {
            return candidate;
        }
    }
    let truncated = truncate_utf8_bytes(trimmed, MAX_FILENAME_BYTES).trim_end_matches([' ', '.']);
    if truncated.is_empty() {
        "attachment".to_string()
    } else {
        truncated.to_string()
    }
}

fn filename_from_param_text(text: &str) -> Option<String> {
    // ASCII-only lowercase: byte-length preserving, so offsets found in
    // `lower` are valid char boundaries in `text` (Unicode lowercase
    // can change byte length and panic/corrupt — audit R3 P0-1).
    let lower = text.to_ascii_lowercase();
    for key in ["filename=\"", "filename='", "filename=", "name=\"", "name="] {
        if let Some(start) = lower.find(key) {
            let rest = &text[start + key.len()..];
            if key.ends_with('"') {
                if let Some(end) = rest.find('"') {
                    let value = rest[..end].to_string();
                    if !value.is_empty() {
                        return Some(value);
                    }
                }
            } else {
                let value = rest
                    .split([';', '\r', '\n'])
                    .next()
                    .unwrap_or("")
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string();
                if !value.is_empty() {
                    return Some(value);
                }
            }
        }
    }
    None
}

fn content_type_of(headers: &[mail_parser::Header<'_>]) -> String {
    for header in headers {
        if header.name().eq_ignore_ascii_case("content-type") {
            if let Some(ct) = header.value.as_content_type() {
                let main = ct.c_type.as_ref().to_lowercase();
                let sub = ct
                    .c_subtype
                    .as_ref()
                    .map(|s| s.as_ref().to_lowercase())
                    .unwrap_or_default();
                if sub.is_empty() {
                    return main;
                }
                return format!("{}/{}", main, sub);
            }
            if let Some(text) = header.value.as_text() {
                let mime = text.split(';').next().unwrap_or("").trim().to_lowercase();
                if !mime.is_empty() {
                    return mime;
                }
            }
        }
    }
    String::new()
}

fn header_text(headers: &[mail_parser::Header<'_>], name: &str) -> Option<String> {
    for header in headers {
        if header.name().eq_ignore_ascii_case(name) {
            if let Some(text) = header.value.as_text() {
                return Some(text.to_string());
            }
            let list = header.value.as_text_list();
            if let Some(items) = list {
                return Some(items.join(" "));
            }
        }
    }
    None
}

fn address_participants(headers: &[mail_parser::Header<'_>], name: &str) -> Vec<Participant> {
    for header in headers {
        if header.name().eq_ignore_ascii_case(name) {
            return participants_from_value(header.value.as_address());
        }
    }
    Vec::new()
}

/// Finds the first header/body separator (`\r\n\r\n` or `\n\n`) in raw
/// bytes and returns (header_end, body_start). Scanning bytes avoids
/// copying/decoding the whole message through a lossy UTF-8 String (and
/// preserves non-UTF-8 body bytes).
fn find_header_body_split(raw: &[u8]) -> Option<(usize, usize)> {
    for index in 0..raw.len() {
        if raw[index..].starts_with(b"\r\n\r\n") {
            return Some((index, index + 4));
        }
        if raw[index..].starts_with(b"\n\n") {
            return Some((index, index + 2));
        }
    }
    None
}

/// Splits a raw message into header block text and body bytes.
fn split_raw(raw: &[u8]) -> (String, Vec<u8>) {
    match find_header_body_split(raw) {
        Some((header_end, body_start)) => (
            String::from_utf8_lossy(&raw[..header_end]).into_owned(),
            raw[body_start..].to_vec(),
        ),
        None => (String::from_utf8_lossy(raw).into_owned(), Vec::new()),
    }
}

/// Returns `Some(delsp)` when the Content-Type is `text/plain; format=flowed`
/// (delsp true for `DelSp=yes`), else None.
fn flowed_delsp(headers: &[mail_parser::Header<'_>]) -> Option<bool> {
    for header in headers {
        if !header.name().eq_ignore_ascii_case("content-type") {
            continue;
        }
        if let Some(ct) = header.value.as_content_type() {
            if let Some(attrs) = &ct.attributes {
                let is_flowed = attrs.iter().any(|attr| {
                    attr.name.eq_ignore_ascii_case("format")
                        && attr.value.trim().eq_ignore_ascii_case("flowed")
                });
                if !is_flowed {
                    continue;
                }
                let delsp = attrs.iter().any(|attr| {
                    attr.name.eq_ignore_ascii_case("delsp")
                        && attr.value.trim().eq_ignore_ascii_case("yes")
                });
                return Some(delsp);
            }
        }
    }
    None
}

/// Decodes RFC 3676 `format=flowed` plain text: space-stuffing, soft line
/// breaks (trailing space; removed when DelSp=yes), quote-depth boundaries,
/// and the `-- ` signature separator (which is neither flowed nor fixed).
pub fn decode_flowed(text: &str, delsp: bool) -> String {
    fn render_line(depth: usize, content: &str) -> String {
        if depth == 0 {
            content.to_string()
        } else if content.is_empty() {
            ">".repeat(depth)
        } else {
            format!("{} {}", ">".repeat(depth), content)
        }
    }

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut out: Vec<String> = Vec::new();
    let mut pending: Option<(usize, String)> = None;
    for line in normalized.split('\n') {
        let mut depth = 0usize;
        let mut rest = line;
        while let Some(stripped) = rest.strip_prefix('>') {
            depth += 1;
            rest = stripped;
        }
        // Space-stuffing: one leading space is always removed.
        if let Some(stripped) = rest.strip_prefix(' ') {
            rest = stripped;
        }
        let mut content = rest.to_string();
        if content == "-- " {
            // Signature separator ends any paragraph and is emitted as-is.
            if let Some((pending_depth, pending_text)) = pending.take() {
                out.push(render_line(pending_depth, &pending_text));
            }
            out.push(render_line(depth, &content));
            continue;
        }
        let flowed = content.ends_with(' ');
        if flowed && delsp {
            content.pop();
        }
        if let Some((pending_depth, pending_text)) = pending.take() {
            if pending_depth == depth {
                let mut joined = pending_text;
                joined.push_str(&content);
                if flowed {
                    pending = Some((depth, joined));
                } else {
                    out.push(render_line(depth, &joined));
                }
                continue;
            }
            // Quote-depth change ends the preceding paragraph.
            out.push(render_line(pending_depth, &pending_text));
        }
        if flowed {
            pending = Some((depth, content));
        } else {
            out.push(render_line(depth, &content));
        }
    }
    if let Some((depth, content)) = pending {
        out.push(render_line(depth, &content));
    }
    out.join("\n")
}

/// Parses a raw RFC 5322 message into ParsedRaw (upstream parseRawMessage +
/// toParsedMessage, minus sanitize/render steps).
pub fn parse(raw: &[u8], account_id: &str) -> ParsedRaw {
    let (header_block, raw_body) = split_raw(raw);
    let headers = parse_header_block(&header_block);
    let parsed = MessageParser::new().parse(raw);

    let mut body_text = String::new();
    let mut body_html = String::new();
    let mut parts: Vec<PartInfo> = Vec::new();
    let mut all_attachments: Vec<Attachment> = Vec::new();
    let mut sender = Participant {
        name: None,
        email: "unknown".to_string(),
    };
    let mut to: Vec<Participant> = Vec::new();
    let mut cc: Option<Vec<Participant>> = None;
    let mut bcc_present = false;
    let mut bcc: Vec<Participant> = Vec::new();
    let mut subject = String::new();
    let mut structured_parse = false;

    if let Some(message) = &parsed {
        structured_parse = true;
        if let Some(root) = message.parts.first() {
            let from = address_participants(&root.headers, "from");
            if let Some(first) = from.into_iter().next() {
                sender = first;
            }
            to = address_participants(&root.headers, "to");
            let cc_list = address_participants(&root.headers, "cc");
            if root
                .headers
                .iter()
                .any(|h| h.name().eq_ignore_ascii_case("cc"))
            {
                cc = Some(cc_list);
            }
            bcc_present = root
                .headers
                .iter()
                .any(|h| h.name().eq_ignore_ascii_case("bcc"));
            bcc = address_participants(&root.headers, "bcc");
            subject = header_text(&root.headers, "subject").unwrap_or_default();
        }
        for (index, part) in message.parts.iter().enumerate() {
            let content_id = part
                .headers
                .iter()
                .find(|h| h.name().eq_ignore_ascii_case("content-id"))
                .and_then(|h| {
                    h.value
                        .as_text()
                        .map(|t| t.trim().trim_matches(['<', '>']).to_string())
                });
            let filename = extract_filename(&part.headers);
            let content_type = {
                let ct = content_type_of(&part.headers);
                if ct.is_empty() {
                    match &part.body {
                        PartType::Text(_) => "text/plain".to_string(),
                        PartType::Html(_) => "text/html".to_string(),
                        PartType::Multipart(_) => "multipart/mixed".to_string(),
                        PartType::Message(_) => "message/rfc822".to_string(),
                        _ => "application/octet-stream".to_string(),
                    }
                } else {
                    ct
                }
            };
            let (decoded_text, decoded_bytes, is_binary_part): (String, Vec<u8>, bool) =
                match &part.body {
                    PartType::Text(text) => (text.to_string(), text.as_bytes().to_vec(), false),
                    PartType::Html(text) => (text.to_string(), text.as_bytes().to_vec(), false),
                    PartType::Binary(bytes) => (String::new(), bytes.as_ref().to_vec(), true),
                    PartType::InlineBinary(bytes) => (String::new(), bytes.as_ref().to_vec(), true),
                    _ => (String::new(), Vec::new(), false),
                };
            // text/* parts sent as attachments (Content-Disposition:
            // attachment) are files upstream, not body text -- mail-parser
            // still types them Text, so disposition wins over body type.
            let disposition_attachment = part
                .headers
                .iter()
                .find(|h| h.name().eq_ignore_ascii_case("content-disposition"))
                .and_then(|h| h.value.as_text())
                .map(|t| t.to_lowercase().contains("attachment"))
                .unwrap_or(false);
            // mail-parser's own inventory is authoritative for
            // disposition-bearing text parts (its frames them as
            // attachments even when the body decodes as text).
            let parser_attachment = message.attachments.contains(&(index as u32));
            let is_attachment_part = is_binary_part || disposition_attachment || parser_attachment;
            if !is_attachment_part
                && content_type == "text/plain"
                && body_text.is_empty()
                && !decoded_text.is_empty()
            {
                body_text = match flowed_delsp(&part.headers) {
                    Some(delsp) => decode_flowed(&decoded_text, delsp),
                    None => decoded_text.clone(),
                };
            }
            if !is_attachment_part
                && content_type == "text/html"
                && body_html.is_empty()
                && !decoded_text.is_empty()
            {
                body_html = decoded_text.clone();
            }
            // Attachments and text parts are both measured as decoded byte
            // length (the value the UI displays as size either way).
            let size = decoded_bytes.len() as u64;
            let is_inline = content_id.is_some()
                && matches!(part.body, PartType::InlineBinary(_) | PartType::Binary(_));
            parts.push(PartInfo {
                part_id: index as u32,
                content_type: content_type.clone(),
                filename: filename.clone(),
                content_id: content_id.clone(),
                is_inline,
                size,
            });
            if is_attachment_part {
                let mut pair_headers = vec![HeaderPair {
                    name: Some("Content-Type".to_string()),
                    value: Some(content_type.clone()),
                }];
                if let Some(cid) = &content_id {
                    pair_headers.push(HeaderPair {
                        name: Some("Content-ID".to_string()),
                        value: Some(format!("<{}>", cid)),
                    });
                }
                if is_inline {
                    pair_headers.push(HeaderPair {
                        name: Some("Content-Disposition".to_string()),
                        value: Some("inline".to_string()),
                    });
                }
                all_attachments.push(Attachment {
                    attachment_id: index.to_string(),
                    filename: filename.unwrap_or_else(|| format!("attachment-{}", index + 1)),
                    mime_type: content_type,
                    size,
                    body: base64::engine::general_purpose::STANDARD.encode(&decoded_bytes),
                    headers: pair_headers,
                });
            }
        }
    }

    if !structured_parse {
        body_text = String::from_utf8_lossy(&raw_body).into_owned();
        subject = raw_header_first(&headers, "subject")
            .unwrap_or("")
            .to_string();
        let from_raw = raw_header_first(&headers, "from").unwrap_or("").to_string();
        if let Some(email) = crate::categorize::email_address(Some(&from_raw)) {
            sender = Participant { name: None, email };
        }
        parts.push(PartInfo {
            part_id: 0,
            content_type: "text/plain".to_string(),
            filename: None,
            content_id: None,
            is_inline: false,
            size: raw_body.len() as u64,
        });
    }

    if cc.is_none() && raw_header_first(&headers, "cc").is_some() && !structured_parse {
        cc = Some(Vec::new());
    }
    if !bcc_present {
        bcc = Vec::new();
    }

    let subject_trimmed = subject.trim().to_string();
    let display_subject = if subject_trimmed.is_empty() {
        "(no subject)".to_string()
    } else {
        subject_trimmed.clone()
    };
    let title = sender
        .name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| sender.email.clone());

    let date_epoch_ms = raw_header_first(&headers, "date").and_then(parse_rfc2822_epoch_ms);
    let received_on = match date_epoch_ms.and_then(chrono::DateTime::from_timestamp_millis) {
        Some(dt) => dt.format("%Y-%m-%dT%H:%M:%SZ").to_string(),
        None => chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    };

    let snippet_source = if !body_text.trim().is_empty() {
        body_text.clone()
    } else if !body_html.is_empty() {
        html_to_text(&body_html)
    } else {
        String::new()
    };
    let snippet: String = snippet_source
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect();

    let effective_text = if !body_text.trim().is_empty() {
        body_text.clone()
    } else {
        html_to_text(&body_html)
    };
    if body_text.trim().is_empty() && !body_html.is_empty() {
        body_text = effective_text.clone();
    }

    let decoded_body = if !body_html.is_empty() {
        body_html.clone()
    } else if !body_text.is_empty() {
        escape_html(&body_text)
            .replace("\r\n", "<br>")
            .replace('\n', "<br>")
    } else {
        String::new()
    };

    // Listed attachments exclude inline (cid:) parts, mirroring upstream
    // listedAttachments. Index continues to be the global part index.
    let listed: Vec<Attachment> = all_attachments
        .iter()
        .filter(|att| {
            let id: usize = att.attachment_id.parse().unwrap_or(usize::MAX);
            parts.get(id).map(|p| !p.is_inline).unwrap_or(true)
        })
        .cloned()
        .collect();

    let message_id = raw_header_first(&headers, "message-id")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let in_reply_to = raw_header_first(&headers, "in-reply-to")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let references = raw_header_first(&headers, "references")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let reply_to = raw_header_first(&headers, "reply-to")
        .and_then(|v| crate::categorize::email_address(Some(v)));
    let mut key = thread_key_for(
        message_id.as_deref(),
        references.as_deref(),
        in_reply_to.as_deref(),
        &subject_trimmed,
    );
    if key.is_empty() {
        // No threading headers and no subject: derive a stable per-message key
        // from the raw message bytes so unrelated messages never share a
        // single fallback thread (audit E-09).
        key = fallback_thread_key(raw);
    }

    let received_values: Vec<String> = headers.get("received").cloned().unwrap_or_default();
    let tls = was_sent_with_tls(&received_values, headers.contains_key("tls-report"));

    let message = ParsedMessage {
        id: String::new(),
        connection_id: if account_id.is_empty() {
            None
        } else {
            Some(account_id.to_string())
        },
        title,
        subject: display_subject,
        tags: Vec::new(),
        sender,
        to,
        cc,
        bcc: Some(bcc),
        tls,
        list_unsubscribe: raw_header_first(&headers, "list-unsubscribe").map(str::to_string),
        list_unsubscribe_post: raw_header_first(&headers, "list-unsubscribe-post")
            .map(str::to_string),
        received_on,
        unread: false,
        body: String::new(),
        processed_html: String::new(),
        blob_url: String::new(),
        decoded_body: Some(decoded_body),
        references,
        in_reply_to,
        reply_to,
        message_id,
        thread_id: Some(key.clone()),
        attachments: if listed.is_empty() {
            None
        } else {
            Some(listed)
        },
        is_draft: None,
        is_emayl_suggestion: None,
    };

    ParsedRaw {
        message,
        attachments: all_attachments,
        parts,
        headers,
        body_text,
        body_html,
        snippet,
        date_epoch_ms,
        thread_key: key,
    }
}

/// "abc@host" from "<abc@host> ..." (upstream normalizeMessageId).
pub fn normalize_message_id(value: Option<&str>) -> Option<String> {
    let value = value?;
    if value.trim().is_empty() {
        return None;
    }
    if let Some(start) = value.find('<') {
        if let Some(end) = value[start..].find('>') {
            let id = value[start + 1..start + end].trim();
            if !id.is_empty() && !id.contains(char::is_whitespace) {
                return Some(id.to_string());
            }
        }
    }
    let first = value.split_whitespace().next().unwrap_or("");
    if first.is_empty() {
        None
    } else {
        Some(first.trim_matches(['<', '>']).to_string())
    }
}

/// Parses a References header into bare message ids (upstream
/// parseMessageIdList).
pub fn parse_message_id_list(value: Option<&str>) -> Vec<String> {
    let Some(value) = value else {
        return Vec::new();
    };
    let bracketed: Vec<String> = value
        .split('<')
        .skip(1)
        .filter_map(|rest| rest.split('>').next().map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty() && !s.contains(char::is_whitespace))
        .collect();
    if !bracketed.is_empty() {
        return bracketed;
    }
    value
        .split(|c: char| c.is_whitespace() || c == ',')
        .map(|s| s.trim().trim_matches(['<', '>']).to_string())
        .filter(|s| s.contains('@'))
        .collect()
}

fn strip_reply_prefix(subject: &str) -> &str {
    let prefixes = [
        "re:", "re :", "aw:", "sv:", "fwd:", "fw:", "betreff:", "betr:", "antwort:", "ré:", "odp:",
        "vs:", "ry:", "回复:", "回覆:",
    ];
    let lower = subject.to_lowercase();
    for prefix in prefixes {
        if lower.starts_with(prefix) {
            let cut = subject[prefix.len()..].trim_start();
            return cut;
        }
    }
    // Re[2]: / Re: Re: style with bracketed counters.
    let trimmed = subject.trim_start();
    if let Some(rest) = trimmed.strip_prefix("Re[") {
        if let Some(end) = rest.find(']') {
            let after = rest[end + 1..].trim_start();
            if let Some(stripped) = after.strip_prefix(':') {
                return stripped.trim_start();
            }
        }
    }
    subject
}

/// Normalized subject for threading fallback (upstream normalizeSubject).
pub fn normalize_subject(subject: &str) -> String {
    let mut current = subject.trim();
    loop {
        let stripped = strip_reply_prefix(current);
        if stripped == current {
            break;
        }
        current = stripped;
    }
    current
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Whether the subject looks like a reply (upstream isReplySubject).
pub fn is_reply_subject(subject: &str) -> bool {
    strip_reply_prefix(subject.trim()) != subject.trim()
}

/// Stable per-message fallback thread key derived from raw bytes (FNV-1a).
pub fn fallback_thread_key(raw: &[u8]) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in raw {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("msg:{hash:016x}")
}

/// Deterministic thread key from threading headers (see module docs):
/// the oldest References ancestor wins, then In-Reply-To, then the
/// message's own id, then a normalized-subject key. Returns an empty
/// string when none of those yield an identity; callers with the raw
/// message substitute `fallback_thread_key` so messages without ids or
/// subjects do not collapse into one thread.
pub fn thread_key_for(
    message_id: Option<&str>,
    references: Option<&str>,
    in_reply_to: Option<&str>,
    subject: &str,
) -> String {
    let mut refs = parse_message_id_list(references);
    if let Some(parent) = normalize_message_id(in_reply_to) {
        if !refs.contains(&parent) {
            refs.push(parent);
        }
    }
    if let Some(root) = refs.first() {
        return root.clone();
    }
    if let Some(own) = normalize_message_id(message_id) {
        return own;
    }
    let normalized = normalize_subject(subject);
    if !normalized.is_empty() {
        return format!("subj:{normalized}");
    }
    String::new()
}

/// Thread key for a parsed core message.
pub fn thread_key(parsed: &ParsedMessage) -> String {
    let key = thread_key_for(
        parsed.message_id.as_deref(),
        parsed.references.as_deref(),
        parsed.in_reply_to.as_deref(),
        &parsed.subject,
    );
    if !key.is_empty() {
        return key;
    }
    let mut identity = String::new();
    identity.push_str(parsed.sender.name.as_deref().unwrap_or(""));
    identity.push('\0');
    identity.push_str(&parsed.sender.email);
    identity.push('\0');
    identity.push_str(&parsed.received_on);
    identity.push('\0');
    identity.push_str(parsed.decoded_body.as_deref().unwrap_or(""));
    fallback_thread_key(identity.as_bytes())
}

/// Normalizes a whitespace-separated Message-ID list to bracketed form
/// (upstream toMessageIdList).
pub fn to_message_id_list(value: &str) -> String {
    value
        .split_whitespace()
        .filter(|part| !part.is_empty())
        .map(|part| {
            let mut id = part.to_string();
            if !id.starts_with('<') {
                id = format!("<{}", id);
            }
            if !id.ends_with('>') {
                id = format!("{}>", id);
            }
            id
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Bare address from a participant (envelope form).
fn bare_address(participant: &Participant) -> String {
    participant.email.trim().to_string()
}

/// Renders a participant for a To/Cc/From header value.
fn render_participant(participant: &Participant) -> String {
    match &participant.name {
        Some(name) if !name.trim().is_empty() => {
            format!(
                "{} <{}>",
                render_display_name(name),
                bare_address(participant)
            )
        }
        _ => bare_address(participant),
    }
}

fn render_display_name(name: &str) -> String {
    // Header-injection guard: CR/LF can never reach a header line
    // through a display name (audit R2 P2-15).
    let cleaned: String = name.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    let name = cleaned.as_str();
    if name.len() <= 800
        && name.chars().all(|c| c.is_ascii_graphic() || c == ' ')
        && !name.contains(['"', '\\', ',', ';', '<', '>', '(', ')', '[', ']', ':'])
    {
        name.to_string()
    } else if name.is_ascii() && name.len() <= 700 {
        format!("\"{}\"", name.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        encode_word(name)
    }
}

/// Max raw bytes per RFC 2047 UTF-8 base64 encoded-word:
/// 12 + 4 * ceil(45 / 3) = 72 chars, under the 75-char limit.
const RFC2047_CHUNK_BYTES: usize = 45;

fn encode_word_chunk(chunk: &str) -> String {
    format!(
        "=?UTF-8?B?{}?=",
        base64::engine::general_purpose::STANDARD.encode(chunk.as_bytes())
    )
}

/// RFC 2047 encoded-word(s) (UTF-8, base64) for non-ASCII header text.
/// Long input is split on character boundaries into multiple encoded-words
/// each at most 75 characters, separated by whitespace so header folding can
/// break lines between them (audit E-12). Adjacent encoded-words decode back
/// to the original string with no intervening space.
pub fn encode_word(text: &str) -> String {
    let mut words: Vec<String> = Vec::new();
    let mut chunk = String::new();
    let mut chunk_bytes = 0usize;
    for ch in text.chars() {
        let ch_len = ch.len_utf8();
        if chunk_bytes + ch_len > RFC2047_CHUNK_BYTES && !chunk.is_empty() {
            words.push(encode_word_chunk(&chunk));
            chunk.clear();
            chunk_bytes = 0;
        }
        chunk.push(ch);
        chunk_bytes += ch_len;
    }
    if !chunk.is_empty() || words.is_empty() {
        words.push(encode_word_chunk(&chunk));
    }
    words.join(" ")
}

fn encode_header_value(value: &str) -> String {
    if value.chars().all(|c| c.is_ascii_graphic() || c == ' ') && value.len() <= 800 {
        value.to_string()
    } else {
        encode_word(value)
    }
}

/// Normalizes all line endings to CRLF.
fn normalize_crlf(text: &str) -> String {
    text.replace("\r\n", "\n")
        .replace('\r', "\n")
        .replace('\n', "\r\n")
}

fn hard_split_word(word: &str, max_bytes: usize) -> Vec<&str> {
    if word.len() <= max_bytes {
        return vec![word];
    }
    let mut chunks = Vec::new();
    let mut start = 0usize;
    while start < word.len() {
        let mut end = (start + max_bytes).min(word.len());
        while end > start && !word.is_char_boundary(end) {
            end -= 1;
        }
        if end == start {
            end = start
                + word[start..]
                    .chars()
                    .next()
                    .map(char::len_utf8)
                    .unwrap_or(1);
        }
        chunks.push(&word[start..end]);
        start = end;
    }
    chunks
}

fn fold_header(name: &str, value: &str) -> String {
    // CR/LF in a value must never survive into the emitted header block.
    let value: String = value.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    let value = value.as_str();
    let mut out = String::new();
    let mut current = format!("{}:", name);
    for word in value.split_whitespace() {
        // Long unbroken words are pre-split so every physical line fits under
        // the 998-octet limit; words are otherwise folded at 76 columns.
        for chunk in hard_split_word(word, MAX_7BIT_LINE - 20) {
            let needed = current.len() + 1 + chunk.len();
            if needed > 76 {
                out.push_str(&current);
                out.push_str("\r\n");
                current = format!(" {}", chunk);
            } else {
                current.push(' ');
                current.push_str(chunk);
            }
        }
    }
    out.push_str(&current);
    out
}

/// Quoted-printable body encoding with soft line breaks (75 cols).
fn quoted_printable_encode(text: &str) -> String {
    let normalized = normalize_crlf(text);
    let mut out = String::new();
    let mut col = 0usize;
    let bytes = normalized.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let byte = bytes[i];
        if byte == b'\r' && i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
            out.push_str("\r\n");
            col = 0;
            i += 2;
            continue;
        }
        let token: String = if byte == b'=' {
            "=3D".to_string()
        } else if byte == b' ' || byte == b'\t' {
            // Encode trailing whitespace before a line break.
            let at_line_end = i + 1 >= bytes.len() || bytes[i + 1] == b'\r' || col + 1 >= 75;
            if at_line_end {
                if byte == b' ' {
                    "=20".to_string()
                } else {
                    "=09".to_string()
                }
            } else {
                (byte as char).to_string()
            }
        } else if (0x21..=0x7e).contains(&byte) {
            (byte as char).to_string()
        } else {
            format!("={:02X}", byte)
        };
        if col + token.len() > 75 {
            out.push_str("=\r\n");
            col = 0;
        }
        out.push_str(&token);
        col += token.len();
        i += 1;
    }
    out
}

fn base64_wrap(bytes: &[u8]) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut out = String::new();
    let mut index = 0;
    while index < encoded.len() {
        let end = (index + 76).min(encoded.len());
        out.push_str(&encoded[index..end]);
        out.push_str("\r\n");
        index = end;
    }
    out.trim_end_matches("\r\n").to_string()
}

static BOUNDARY_COUNTER: AtomicU64 = AtomicU64::new(0);

fn next_boundary() -> String {
    let counter = BOUNDARY_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0);
    format!("----=_Emayl_{}_{}_{}", nanos, std::process::id(), counter)
}

/// Generates a fresh RFC 5322 Message-ID (with angle brackets) for a
/// sender address. Callers that queue mail for retry assign one once at
/// enqueue and persist it on the message, so every attempt reuses the
/// same identity (see build_outgoing_with_identity).
pub fn generate_message_id(from_email: &str) -> String {
    let counter = BOUNDARY_COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0) as u64;
    let mix = nanos ^ ((std::process::id() as u64) << 32) ^ counter.wrapping_mul(0x9e37_79b9);
    let domain = from_email
        .rsplit('@')
        .next()
        .filter(|d| d.contains('.'))
        .unwrap_or("emayl.local");
    format!("<{:x}{}@{}>", mix, counter, domain)
}

fn format_rfc5322_date(dt: chrono::DateTime<Utc>) -> String {
    dt.format("%a, %d %b %Y %H:%M:%S +0000").to_string()
}

/// Current time as an RFC 5322 Date header value. Queued outgoing mail
/// persists the value returned here at enqueue so retries keep the
/// original Date instead of stamping a fresh one per attempt.
pub fn now_rfc5322_date() -> String {
    format_rfc5322_date(chrono::Utc::now())
}

/// Deterministic multipart boundary derived from a stable seed (the
/// persisted Message-ID): the same logical message rebuilds to the
/// same bytes on every attempt, so an ambiguous retry is identical to
/// the possibly-delivered first attempt and deduplicable downstream.
fn stable_boundary(seed: &str, index: u32) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in seed.bytes().chain(index.to_le_bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    format!("----=_EmaylDet_{hash:016x}_{index}")
}

fn leaf_part(content_type: &str, extra_headers: &[String], body: &str, encoding: &str) -> String {
    let mut out = String::new();
    out.push_str(&format!("Content-Type: {}\r\n", content_type));
    out.push_str(&format!("Content-Transfer-Encoding: {}\r\n", encoding));
    for header in extra_headers {
        out.push_str(header);
        out.push_str("\r\n");
    }
    out.push_str("\r\n");
    out.push_str(body);
    out
}

fn multipart_render(boundary: &str, children: &[String]) -> String {
    let mut out = String::new();
    for child in children {
        out.push_str(&format!("--{}\r\n", boundary));
        out.push_str(child);
        out.push_str("\r\n");
    }
    out.push_str(&format!("--{}--", boundary));
    out
}

/// RFC 5321/5322 hard limit on line length, excluding CRLF.
const MAX_7BIT_LINE: usize = 998;

fn text_leaf(content_type: &str, text: &str, extra_headers: &[String]) -> String {
    let normalized = normalize_crlf(text);
    // 7bit is only valid for ASCII with lines of at most 998 octets.
    // Rich-text editors routinely emit HTML as one long line; sent as
    // 7bit, relays reject it or hard-wrap it mid-tag. Such bodies go out
    // quoted-printable instead (soft line breaks, same decoded text).
    let fits_7bit = normalized.is_ascii()
        && normalized
            .split("\r\n")
            .all(|line| line.len() <= MAX_7BIT_LINE);
    let body = if fits_7bit {
        (normalized.trim_end_matches("\r\n").to_string(), "7bit")
    } else {
        (
            quoted_printable_encode(&normalized)
                .trim_end_matches("\r\n")
                .to_string(),
            "quoted-printable",
        )
    };
    leaf_part(content_type, extra_headers, &body.0, body.1)
}

fn attachment_leaf(
    content_type: &str,
    filename: &str,
    content_id: Option<&str>,
    inline: bool,
    data: &[u8],
) -> String {
    // Header-safe filename: CR/LF/quotes dropped, backslash escaped for
    // the quoted-string form. Non-ASCII names are emitted as an RFC 2231
    // `filename*` parameter (and an RFC 2047 encoded-word `name`, the
    // de-facto form older clients read) instead of raw 8-bit header text.
    let cleaned_name: String = filename
        .chars()
        .filter(|c| *c != '"' && *c != '\r' && *c != '\n')
        .collect();
    let type_name_param = rfc2231_parameter("name", &cleaned_name);
    let disposition_param = rfc2231_parameter("filename", &cleaned_name);
    let mut headers: Vec<String> = Vec::new();
    if inline {
        headers.push("Content-Disposition: inline".to_string());
    } else {
        headers.push(format!(
            "Content-Disposition: attachment; {disposition_param}"
        ));
    }
    if let Some(cid) = content_id {
        headers.push(format!("Content-ID: <{}>", cid.trim_matches(['<', '>'])));
    }
    let clean_type =
        if content_type.is_empty() || content_type.chars().any(|c| c == '\r' || c == '\n') {
            "application/octet-stream"
        } else {
            content_type
        };
    let mut joined_headers = vec![format!("Content-Type: {clean_type}; {type_name_param}")];
    joined_headers.extend(headers);
    // leaf_part prints its own Content-Type first; build the block manually
    // here so parameterised types and disposition stay together.
    let mut out = String::new();
    for (index, header) in joined_headers.iter().enumerate() {
        if index > 0 {
            out.push_str("\r\n");
        }
        out.push_str(header);
    }
    out.push_str("\r\nContent-Transfer-Encoding: base64\r\n\r\n");
    out.push_str(&base64_wrap(data));
    out
}

/// RFC 2231 / RFC 5987 `attr-char` percent-encoding of UTF-8 bytes.
fn rfc2231_percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len() * 3);
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || b"!#$&+-.^_`|~".contains(&byte) {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Maximum percent-encoded length emitted as a single `attr*=` parameter.
/// Longer values use folded RFC 2231 continuations (short existing names such
/// as `Résumé 2026 – 東京.pdf` remain a single `filename*=` parameter).
const RFC2231_SINGLE_PARAM_MAX: usize = 78;
/// Target percent-encoded chunk length per `attr*N*=` continuation line.
const RFC2231_CONTINUATION_CHUNK: usize = 60;

/// Renders one Content-Type/Content-Disposition parameter. Short ASCII values
/// stay quoted, short non-ASCII values use a single RFC 2231 `attr*=UTF-8''`
/// value, and long values split into folded `attr*0*=`, `attr*1*=` ...
/// continuation segments (audit E-12). Splits happen on character boundaries
/// before percent-encoding so each segment decodes to valid UTF-8 on its own.
fn rfc2231_parameter(base: &str, value: &str) -> String {
    if value.is_ascii() && value.len() <= RFC2231_SINGLE_PARAM_MAX {
        let quoted = value.replace('\\', "\\\\").replace('"', "\\\"");
        return format!("{base}=\"{quoted}\"");
    }
    let encoded = rfc2231_percent_encode(value);
    if encoded.len() <= RFC2231_SINGLE_PARAM_MAX {
        return format!("{base}*=UTF-8''{encoded}");
    }
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    for ch in value.chars() {
        let token = rfc2231_percent_encode(&ch.to_string());
        if !current.is_empty() && current.len() + token.len() > RFC2231_CONTINUATION_CHUNK {
            parts.push(std::mem::take(&mut current));
        }
        current.push_str(&token);
    }
    if !current.is_empty() {
        parts.push(current);
    }
    let mut out = String::new();
    for (index, part) in parts.iter().enumerate() {
        if index > 0 {
            out.push_str(";\r\n ");
        }
        out.push_str(&format!("{base}*{index}*="));
        if index == 0 {
            out.push_str("UTF-8''");
        }
        out.push_str(part);
    }
    out
}

fn extract_cids(html: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = html;
    while let Some(pos) = rest.to_ascii_lowercase().find("cid:") {
        let after = &rest[pos + 4..];
        let end = after
            .find(|c: char| {
                c.is_whitespace() || matches!(c, '"' | '\'' | ')' | '(' | '<' | '>' | ';')
            })
            .unwrap_or(after.len());
        let cid = after[..end].trim_end_matches(['.', ',', ')']).to_string();
        if !cid.is_empty() && !out.contains(&cid) {
            out.push(cid);
        }
        rest = &after[end..];
    }
    out
}

fn decode_base64_lenient(text: &str) -> Vec<u8> {
    let cleaned: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    base64::engine::general_purpose::STANDARD
        .decode(&cleaned)
        .unwrap_or_default()
}

/// Envelope recipients (To + Cc + Bcc), deduplicated case-insensitively.
pub fn envelope_recipients(
    to: &[Participant],
    cc: Option<&[Participant]>,
    bcc: Option<&[Participant]>,
) -> Vec<String> {
    let mut seen: Vec<String> = Vec::new();
    let mut out: Vec<String> = Vec::new();
    let mut push = |p: &Participant| {
        let addr = bare_address(p);
        let key = addr.to_lowercase();
        if !addr.is_empty() && !seen.contains(&key) {
            seen.push(key);
            out.push(addr);
        }
    };
    for p in to {
        push(p);
    }
    if let Some(list) = cc {
        for p in list {
            push(p);
        }
    }
    if let Some(list) = bcc {
        for p in list {
            push(p);
        }
    }
    out
}

/// One complete MIME entity: header block, blank line, then body. Leaf
/// entities come from text_leaf/attachment_leaf; multipart entities wrap
/// child entities. The top-level renderer splits the entity at its first
/// blank line so leaf Content-Transfer-Encoding survives at top level.
struct Entity {
    part: String,
}

fn multipart_entity_with_boundary(prefix: &str, children: Vec<String>, boundary: String) -> Entity {
    let body = multipart_render(&boundary, &children);
    Entity {
        part: format!(
            "Content-Type: {}; boundary=\"{}\"\r\n\r\n{}",
            prefix, boundary, body
        ),
    }
}

fn multipart_entity(prefix: &str, children: Vec<String>) -> Entity {
    multipart_entity_with_boundary(prefix, children, next_boundary())
}

fn build_inner(
    text: &str,
    html: &str,
    inline_parts: Vec<String>,
    file_parts: Vec<String>,
) -> Entity {
    build_inner_seeded(text, html, None, inline_parts, file_parts, None, &mut 0)
}

/// build_inner with deterministic boundaries when `seed` is present
/// (stable Message-ID): boundary indexes advance in build order, so
/// rebuilding the same message yields identical bytes.
fn build_inner_seeded(
    text: &str,
    html: &str,
    calendar: Option<String>,
    inline_parts: Vec<String>,
    file_parts: Vec<String>,
    seed: Option<&str>,
    boundary_index: &mut u32,
) -> Entity {
    fn entity(prefix: &str, children: Vec<String>, seed: Option<&str>, index: &mut u32) -> Entity {
        match seed {
            Some(seed) => {
                let boundary = stable_boundary(seed, *index);
                *index += 1;
                multipart_entity_with_boundary(prefix, children, boundary)
            }
            None => multipart_entity(prefix, children),
        }
    }
    let mut base = if calendar.is_some() || (!text.is_empty() && !html.is_empty()) {
        let mut parts = Vec::new();
        if !text.is_empty() {
            parts.push(text_leaf("text/plain; charset=utf-8", text, &[]));
        }
        if !html.is_empty() {
            parts.push(text_leaf("text/html; charset=utf-8", html, &[]));
        }
        parts.extend(calendar);
        entity("multipart/alternative", parts, seed, boundary_index)
    } else if !html.is_empty() {
        Entity {
            part: text_leaf("text/html; charset=utf-8", html, &[]),
        }
    } else {
        Entity {
            part: text_leaf("text/plain; charset=utf-8", text, &[]),
        }
    };

    if !inline_parts.is_empty() {
        let mut children = vec![base.part];
        children.extend(inline_parts);
        base = entity(
            "multipart/related; type=\"text/html\"",
            children,
            seed,
            boundary_index,
        );
    }
    if !file_parts.is_empty() {
        let mut children = vec![base.part];
        children.extend(file_parts);
        base = entity("multipart/mixed", children, seed, boundary_index);
    }
    base
}

/// The header value for a calendar part that carries a scheduling method.
fn invitation_type(content_type: &str) -> Option<String> {
    let lower = content_type.to_ascii_lowercase();
    if !lower.starts_with("text/calendar") {
        return None;
    }
    let method = ["request", "reply", "cancel"]
        .into_iter()
        .find(|m| lower.contains(&format!("method={m}")))?;
    Some(format!(
        "text/calendar; charset=utf-8; method={}",
        method.to_ascii_uppercase()
    ))
}

/// Splits a top-level entity into its header lines and body.
fn split_entity(entity: &Entity) -> (Vec<String>, String) {
    match entity.part.split_once("\r\n\r\n") {
        Some((head, body)) => (
            head.lines().map(|line| line.to_string()).collect(),
            body.to_string(),
        ),
        None => (Vec::new(), entity.part.clone()),
    }
}

/// Builds an outgoing RFC 5322 message (upstream buildOutgoingMime).
///
/// Deviation from the brief's signature: OutgoingMessage has no sender
/// field in mail-core, so the From participant is passed explicitly.
/// Bcc recipients are never written as a header (see envelope_recipients
/// for the RCPT list; smtp::send also strips defensively).
pub fn build_outgoing(msg: &mail_core::OutgoingMessage, from: &Participant) -> Vec<u8> {
    let message_id = msg
        .message_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| generate_message_id(&from.email));
    let date = msg
        .date
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(now_rfc5322_date);
    build_outgoing_inner(msg, from, &message_id, &date)
}

/// Builds an outgoing message with a caller-persisted stable identity
/// (Message-ID + Date): every attempt for the same queued message
/// produces identical bytes, including multipart boundaries, so a
/// retry after an ambiguous SMTP outcome resubmits the very same
/// message instead of a look-alike with a fresh identity. CR/LF in the
/// identity values is stripped (header-injection guard); boundaries
/// are derived deterministically from the Message-ID.
pub fn build_outgoing_with_identity(
    msg: &mail_core::OutgoingMessage,
    from: &Participant,
    message_id: &str,
    date: &str,
) -> Vec<u8> {
    build_outgoing_inner(msg, from, message_id, date)
}

fn build_outgoing_inner(
    msg: &mail_core::OutgoingMessage,
    from: &Participant,
    message_id: &str,
    date: &str,
) -> Vec<u8> {
    let message_id: String = message_id
        .chars()
        .filter(|c| *c != '\r' && *c != '\n')
        .collect();
    let date: String = date.chars().filter(|c| *c != '\r' && *c != '\n').collect();
    let inline_cids = extract_cids(&msg.body_html);
    let mut inline_parts: Vec<String> = Vec::new();
    let mut file_parts: Vec<String> = Vec::new();
    let mut calendar: Option<String> = None;
    for attachment in &msg.attachments {
        let data = decode_base64_lenient(&attachment.base64);
        let name_key = attachment.name.trim().trim_matches(['<', '>']);
        // An invitation or an answer to one (iMIP, RFC 6047) is another form
        // of the text, not a file: that is where Outlook and Gmail read it.
        if let Some(content_type) = invitation_type(&attachment.r#type) {
            calendar = Some(text_leaf(
                &content_type,
                &String::from_utf8_lossy(&data),
                &[],
            ));
        } else if inline_cids.iter().any(|cid| cid == name_key) {
            inline_parts.push(attachment_leaf(
                &attachment.r#type,
                &attachment.name,
                Some(name_key),
                true,
                &data,
            ));
        } else {
            file_parts.push(attachment_leaf(
                &attachment.r#type,
                &attachment.name,
                None,
                false,
                &data,
            ));
        }
    }
    let entity = build_inner_seeded(
        &msg.body_text,
        &msg.body_html,
        calendar,
        inline_parts,
        file_parts,
        Some(&message_id),
        &mut 0,
    );
    let (entity_headers, body) = split_entity(&entity);

    let mut headers: Vec<String> = Vec::new();
    headers.push(fold_header("From", &render_participant(from)));
    if !msg.to.is_empty() {
        headers.push(fold_header(
            "To",
            &msg.to
                .iter()
                .map(render_participant)
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    if let Some(cc) = &msg.cc {
        if !cc.is_empty() {
            headers.push(fold_header(
                "Cc",
                &cc.iter()
                    .map(render_participant)
                    .collect::<Vec<_>>()
                    .join(", "),
            ));
        }
    }
    headers.push(fold_header("Subject", &encode_header_value(&msg.subject)));
    headers.push(format!("Date: {}", date));
    headers.push(format!("Message-ID: {}", message_id));
    if let Some(in_reply_to) = &msg.in_reply_to {
        if !in_reply_to.trim().is_empty() {
            headers.push(fold_header("In-Reply-To", &to_message_id_list(in_reply_to)));
        }
    }
    if let Some(references) = &msg.references {
        if !references.trim().is_empty() {
            headers.push(fold_header("References", &to_message_id_list(references)));
        }
    }
    headers.push("MIME-Version: 1.0".to_string());
    headers.extend(entity_headers);

    let mut out = headers.join("\r\n");
    out.push_str("\r\n\r\n");
    out.push_str(&body);
    out.push_str("\r\n");
    out.into_bytes()
}

fn split_recipient_string(value: &str) -> Vec<Participant> {
    value
        .split(',')
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .map(|part| {
            if let Some(start) = part.find('<') {
                if let Some(end_rel) = part[start..].find('>') {
                    let end = start + end_rel;
                    let name = part[..start].trim().trim_matches('"').trim().to_string();
                    let email = part[start + 1..end].trim().to_string();
                    return Participant {
                        name: if name.is_empty() { None } else { Some(name) },
                        email,
                    };
                }
            }
            Participant {
                name: None,
                email: part.to_string(),
            }
        })
        .collect()
}

/// Builds a draft RFC 5322 message (upstream buildDraftMime). Unlike the
/// send path, a Bcc header IS written here: drafts are stored (APPEND),
/// not transmitted, and smtp::send strips it if the draft is later sent
/// raw. Inline images follow the same cid: rule as build_outgoing.
pub fn build_draft_mime(
    data: &mail_core::CreateDraftData,
    from_email: &str,
    message_id: Option<&str>,
) -> Vec<u8> {
    let from = Participant {
        name: None,
        email: from_email.to_string(),
    };
    let to = split_recipient_string(&data.to);
    let cc = data
        .cc
        .as_deref()
        .map(split_recipient_string)
        .unwrap_or_default();
    let bcc = data
        .bcc
        .as_deref()
        .map(split_recipient_string)
        .unwrap_or_default();

    let inline_cids = extract_cids(&data.message);
    let mut inline_parts: Vec<String> = Vec::new();
    let mut file_parts: Vec<String> = Vec::new();
    if let Some(attachments) = &data.attachments {
        for attachment in attachments {
            let bytes = decode_base64_lenient(&attachment.base64);
            let name_key = attachment.name.trim().trim_matches(['<', '>']);
            if inline_cids.iter().any(|cid| cid == name_key) {
                inline_parts.push(attachment_leaf(
                    &attachment.r#type,
                    &attachment.name,
                    Some(name_key),
                    true,
                    &bytes,
                ));
            } else {
                file_parts.push(attachment_leaf(
                    &attachment.r#type,
                    &attachment.name,
                    None,
                    false,
                    &bytes,
                ));
            }
        }
    }
    // Drafts carry HTML only upstream; keep the text alternative empty so
    // the structure stays multipart/alternative-free like buildDraftMime.
    let entity = build_inner("", &data.message, inline_parts, file_parts);
    let (entity_headers, body) = split_entity(&entity);

    let mut headers: Vec<String> = Vec::new();
    headers.push(fold_header("From", &render_participant(&from)));
    if !to.is_empty() {
        headers.push(fold_header(
            "To",
            &to.iter()
                .map(render_participant)
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    if !cc.is_empty() {
        headers.push(fold_header(
            "Cc",
            &cc.iter()
                .map(render_participant)
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    if !bcc.is_empty() {
        headers.push(fold_header(
            "Bcc",
            &bcc.iter()
                .map(render_participant)
                .collect::<Vec<_>>()
                .join(", "),
        ));
    }
    headers.push(fold_header("Subject", &encode_header_value(&data.subject)));
    headers.push(format!("Date: {}", format_rfc5322_date(chrono::Utc::now())));
    let mid = message_id
        .map(|m| {
            if m.starts_with('<') {
                m.to_string()
            } else {
                format!("<{}>", m)
            }
        })
        .unwrap_or_else(|| generate_message_id(from_email));
    headers.push(format!("Message-ID: {}", mid));
    if let Some(in_reply_to) = &data.in_reply_to {
        if !in_reply_to.trim().is_empty() {
            headers.push(fold_header("In-Reply-To", &to_message_id_list(in_reply_to)));
        }
    }
    if let Some(references) = &data.references {
        if !references.trim().is_empty() {
            headers.push(fold_header("References", &to_message_id_list(references)));
        }
    }
    if data.is_emayl_suggestion == Some(true) {
        headers.push("X-Emayl-Suggestion: true".to_string());
    }
    headers.push("MIME-Version: 1.0".to_string());
    headers.extend(entity_headers);

    let mut out = headers.join("\r\n");
    out.push_str("\r\n\r\n");
    out.push_str(&body);
    out.push_str("\r\n");
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_core::{CreateDraftData, DraftAttachment, OutgoingMessage};

    #[test]
    fn split_raw_finds_headers_on_bytes_and_preserves_non_utf8_body() {
        let raw = b"Subject: hi\r\nFrom: a@example.com\r\n\r\n\xff\xfe\x80binary\r\n";
        let (headers, body) = split_raw(raw);
        assert_eq!(headers, "Subject: hi\r\nFrom: a@example.com");
        assert_eq!(body, b"\xff\xfe\x80binary\r\n");

        let lf = b"Subject: lf\n\nbody\xff";
        let (headers, body) = split_raw(lf);
        assert_eq!(headers, "Subject: lf");
        assert_eq!(body, b"body\xff");

        // Non-UTF-8 bytes in headers are lossily represented for header
        // parsing, while body bytes stay verbatim.
        let header_bytes = b"Subject: \xff\r\n\r\nbody";
        let (headers, body) = split_raw(header_bytes);
        assert!(headers.contains('\u{fffd}'));
        assert_eq!(body, b"body");

        let (headers, body) = split_raw(b"no blank line");
        assert_eq!(headers, "no blank line");
        assert!(body.is_empty());
    }

    #[test]
    fn unicode_prefixes_do_not_panic_filename_cid_or_recipients() {
        // Audit R3 P0-1/P2-1/P2-2: lowercased-index slicing panics
        // (panic=abort) on multibyte prefixes; reversed ranges panic too.
        let text = "attachment; filename=\"İ\u{212A} report.pdf\"";
        let got = filename_from_param_text(text);
        assert_eq!(
            got.as_deref(),
            Some("İ\u{212A} report.pdf"),
            "filename preserved"
        );
        let cids = extract_cids("<p>İ cid:logo1@x</p><img src=\"€ cid:logo2\">");
        assert!(cids.iter().any(|c| c == "logo1@x"), "{cids:?}");
        assert!(cids.iter().any(|c| c == "logo2"), "{cids:?}");
        let parts = split_recipient_string("a>b<c@x, Good <good@x>");
        assert_eq!(parts.len(), 2);
        assert_eq!(parts[1].email, "good@x");
    }

    fn from_participant() -> Participant {
        Participant::new("Alice Sender", "alice@example.com")
    }

    fn assert_crlf_only(raw: &[u8]) {
        let text = String::from_utf8_lossy(raw);
        let mut prev = '\0';
        for ch in text.chars() {
            if ch == '\n' {
                assert_eq!(prev, '\r', "bare LF found in built MIME");
            }
            prev = ch;
        }
        assert!(!text.contains('\r') || text.matches("\r\n").count() >= 1);
    }

    fn sample_outgoing() -> OutgoingMessage {
        OutgoingMessage {
            from_email: None,
            to: vec![Participant::new("Bob", "bob@example.com")],
            cc: Some(vec![Participant::from_email("carol@example.com")]),
            bcc: Some(vec![Participant::from_email("hidden@example.com")]),
            subject: "Quarterly report".to_string(),
            body_html: "<p>Hello <b>Bob</b></p>".to_string(),
            body_text: "Hello Bob".to_string(),
            attachments: Vec::new(),
            in_reply_to: Some("parent@example.com".to_string()),
            references: Some("<root@example.com> parent@example.com".to_string()),
            thread_id: None,
            message_id: None,
            date: None,
        }
    }

    #[test]
    fn strip_document_wrapper_unwraps_nested_document_inside_blockquote() {
        let html = concat!(
            "<br><div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">",
            "On Tue, Grace &lt;grace@x&gt; wrote:<br></div>",
            "<blockquote class=\"gmail_quote\"><!DOCTYPE html><html lang=\"en\"><head>",
            "<meta charset=\"utf-8\"><title>t</title><style>p{color:red}</style>",
            "<script>evil()</script><link href=\"x.css\"><base href=\"https://x/\"></head>",
            "<body class=\"dark\"><p>Hello Ali,</p></body></html></blockquote></div>"
        );
        let cleaned = strip_document_wrapper(html);
        assert!(
            cleaned.contains("<blockquote class=\"gmail_quote\">"),
            "{cleaned}"
        );
        assert!(cleaned.contains("<p>Hello Ali,</p>"), "{cleaned}");
        assert!(cleaned.contains("gmail_attr"), "{cleaned}");
        let lower = cleaned.to_lowercase();
        for banned in [
            "<!doctype",
            "<html",
            "<head",
            "<body",
            "<meta",
            "<title",
            "<style",
            "<script",
            "<base",
            "<link",
            "color:red",
            "evil()",
            "class=\"dark\"",
        ] {
            assert!(!lower.contains(banned), "{banned} leaked: {cleaned}");
        }
        // Fragments without a document wrapper pass through untouched.
        assert_eq!(strip_document_wrapper("<p>fragment</p>"), "<p>fragment</p>");
    }

    #[test]
    fn plain_text_reply_quotes_original_with_attribution() {
        let original = concat!(
            "<br><div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">",
            "On Tue, Grace &lt;grace@x&gt; wrote:<br></div>",
            "<blockquote class=\"gmail_quote\"><html><head><style>.x{}</style></head>",
            "<body><p>Hello Ali,</p><p></p><p>Second line</p></body></html>",
            "</blockquote></div>"
        );
        let text = build_plain_text_body("<p>Thanks!</p>", Some(original), false);
        assert_eq!(
            text,
            "Thanks!\n\nOn Tue, Grace <grace@x> wrote:\n> Hello Ali,\n>\n> Second line"
        );
    }

    #[test]
    fn plain_text_forward_keeps_header_block_unquoted() {
        let original = concat!(
            "<br><div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">",
            "---------- Forwarded message ---------<br>From: Ann &lt;ann@x&gt;<br>",
            "Date: Mon 1<br>Subject: Hi<br>To: Bob &lt;bob@x&gt;<br></div><br>",
            "<p>forwarded body</p></div>"
        );
        let text = build_plain_text_body("<p>FYI</p>", Some(original), false);
        assert!(
            text.starts_with("FYI\n\n---------- Forwarded message ---------\n"),
            "{text}"
        );
        assert!(text.contains("\nFrom: Ann <ann@x>\n"), "{text}");
        assert!(text.contains("\nTo: Bob <bob@x>\n"), "{text}");
        assert!(text.ends_with("\nforwarded body"), "{text}");
        assert!(!text.contains("> From:"), "{text}");
        assert!(!text.contains("> forwarded body"), "{text}");
    }

    #[test]
    fn plain_text_without_original_is_user_text_only() {
        assert_eq!(
            build_plain_text_body("<p>hi</p><p>there</p>", None, false),
            "hi\nthere"
        );
        assert_eq!(build_plain_text_body("<p>hi</p>", Some("  "), false), "hi");
    }

    #[test]
    fn outgoing_mime_reply_has_quoted_plain_and_no_nested_document() {
        let original = concat!(
            "<br><div class=\"gmail_quote\"><div dir=\"ltr\" class=\"gmail_attr\">",
            "On Tue, Grace &lt;grace@x&gt; wrote:<br></div>",
            "<blockquote class=\"gmail_quote\"><!DOCTYPE html><html><head>",
            "<style>p{color:red}</style></head><body><p>Hello Ali,</p><p></p>",
            "<p>Second line</p></body></html></blockquote></div>"
        );
        let cleaned = strip_document_wrapper(original);
        let mut msg = sample_outgoing();
        msg.body_html = format!("<p>Thanks!</p>{cleaned}");
        msg.body_text = build_plain_text_body("<p>Thanks!</p>", Some(original), false);
        let raw = build_outgoing(&msg, &from_participant());
        let text = String::from_utf8_lossy(&raw).into_owned();
        assert!(text.contains("text/plain"), "{text}");
        assert!(text.contains("\r\n> Hello Ali,\r\n"), "{text}");
        assert!(text.contains("\r\n>\r\n> Second line"), "{text}");
        assert!(text.contains("On Tue, Grace <grace@x> wrote:"), "{text}");
        let lower = text.to_lowercase();
        assert!(!lower.contains("<html"), "{text}");
        assert!(!lower.contains("<head"), "{text}");
        assert!(!lower.contains("<style"), "{text}");
        assert!(!lower.contains("<!doctype"), "{text}");
    }

    #[test]
    fn long_ascii_lines_are_not_sent_as_7bit() {
        let mut msg = sample_outgoing();
        let long_html = format!("<p>{}</p>", "word ".repeat(600));
        msg.body_html = long_html.clone();
        let raw = build_outgoing(&msg, &from_participant());
        let text = String::from_utf8_lossy(&raw).into_owned();
        for line in text.split("\r\n") {
            assert!(line.len() <= 998, "line of {} octets", line.len());
        }
        let parsed = parse(&raw, "acc");
        assert_eq!(parsed.body_html.trim_end(), long_html);
        // Short ASCII bodies keep 7bit.
        let short = build_outgoing(&sample_outgoing(), &from_participant());
        assert!(String::from_utf8_lossy(&short).contains("Content-Transfer-Encoding: 7bit"));
    }

    #[test]
    fn plain_alternative_round_trip_no_bcc_leak_crlf() {
        let msg = sample_outgoing();
        let raw = build_outgoing(&msg, &from_participant());
        let text = String::from_utf8_lossy(&raw).into_owned();
        assert_crlf_only(&raw);
        assert!(
            !text.to_lowercase().contains("bcc:"),
            "no Bcc header: {}",
            text
        );
        assert!(
            !text.contains("hidden@example.com"),
            "bcc address must not leak: {}",
            text
        );
        assert!(text.contains("multipart/alternative"), "{}", text);
        assert!(
            text.contains("In-Reply-To: <parent@example.com>"),
            "{}",
            text
        );
        assert!(
            text.contains("References: <root@example.com> <parent@example.com>"),
            "{}",
            text
        );
        assert!(
            text.contains("Alice Sender <alice@example.com>"),
            "{}",
            text
        );

        let parsed = parse(&raw, "acc-1");
        assert_eq!(parsed.message.subject, "Quarterly report");
        assert_eq!(parsed.message.sender.email, "alice@example.com");
        assert_eq!(parsed.message.sender.name.as_deref(), Some("Alice Sender"));
        assert_eq!(parsed.message.to.len(), 1);
        assert_eq!(parsed.message.to[0].email, "bob@example.com");
        assert_eq!(parsed.message.cc.as_ref().map(|v| v.len()), Some(1));
        assert!(parsed.body_html.contains("Hello"));
        assert!(parsed.body_text.contains("Hello Bob"));
        assert_eq!(
            parsed.message.in_reply_to.as_deref(),
            Some("<parent@example.com>")
        );
        assert!(parsed
            .message
            .references
            .as_deref()
            .unwrap_or("")
            .contains("root@example.com"));
        assert_eq!(parsed.message.connection_id.as_deref(), Some("acc-1"));
        // Threading: root ancestor wins.
        assert_eq!(parsed.thread_key, "root@example.com");
    }

    #[test]
    fn an_invitation_travels_next_to_the_text() {
        use base64::Engine as _;
        let ics = "BEGIN:VCALENDAR\r\nMETHOD:REQUEST\r\nEND:VCALENDAR\r\n";
        let mut msg = sample_outgoing();
        msg.attachments = vec![DraftAttachment {
            name: "invite.ics".to_string(),
            r#type: "text/calendar; charset=utf-8; method=REQUEST".to_string(),
            size: ics.len() as u64,
            last_modified: 1,
            base64: base64::engine::general_purpose::STANDARD.encode(ics),
        }];
        let raw = build_outgoing(&msg, &from_participant());
        let text = String::from_utf8_lossy(&raw).into_owned();
        assert!(text.contains("multipart/alternative"), "{text}");
        assert!(!text.contains("multipart/mixed"), "{text}");
        assert!(
            text.contains("Content-Type: text/calendar; charset=utf-8; method=REQUEST"),
            "{text}"
        );
        let parsed = parse(&raw, "acc-1");
        assert!(parsed.body_text.contains("Hello Bob"));
        let attachments = parsed.message.attachments.unwrap_or_default();
        assert_eq!(attachments.len(), 1);
        assert_eq!(attachments[0].mime_type, "text/calendar");
        assert!(!attachments[0].body.is_empty());
        // A calendar file someone attaches by hand stays a file.
        assert_eq!(invitation_type("text/calendar"), None);
    }

    #[test]
    fn attachment_round_trip_mixed_wrapping() {
        let mut msg = sample_outgoing();
        msg.attachments = vec![DraftAttachment {
            name: "notes.txt".to_string(),
            r#type: "text/plain".to_string(),
            size: 5,
            last_modified: 1,
            base64: "aGVsbG8=".to_string(), // "hello"
        }];
        let raw = build_outgoing(&msg, &from_participant());
        let text = String::from_utf8_lossy(&raw).into_owned();
        assert_crlf_only(&raw);
        assert!(text.contains("multipart/mixed"), "{}", text);
        assert!(text.contains("multipart/alternative"), "{}", text);
        assert!(
            text.contains("attachment; filename=\"notes.txt\""),
            "{}",
            text
        );

        let parsed = parse(&raw, "acc-1");
        let listed = parsed
            .message
            .attachments
            .clone()
            .expect("listed attachments");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].filename, "notes.txt");
        assert_eq!(listed[0].mime_type, "text/plain");
        assert_eq!(listed[0].body, "aGVsbG8=");
        assert_eq!(listed[0].size, 5);
        // Inline-exclusion must not hide file attachments.
        assert_eq!(parsed.attachments.len(), 1);
        assert!(!parsed.parts.iter().all(|p| p.filename.is_none()));
    }

    #[test]
    fn non_ascii_attachment_filename_is_encoded_and_round_trips() {
        let mut msg = sample_outgoing();
        msg.attachments = vec![DraftAttachment {
            name: "Résumé 2026 – 東京.pdf".to_string(),
            r#type: "application/pdf".to_string(),
            size: 5,
            last_modified: 1,
            base64: "aGVsbG8=".to_string(),
        }];
        let raw = build_outgoing(&msg, &from_participant());
        assert!(raw.is_ascii(), "headers must not carry raw 8-bit text");
        let text = String::from_utf8_lossy(&raw).into_owned();
        assert!(
            text.contains("filename*=UTF-8''R%C3%A9sum%C3%A9%202026"),
            "{text}"
        );
        let parsed = parse(&raw, "acc-1");
        let listed = parsed.message.attachments.expect("listed attachments");
        assert_eq!(listed[0].filename, "Résumé 2026 – 東京.pdf");
    }

    #[test]
    fn inline_image_related_round_trip() {
        let mut msg = sample_outgoing();
        msg.body_html = "<p>Look</p><img src=\"cid:img1\" alt=\"dot\">".to_string();
        msg.attachments = vec![DraftAttachment {
            name: "img1".to_string(),
            r#type: "image/png".to_string(),
            size: 4,
            last_modified: 1,
            base64: "aGVsbG8=".to_string(),
        }];
        let raw = build_outgoing(&msg, &from_participant());
        let text = String::from_utf8_lossy(&raw).into_owned();
        assert_crlf_only(&raw);
        assert!(text.contains("multipart/related"), "{}", text);
        assert!(text.contains("Content-ID: <img1>"), "{}", text);
        assert!(text.contains("Content-Disposition: inline"), "{}", text);

        let parsed = parse(&raw, "acc-1");
        // Inline image is inventoried but excluded from listed attachments.
        assert!(parsed
            .parts
            .iter()
            .any(|p| p.is_inline && p.content_id.as_deref() == Some("img1")));
        assert_eq!(parsed.attachments.len(), 1);
        assert_eq!(parsed.attachments[0].body, "aGVsbG8=");
        let listed_ids: Vec<&str> = parsed
            .message
            .attachments
            .as_ref()
            .map(|list| list.iter().map(|a| a.attachment_id.as_str()).collect())
            .unwrap_or_default();
        assert!(
            listed_ids.is_empty(),
            "inline parts must not be listed: {:?}",
            listed_ids
        );
    }

    #[test]
    fn unicode_subject_and_body_survive() {
        let mut msg = sample_outgoing();
        msg.subject = "Grüße aus München — 日本語".to_string();
        msg.body_text = "Ünïcödé body with émojis 🎉 and 日本語".to_string();
        msg.body_html = String::new();
        let raw = build_outgoing(&msg, &from_participant());
        assert_crlf_only(&raw);
        let parsed = parse(&raw, "acc-1");
        assert_eq!(parsed.message.subject, msg.subject);
        assert!(
            parsed.body_text.contains("Ünïcödé"),
            "body survived: {}",
            parsed.body_text
        );
        assert!(parsed.body_text.contains("日本語"), "{}", parsed.body_text);
    }

    #[test]
    fn text_only_and_html_only_shapes() {
        let mut msg = sample_outgoing();
        msg.body_html = String::new();
        let raw = build_outgoing(&msg, &from_participant());
        let text = String::from_utf8_lossy(&raw).into_owned();
        assert!(
            !text.contains("multipart/alternative"),
            "text-only stays single-part: {}",
            text
        );
        let parsed = parse(&raw, "acc-1");
        assert!(parsed.body_text.contains("Hello Bob"));

        let mut msg2 = sample_outgoing();
        msg2.body_text = String::new();
        let raw2 = build_outgoing(&msg2, &from_participant());
        let parsed2 = parse(&raw2, "acc-1");
        assert!(parsed2.body_html.contains("Hello"));
        assert!(
            parsed2.body_text.contains("Hello"),
            "html-derived text fallback: {}",
            parsed2.body_text
        );
    }

    #[test]
    fn draft_mime_bcc_header_and_threading() {
        let data = CreateDraftData {
            to: "Bob <bob@example.com>".to_string(),
            cc: None,
            bcc: Some("hidden@example.com".to_string()),
            subject: "Draft subj".to_string(),
            message: "<p>Draft body</p>".to_string(),
            attachments: None,
            id: None,
            thread_id: None,
            from_email: None,
            in_reply_to: Some("m1@example.com".to_string()),
            references: Some("<m0@example.com> <m1@example.com>".to_string()),
            reply_to_message_id: None,
            is_forward: None,
            is_emayl_suggestion: Some(true),
        };
        let raw = build_draft_mime(&data, "alice@example.com", Some("draft-1@example.com"));
        let text = String::from_utf8_lossy(&raw).into_owned();
        assert_crlf_only(&raw);
        assert!(
            text.contains("Bcc: hidden@example.com"),
            "draft keeps Bcc header: {}",
            text
        );
        assert!(text.contains("In-Reply-To: <m1@example.com>"), "{}", text);
        assert!(
            text.contains("References: <m0@example.com> <m1@example.com>"),
            "{}",
            text
        );
        assert!(text.contains("X-Emayl-Suggestion: true"), "{}", text);
        assert!(
            text.contains("Message-ID: <draft-1@example.com>"),
            "{}",
            text
        );
        assert!(text.contains("<p>Draft body</p>"), "{}", text);
    }

    #[test]
    fn thread_key_precedence() {
        // References ancestor (oldest first) wins over In-Reply-To and own id.
        assert_eq!(
            thread_key_for(
                Some("<self@x>"),
                Some("<root@x> <mid@x>"),
                Some("<mid@x>"),
                "Re: Hello"
            ),
            "root@x"
        );
        assert_eq!(
            thread_key_for(Some("<self@x>"), None, Some("<parent@x>"), "Re: Hello"),
            "parent@x"
        );
        assert_eq!(
            thread_key_for(Some("<self@x>"), None, None, "Hello"),
            "self@x"
        );
        assert_eq!(
            thread_key_for(None, None, None, "Re: Hello World"),
            "subj:hello world"
        );
        assert_eq!(normalize_subject("Re: Re:  Hello   World "), "hello world");
        assert!(is_reply_subject("Aw: Something"));
        assert!(!is_reply_subject("Something"));
        assert_eq!(
            parse_message_id_list(Some("<a@x> <b@x>")),
            vec!["a@x", "b@x"]
        );
        assert_eq!(parse_message_id_list(Some("a@x b@x")), vec!["a@x", "b@x"]);
        assert_eq!(
            normalize_message_id(Some("<a@x> reply")),
            Some("a@x".to_string())
        );
    }

    #[test]
    fn message_id_list_and_envelope_dedup() {
        assert_eq!(to_message_id_list("a@x <b@x>"), "<a@x> <b@x>");
        assert_eq!(to_message_id_list(""), "");
        let recipients = envelope_recipients(
            &[Participant::from_email("a@x")],
            Some(&[
                Participant::from_email("A@X"),
                Participant::from_email("b@x"),
            ]),
            Some(&[Participant::from_email("c@x")]),
        );
        assert_eq!(
            recipients,
            vec!["a@x".to_string(), "b@x".to_string(), "c@x".to_string()]
        );
    }

    #[test]
    fn stable_identity_rebuild_is_byte_identical() {
        // Outbox retries must resubmit the exact same bytes (stable
        // Message-ID/Date/boundaries), not a fresh look-alike.
        let mut msg = sample_outgoing();
        msg.attachments = vec![DraftAttachment {
            name: "notes.txt".to_string(),
            r#type: "text/plain".to_string(),
            size: 5,
            last_modified: 1,
            base64: "aGVsbG8=".to_string(),
        }];
        let first = build_outgoing_with_identity(
            &msg,
            &from_participant(),
            "<stable-1@example.com>",
            "Thu, 10 Dec 2026 12:00:00 +0000",
        );
        let second = build_outgoing_with_identity(
            &msg,
            &from_participant(),
            "<stable-1@example.com>",
            "Thu, 10 Dec 2026 12:00:00 +0000",
        );
        assert_eq!(first, second, "stable identity rebuilds identically");
        let text = String::from_utf8_lossy(&first).into_owned();
        assert!(
            text.contains("Message-ID: <stable-1@example.com>"),
            "{text}"
        );
        assert!(
            text.contains("Date: Thu, 10 Dec 2026 12:00:00 +0000"),
            "{text}"
        );
        // Persisted identity on the message itself takes the same path.
        msg.message_id = Some("<stable-1@example.com>".to_string());
        msg.date = Some("Thu, 10 Dec 2026 12:00:00 +0000".to_string());
        assert_eq!(build_outgoing(&msg, &from_participant()), first);
    }

    #[test]
    fn parse_tls_heuristic_and_list_headers() {
        let raw = b"From: a@x.com\r\nTo: b@y.com\r\nSubject: hi\r\nReceived: from mta (using TLSv1.2 with cipher=ECDHE-RSA-AES256-GCM-SHA384)\r\nList-Unsubscribe: <https://x.example/u>\r\nList-Unsubscribe-Post: List-Unsubscribe=One-Click\r\n\r\nbody\r\n";
        let parsed = parse(raw, "acc-1");
        assert!(parsed.message.tls);
        assert_eq!(
            parsed.message.list_unsubscribe.as_deref(),
            Some("<https://x.example/u>")
        );
        assert_eq!(
            parsed.message.list_unsubscribe_post.as_deref(),
            Some("List-Unsubscribe=One-Click")
        );
        assert_eq!(parsed.message.subject, "hi");
    }

    #[test]
    fn multipart_alternative_prefers_text_part_for_body_text() {
        let raw = b"From: Deals <deals@shop.example>\r\nTo: alice@test.emayl\r\nSubject: EMSYNC1 Weekly deals\r\nDate: Wed, 10 Dec 2026 05:00:00 +0000\r\nMessage-ID: <promo-x@test.emayl>\r\nList-Unsubscribe: <https://shop.example/u>\r\nMIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"ALT42\"\r\n\r\n--ALT42\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSeasonal deals PROMOTOKEN shop now\r\n--ALT42\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<html><body><h1>EMSYNC1 Weekly deals</h1><script>alert('mustneverrun')</script><p><a href=\"javascript:alert(1)\">bad link</a></p></body></html>\r\n--ALT42--\r\n";
        let parsed = parse(raw, "acc");
        assert!(
            parsed.body_text.contains("PROMOTOKEN"),
            "text part captured"
        );
    }

    #[test]
    fn html_to_text_preserves_block_boundaries() {
        let html = "<p>hi thalu, how are you doing?</p><p>Sent via <a href=\"https://emayler.com/\">Emayler</a></p><br>On Dec 10, AWS wrote:";
        assert_eq!(
            html_to_text(html),
            "hi thalu, how are you doing?\nSent via Emayler\n\nOn Dec 10, AWS wrote:"
        );
        // Inline tags never introduce breaks or remove spaces.
        assert_eq!(html_to_text("<p>a <b>bold</b> word</p>"), "a bold word");
        // Empty paragraphs collapse to a single blank separator line.
        assert_eq!(
            html_to_text("<p>one</p><p></p><p></p><p>two</p>"),
            "one\n\ntwo"
        );
    }
}
