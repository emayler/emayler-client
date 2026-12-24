//! GreenMail-backed vertical-slice test for the sync engine
//! (feature "greenmail", #[ignore]d).
//!
//! Run with:
//!   cargo test -p mail-sync --features greenmail --test greenmail -- --ignored --test-threads=1
//!
//! One server, one sequential scenario:
//! 1. seed Alice INBOX via APPEND, first engine pass, assert storage /
//!    threads / sanitization / FTS / promotions category;
//! 2. incremental pass: 2 appended, 1 marked Seen, 1 expunged;
//! 3. outbox reply delivered to Bob and appended to Alice Sent;
//! 4. UIDVALIDITY reset (INBOX delete/recreate when the server allows
//!    it, else the ResetMe user folder) re-syncs without duplicates;
//! 5. folder_sync_state survives a storage reopen.

#![cfg(feature = "greenmail")]

mod common;

use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use common::GreenMail;
use mail_core::{OutgoingMessage, Participant};
use mail_protocol::imap::{AuthSecret, ImapConnection, StoreMode, TlsMode};
use mail_protocol::search::translate_search;
use mail_security::secrets::{MemoryStore, Secret, SecretStore};
use mail_storage::records::AccountRecord;
use mail_storage::{ImapSettings, Storage};
use mail_sync::engine::SyncEngine;
use mail_sync::manager::ImapTransport;
use mail_sync::outbox::{OutboxWorker, ProtocolMessageSender};
use mail_sync::watcher::NoopEvents;

const ALICE: &str = "alice@test.emayl";
const BOB: &str = "bob@test.emayl";
const PASSWORD: &str = "password123";
const ACC: &str = "acc-alice";

fn now_rfc2822() -> String {
    chrono::Utc::now()
        .format("%a, %d %b %Y %H:%M:%S +0000")
        .to_string()
}

fn headers(from: &str, to: &str, subject: &str, message_id: &str, extra: &str) -> String {
    format!(
        "From: {from}\r\nTo: {to}\r\nSubject: {subject}\r\nDate: {}\r\nMessage-ID: <{message_id}>\r\n{extra}",
        now_rfc2822()
    )
}

fn plain_msg(
    from: &str,
    to: &str,
    subject: &str,
    message_id: &str,
    extra: &str,
    body: &str,
) -> Vec<u8> {
    format!(
        "{}MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{}\r\n",
        headers(from, to, subject, message_id, extra),
        body
    )
    .into_bytes()
}

fn html_promo_msg(from: &str, to: &str, subject: &str, message_id: &str, token: &str) -> Vec<u8> {
    let html = format!(
        "<html><body><h1>{subject}</h1><script>alert('mustneverrun')</script><p><a href=\"javascript:alert(1)\">bad link</a></p></body></html>"
    );
    format!(
        "{}MIME-Version: 1.0\r\nContent-Type: multipart/alternative; boundary=\"ALT42\"\r\n\r\n--ALT42\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSeasonal deals {token} shop now\r\n--ALT42\r\nContent-Type: text/html; charset=utf-8\r\n\r\n{}\r\n--ALT42--\r\n",
        headers(
            from,
            to,
            subject,
            message_id,
            "List-Unsubscribe: <https://shop.example/u>\r\n"
        ),
        html
    )
    .into_bytes()
}

fn attachment_msg(from: &str, to: &str, subject: &str, message_id: &str, token: &str) -> Vec<u8> {
    format!(
        "{}MIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"MIX42\"\r\n\r\n--MIX42\r\nContent-Type: text/plain; charset=utf-8\r\n\r\ninvoice attached {token}\r\n--MIX42\r\nContent-Type: text/plain; name=\"note.txt\"\r\nContent-Disposition: attachment; filename=\"note.txt\"\r\nContent-Transfer-Encoding: base64\r\n\r\naGVsbG8=\r\n--MIX42--\r\n",
        headers(from, to, subject, message_id, "")
    )
    .into_bytes()
}

async fn connect_plain(server: &GreenMail, user: &str) -> ImapConnection {
    ImapConnection::connect(
        "127.0.0.1",
        server.imap_port,
        TlsMode::PlainAllowedForTests,
        user,
        &AuthSecret::Password(PASSWORD.to_string()),
    )
    .await
    .expect("plain IMAP login")
}

fn setup_storage(path: &std::path::Path, server: &GreenMail) -> (Arc<Storage>, Arc<MemoryStore>) {
    let storage = Arc::new(Storage::open(path).expect("open storage"));
    storage
        .upsert_account(&AccountRecord::new(ACC, ALICE, "imap"))
        .expect("account");
    storage
        .upsert_imap_settings(&ImapSettings {
            account_id: ACC.to_string(),
            imap_host: "127.0.0.1".to_string(),
            imap_port: server.imap_port,
            imap_security: "tls".to_string(),
            imap_username: ALICE.to_string(),
            smtp_host: "127.0.0.1".to_string(),
            smtp_port: server.smtp_port,
            smtp_security: "tls".to_string(),
            smtp_username: ALICE.to_string(),
            auth_method: "password".to_string(),
            server_saves_sent: false,
        })
        .expect("settings");
    let secrets = Arc::new(MemoryStore::new());
    secrets
        .put(ACC, &Secret::Password(PASSWORD.to_string()))
        .expect("secret");
    (storage, secrets)
}

/// Runs passes on a fresh connection until complete (bounded).
/// Returns the summed fetched count across passes.
async fn run_to_complete(engine: &SyncEngine, server: &GreenMail, refresh_first: bool) -> u32 {
    let conn = connect_plain(server, ALICE).await;
    let mut transport = ImapTransport(conn);
    let mut total = 0u32;
    let mut refresh = refresh_first;
    for _ in 0..10 {
        let result = engine
            .run_pass(ACC, &mut transport, refresh)
            .await
            .expect("run_pass");
        refresh = false;
        total += result.fetched;
        if result.complete {
            break;
        }
    }
    let _ = transport.0.logout().await;
    total
}

async fn append_tracked(
    conn: &mut ImapConnection,
    folder: &str,
    raw: &[u8],
    flags: &[&str],
) -> u32 {
    let before = conn
        .status(folder, &["UIDNEXT"])
        .await
        .expect("status")
        .uidnext;
    let flag_strings: Vec<String> = flags.iter().map(|f| f.to_string()).collect();
    conn.append(folder, &flag_strings, None, raw)
        .await
        .expect("append");
    before
}

fn mailbox_id(storage: &Storage, name: &str) -> String {
    storage
        .list_mailboxes(ACC)
        .expect("mailboxes")
        .into_iter()
        .find(|mb| mb.name == name)
        .map(|mb| mb.id)
        .unwrap_or_else(|| panic!("mailbox {name} in storage"))
}

/// Minimal synchronous raw IMAP client for DELETE/CREATE/APPEND
/// (ImapConnection exposes no delete-mailbox call).
fn raw_delete_create_append(port: u16, folder: &str, old_name: &str, raw: &[u8]) -> bool {
    let stream = match TcpStream::connect(("127.0.0.1", port)) {
        Ok(stream) => stream,
        Err(_) => return false,
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let mut writer = match stream.try_clone() {
        Ok(w) => w,
        Err(_) => return false,
    };
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return false;
    }
    fn tagged(reader: &mut BufReader<TcpStream>, tag: &str) -> String {
        let mut last = String::new();
        loop {
            let mut buf = String::new();
            match reader.read_line(&mut buf) {
                Ok(0) => break,
                Ok(_) => {
                    last = buf.clone();
                    if buf.starts_with(&format!("{tag} ")) {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        last
    }
    let _ = writeln!(writer, "a LOGIN {ALICE} {PASSWORD}");
    let _ = writer.flush();
    let login = tagged(&mut reader, "a");
    if !login.contains("a OK") {
        return false;
    }
    let _ = writeln!(writer, "b RENAME \"{folder}\" \"{old_name}\"");
    let _ = writer.flush();
    let deleted = tagged(&mut reader, "b");
    if !deleted.contains("b OK") {
        let _ = writeln!(writer, "z LOGOUT");
        let _ = writer.flush();
        let _ = tagged(&mut reader, "z");
        return false;
    }
    let _ = writeln!(writer, "c CREATE \"{folder}\"");
    let _ = writer.flush();
    let _ = tagged(&mut reader, "c");
    let _ = writeln!(writer, "d APPEND \"{folder}\" {{{}}}", raw.len());
    let _ = writer.flush();
    // Continuation line.
    let mut cont = String::new();
    let _ = reader.read_line(&mut cont);
    let _ = writer.write_all(raw);
    let _ = writer.write_all(b"\r\n");
    let _ = writer.flush();
    let appended = tagged(&mut reader, "d");
    let _ = writeln!(writer, "z LOGOUT");
    let _ = writer.flush();
    let _ = tagged(&mut reader, "z");
    appended.contains("d OK")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires GreenMail; run with --features greenmail -- --ignored"]
async fn greenmail_vertical_slice() {
    let server = GreenMail::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("mail.db");
    let (storage, secrets) = setup_storage(&db_path, &server);
    let engine = SyncEngine::new(storage.clone());
    let tag = server
        .unique_subject("EMSYNC")
        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
    let token = |prefix: &str| format!("{prefix}{tag}");

    // ---- seed ------------------------------------------------------
    let mut conn = connect_plain(&server, ALICE).await;
    let caps = conn.cached_capabilities().to_vec();
    eprintln!("GreenMail capabilities: {caps:?}");
    let folders = conn.list_folders().await.expect("list");
    eprintln!(
        "GreenMail folders: {:?}",
        folders.iter().map(|f| &f.path).collect::<Vec<_>>()
    );
    let _ = conn.create_mailbox("Sent").await;
    conn.select("INBOX", false, None)
        .await
        .expect("select INBOX");

    let root_id = format!("root-{tag}@test.emayl");
    let subject = format!("{tag} Quarterly planning");
    let m1 = plain_msg(
        "Bob <bob@test.emayl>",
        ALICE,
        &subject,
        &root_id,
        "",
        &format!("root body {}", token("chain")),
    );
    let m1_uid = append_tracked(&mut conn, "INBOX", &m1, &[]).await;
    let m2_id = format!("child1-{tag}@test.emayl");
    let m2 = plain_msg(
        "Alice <alice@test.emayl>",
        BOB,
        &format!("Re: {subject}"),
        &m2_id,
        &format!("In-Reply-To: <{root_id}>\r\nReferences: <{root_id}>\r\n"),
        "reply one",
    );
    append_tracked(&mut conn, "INBOX", &m2, &[]).await;
    let m3_id = format!("child2-{tag}@test.emayl");
    let m3 = plain_msg(
        "Bob <bob@test.emayl>",
        ALICE,
        &format!("Re: {subject}"),
        &m3_id,
        &format!("In-Reply-To: <{m2_id}>\r\nReferences: <{root_id}> <{m2_id}>\r\n"),
        "reply two",
    );
    append_tracked(&mut conn, "INBOX", &m3, &[]).await;
    let m4_id = format!("child3-{tag}@test.emayl");
    let m4 = plain_msg(
        "Alice <alice@test.emayl>",
        BOB,
        &format!("Re: {subject}"),
        &m4_id,
        &format!("In-Reply-To: <{m3_id}>\r\nReferences: <{root_id}> <{m2_id}> <{m3_id}>\r\n"),
        "reply three",
    );
    append_tracked(&mut conn, "INBOX", &m4, &[]).await;

    let promo = html_promo_msg(
        "Deals <deals@shop.example>",
        ALICE,
        &format!("{tag} Weekly deals"),
        &format!("promo-{tag}@test.emayl"),
        &token("promo"),
    );
    append_tracked(&mut conn, "INBOX", &promo, &[]).await;
    let attach = attachment_msg(
        "Billing <billing@saas.example>",
        ALICE,
        &format!("{tag} Invoice"),
        &format!("attach-{tag}@test.emayl"),
        &token("attach"),
    );
    append_tracked(&mut conn, "INBOX", &attach, &[]).await;
    let uni = plain_msg(
        "Yuki <yuki@tokyo.example>",
        ALICE,
        &format!("{tag} Multilingual"),
        &format!("uni-{tag}@test.emayl"),
        "",
        &format!("yuki {} \u{65e5}\u{672c}\u{8a9e} \u{1f389}", token("uni")),
    );
    append_tracked(&mut conn, "INBOX", &uni, &["\\Seen"]).await;
    let seen_one = plain_msg(
        "Bob <bob@test.emayl>",
        ALICE,
        &format!("{tag} SeenOne"),
        &format!("seen-{tag}@test.emayl"),
        "",
        &format!("seen body {}", token("seenone")),
    );
    append_tracked(&mut conn, "INBOX", &seen_one, &["\\Seen"]).await;
    let expunge_raw = plain_msg(
        "Bob <bob@test.emayl>",
        ALICE,
        &format!("{tag} Expungeme"),
        &format!("expunge-{tag}@test.emayl"),
        "",
        &format!("expunge body {}", token("expunge")),
    );
    let expunge_uid = append_tracked(&mut conn, "INBOX", &expunge_raw, &[]).await;
    conn.logout().await.expect("logout seed");

    // ---- scenario 1: first full sync -------------------------------
    let fetched1 = run_to_complete(&engine, &server, true).await;
    eprintln!("phase1 fetched={fetched1}");
    assert!(fetched1 >= 9, "seeded 9 inbox messages, fetched {fetched1}");
    assert!(
        storage.count_messages(ACC).expect("count") >= 9,
        "storage holds the seeded mail"
    );
    let chain = storage.get_thread(ACC, &root_id).expect("chain thread");
    assert_eq!(
        chain.messages.len(),
        4,
        "4-message References chain shares one thread"
    );
    assert_eq!(
        engine.take_new_mail_threads(ACC).expect("drain"),
        Vec::<String>::new(),
        "backfill never queues new mail"
    );

    let promo_hits = storage
        .search_messages(&token("promo"))
        .expect("search promo");
    assert_eq!(promo_hits.len(), 1, "FTS finds the promo body word");
    let promo_thread = storage
        .get_thread(ACC, promo_hits[0].thread_id.as_deref().expect("thread id"))
        .expect("promo thread");
    let promo_msg = &promo_thread.messages[0];
    assert!(
        !promo_msg
            .processed_html
            .to_ascii_lowercase()
            .contains("<script"),
        "script tag sanitized away: {}",
        promo_msg.processed_html
    );
    assert!(
        !promo_msg.processed_html.contains("mustneverrun"),
        "script body removed: {}",
        promo_msg.processed_html
    );
    assert!(
        !promo_msg.processed_html.contains("javascript:"),
        "javascript link stripped: {}",
        promo_msg.processed_html
    );
    let promo_row = storage
        .get_message(&promo_msg.id)
        .expect("get")
        .expect("row");
    assert_eq!(promo_row.category.as_deref(), Some("promotions"));

    let attach_hits = storage
        .search_messages(&token("attach"))
        .expect("search attach");
    assert_eq!(attach_hits.len(), 1);
    let attach_thread = storage
        .get_thread(ACC, attach_hits[0].thread_id.as_deref().expect("thread"))
        .expect("attach thread");
    let atts = attach_thread.messages[0]
        .attachments
        .clone()
        .expect("attachments");
    assert_eq!(atts.len(), 1);
    assert_eq!(atts[0].filename, "note.txt");

    let uni_hits = storage.search_messages(&token("uni")).expect("search uni");
    assert_eq!(uni_hits.len(), 1);
    let uni_body = uni_hits[0].decoded_body.clone().unwrap_or_default() + &uni_hits[0].body;
    assert!(
        uni_body.contains('\u{1f389}'),
        "unicode survives: {uni_body}"
    );

    // ---- scenario 2: incremental -----------------------------------
    let mut conn = connect_plain(&server, ALICE).await;
    conn.select("INBOX", false, None).await.expect("select");
    let fresh1 = plain_msg(
        "Bob <bob@test.emayl>",
        ALICE,
        &format!("{tag} FreshOne"),
        &format!("fresh1-{tag}@test.emayl"),
        "",
        &format!("fresh body {}", token("freshone")),
    );
    append_tracked(&mut conn, "INBOX", &fresh1, &[]).await;
    let fresh2 = plain_msg(
        "Bob <bob@test.emayl>",
        ALICE,
        &format!("{tag} FreshTwo"),
        &format!("fresh2-{tag}@test.emayl"),
        "",
        &format!("fresh body {}", token("freshtwo")),
    );
    append_tracked(&mut conn, "INBOX", &fresh2, &[]).await;
    conn.uid_store(&[m1_uid], StoreMode::Add, &["\\Seen".to_string()])
        .await
        .expect("store seen");
    conn.uid_store(&[expunge_uid], StoreMode::Add, &["\\Deleted".to_string()])
        .await
        .expect("store deleted");
    let expunged = conn.uid_expunge(&[expunge_uid]).await.expect("uid expunge");
    eprintln!("expunged uids: {expunged:?}");
    conn.logout().await.expect("logout2");

    let inbox_mb = mailbox_id(&storage, "INBOX");
    let mut fetched2_total = 0u32;
    let mut passes = 0;
    loop {
        passes += 1;
        let conn = connect_plain(&server, ALICE).await;
        let mut transport = ImapTransport(conn);
        let result = engine
            .run_pass(ACC, &mut transport, false)
            .await
            .expect("pass");
        fetched2_total += result.fetched;
        let _ = transport.0.logout().await;
        let known = storage.known_uids(&inbox_mb).expect("known");
        if !known.contains(&u64::from(expunge_uid)) {
            break;
        }
        assert!(
            passes < 8,
            "expunge diff must run by poll 5; known={known:?}"
        );
    }
    eprintln!("phase2 passes={passes} fetched={fetched2_total}");
    assert_eq!(
        fetched2_total, 2,
        "only the two fresh messages were fetched"
    );
    let known = storage.known_uids(&inbox_mb).expect("known");
    assert!(
        !known.contains(&u64::from(expunge_uid)),
        "expunged gone locally"
    );
    let m1_row = storage
        .message_at(&inbox_mb, u64::from(m1_uid))
        .expect("at")
        .expect("row");
    assert!(!m1_row.unread, "Seen flag follows the server");
    assert_eq!(
        storage
            .search_messages(&token("freshone"))
            .expect("s")
            .len(),
        1
    );
    assert_eq!(
        storage
            .search_messages(&token("freshtwo"))
            .expect("s")
            .len(),
        1
    );
    assert!(
        storage
            .search_messages(&token("expunge"))
            .expect("s")
            .is_empty(),
        "expunged message leaves FTS too"
    );

    // ---- scenario 3: outbox ----------------------------------------
    let reply = OutgoingMessage {
        to: vec![Participant::from_email(BOB)],
        subject: format!("Re: {subject}"),
        body_text: format!("reply body {}", token("outboxreply")),
        body_html: format!("<p>reply body {}</p>", token("outboxreply")),
        in_reply_to: Some(format!("<{root_id}>")),
        references: Some(format!("<{root_id}>")),
        thread_id: Some(root_id.clone()),
        ..OutgoingMessage::default()
    };
    storage.enqueue_outgoing(&reply, "").expect("enqueue");
    let worker = OutboxWorker::new(
        storage.clone(),
        secrets.clone(),
        Arc::new(NoopEvents),
        Arc::new(ProtocolMessageSender::plain_for_tests()),
    );
    let mut sent_ok = false;
    for _ in 0..10 {
        worker.tick().await.expect("outbox tick");
        if storage.list_outbox(Some("sent")).expect("list").len() == 1 {
            sent_ok = true;
            break;
        }
    }
    assert!(
        sent_ok,
        "outbox entry sent: {:?}",
        storage.list_outbox(None).expect("list")
    );

    let mut bob = connect_plain(&server, BOB).await;
    bob.select("INBOX", false, None).await.expect("bob select");
    let criteria = translate_search(&format!("subject:{tag}")).criteria;
    let bob_uids = bob.uid_search(&criteria).await.expect("bob search");
    assert!(
        !bob_uids.is_empty(),
        "reply in Bob inbox (criteria {criteria})"
    );
    let bob_raw = bob.uid_fetch_raw(&bob_uids).await.expect("bob fetch");
    assert!(
        bob_raw.iter().any(|m| {
            m.body
                .as_ref()
                .is_some_and(|b| String::from_utf8_lossy(b).contains(&token("outboxreply")))
        }),
        "Bob received the outbox body"
    );
    bob.logout().await.expect("bob logout");

    let mut alice = connect_plain(&server, ALICE).await;
    alice
        .select("Sent", false, None)
        .await
        .expect("select Sent");
    let sent_uids = alice.uid_search(&criteria).await.expect("sent search");
    assert!(!sent_uids.is_empty(), "APPEND copy in Alice Sent");
    alice.logout().await.expect("alice logout");
    let _ = run_to_complete(&engine, &server, false).await;
    let reply_hits = storage
        .search_messages(&token("outboxreply"))
        .expect("search reply");
    assert!(!reply_hits.is_empty(), "Sent copy indexed locally");

    // ---- scenario 4: UIDVALIDITY reset -----------------------------
    let mut conn = connect_plain(&server, ALICE).await;
    let _ = conn.create_mailbox("ResetMe").await;
    let legacy = plain_msg(
        "Bob <bob@test.emayl>",
        ALICE,
        &format!("{tag} ResetOld"),
        &format!("resetold-{tag}@test.emayl"),
        "",
        &format!("reset old {}", token("resetold")),
    );
    append_tracked(&mut conn, "ResetMe", &legacy, &[]).await;
    conn.logout().await.expect("logout reset seed");
    run_to_complete(&engine, &server, true).await;
    let reset_mb = mailbox_id(&storage, "ResetMe");
    assert_eq!(known_helper(&storage, &reset_mb).len(), 1);

    // GreenMail UIDVALIDITY is epoch-seconds at CREATE time; wait
    // out a second boundary since server start/original creation.
    std::thread::sleep(std::time::Duration::from_millis(1200));
    let fresh_reset = plain_msg(
        "Bob <bob@test.emayl>",
        ALICE,
        &format!("{tag} ResetNew"),
        &format!("resetnew-{tag}@test.emayl"),
        "",
        &format!("reset new {}", token("resetnew")),
    );
    // GreenMail refuses DELETE INBOX, drops the connection when a
    // previously-selected folder is deleted, and preserves the
    // INBOX UIDVALIDITY across rename+recreate. A user-folder
    // rename+recreate gets a fresh UIDVALIDITY (epoch-seconds at
    // CREATE) and exercises the identical engine reset ladder;
    // the INBOX-specific reset is covered by the mock unit test.
    assert!(
        raw_delete_create_append(
            server.imap_port,
            "ResetMe",
            &format!("ResetMeOld{tag}"),
            &fresh_reset
        ),
        "ResetMe rename/recreate"
    );
    let target_folder = "ResetMe";
    let target_mb = mailbox_id(&storage, "ResetMe");
    let before = previous_row(&storage, &target_mb);
    let _ = run_to_complete(&engine, &server, true).await;
    let after = storage.get_mailbox(&target_mb).expect("mb").expect("row");
    eprintln!(
        "target {target_folder}: uidvalidity {} -> {}",
        before.uidvalidity, after.uidvalidity
    );
    let target_known = known_helper(&storage, &target_mb);
    assert_eq!(
        target_known.len(),
        1,
        "folder reset to the single fresh message, no duplicates: {target_known:?}"
    );
    let fresh_uid = target_known[0];
    let fresh_token = if target_folder == "INBOX" {
        token("reborn")
    } else {
        token("resetnew")
    };
    let fresh_hits = storage.search_messages(&fresh_token).expect("search fresh");
    assert_eq!(fresh_hits.len(), 1, "fresh message indexed");
    let fresh_row = storage
        .get_message(&fresh_hits[0].id)
        .expect("get")
        .expect("row");
    assert_eq!(fresh_row.mailbox_id, target_mb);
    assert_eq!(fresh_row.uid, fresh_uid);
    assert_ne!(after.uidvalidity, before.uidvalidity, "UIDVALIDITY changed");

    // ---- scenario 5: restart resilience ----------------------------
    drop(worker);
    drop(engine);
    drop(storage);
    let reopened = Storage::open(&db_path).expect("reopen");
    assert_eq!(reopened.schema_version().expect("version"), 12);
    let states = reopened.list_folder_sync_states(ACC).expect("states");
    assert!(!states.is_empty(), "folder_sync_state rows survive restart");
    assert!(
        states
            .iter()
            .any(|s| s.mailbox_id == target_mb && s.uid_next == fresh_uid + 1),
        "target folder state survives: {states:?}"
    );
    eprintln!("vertical slice complete (target_folder={target_folder})");
}

fn known_helper(storage: &Storage, mailbox_id: &str) -> Vec<u64> {
    storage.known_uids(mailbox_id).expect("known")
}

/// Round-1 move push: a local move_thread (delete-to-trash) must land
/// on the server as a MOVE/COPY+expunge via the outbox worker
/// (audit R2 P1-5). GreenMail advertises MOVE, exercising uid_mv.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires GreenMail; run with --features greenmail -- --ignored"]
async fn greenmail_move_push() {
    let server = GreenMail::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("mail.db");
    let (storage, secrets) = setup_storage(&db_path, &server);
    let mut settings = storage
        .get_imap_settings(ACC)
        .expect("settings")
        .expect("settings row");
    settings.imap_security = "plain".to_string();
    settings.smtp_security = "plain".to_string();
    storage
        .upsert_imap_settings(&settings)
        .expect("plain settings");

    let engine = SyncEngine::new(storage.clone());
    let tag = server
        .unique_subject("EMMOVE")
        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
    let mut conn = connect_plain(&server, ALICE).await;
    let _ = conn.create_mailbox("Sent").await;
    let _ = conn.create_mailbox("Trash").await;
    conn.select("INBOX", false, None)
        .await
        .expect("select INBOX");
    let raw = plain_msg(
        "Bob <bob@test.emayl>",
        ALICE,
        &format!("{tag} move push test"),
        &format!("move-{tag}@test.emayl"),
        "",
        "move push body",
    );
    let uid = append_tracked(&mut conn, "INBOX", &raw, &[]).await;
    let _ = conn.logout().await;

    let fetched = run_to_complete(&engine, &server, true).await;
    assert!(fetched >= 1, "seeded message synced");
    let thread_key = format!("move-{tag}@test.emayl");
    storage
        .move_thread(ACC, &thread_key, "TRASH")
        .expect("local move");
    // move_thread queued a durable move op for the origin location.
    let queued = storage.list_outbox(None).expect("outbox");
    assert!(
        queued
            .iter()
            .any(|e| e.payload_json.contains("\"kind\":\"move\"")),
        "move op queued: {queued:?}"
    );
    let worker = OutboxWorker::new(
        storage.clone(),
        secrets.clone(),
        Arc::new(NoopEvents),
        Arc::new(ProtocolMessageSender::plain_for_tests()),
    );
    worker.tick().await.expect("outbox tick");
    assert_eq!(storage.list_outbox(Some("sent")).expect("sent").len(), 1);

    // Server truth: gone from INBOX, present in Trash.
    let mut verify = connect_plain(&server, ALICE).await;
    verify
        .select("INBOX", false, None)
        .await
        .expect("select INBOX verify");
    let in_inbox = verify
        .uid_fetch_headers(&[uid], &mail_protocol::imap::FetchItems::default())
        .await
        .expect("fetch inbox");
    assert!(in_inbox.is_empty(), "moved away from INBOX: {in_inbox:?}");
    verify
        .select("Trash", false, None)
        .await
        .expect("select Trash verify");
    let in_trash = verify.uid_search("ALL").await.expect("search Trash");
    assert_eq!(in_trash.len(), 1, "one message in Trash: {in_trash:?}");
}

/// Round-1 flag-push: a queued flagStore outbox op must land on the
/// server as IMAP STORE +FLAGS (\Seen, \Flagged) via the outbox worker.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires GreenMail; run with --features greenmail -- --ignored"]
async fn greenmail_flag_store_push() {
    let server = GreenMail::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("mail.db");
    let (storage, secrets) = setup_storage(&db_path, &server);
    // Plain IMAP against the local fixture (dev feature gates this).
    let mut settings = storage
        .get_imap_settings(ACC)
        .expect("settings")
        .expect("settings row");
    settings.imap_security = "plain".to_string();
    settings.smtp_security = "plain".to_string();
    storage
        .upsert_imap_settings(&settings)
        .expect("plain settings");

    let engine = SyncEngine::new(storage.clone());
    let tag = server
        .unique_subject("EMFLAG")
        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
    let mut conn = connect_plain(&server, ALICE).await;
    let _ = conn.create_mailbox("Sent").await;
    let selected = conn
        .select("INBOX", false, None)
        .await
        .expect("select INBOX");
    let raw = plain_msg(
        "Bob <bob@test.emayl>",
        ALICE,
        &format!("{tag} flag push test"),
        &format!("flag-{tag}@test.emayl"),
        "",
        "flag push body",
    );
    let uid = append_tracked(&mut conn, "INBOX", &raw, &[]).await;
    let _ = conn.logout().await;

    let fetched = run_to_complete(&engine, &server, true).await;
    assert!(fetched >= 1, "seeded message synced");

    let payload = serde_json::json!({
        "kind": "flagStore",
        "uidValidity": selected.uidvalidity,
        "accountId": ACC,
        "mailbox": "INBOX",
        "uids": [uid],
        "add": ["\\Seen", "\\Flagged"],
        "remove": []
    });
    storage
        .enqueue(&payload.to_string(), "")
        .expect("enqueue flag op");
    let worker = OutboxWorker::new(
        storage.clone(),
        secrets.clone(),
        Arc::new(NoopEvents),
        Arc::new(ProtocolMessageSender::plain_for_tests()),
    );
    worker.tick().await.expect("outbox tick");
    let sent = storage.list_outbox(Some("sent")).expect("list sent");
    assert_eq!(
        sent.len(),
        1,
        "flag op executed: {:?}",
        storage.list_outbox(None).expect("list all")
    );

    // Replaying an operation from a different mailbox generation must
    // leave the server flags unchanged, even if that UID exists today.
    let mut stale = payload;
    stale["uidValidity"] = serde_json::json!(selected.uidvalidity + 1);
    stale["remove"] = stale["add"].take();
    stale["add"] = serde_json::json!([]);
    storage
        .enqueue(&stale.to_string(), "")
        .expect("enqueue stale flag op");
    worker.tick().await.expect("reject stale flags");
    let failed = storage.list_outbox(Some("failed")).expect("list failed");
    assert_eq!(failed.len(), 1);
    assert!(failed[0]
        .error
        .as_deref()
        .unwrap_or_default()
        .contains("UIDVALIDITY"));

    let mut verify = connect_plain(&server, ALICE).await;
    verify
        .select("INBOX", false, None)
        .await
        .expect("select verify");
    let fetched = verify
        .uid_fetch_headers(&[uid], &mail_protocol::imap::FetchItems::default())
        .await
        .expect("fetch flags");
    let flags = fetched.first().expect("one message").flags.clone();
    let has = |want: &str| flags.iter().any(|f| f.eq_ignore_ascii_case(want));
    assert!(has("\\Seen"), "server has \\Seen: {flags:?}");
    assert!(has("\\Flagged"), "server has \\Flagged: {flags:?}");
}

fn previous_row(storage: &Storage, mailbox_id: &str) -> mail_core::Mailbox {
    storage.get_mailbox(mailbox_id).expect("mb").expect("row")
}

/// Draft lifecycle against a real IMAP server: an edited draft replaces its
/// server copy (same Message-ID, never two copies, no stale mirror row beside
/// the new one) and a discard expunges the server copy AND drops the local
/// mirror row immediately, without waiting for a Drafts-folder reconcile.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires GreenMail; run with --features greenmail -- --ignored"]
async fn greenmail_draft_replace_and_discard_drop_mirror_rows() {
    use mail_sync::outbox::{AppendDraftOp, DeleteDraftOp, APPEND_DRAFT_KIND, DELETE_DRAFT_KIND};

    let server = GreenMail::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let (storage, secrets) = setup_storage(&dir.path().join("mail.db"), &server);
    let mut settings = storage
        .get_imap_settings(ACC)
        .expect("settings")
        .expect("settings row");
    settings.imap_security = "plain".to_string();
    settings.smtp_security = "plain".to_string();
    storage
        .upsert_imap_settings(&settings)
        .expect("plain settings");
    let engine = SyncEngine::new(storage.clone());
    let mut conn = connect_plain(&server, ALICE).await;
    let _ = conn.create_mailbox("Drafts").await;
    let _ = conn.logout().await;

    let rfc = format!(
        "<draft-{}@test.emayl>",
        server
            .unique_subject("D")
            .replace(|c: char| !c.is_ascii_alphanumeric(), "")
    );
    let raw = |body: &str| {
        format!(
            "From: Alice <{ALICE}>\r\nTo: Bob <{BOB}>\r\nSubject: Draft test\r\nMessage-ID: {rfc}\r\nDate: {}\r\nMIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n",
            now_rfc2822()
        )
    };
    let worker = OutboxWorker::new(
        storage.clone(),
        secrets.clone(),
        Arc::new(NoopEvents),
        Arc::new(ProtocolMessageSender::plain_for_tests()),
    );
    let enqueue_append = |body: &str| {
        let op = AppendDraftOp {
            kind: APPEND_DRAFT_KIND.to_string(),
            account_id: ACC.to_string(),
            draft_id: "draft_local_1".to_string(),
            message_id: rfc.clone(),
            mailbox: "Drafts".to_string(),
            raw: raw(body),
            subject: Some("Draft test".to_string()),
        };
        let meta = mail_storage::EnqueueMeta {
            account_id: Some(ACC.to_string()),
            kind: Some(APPEND_DRAFT_KIND.to_string()),
            source_draft_id: Some("draft_local_1".to_string()),
            message_id: Some(rfc.clone()),
            ..mail_storage::EnqueueMeta::default()
        };
        storage
            .enqueue_with_meta(&serde_json::to_string(&op).expect("json"), "", &meta)
            .expect("enqueue append");
    };
    let server_count = |server: &GreenMail| {
        let port = server.imap_port;
        async move {
            let mut c = ImapConnection::connect(
                "127.0.0.1",
                port,
                TlsMode::PlainAllowedForTests,
                ALICE,
                &AuthSecret::Password(PASSWORD.to_string()),
            )
            .await
            .expect("login");
            c.select("Drafts", false, None)
                .await
                .expect("select Drafts");
            let n = c.uid_search("ALL").await.expect("search").len();
            let _ = c.logout().await;
            n
        }
    };
    let mirror_rows = || {
        storage
            .draft_mirror_row_ids(ACC, &rfc)
            .expect("mirror rows")
    };

    // 1. First save uploads one copy; a sync mirrors it.
    enqueue_append("first body");
    worker.tick().await.expect("tick append 1");
    assert_eq!(server_count(&server).await, 1);
    run_to_complete(&engine, &server, true).await;
    assert_eq!(mirror_rows().len(), 1, "synced copy is mirrored once");

    // 2. Editing replaces the server copy (same Message-ID) and drops the
    //    replaced mirror row at once; the next sync mirrors only the new one.
    enqueue_append("second body");
    worker.tick().await.expect("tick append 2");
    assert_eq!(server_count(&server).await, 1, "replaced, not duplicated");
    assert!(
        mirror_rows().is_empty(),
        "stale mirror row dropped after replace"
    );
    run_to_complete(&engine, &server, true).await;
    assert_eq!(mirror_rows().len(), 1, "exactly one mirror of the new copy");

    // 3. Discard: the server copy is expunged and the mirror row is gone
    //    right after the op, with no sync in between.
    let op = DeleteDraftOp {
        kind: DELETE_DRAFT_KIND.to_string(),
        account_id: ACC.to_string(),
        draft_id: Some("draft_local_1".to_string()),
        message_id: rfc.clone(),
        mailbox: "Drafts".to_string(),
    };
    let meta = mail_storage::EnqueueMeta {
        account_id: Some(ACC.to_string()),
        kind: Some(DELETE_DRAFT_KIND.to_string()),
        source_draft_id: Some("draft_local_1".to_string()),
        message_id: Some(rfc.clone()),
        ..mail_storage::EnqueueMeta::default()
    };
    storage
        .enqueue_with_meta(&serde_json::to_string(&op).expect("json"), "", &meta)
        .expect("enqueue delete");
    worker.tick().await.expect("tick delete");
    assert_eq!(server_count(&server).await, 0, "server copy expunged");
    assert!(
        mirror_rows().is_empty(),
        "mirror row dropped without a reconcile"
    );
}

/// A second IMAP connection deletes message A while the engine IDLEs: the
/// local row must disappear within a couple of seconds, without waiting
/// for the 5-minute reconcile gate. Message B must stay.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "requires GreenMail; run with --features greenmail -- --ignored"]
async fn greenmail_idle_expunge_removes_local_row_quickly() {
    use mail_sync::watcher::{IdleWatcher, WatcherOptions};
    use mail_sync::ImapTransportFactory;

    let server = GreenMail::start();
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("mail.db");
    let (storage, secrets) = setup_storage(&db_path, &server);
    let mut settings = storage
        .get_imap_settings(ACC)
        .expect("settings")
        .expect("settings row");
    settings.imap_security = "plain".to_string();
    storage
        .upsert_imap_settings(&settings)
        .expect("plain settings");

    let tag = server
        .unique_subject("EMEXP")
        .replace(|c: char| !c.is_ascii_alphanumeric(), "");
    let mut conn = connect_plain(&server, ALICE).await;
    let mut uids = Vec::new();
    for name in ["a", "b"] {
        let raw = plain_msg(
            "Bob <bob@test.emayl>",
            ALICE,
            &format!("{tag} {name}"),
            &format!("exp-{name}-{tag}@test.emayl"),
            "",
            "expunge push body",
        );
        uids.push(append_tracked(&mut conn, "INBOX", &raw, &[]).await);
    }
    let _ = conn.logout().await;
    let (uid_a, uid_b) = (uids[0], uids[1]);

    let engine = Arc::new(SyncEngine::new(storage.clone()));
    let watcher = IdleWatcher::with_options(
        storage.clone(),
        secrets,
        Arc::new(NoopEvents),
        Arc::new(ImapTransportFactory),
        engine,
        WatcherOptions::default(),
    );
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let handle = tokio::spawn(async move { watcher.run(ACC, stop_rx).await });

    let inbox = format!("{ACC}/INBOX");
    let mut synced = false;
    for _ in 0..300 {
        let known = storage.known_uids(&inbox).unwrap_or_default();
        if known.contains(&u64::from(uid_a)) && known.contains(&u64::from(uid_b)) {
            synced = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(synced, "both messages synced before the delete");
    // Let the watcher settle into IDLE.
    tokio::time::sleep(Duration::from_secs(2)).await;

    let mut other = connect_plain(&server, ALICE).await;
    other
        .select("INBOX", false, None)
        .await
        .expect("select INBOX");
    other
        .uid_store(&[uid_a], StoreMode::Add, &["\\Deleted".to_string()])
        .await
        .expect("flag deleted");
    other.uid_expunge(&[uid_a]).await.expect("expunge A");
    let started = std::time::Instant::now();
    let mut gone = false;
    for _ in 0..100 {
        if !storage
            .known_uids(&inbox)
            .unwrap_or_default()
            .contains(&u64::from(uid_a))
        {
            gone = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let elapsed = started.elapsed();
    let _ = other.logout().await;
    let _ = stop_tx.send(true);
    let _ = tokio::time::timeout(Duration::from_secs(10), handle).await;
    assert!(gone, "local row for A removed (waited {elapsed:?})");
    assert!(
        elapsed < Duration::from_secs(5),
        "removal took {elapsed:?}, expected a couple of seconds"
    );
    assert!(
        storage
            .known_uids(&inbox)
            .expect("known")
            .contains(&u64::from(uid_b)),
        "message B untouched"
    );
}
