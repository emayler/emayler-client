//! Regression tests for MIME correctness findings E-09, E-10, E-11, E-12,
//! E-27 and E-28. These exercise only the public `mail_protocol::mime` API
//! (plus fixtures under `tests/fixtures/charsets`).

use base64::Engine as _;
use mail_core::{DraftAttachment, OutgoingMessage, Participant};
use mail_protocol::mime;

// ---------------------------------------------------------------------------
// E-09: messages with no Message-ID/References/In-Reply-To and no subject
// must not share one fallback thread key.
// ---------------------------------------------------------------------------

#[test]
fn idless_subjectless_messages_do_not_share_a_thread_key() {
    let first = b"From: Alice <alice@example.com>\r\nTo: Bob <bob@example.com>\r\nDate: Thu, 10 Dec 2026 12:00:00 +0000\r\n\r\nFirst body\r\n";
    let second = b"From: Alice <alice@example.com>\r\nTo: Bob <bob@example.com>\r\nDate: Thu, 10 Dec 2026 12:05:00 +0000\r\n\r\nSecond body\r\n";
    let first_parsed = mime::parse(first, "acc-1");
    let second_parsed = mime::parse(second, "acc-1");

    assert_ne!(first_parsed.thread_key, second_parsed.thread_key);
    assert!(!first_parsed.thread_key.is_empty());
    assert!(!first_parsed.thread_key.starts_with("subj:"));
    assert!(!first_parsed.thread_key.contains("no subject"));

    // Re-parsing the same bytes is stable (dedupe/indexing relies on it).
    assert_eq!(
        first_parsed.thread_key,
        mime::parse(first, "acc-1").thread_key
    );

    // Even identical headers with different bodies stay separate.
    let third = b"From: Alice <alice@example.com>\r\nTo: Bob <bob@example.com>\r\nDate: Thu, 10 Dec 2026 12:00:00 +0000\r\n\r\nDifferent body\r\n";
    assert_ne!(
        first_parsed.thread_key,
        mime::parse(third, "acc-1").thread_key
    );

    // Whitespace-only subject is the same case as a missing subject.
    let blank_subject = b"From: Alice <alice@example.com>\r\nSubject:   \r\n\r\nBody\r\n";
    let blank_parsed = mime::parse(blank_subject, "acc-1");
    assert!(!blank_parsed.thread_key.starts_with("subj:"));

    // A Message-ID still wins and keeps its normal key.
    let with_id =
        b"From: Alice <alice@example.com>\r\nMessage-ID: <known@example.com>\r\n\r\nBody\r\n";
    assert_eq!(
        mime::parse(with_id, "acc-1").thread_key,
        "known@example.com"
    );

    // thread_key_for itself no longer emits a shared "subj:" sentinel.
    assert_eq!(mime::thread_key_for(None, None, None, ""), "");
}

// ---------------------------------------------------------------------------
// E-10: full charset decoding (mail-parser `full_encoding`) for CJK mail.
// ---------------------------------------------------------------------------

fn assert_charset_fixture(raw: &[u8], subject: &str, body: &str) {
    let parsed = mime::parse(raw, "acc-charset");
    assert_eq!(parsed.message.subject, subject, "subject decoded");
    assert!(
        parsed.body_text.contains(body),
        "body decoded as {:?}, expected to contain {:?}",
        parsed.body_text,
        body
    );
}

#[test]
fn shift_jis_subject_and_body_decode() {
    assert_charset_fixture(
        include_bytes!("fixtures/charsets/shift_jis.eml"),
        "日本語の件名",
        "こんにちは、世界！テスト",
    );
}

#[test]
fn iso_2022_jp_subject_and_body_decode() {
    assert_charset_fixture(
        include_bytes!("fixtures/charsets/iso2022_jp.eml"),
        "日本語メール",
        "こんにちは世界",
    );
}

#[test]
fn gb18030_subject_and_body_decode() {
    assert_charset_fixture(
        include_bytes!("fixtures/charsets/gb18030.eml"),
        "中文主题测试",
        "你好，世界！这是 GB18030 编码的正文。",
    );
}

#[test]
fn gbk_subject_and_body_decode() {
    assert_charset_fixture(
        include_bytes!("fixtures/charsets/gbk.eml"),
        "中文主题",
        "你好，世界！这是 GBK 编码的正文。",
    );
}

#[test]
fn big5_subject_and_body_decode() {
    assert_charset_fixture(
        include_bytes!("fixtures/charsets/big5.eml"),
        "繁體中文主旨",
        "你好，世界！這是 Big5 編碼的內文。",
    );
}

#[test]
fn euc_kr_subject_and_body_decode() {
    assert_charset_fixture(
        include_bytes!("fixtures/charsets/euc_kr.eml"),
        "한국어 제목",
        "안녕하세요, 세계! 이것은 EUC-KR 본문입니다.",
    );
}

#[test]
fn unknown_and_malformed_charsets_fall_back_without_panicking() {
    let unknown = b"From: a@example.com\r\nSubject: plain\r\nContent-Type: text/plain; charset=x-unknown-charset\r\n\r\nASCII body still readable\r\n";
    let parsed = mime::parse(unknown, "acc");
    assert_eq!(parsed.message.subject, "plain");
    assert!(parsed.body_text.contains("ASCII body still readable"));

    let mut malformed =
        b"From: a@example.com\r\nSubject: broken\r\nContent-Type: text/plain; charset=Shift_JIS\r\n\r\n"
            .to_vec();
    malformed.extend_from_slice(&[0x82, 0x00, 0xff, 0xfe]);
    let parsed = mime::parse(&malformed, "acc");
    assert_eq!(parsed.message.subject, "broken");
    assert!(!parsed.body_text.is_empty());
}

// ---------------------------------------------------------------------------
// E-11: inbound attachment filename sanitization at the MIME boundary.
// ---------------------------------------------------------------------------

#[test]
fn sanitize_filename_strips_paths_controls_and_bounds_length() {
    assert_eq!(mime::sanitize_filename("../../etc/passwd"), "passwd");
    assert_eq!(
        mime::sanitize_filename(r"C:\Users\evil\..\report.pdf"),
        "report.pdf"
    );
    assert_eq!(mime::sanitize_filename("..\\.."), "attachment");
    assert_eq!(mime::sanitize_filename("////"), "attachment");
    assert_eq!(mime::sanitize_filename(".."), "attachment");
    assert_eq!(mime::sanitize_filename(" \t . "), "attachment");
    assert_eq!(
        mime::sanitize_filename("bad\x00\x07\x1f\nname.txt"),
        "badname.txt"
    );
    assert_eq!(
        mime::sanitize_filename("  ..  report.pdf. . "),
        "report.pdf"
    );

    let long_ascii = format!("{}.pdf", "a".repeat(400));
    let cleaned = mime::sanitize_filename(&long_ascii);
    assert_eq!(cleaned.len(), 200);
    assert!(cleaned.ends_with(".pdf"), "{cleaned}");

    let long_unicode = format!("{}.pdf", "日本語".repeat(100));
    let cleaned = mime::sanitize_filename(&long_unicode);
    assert!(cleaned.len() <= 200, "len {}", cleaned.len());
    assert!(cleaned.ends_with(".pdf"), "{cleaned}");
    assert!(cleaned.starts_with('日'), "{cleaned}");
}

fn parse_single_attachment(disposition_headers: &str) -> (Option<String>, String) {
    let raw = format!(
        "From: a@example.com\r\nTo: b@example.com\r\nSubject: att\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"B\"\r\n\r\n--B\r\nContent-Type: text/plain\r\n\r\nbody\r\n--B\r\nContent-Type: application/pdf\r\n{disposition_headers}\r\nContent-Transfer-Encoding: base64\r\n\r\nYWJj\r\n--B--\r\n"
    );
    let parsed = mime::parse(raw.as_bytes(), "acc");
    assert_eq!(parsed.attachments.len(), 1, "{:?}", parsed.parts);
    (
        parsed
            .parts
            .iter()
            .find(|p| p.content_type == "application/pdf")
            .and_then(|p| p.filename.clone()),
        parsed.attachments[0].filename.clone(),
    )
}

#[test]
fn parse_sanitizes_pathological_quoted_and_rfc2231_filenames() {
    let (part, attachment) =
        parse_single_attachment("Content-Disposition: attachment; filename=\"../../etc/passwd\"");
    assert_eq!(part.as_deref(), Some("passwd"));
    assert_eq!(attachment, "passwd");

    let (_, attachment) = parse_single_attachment(
        "Content-Disposition: attachment; filename=\"C:\\\\Users\\\\evil\\\\..\\\\report.pdf\"",
    );
    assert_eq!(attachment, "report.pdf");

    // Percent-encoded binary/control bytes from RFC 2231 are cleaned after
    // decoding; the path prefix is removed too.
    let (_, attachment) = parse_single_attachment(
        "Content-Disposition: attachment; filename*=UTF-8''..%2Fdir%2Fbad%00%07name.pdf",
    );
    assert_eq!(attachment, "badname.pdf");

    // RFC 2231 continuations concatenate and decode before sanitizing.
    let (_, attachment) = parse_single_attachment(
        "Content-Disposition: attachment; filename*0*=UTF-8''..%2Fdir%2F;\r\n filename*1*=%E6%97%A5%E6%9C%AC%E8%AA%9E.pdf",
    );
    assert_eq!(attachment, "日本語.pdf");

    let (part, attachment) = parse_single_attachment(
        "Content-Disposition: attachment; filename*0*=UTF-8''..%2F..%2F;\r\n filename*1*=%2E%2E",
    );
    assert_eq!(part.as_deref(), Some("attachment"));
    assert_eq!(attachment, "attachment");

    let (part, attachment) =
        parse_single_attachment("Content-Disposition: attachment; filename=\"\"");
    assert_eq!(part.as_deref(), Some("attachment"));
    assert_eq!(attachment, "attachment");
}

// ---------------------------------------------------------------------------
// E-12: RFC 2047 <=75 char encoded words, folded lines; RFC 2231 filename
// continuations; every header line under 998 chars.
// ---------------------------------------------------------------------------

fn all_header_lines(raw: &[u8]) -> Vec<String> {
    let text = String::from_utf8(raw.to_vec()).expect("outgoing MIME is 7bit ASCII");
    text.split("\r\n").map(str::to_string).collect()
}

fn assert_header_lines_and_encoded_words(raw: &[u8]) {
    for line in all_header_lines(raw) {
        assert!(line.len() < 998, "line of {} octets: {line}", line.len());
    }
    let text = String::from_utf8_lossy(raw);
    // Check every RFC 2047 encoded-word token in the message headers.
    let mut rest = text.as_ref();
    while let Some(start) = rest.find("=?") {
        let slice = &rest[start..];
        let Some(end_rel) = slice.find("?=") else {
            panic!("unterminated encoded-word in headers: {slice}");
        };
        let word = &slice[..end_rel + 2];
        assert!(
            word.len() <= 75,
            "encoded-word of {} chars exceeds RFC 2047 limit: {word}",
            word.len()
        );
        assert!(word.starts_with("=?UTF-8?B?"), "{word}");
        rest = &slice[end_rel + 2..];
    }
}

#[test]
fn encode_word_chunks_long_text_at_75_chars() {
    let text = format!(
        "{}日本語の長い件名と絵文字🎉",
        "Grüße aus München ".repeat(12)
    );
    let encoded = mime::encode_word(&text);
    let words: Vec<&str> = encoded.split(' ').collect();
    assert!(
        words.len() > 1,
        "long text must be split into multiple words"
    );
    for word in &words {
        assert!(word.len() <= 75, "word len {}: {word}", word.len());
        assert!(word.starts_with("=?UTF-8?B?"), "{word}");
        assert!(word.ends_with("?="), "{word}");
    }
    let decoded: String = words
        .iter()
        .map(|word| {
            let b64 = word
                .strip_prefix("=?UTF-8?B?")
                .unwrap()
                .strip_suffix("?=")
                .unwrap();
            let bytes = base64::engine::general_purpose::STANDARD
                .decode(b64)
                .unwrap();
            String::from_utf8(bytes).unwrap()
        })
        .collect();
    assert_eq!(decoded, text);
}

#[test]
fn long_subject_display_name_and_filename_round_trip_with_rfc_limits() {
    let long_subject = format!(
        "{} — 日本語のとても長い件名 🎉 {}",
        "Grüße ".repeat(25),
        "終わり".repeat(10)
    );
    let long_sender_name = format!("{} 送信者", "Müller ".repeat(25));
    let long_to_name = format!("{} 受信者", "佐藤 ".repeat(25));
    let long_filename = format!("{}.pdf", "日本語の非常に長いファイル名".repeat(4));

    let msg = OutgoingMessage {
        from_email: None,
        to: vec![Participant::new(&long_to_name, "bob@example.com")],
        cc: None,
        bcc: None,
        subject: long_subject.clone(),
        body_text: "Hello".to_string(),
        body_html: "<p>Hello</p>".to_string(),
        attachments: vec![DraftAttachment {
            name: long_filename.clone(),
            r#type: "application/pdf".to_string(),
            size: 3,
            last_modified: 1,
            base64: "YWJj".to_string(),
        }],
        in_reply_to: None,
        references: None,
        thread_id: None,
        message_id: None,
        date: None,
    };
    let from = Participant::new(&long_sender_name, "alice@example.com");
    let raw = mime::build_outgoing(&msg, &from);
    assert_header_lines_and_encoded_words(&raw);

    let text = String::from_utf8_lossy(&raw);
    assert!(
        text.contains("filename*0*=UTF-8''"),
        "expected RFC 2231 continuation start:\n{text}"
    );
    assert!(
        text.contains("filename*1*="),
        "expected RFC 2231 continuation segment:\n{text}"
    );
    assert!(
        text.contains("\r\n "),
        "long headers should be folded across lines:\n{text}"
    );

    let parsed = mime::parse(&raw, "acc");
    assert_eq!(parsed.message.subject, long_subject);
    assert_eq!(
        parsed.message.sender.name.as_deref(),
        Some(long_sender_name.as_str())
    );
    assert_eq!(
        parsed.message.to[0].name.as_deref(),
        Some(long_to_name.as_str())
    );
    let listed = parsed.message.attachments.expect("listed attachment");
    assert_eq!(listed[0].filename, long_filename);
}

#[test]
fn long_unbroken_ascii_subject_round_trips_under_line_limit() {
    let subject = "a".repeat(1500);
    let msg = OutgoingMessage {
        from_email: None,
        to: vec![Participant::from_email("bob@example.com")],
        cc: None,
        bcc: None,
        subject: subject.clone(),
        body_text: "hi".to_string(),
        body_html: String::new(),
        attachments: Vec::new(),
        in_reply_to: None,
        references: None,
        thread_id: None,
        message_id: None,
        date: None,
    };
    let raw = mime::build_outgoing(&msg, &Participant::from_email("alice@example.com"));
    assert_header_lines_and_encoded_words(&raw);
    let parsed = mime::parse(&raw, "acc");
    assert_eq!(parsed.message.subject, subject);
}

// ---------------------------------------------------------------------------
// E-27: RFC 3676 format=flowed decoding.
// ---------------------------------------------------------------------------

#[test]
fn decode_flowed_handles_soft_breaks_space_stuffing_and_delsp() {
    assert_eq!(
        mime::decode_flowed("This is a long \r\nflowed line.\r\nNext.\r\n", false),
        "This is a long flowed line.\nNext.\n"
    );
    // DelSp=yes deletes the trailing soft-break space.
    assert_eq!(
        mime::decode_flowed("これは長い \r\n文です\r\n", true),
        "これは長い文です\n"
    );
    // With extra content space before the soft-break space, DelSp keeps one.
    assert_eq!(
        mime::decode_flowed("two  \r\nspaces\r\n", true),
        "two spaces\n"
    );
    // Space-stuffing is removed from fixed and flowed lines.
    assert_eq!(
        mime::decode_flowed(" Hello\r\n From here\r\n", false),
        "Hello\nFrom here\n"
    );
    // Signature separator is preserved and breaks the paragraph.
    assert_eq!(
        mime::decode_flowed("Hello \r\nworld\r\n-- \r\nSignature \r\nline\r\n", false),
        "Hello world\n-- \nSignature line\n"
    );
    assert_eq!(
        mime::decode_flowed("Hello \r\n-- \r\nsig\r\n", true),
        "Hello\n-- \nsig\n"
    );
    // Quoted lines keep their quote depth and flow at matching depth.
    assert_eq!(
        mime::decode_flowed("> Hello \r\n> world\r\n>> other\r\n", false),
        "> Hello world\n>> other\n"
    );
}

#[test]
fn parse_decodes_format_flowed_text_plain_with_delsp_and_signature() {
    let raw = b"From: a@example.com\r\nTo: b@example.com\r\nSubject: flowed\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8; format=flowed\r\n\r\nThis is a flowed \r\nline with a signature.\r\n-- \r\nSig line\r\n";
    let parsed = mime::parse(raw, "acc");
    assert_eq!(
        parsed.body_text,
        "This is a flowed line with a signature.\n-- \nSig line\n"
    );

    let raw_delsp = "From: a@example.com\r\nTo: b@example.com\r\nSubject: flowed\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8; format=flowed; delsp=yes\r\n\r\nこれは長い \r\n文です。\r\n".as_bytes();
    let parsed_delsp = mime::parse(raw_delsp, "acc");
    assert_eq!(parsed_delsp.body_text, "これは長い文です。\n");

    // Without format=flowed the same bytes remain literal line breaks.
    let plain = b"From: a@example.com\r\nSubject: plain\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nThis is a flowed \r\nline.\r\n";
    let parsed_plain = mime::parse(plain, "acc");
    assert!(parsed_plain.body_text.contains("\r\n") || parsed_plain.body_text.contains('\n'));
    assert!(parsed_plain.body_text.contains("flowed "));
}
