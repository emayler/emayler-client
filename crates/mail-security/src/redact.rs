//! Log redaction helpers.
//!
//! Email is hostile input and IMAP/SMTP transcripts are exactly the kind
//! of text that ends up in debug logs, so anything that looks like a
//! credential is masked before it can be written anywhere:
//! bearer/basic authorization tokens, XOAUTH2 blobs and long base64
//! tokens following AUTH, password/token key=value pairs, and passwords
//! embedded in URLs. Ordinary prose is left untouched.

use std::fmt;

/// Marker wrapper for values that must never be printed. Debug and
/// Display both render "[redacted]"; the inner value is reachable only
/// through the explicit expose() call.
#[derive(Clone, PartialEq, Eq, Hash)]
pub struct Sensitive<T>(T);

impl<T> Sensitive<T> {
    /// Wraps a value as sensitive.
    pub fn new(value: T) -> Self {
        Sensitive(value)
    }

    /// Borrows the inner value. Callers must not log the result.
    pub fn expose(&self) -> &T {
        &self.0
    }

    /// Unwraps the sensitive value.
    pub fn into_inner(self) -> T {
        self.0
    }
}

impl<T> fmt::Debug for Sensitive<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sensitive([redacted])")
    }
}

impl<T> fmt::Display for Sensitive<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[redacted]")
    }
}

const REDACTED: &str = "[REDACTED]";

/// Keys whose values are masked when they appear as key=value or
/// key: value (case-insensitive, word-boundary matched).
const SECRET_KEYS: &[&str] = &[
    "password",
    "passwd",
    "pwd",
    "access_token",
    "refresh_token",
    "auth_token",
    "token",
    "secret",
    "api_key",
    "apikey",
];

/// Masks credential-looking material in a log line. See module docs for
/// the patterns. Text that matches nothing is returned unchanged.
pub fn redact(input: &str) -> String {
    let mut out = mask_url_passwords(input);
    out = mask_keyword_token(&out, "bearer");
    out = mask_keyword_token(&out, "basic");
    out = mask_standalone_xoauth2(&out);
    out = mask_auth_blobs(&out);
    out = mask_key_values(&out);
    out
}

fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Finds ASCII-case-insensitive occurrences of needle at word boundaries
/// (preceded/followed by a non-word byte or string edge). Byte indices
/// are valid in the original string because ASCII bytes never occur
/// inside multi-byte UTF-8 sequences.
fn find_word_occurrences(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    if needle.is_empty() || haystack.len() < needle.len() {
        return found;
    }
    let mut i = 0;
    while i + needle.len() <= haystack.len() {
        let candidate = &haystack[i..i + needle.len()];
        let matches = candidate
            .iter()
            .zip(needle.iter())
            .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if matches {
            let before_ok = i == 0 || !is_word_byte(haystack[i - 1]);
            let after_index = i + needle.len();
            let after_ok = after_index >= haystack.len() || !is_word_byte(haystack[after_index]);
            if before_ok && after_ok {
                found.push(i);
            }
        }
        i += 1;
    }
    found
}

fn skip_spaces(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i] == b' ' {
        i += 1;
    }
    i
}

fn token_end(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

/// Masks the token right after a keyword such as Bearer or Basic:
/// "Bearer abc123" becomes "Bearer [REDACTED]".
fn mask_keyword_token(input: &str, keyword: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    for start in find_word_occurrences(bytes, keyword.as_bytes()) {
        if start < cursor {
            continue;
        }
        let after_keyword = start + keyword.len();
        let token_start = skip_spaces(bytes, after_keyword);
        if token_start == after_keyword || token_start >= bytes.len() {
            continue;
        }
        let end = token_end(bytes, token_start);
        out.push_str(&input[cursor..token_start]);
        out.push_str(REDACTED);
        cursor = end;
    }
    out.push_str(&input[cursor..]);
    out
}

/// Masks the token following a standalone XOAUTH2 keyword (the AUTH form
/// is handled by mask_auth_blobs; a bare XOAUTH2 in a log line is always
/// a credential context).
fn mask_standalone_xoauth2(input: &str) -> String {
    mask_keyword_token(input, "xoauth2")
}

const AUTH_METHODS: &[&str] = &[
    "plain",
    "login",
    "xoauth2",
    "oauthbearer",
    "cram-md5",
    "digest-md5",
    "ntlm",
];

fn looks_like_base64(token: &str) -> bool {
    !token.is_empty()
        && token.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || b == b'+'
                || b == b'/'
                || b == b'='
                || b == b'-'
                || b == b'_'
        })
}

/// Masks a long base64 credential following AUTH (with or without an
/// explicit SASL mechanism word): the token after AUTH, or after the
/// mechanism when one is present, is masked when it is base64-shaped
/// and longer than 40 characters.
fn mask_auth_blobs(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    for start in find_word_occurrences(bytes, b"auth") {
        if start < cursor {
            continue;
        }
        let pos = skip_spaces(bytes, start + 4);
        if pos == start + 4 || pos >= bytes.len() {
            continue;
        }
        let first_end = token_end(bytes, pos);
        let first = &input[pos..first_end];
        let (token_start, token_end) = if AUTH_METHODS
            .iter()
            .any(|method| method.eq_ignore_ascii_case(first))
        {
            let next = skip_spaces(bytes, first_end);
            if next == first_end || next >= bytes.len() {
                continue;
            }
            (next, token_end(bytes, next))
        } else {
            (pos, first_end)
        };
        let token = &input[token_start..token_end];
        if token.len() > 40 && looks_like_base64(token) {
            out.push_str(&input[cursor..token_start]);
            out.push_str(REDACTED);
            cursor = token_end;
        }
    }
    out.push_str(&input[cursor..]);
    out
}

/// Masks values of SECRET_KEYS in key=value / key: value shapes.
fn mask_key_values(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for key in SECRET_KEYS {
        for start in find_word_occurrences(bytes, key.as_bytes()) {
            let mut pos = skip_spaces(bytes, start + key.len());
            if pos >= bytes.len() {
                continue;
            }
            if bytes[pos] == b'=' || bytes[pos] == b':' {
                pos += 1;
                pos = skip_spaces(bytes, pos);
                if pos >= bytes.len() {
                    continue;
                }
                let end = if bytes[pos] == b'"' {
                    // Quoted value: mask through the closing quote.
                    let mut i = pos + 1;
                    while i < bytes.len() && bytes[i] != b'"' {
                        i += 1;
                    }
                    if i < bytes.len() {
                        i + 1
                    } else {
                        token_end(bytes, pos)
                    }
                } else {
                    let mut i = pos;
                    while i < bytes.len()
                        && !bytes[i].is_ascii_whitespace()
                        && !matches!(bytes[i], b',' | b';' | b')' | b']' | b'}')
                    {
                        i += 1;
                    }
                    i
                };
                if end > pos {
                    spans.push((pos, end));
                }
            }
        }
    }
    spans.sort_unstable();
    spans.dedup();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    for (start, end) in spans {
        if start < cursor {
            continue;
        }
        out.push_str(&input[cursor..start]);
        out.push_str(REDACTED);
        cursor = end;
    }
    out.push_str(&input[cursor..]);
    out
}

/// Masks the password in scheme://user:password@host URLs.
fn mask_url_passwords(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut cursor = 0;
    let needle = b"://";
    let mut search_from = 0;
    while search_from + needle.len() <= bytes.len() {
        let Some(rel) = find_subslice(&bytes[search_from..], needle) else {
            break;
        };
        let authority_start = search_from + rel + needle.len();
        let mut authority_end = authority_start;
        while authority_end < bytes.len() {
            let b = bytes[authority_end];
            if b.is_ascii_whitespace() || matches!(b, b'/' | b'?' | b'#') {
                break;
            }
            authority_end += 1;
        }
        // userinfo is everything before the LAST '@' in the authority.
        let mut at: Option<usize> = None;
        let mut i = authority_start;
        while i < authority_end {
            if bytes[i] == b'@' {
                at = Some(i);
            }
            i += 1;
        }
        if let Some(at_pos) = at {
            if let Some(colon_rel) = find_subslice(&bytes[authority_start..at_pos], b":") {
                let password_start = authority_start + colon_rel + 1;
                if password_start < at_pos && password_start >= cursor {
                    out.push_str(&input[cursor..password_start]);
                    out.push_str(REDACTED);
                    cursor = at_pos;
                }
            }
        }
        search_from = authority_end.max(authority_start);
    }
    out.push_str(&input[cursor..]);
    out
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_bearer_and_basic_tokens() {
        assert_eq!(
            redact("Authorization: Bearer abc.def.ghi"),
            "Authorization: Bearer [REDACTED]"
        );
        assert_eq!(
            redact("authorization: Basic dXNlcjpwYXNz"),
            "authorization: Basic [REDACTED]"
        );
    }

    #[test]
    fn masks_password_and_token_key_values() {
        assert_eq!(
            redact("LOGIN password=hunter2 done"),
            "LOGIN password=[REDACTED] done"
        );
        assert_eq!(redact("Password: hunter2"), "Password: [REDACTED]");
        assert_eq!(redact("refresh_token=abc123"), "refresh_token=[REDACTED]");
        assert_eq!(redact("token: abc, next"), "token: [REDACTED], next");
        assert_eq!(
            redact("oops password=\"two words\" end"),
            "oops password=[REDACTED] end"
        );
    }

    #[test]
    fn masks_long_base64_after_auth() {
        let blob = "dXNlcj1hbGljZUBleGFtcGxlLmNvbQAxYXV0aD1CZWFyZXIgeS50b2tlbgAB";
        assert!(blob.len() > 40);
        let line = format!("a12 AUTH XOAUTH2 {blob}");
        assert_eq!(redact(&line), "a12 AUTH XOAUTH2 [REDACTED]");
        let plain = format!("AUTH PLAIN {blob}");
        assert_eq!(redact(&plain), "AUTH PLAIN [REDACTED]");
        // Short tokens after AUTH are not the >40-char pattern.
        assert_eq!(redact("AUTH PLAIN abc"), "AUTH PLAIN abc");
    }

    #[test]
    fn masks_url_passwords() {
        assert_eq!(
            redact("imap://alice:s3cret@imap.example.com:993/INBOX"),
            "imap://alice:[REDACTED]@imap.example.com:993/INBOX"
        );
        assert_eq!(
            redact("https://example.com/path"),
            "https://example.com/path"
        );
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        for text in [
            "the passwordless login token of appreciation",
            "passwords are hard to remember",
            "user alice@example.com logged in",
            "the token bucket algorithm",
            "AUTH required by server (see RFC 3501)",
        ] {
            assert_eq!(redact(text), text, "should not redact: {text}");
        }
    }

    #[test]
    fn sensitive_never_prints_value() {
        let wrapped = Sensitive::new("hunter2".to_string());
        assert!(!format!("{wrapped:?}").contains("hunter2"));
        assert!(!format!("{wrapped}").contains("hunter2"));
        assert_eq!(wrapped.expose(), "hunter2");
        assert_eq!(wrapped.into_inner(), "hunter2");
    }
}
