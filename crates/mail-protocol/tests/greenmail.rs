//! GreenMail-backed integration tests (feature "greenmail", #[ignore]d).
//!
//! Run with:
//!   cargo test -p mail-protocol --features greenmail --test greenmail -- --ignored --nocapture
//!
//! Each test launches its own GreenMail (tests/common) on offset ports
//! 14143/14025 and talks plaintext IMAP/SMTP via the test-only modes.

#![cfg(feature = "greenmail")]

mod common;

use common::GreenMail;
use mail_protocol::imap::{
    AuthSecret, FetchItems, ImapConnection, QresyncParams, StoreMode, TlsMode,
};
use mail_protocol::mime;
use mail_protocol::search::translate_search;
use mail_protocol::smtp::{send as smtp_send, Envelope, SmtpSecurity};

const ALICE: &str = "alice@test.emayl";
const ALICE_PASSWORD: &str = "password123";
const BOB: &str = "bob@test.emayl";
const BOB_PASSWORD: &str = "password123";

async fn connect_alice(server: &GreenMail) -> ImapConnection {
    ImapConnection::connect(
        "127.0.0.1",
        server.imap_port,
        TlsMode::PlainAllowedForTests,
        ALICE,
        &AuthSecret::Password(ALICE_PASSWORD.to_string()),
    )
    .await
    .expect("alice IMAP login")
}

fn threaded_raw(
    subject: &str,
    message_id: &str,
    references: Option<&str>,
    in_reply_to: Option<&str>,
) -> Vec<u8> {
    let mut headers = format!(
        "From: Alice Tester <alice@test.emayl>\r\nTo: bob@test.emayl\r\nSubject: {}\r\nDate: Thu, 10 Dec 2026 12:00:00 +0000\r\nMessage-ID: <{}>\r\n",
        subject, message_id
    );
    if let Some(refs) = references {
        headers.push_str(&format!("References: {}\r\n", refs));
    }
    if let Some(irt) = in_reply_to {
        headers.push_str(&format!("In-Reply-To: {}\r\n", irt));
    }
    headers.push_str(
        "MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"GMBOUND\"\r\n\r\n",
    );
    headers.push_str("--GMBOUND\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 7bit\r\n\r\nHello from GreenMail fixture\r\n");
    headers.push_str("--GMBOUND\r\nContent-Type: text/plain; name=\"note.txt\"\r\nContent-Disposition: attachment; filename=\"note.txt\"\r\nContent-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n");
    headers.push_str("--GMBOUND--\r\n");
    headers.into_bytes()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires GreenMail; run with --features greenmail -- --ignored"]
async fn imap_append_search_fetch_store_round_trip() {
    let server = GreenMail::start();
    let mut conn = connect_alice(&server).await;

    let caps = conn.capabilities().await.expect("capabilities");
    assert!(
        caps.iter().any(|c| c.eq_ignore_ascii_case("IMAP4REV1")),
        "caps: {:?}",
        caps
    );

    let folders = conn.list_folders().await.expect("list");
    assert!(
        folders.iter().any(|f| f.path.eq_ignore_ascii_case("INBOX")),
        "folders: {:?}",
        folders.iter().map(|f| &f.path).collect::<Vec<_>>()
    );

    let info = conn
        .select("INBOX", false, None)
        .await
        .expect("select INBOX");
    assert!(info.uidvalidity > 0, "uidvalidity: {}", info.uidvalidity);
    assert!(!info.qresync_applied);
    assert!(!info.needs_rescan);

    let subject = server.unique_subject("GM-append");
    let raw = threaded_raw(&subject, "gm-append-1@test.emayl", None, None);
    conn.append("INBOX", &[], None, &raw).await.expect("append");

    let status = conn
        .status("INBOX", &["UIDNEXT", "UIDVALIDITY", "MESSAGES"])
        .await
        .expect("status");
    assert!(status.messages >= 1, "status: {:?}", status);
    assert!(status.uidnext > 0);

    let translated = translate_search(&format!("subject:{}", subject));
    let uids = conn
        .uid_search(&translated.criteria)
        .await
        .expect("uid search");
    assert!(
        !uids.is_empty(),
        "search {:?} found nothing",
        translated.criteria
    );

    let fetched = conn
        .uid_fetch_headers(&uids, &FetchItems::default())
        .await
        .expect("fetch headers");
    let hit = fetched
        .iter()
        .find(|m| String::from_utf8_lossy(&m.header_block).contains(&subject))
        .expect("appended message in fetch results");
    let parsed = mime::parse(&hit.header_block, "acc-gm");
    assert_eq!(parsed.message.subject, subject);
    assert_eq!(parsed.message.sender.email, "alice@test.emayl");

    let raw_fetched = conn.uid_fetch_raw(&[hit.uid]).await.expect("fetch raw");
    let parsed_full = mime::parse(&raw_fetched[0].body.clone().expect("body bytes"), "acc-gm");
    assert_eq!(parsed_full.message.subject, subject);
    let listed = parsed_full
        .message
        .attachments
        .clone()
        .expect("attachment listed");
    assert_eq!(listed.len(), 1, "parts: {:?}", parsed_full.parts);
    assert_eq!(listed[0].filename, "note.txt");
    assert_eq!(listed[0].body, "aGVsbG8=");

    conn.uid_store(&[hit.uid], StoreMode::Add, &["\\Seen".to_string()])
        .await
        .expect("store seen");
    let refetched = conn
        .uid_fetch_headers(&[hit.uid], &FetchItems::default())
        .await
        .expect("re-fetch");
    assert!(
        refetched[0]
            .flags
            .iter()
            .any(|f| f.eq_ignore_ascii_case("\\Seen")),
        "flags after store: {:?}",
        refetched[0].flags
    );

    // QRESYNC resume parameters cannot be expressed by async-imap; the
    // fallback must be flagged (needs_rescan) rather than silently OK.
    let resumed = conn
        .select(
            "INBOX",
            true,
            Some(QresyncParams {
                uidvalidity: info.uidvalidity as u32,
                modseq: 1,
            }),
        )
        .await
        .expect("select with qresync params");
    assert!(!resumed.qresync_applied);
    assert!(resumed.needs_rescan);
    assert!(resumed.vanished.is_empty());

    // Created folder appears in a fresh LIST and accepts APPEND.
    let folder_name = format!("EmaylGM{}", std::process::id());
    let _ = conn.create_mailbox(&folder_name).await;
    conn.append(&folder_name, &[], None, &raw)
        .await
        .expect("append to created folder");
    let folders_after = conn.list_folders().await.expect("list after create");
    assert!(
        folders_after.iter().any(|f| f.path == folder_name),
        "folders: {:?}",
        folders_after.iter().map(|f| &f.path).collect::<Vec<_>>()
    );

    conn.logout().await.expect("logout");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires GreenMail; run with --features greenmail -- --ignored"]
async fn threaded_messages_share_thread_key() {
    let server = GreenMail::start();
    let mut conn = connect_alice(&server).await;
    conn.select("INBOX", false, None).await.expect("select");

    let tag = server.unique_subject("GM-thread");
    let parent_raw = threaded_raw(&format!("{} parent", tag), "gm-root@test.emayl", None, None);
    let child_raw = threaded_raw(
        &format!("Re: {} parent", tag),
        "gm-child@test.emayl",
        Some("<gm-root@test.emayl>"),
        Some("<gm-root@test.emayl>"),
    );
    conn.append("INBOX", &[], None, &parent_raw)
        .await
        .expect("append parent");
    conn.append("INBOX", &[], None, &child_raw)
        .await
        .expect("append child");

    let translated = translate_search(&format!("subject:{}", tag));
    let uids = conn.uid_search(&translated.criteria).await.expect("search");
    assert!(uids.len() >= 2, "both messages found: {:?}", uids);
    let fetched = conn
        .uid_fetch_headers(&uids, &FetchItems::default())
        .await
        .expect("fetch");
    let mut keys: Vec<String> = Vec::new();
    for message in &fetched {
        let parsed = mime::parse(&message.header_block, "acc-gm");
        keys.push(parsed.thread_key.clone());
    }
    assert!(
        keys.iter().all(|k| k == "gm-root@test.emayl"),
        "shared root key: {:?}",
        keys
    );
    conn.logout().await.expect("logout");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires GreenMail; run with --features greenmail -- --ignored"]
async fn smtp_send_lands_in_recipient_inbox() {
    let server = GreenMail::start();
    let subject = server.unique_subject("GM-smtp");
    let outgoing = mail_core::OutgoingMessage {
        from_email: None,
        to: vec![mail_core::Participant::from_email(BOB)],
        cc: None,
        bcc: None,
        subject: subject.clone(),
        body_html: "<p>Delivered via SMTP test</p>".to_string(),
        body_text: "Delivered via SMTP test".to_string(),
        attachments: Vec::new(),
        in_reply_to: None,
        references: None,
        thread_id: None,
        message_id: None,
        date: None,
    };
    let from = mail_core::Participant::new("Alice Tester", ALICE);
    let raw = mime::build_outgoing(&outgoing, &from);
    let envelope = Envelope {
        from: ALICE.to_string(),
        to: vec![BOB.to_string()],
        cc: Vec::new(),
        bcc: Vec::new(),
    };
    let report = smtp_send(
        "127.0.0.1",
        server.smtp_port,
        SmtpSecurity::PlainAllowedForTests,
        ALICE,
        &AuthSecret::Password(ALICE_PASSWORD.to_string()),
        &envelope,
        &raw,
    )
    .await
    .expect("smtp send");
    assert_eq!(report.accepted, vec![BOB.to_string()]);
    assert!(report.rejected.is_empty());

    // Verify through IMAP as the recipient.
    let mut bob = ImapConnection::connect(
        "127.0.0.1",
        server.imap_port,
        TlsMode::PlainAllowedForTests,
        BOB,
        &AuthSecret::Password(BOB_PASSWORD.to_string()),
    )
    .await
    .expect("bob login");
    bob.select("INBOX", false, None)
        .await
        .expect("bob select INBOX");
    let translated = translate_search(&format!("subject:{}", subject));
    let uids = bob
        .uid_search(&translated.criteria)
        .await
        .expect("bob search");
    assert!(
        !uids.is_empty(),
        "smtp message in bob inbox (criteria {})",
        translated.criteria
    );
    let fetched = bob
        .uid_fetch_headers(&uids, &FetchItems::default())
        .await
        .expect("bob fetch");
    let parsed = mime::parse(&fetched[0].header_block, "acc-bob");
    assert_eq!(parsed.message.subject, subject);
    assert_eq!(parsed.message.sender.email, ALICE);
    bob.logout().await.expect("bob logout");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires GreenMail; run with --features greenmail -- --ignored"]
async fn idle_wait_times_out_cleanly() {
    let server = GreenMail::start();
    let mut conn = connect_alice(&server).await;
    conn.select("INBOX", false, None).await.expect("select");
    let has_idle = conn.has_capability("IDLE");
    let outcome = conn.idle(std::time::Duration::from_secs(2)).await;
    match outcome {
        mail_protocol::imap::IdleOutcome::Timeout | mail_protocol::imap::IdleOutcome::Changed => {}
        mail_protocol::imap::IdleOutcome::Unsupported => {
            assert!(
                !has_idle,
                "server advertised IDLE but idle() said unsupported"
            );
        }
        mail_protocol::imap::IdleOutcome::Disconnected => {
            panic!(
                "idle disconnected (capabilities: {:?})",
                conn.cached_capabilities()
            )
        }
    }
    if conn.is_connected() {
        conn.logout().await.expect("logout after idle");
    }
}
