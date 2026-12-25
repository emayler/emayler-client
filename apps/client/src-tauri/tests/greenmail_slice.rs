//! End-to-end vertical slice through the REAL IPC dispatch layer against a
//! live GreenMail server: the exact procedure sequence the UI drives.
//!
//! add account (imap.test -> imap.create) -> sync -> list/open threads ->
//! reply via mail.send -> outbox delivers over SMTP -> Bob receives ->
//! Sent copy appended -> engine restart -> persistence.
//!
//! Run: cargo test -p emayl-client --features dev-greenmail --test greenmail_slice -- --ignored --test-threads=1
//! Requires GreenMail on 127.0.0.1:3143 (IMAP) / 3025 (SMTP) with
//! alice:password123@test.emayl + bob:password123@test.emayl and the repo
//! seed script applied (tests/fixtures/launch_greenmail.sh + seed_greenmail.py).

#![cfg(feature = "dev-greenmail")]

use std::sync::Arc;
use std::time::{Duration, Instant};

use emayl_client_lib::ipc::{dispatch, AppState};

use mail_security::secrets::MemoryStore;
use mail_storage::Storage;
use mail_sync::{NoopEvents, SyncManager};

const GREENMAIL_IMAP: u16 = 3143;
const GREENMAIL_SMTP: u16 = 3025;

fn settings_json() -> serde_json::Value {
    serde_json::json!({
        "email": "alice@test.emayl",
        "name": "Alice Test",
        "password": "password123",
        "imap": { "host": "127.0.0.1", "port": GREENMAIL_IMAP, "security": "plain", "username": "alice@test.emayl" },
        "smtp": { "host": "127.0.0.1", "port": GREENMAIL_SMTP, "security": "plain", "username": "alice@test.emayl" },
        "serverSavesSent": false
    })
}

async fn state_with_temp_db(dir: &std::path::Path) -> AppState {
    let storage = Arc::new(Storage::open(dir.join("slice.db")).expect("open db"));
    // One shared secret store: imap.create writes here, the SyncManager reads here.
    let secrets: Arc<mail_security::secrets::MemoryStore> = Arc::new(MemoryStore::new());
    let sync = Arc::new(SyncManager::new(
        storage.clone(),
        Arc::new(NoopEvents),
        secrets.clone(),
    ));
    AppState {
        storage,
        sync,
        secrets,
        imap_validator: emayl_client_lib::ipc::real_imap_login_validator(),
        create_lock: tokio::sync::Mutex::new(()),
    }
}

async fn wait_until<F, Fut>(what: &str, timeout: Duration, mut f: F)
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    let start = Instant::now();
    while start.elapsed() < timeout {
        if f().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Debug helper: dump outbox rows + all tables for post-mortems.
#[allow(dead_code)]
fn dump_outbox(state: &AppState, dir: &std::path::Path) {
    for entry in state.storage.list_outbox(None).expect("outbox") {
        eprintln!("outbox row: {:?}", entry);
    }
    let out = std::process::Command::new("python3")
        .arg("-c")
        .arg(format!(
            "import sqlite3; db=sqlite3.connect(r'{}'); [print(r) for r in db.execute('SELECT state, attempts, next_attempt_at, substr(payload_json,1,120) FROM outbox').fetchall()]",
            dir.join("slice.db").display()
        ))
        .output()
        .expect("dbg");
    eprintln!("{}", String::from_utf8_lossy(&out.stdout));
}

#[tokio::test]
#[ignore = "debug probe against the live GreenMail server"]
async fn probe_fetch_all() {
    let mut conn = mail_protocol::imap::ImapConnection::connect(
        "127.0.0.1",
        GREENMAIL_IMAP,
        mail_protocol::imap::TlsMode::PlainAllowedForTests,
        "alice@test.emayl",
        &mail_protocol::imap::AuthSecret::Password("password123".into()),
    )
    .await
    .expect("connect");
    let list = conn.list_folders().await.expect("list");
    eprintln!(
        "folders: {:?}",
        list.iter().map(|f| f.path.clone()).collect::<Vec<_>>()
    );
    let sel = conn.select("INBOX", true, None).await.expect("select");
    eprintln!("select: {:?}", sel);
    let uids = conn.uid_search("UID 1:*").await.expect("search");
    eprintln!("uids(UID 1:*): {:?}", uids);
    for crit in ["ALL", "UID 1:*", "UID ALL", "UNSEEN", "1:16"] {
        match conn.uid_search(crit).await {
            Ok(v) => eprintln!("search({crit:?}) -> {:?}", v),
            Err(e) => eprintln!("search({crit:?}) ERROR: {e}"),
        }
    }
    // one big batch
    match conn.uid_fetch_raw(&uids).await {
        Ok(all) => {
            eprintln!("one-batch fetch returned {} items", all.len());
            for m in &all {
                eprintln!(
                    "  uid={} size={} body_len={} flags={:?}",
                    m.uid,
                    m.size.unwrap_or(0),
                    m.body.as_ref().map(|b| b.len()).unwrap_or(0),
                    m.flags
                );
            }
        }
        Err(e) => eprintln!("one-batch fetch ERROR: {e}"),
    }
    // batches of 5
    for chunk in uids.chunks(5) {
        match conn.uid_fetch_raw(chunk).await {
            Ok(items) => eprintln!("chunk {:?} -> {} items", chunk, items.len()),
            Err(e) => eprintln!("chunk {:?} ERROR: {e}", chunk),
        }
    }
}

#[tokio::test]
#[ignore = "requires the local GreenMail server (launch_greenmail.sh + seed_greenmail.py)"]
async fn vertical_slice_through_ipc() {
    let _ = tracing_subscriber::fmt()
        .with_env_filter("mail_sync=debug,mail_protocol=debug,info")
        .with_test_writer()
        .try_init();
    let dir = tempfile_dir();
    let state = state_with_temp_db(&dir).await;

    // 1. Connection test: the exact call the IMAP form makes before create.
    let test = dispatch(&state, "connections.imap.test", settings_json())
        .await
        .expect("imap.test");
    assert_eq!(
        test["imap"]["ok"],
        serde_json::json!(true),
        "imap login: {test}"
    );
    assert_eq!(
        test["smtp"]["ok"],
        serde_json::json!(true),
        "smtp reachable: {test}"
    );

    // 2. Create the account (persist + secret store + watcher start).
    let created = dispatch(&state, "connections.imap.create", settings_json())
        .await
        .expect("imap.create");
    let account_id = created["id"].as_str().expect("id").to_string();
    assert!(!account_id.is_empty(), "created account id: {created}");
    assert_eq!(created["created"], serde_json::json!(true));

    // The secret went to the injected store, never SQLite.
    let secret = state
        .secrets
        .get(&account_id)
        .expect("get secret")
        .expect("present");
    assert!(
        matches!(secret, mail_security::secrets::Secret::Password(ref p) if p == "password123")
    );

    // 3. Initial sync: passes until complete (what the watcher schedules automatically).
    let mut total_fetched = 0u32;
    for pass in 0..8 {
        let run = state.sync.sync_now(&account_id).await.expect("sync pass");
        total_fetched += run.fetched;
        if run.complete && pass > 0 {
            break;
        }
    }
    assert!(total_fetched > 0, "no mail fetched at all");

    // 4. The inbox lists the seeded threads (All Mail category query).
    let listed = dispatch(
        &state,
        "mail.listThreads",
        serde_json::json!({
            "folder": "inbox",
            "q": "NOT is:draft (is:inbox OR (is:sent AND to:me))",
            "maxResults": 50
        }),
    )
    .await
    .expect("listThreads");
    let threads = listed["threads"].as_array().expect("threads");
    assert!(!threads.is_empty(), "inbox is empty after sync");

    // 5. Open the seeded References chain ("Quarterly planning", 5 messages).
    let chain = threads
        .iter()
        .find(|t| {
            t["summary"]["latest"]["subject"]
                .as_str()
                .map(|s| s.contains("Quarterly planning"))
                .unwrap_or(false)
        })
        .expect("quarterly planning thread listed");
    let thread_id = chain["id"].as_str().expect("thread id").to_string();
    let thread = dispatch(&state, "mail.get", serde_json::json!({ "id": thread_id }))
        .await
        .expect("mail.get");
    let messages = thread["messages"].as_array().expect("messages");
    // The seeded chain alternates senders: alice's INBOX holds m1/m3/m5 (3 of 5);
    // the alice->bob legs live in Bob's mailbox. Prior slice runs leave a Sent
    // reply in this same thread (correct References threading!), so >= 3.
    assert!(
        messages.len() >= 3,
        "chain should hold the 3 alice-side messages (+ any prior-run Sent copies), got {}",
        messages.len()
    );
    // Upstream: totalReplies = non-draft message count (driver/imap.ts:623).
    assert_eq!(thread["totalReplies"], serde_json::json!(messages.len()));

    // 6. The hostile newsletter is sanitized in stored processed_html.
    let hostile = threads
        .iter()
        .find(|t| {
            t["summary"]["latest"]["subject"]
                .as_str()
                .map(|s| s.contains("Weekly deals"))
                .unwrap_or(false)
        })
        .expect("newsletter listed");
    let hostile_id = hostile["id"].as_str().expect("id").to_string();
    let hostile_thread = dispatch(&state, "mail.get", serde_json::json!({ "id": hostile_id }))
        .await
        .expect("get newsletter");
    let html = hostile_thread["messages"][0]["processedHtml"]
        .as_str()
        .expect("html")
        .to_string();
    assert!(!html.contains("<script"), "script survived sanitize");
    assert!(!html.contains("javascript:"), "js: url survived sanitize");
    assert!(
        !html.contains("tracker.example.com"),
        "1x1 tracker survived sanitize"
    );

    // 7. Reply through mail.send (the reply-composer path).
    // Unique body per run: the slice must be re-runnable against the shared
    // GreenMail server (prior runs leave replies in Bob's INBOX).
    let run_token = format!(
        "slice-run-{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    );
    let reply_body = format!("<p>Reply from the OpenMayl vertical slice. {run_token}</p>");
    let latest = messages.last().expect("latest");
    let reply_target = latest["id"].as_str().expect("latest id");
    let latest_message_id = latest["messageId"].as_str().map(str::to_string);
    let sent = dispatch(
        &state,
        "mail.send",
        serde_json::json!({
            "to": [{ "email": "bob@test.emayl" }],
            "subject": "Re: Quarterly planning",
            "message": reply_body.clone(),
            "threadId": thread_id,
            "replyToMessageId": reply_target
        }),
    )
    .await
    .expect("mail.send");
    assert_eq!(sent["success"], serde_json::json!(true));

    // 8. The outbox delivers over real SMTP; Bob receives the reply.
    wait_until(
        "reply delivered to Bob",
        Duration::from_secs(30),
        || async { greenmail_inbox_has("bob@test.emayl", &run_token) },
    )
    .await;

    // ...and the Sent copy is indexed locally (APPEND + re-sync).
    wait_until("sent copy indexed", Duration::from_secs(30), || async {
        let _ = state.sync.sync_now(&account_id).await;
        let out = dispatch(
            &state,
            "mail.listThreads",
            serde_json::json!({ "folder": "sent", "maxResults": 50 }),
        )
        .await;
        match out {
            Ok(v) => v["threads"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .any(|t| {
                    t["summary"]["latest"]["subject"]
                        .as_str()
                        .map(|s| s.contains("Quarterly planning"))
                        .unwrap_or(false)
                }),
            Err(_) => false,
        }
    })
    .await;

    // Threading headers made it into the delivered message.
    if let Some(mid) = latest_message_id {
        let raw = greenmail_raw_of("bob@test.emayl", &run_token);
        if let Some(raw) = raw {
            assert!(
                raw.contains(&mid),
                "In-Reply-To/References missing {mid} in delivered message"
            );
        }
    }

    // 9. syncStatus reflects the engine (not the static idle stub).
    let status = dispatch(&state, "mail.syncStatus", serde_json::Value::Null)
        .await
        .expect("syncStatus");
    assert!(
        status.get("stage").is_some() || status.get("complete").is_some(),
        "status shape: {status}"
    );

    // 10. Restart persistence: reopen the database from disk.
    drop(state);
    let reopened = Storage::open(dir.join("slice.db")).expect("reopen db");
    let accounts = reopened.list_accounts().expect("accounts");
    assert_eq!(accounts.len(), 1, "account survived restart");
    assert_eq!(accounts[0].email, "alice@test.emayl");
    let messages = reopened.count_messages(&accounts[0].id).expect("count");
    assert!(messages > 0, "messages survived restart");
}

#[allow(dead_code)]
fn state_active_account(state: &AppState) -> String {
    state
        .storage
        .list_accounts()
        .expect("accounts")
        .first()
        .map(|a| a.id.clone())
        .expect("one account")
}

/// Fresh temp dir for the slice database (no tempfile dep in this crate).
fn tempfile_dir() -> std::path::PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!("emayl-slice-{nanos}"));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// Python-assisted IMAP checks against the live GreenMail server.
fn greenmail_inbox_has(user: &str, needle: &str) -> bool {
    greenmail_raw_of(user, needle).is_some()
}

fn greenmail_raw_of(user: &str, needle: &str) -> Option<String> {
    // Decodes transfer encoding (QP/base64) before searching: raw-byte
    // substring checks miss encoded bodies.
    let script = format!(
        r#"
import imaplib, sys
from email import message_from_bytes
with imaplib.IMAP4('127.0.0.1', {port}) as im:
    im.login('{user}', 'password123')
    im.select('INBOX')
    typ, data = im.search(None, 'ALL')
    for num in data[0].split():
        typ, body = im.fetch(num, '(RFC822)')
        raw = b''.join(part[1] for part in body if isinstance(part, tuple))
        msg = message_from_bytes(raw)
        decoded = []
        if msg.is_multipart():
            for part in msg.walk():
                payload = part.get_payload(decode=True)
                if payload:
                    decoded.append(payload)
        else:
            payload = msg.get_payload(decode=True)
            if payload:
                decoded.append(payload)
        blob = b''.join(decoded) + raw
        if b'{needle}'.lower() in blob.lower():
            sys.stdout.write(raw.decode('utf-8', 'replace'))
            sys.exit(0)
sys.exit(1)
"#,
        port = GREENMAIL_IMAP,
        user = user,
        needle = needle
    );
    let out = std::process::Command::new("python3")
        .arg("-c")
        .arg(script)
        .output()
        .expect("python3");
    if out.status.success() {
        Some(String::from_utf8_lossy(&out.stdout).to_string())
    } else {
        None
    }
}
