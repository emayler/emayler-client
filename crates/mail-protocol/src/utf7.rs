//! IMAP modified UTF-7 mailbox names (RFC 3501 section 5.1.3) --
//! direct port of upstream utf7.ts. Used unless the server accepts
//! UTF8=ACCEPT.

use base64::Engine as _;

fn encode_base64_modified(units: &[u16]) -> String {
    let mut bytes: Vec<u8> = Vec::with_capacity(units.len() * 2);
    for unit in units {
        bytes.push((unit >> 8) as u8);
        bytes.push((unit & 0xff) as u8);
    }
    base64::engine::general_purpose::STANDARD
        .encode(&bytes)
        .trim_end_matches('=')
        .replace('/', ",")
}

fn decode_base64_modified(value: &str) -> String {
    let padded = value.replace(',', "/");
    let mut padded = padded;
    while !padded.len().is_multiple_of(4) {
        padded.push('=');
    }
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(&padded) else {
        return String::new();
    };
    let units: Vec<u16> = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| ((pair[0] as u16) << 8) | pair[1] as u16)
        .collect();
    String::from_utf16_lossy(&units)
}

/// Encodes a mailbox name into modified UTF-7 for the wire.
pub fn encode_mailbox_name(name: &str) -> String {
    let mut out = String::new();
    let mut pending: Vec<u16> = Vec::new();
    let flush = |out: &mut String, pending: &mut Vec<u16>| {
        if !pending.is_empty() {
            out.push('&');
            out.push_str(&encode_base64_modified(pending));
            out.push('-');
            pending.clear();
        }
    };
    for ch in name.chars() {
        let code = ch as u32;
        if (0x20..=0x7e).contains(&code) {
            flush(&mut out, &mut pending);
            if code == 0x26 {
                out.push_str("&-");
            } else {
                out.push(ch);
            }
        } else {
            for unit in ch.encode_utf16(&mut [0u16; 2]) {
                pending.push(*unit);
            }
        }
    }
    flush(&mut out, &mut pending);
    out
}

/// Decodes a modified UTF-7 mailbox name from the wire.
pub fn decode_mailbox_name(name: &str) -> String {
    let mut out = String::new();
    let mut chars = name.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '&' {
            out.push(ch);
            continue;
        }
        let mut chunk = String::new();
        let mut terminated = false;
        for next in chars.by_ref() {
            if next == '-' {
                terminated = true;
                break;
            }
            chunk.push(next);
        }
        if !terminated {
            out.push('&');
            out.push_str(&chunk);
            break;
        }
        if chunk.is_empty() {
            out.push('&');
        } else {
            out.push_str(&decode_base64_modified(&chunk));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upstream_cases() {
        assert_eq!(encode_mailbox_name("Entwürfe"), "Entw&APw-rfe");
        assert_eq!(encode_mailbox_name("A&B"), "A&-B");
        assert_eq!(decode_mailbox_name("Entw&APw-rfe"), "Entwürfe");
        assert_eq!(decode_mailbox_name("&ZeVnLIqe-"), "日本語");
        assert_eq!(
            decode_mailbox_name(&encode_mailbox_name("Отправленные")),
            "Отправленные"
        );
    }

    #[test]
    fn ascii_and_plain_ampersand() {
        assert_eq!(encode_mailbox_name("INBOX"), "INBOX");
        assert_eq!(decode_mailbox_name("INBOX"), "INBOX");
        assert_eq!(decode_mailbox_name("A&-B"), "A&B");
        assert_eq!(
            decode_mailbox_name(&encode_mailbox_name("Sent & Drafts")),
            "Sent & Drafts"
        );
    }
}
