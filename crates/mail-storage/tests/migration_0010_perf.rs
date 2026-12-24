//! Ignored release-mode timing check for the migration 0010 upgrade path.

use std::time::Instant;

use mail_core::{Attachment, HeaderPair, ParsedMessage, Participant, Tag};
use mail_storage::schema::MIGRATIONS;
use mail_storage::{format_iso8601_utc, Storage};
use rusqlite::{params, Connection};

const LARGE_BODY: usize = 20_000;

fn body_text(seed: usize) -> String {
    let mut text = String::with_capacity(LARGE_BODY);
    let line = format!(
        "Message {seed}: quarterly report zebra invoice project notes and status updates for the team. "
    );
    while text.len() + line.len() <= LARGE_BODY {
        text.push_str(&line);
    }
    text
}

fn seed_v9(path: &std::path::Path, threads_per_account: usize) {
    let _ = std::fs::remove_file(path);
    for suffix in ["-wal", "-shm"] {
        let mut p = path.as_os_str().to_os_string();
        p.push(suffix);
        let _ = std::fs::remove_file(std::path::PathBuf::from(p));
    }
    let mut conn = Connection::open(path).expect("open");
    conn.execute_batch(
        "CREATE TABLE _migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL);",
    )
    .unwrap();
    for migration in MIGRATIONS.iter().take(9) {
        conn.execute_batch(migration.sql).expect("legacy migration");
        conn.execute(
            "INSERT INTO _migrations(version, name, applied_at) VALUES (?1, ?2, '2026-01-01T00:00:00Z')",
            params![migration.version as i64, migration.name],
        )
        .unwrap();
    }
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.pragma_update(None, "synchronous", "NORMAL").unwrap();
    {
        let tx = conn.transaction().unwrap();
        for (ai, account_id) in ["acc-1", "acc-2"].iter().enumerate() {
            tx.execute(
                "INSERT INTO accounts(id, email, name, provider_id, status, is_default, created_at, updated_at) VALUES (?1, ?2, ?3, 'imap', 'active', ?4, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z')",
                params![account_id, format!("user{ai}@example.com"), format!("User {ai}"), i64::from(ai == 0)],
            )
            .unwrap();
            for (mb_id, name, special) in [
                (format!("{account_id}/INBOX"), "INBOX", "\\Inbox"),
                (format!("{account_id}/Sent"), "Sent", "\\Sent"),
                (format!("{account_id}/Archive"), "Archive", "\\Archive"),
            ] {
                tx.execute(
                    "INSERT INTO mailboxes(id, account_id, name, delimiter, special_use, uidvalidity, last_uid) VALUES (?1, ?2, ?3, NULL, ?4, ?5, 0)",
                    params![mb_id, account_id, name, special, 1000 + ai as i64],
                )
                .unwrap();
                tx.execute(
                    "INSERT INTO folder_sync_state(mailbox_id) VALUES (?1)",
                    params![mb_id],
                )
                .unwrap();
            }
        }
        let base_epoch: i64 = 1_767_225_600;
        let mut uid_inbox = 0u64;
        let mut uid_sent = 0u64;
        let mut uid_archive = 0u64;
        let mut messages_created = 0usize;
        for (ai, account_id) in ["acc-1", "acc-2"].iter().enumerate() {
            for t in 0..threads_per_account {
                let thread_id = format!("t-{account_id}-{t}");
                let size = if t < 10 {
                    55
                } else if t < 2000 {
                    4
                } else {
                    3
                };
                let labeled = t % 5 == 0;
                let starred = t % 3 == 0;
                let archived = t % 13 == 0;
                if labeled && ai == 0 {
                    // matches perf_harness: label ids per account, set thread label
                    let _ = t;
                }
                for j in 0..size {
                    let sent_msg = t % 5 == 0 && j == size - 1;
                    let (mailbox_id, uid) = if archived {
                        uid_archive += 1;
                        (format!("{account_id}/Archive"), uid_archive)
                    } else if sent_msg {
                        uid_sent += 1;
                        (format!("{account_id}/Sent"), uid_sent)
                    } else {
                        uid_inbox += 1;
                        (format!("{account_id}/INBOX"), uid_inbox)
                    };
                    let id = format!("{}-{}-{}", mailbox_id.replace('/', "_"), 1000 + ai, uid);
                    let epoch = base_epoch + (ai as i64) * 2_000_000 + (t as i64) * 120 + j as i64;
                    let received_on = format_iso8601_utc(epoch);
                    let seed = messages_created;
                    let body = body_text(seed);
                    let subject = if t % 10 == 0 {
                        format!("Quarterly zebra report {t}")
                    } else if t % 7 == 0 {
                        format!("Invoice {t}")
                    } else {
                        format!("Thread {thread_id} message {j}")
                    };
                    let mut tags = vec![if sent_msg {
                        Tag::system("SENT", "Sent")
                    } else {
                        Tag::system("INBOX", "Inbox")
                    }];
                    if starred {
                        tags.push(Tag::system("STARRED", "STARRED"));
                    }
                    if t % 4 == 0 {
                        tags.push(Tag {
                            id: "Personal".to_string(),
                            name: "Personal".to_string(),
                            r#type: "category".to_string(),
                        });
                    }
                    let to = if sent_msg {
                        vec![Participant::new(
                            "Alice",
                            format!("alice{}@example.com", t % 17),
                        )]
                    } else if t % 6 == 0 {
                        vec![
                            Participant::new("Me", format!("user{ai}@example.com")),
                            Participant::from_email(format!("cc{}@example.com", t % 11)),
                        ]
                    } else {
                        vec![Participant::new("Me", format!("user{ai}@example.com"))]
                    };
                    let cc = if t % 9 == 0 {
                        Some(vec![Participant::new(
                            "Bob",
                            format!("bob{}@example.com", t % 13),
                        )])
                    } else {
                        None
                    };
                    let attachments = if j % 3 == 0 {
                        let (name, mime) = if j % 2 == 0 {
                            ("report.pdf", "application/pdf")
                        } else {
                            ("photo.png", "image/png")
                        };
                        Some(vec![Attachment {
                            attachment_id: format!("att-{seed}"),
                            filename: name.to_string(),
                            mime_type: mime.to_string(),
                            size: 1234,
                            body: String::new(),
                            headers: vec![HeaderPair {
                                name: Some("Content-Type".to_string()),
                                value: Some(mime.to_string()),
                            }],
                        }])
                    } else {
                        None
                    };
                    let mut parsed = ParsedMessage {
                        id: id.clone(),
                        connection_id: Some((*account_id).to_string()),
                        title: if sent_msg {
                            "User".to_string()
                        } else {
                            format!("Sender {}", t % 100)
                        },
                        subject,
                        tags,
                        sender: if sent_msg {
                            Participant::new("User", format!("user{ai}@example.com"))
                        } else {
                            Participant::new(
                                format!("Sender {}", t % 100),
                                format!("sender{}@example.com", t % 500),
                            )
                        },
                        to,
                        cc,
                        received_on,
                        unread: j % 2 == 0 && !sent_msg,
                        body: body.clone(),
                        processed_html: format!("<p>{body}</p>"),
                        decoded_body: Some(body.clone()),
                        message_id: Some(format!("<{id}@example.com>")),
                        thread_id: Some(thread_id.clone()),
                        attachments,
                        ..ParsedMessage::default()
                    };
                    parsed.is_draft = None;
                    let parsed_json = serde_json::to_string(&parsed).unwrap();
                    tx.execute(
                        "INSERT INTO messages(id, account_id, mailbox_id, uid, message_id, thread_id, subject, sender_name, sender_email, received_at, unread, flagged, size, category, draft, body_text, parsed_json, moved_to, important) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,NULL,0,?14,?15,NULL,0)",
                        params![
                            id,
                            account_id,
                            mailbox_id,
                            uid as i64,
                            format!("<{id}@example.com>"),
                            thread_id,
                            parsed.subject,
                            parsed.sender.name,
                            parsed.sender.email,
                            parsed.received_on,
                            i64::from(parsed.unread),
                            i64::from(starred),
                            0i64,
                            body,
                            parsed_json,
                        ],
                    )
                    .unwrap();
                    messages_created += 1;
                }
            }
        }
        // seed thread_labels for labeled threads
        for (ai, account_id) in ["acc-1", "acc-2"].iter().enumerate() {
            let _ = ai;
            for t in (0..threads_per_account).step_by(5) {
                let thread_id = format!("t-{account_id}-{t}");
                tx.execute(
                    "INSERT OR IGNORE INTO thread_labels(account_id, thread_id, label_id) VALUES (?1, ?2, ?3)",
                    params![account_id, thread_id, format!("{}-LabelWork", account_id)],
                )
                .unwrap();
            }
        }
        tx.commit().unwrap();
    }
    conn.execute_batch("ANALYZE messages").unwrap();
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))
        .unwrap();
    eprintln!("seeded {count} messages");
}

/// Ignored release-mode timing check for the migration 0010 upgrade on a
/// perf-harness-shaped 20k-message v9 database. Run with:
///   cargo test -p mail-storage --release --test migration_0010_perf -- --ignored --nocapture
#[test]
#[ignore]
fn migration_0010_upgrade_is_fast_on_large_mailbox() {
    let dir = tempfile::tempdir().expect("tempdir");
    let base = dir.path().join("base-v9.db");
    seed_v9(&base, 2500);
    let path = dir.path().join("upgrade.db");
    std::fs::copy(&base, &path).expect("copy v9 db");
    let started = Instant::now();
    let storage = Storage::open(&path).expect("upgrade v9");
    let blocking_secs = started.elapsed().as_secs_f64();
    eprintln!("migration 0010 blocking Storage::open: {blocking_secs:.3} s");
    assert!(
        blocking_secs < 1.0,
        "migration 0010 blocked startup for {blocking_secs:.3}s (budget 1s)"
    );
    assert!(!storage
        .message_search_index_complete()
        .expect("backfill pending"));
    let mut chunks = 0usize;
    let mut worst = 0.0f64;
    let backfill_started = Instant::now();
    loop {
        let t = Instant::now();
        let done = storage
            .backfill_message_search_index_chunk(2_000)
            .expect("backfill chunk");
        let secs = t.elapsed().as_secs_f64();
        chunks += 1;
        worst = worst.max(secs);
        if done {
            break;
        }
    }
    let backfill_secs = backfill_started.elapsed().as_secs_f64();
    eprintln!(
        "migration 0010 background backfill: {backfill_secs:.3} s over {chunks} chunks (worst {worst:.3}s)"
    );
    assert!(storage
        .message_search_index_complete()
        .expect("backfill complete"));
    drop(storage);
    let conn = Connection::open(&path).expect("verify db");
    let count = |table: &str| -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .expect("count")
    };
    assert_eq!(count("message_meta"), 20_020);
    assert_eq!(count("message_recipients"), 25_544);
    assert_eq!(count("contacts"), 58);
    let indexes: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name IN \
             ('idx_message_meta_account_thread', 'idx_messages_account_message_id')",
            [],
            |r| r.get(0),
        )
        .expect("indexes");
    assert_eq!(indexes, 2);
}
