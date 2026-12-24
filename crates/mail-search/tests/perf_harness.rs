//! Ignored release-mode performance harness (audit E-05/E-06/E-18/E-19/E-25).
//!
//! Builds a temp SQLite database with ~20k messages across ~5k threads (two
//! accounts, some 50+ message threads, ~20 KB realistic bodies, attachment
//! metadata, Sent mail) and times the hot list/count/search paths.
//!
//! Run with:
//!   cargo test -p mail-search --release --test perf_harness -- --ignored --nocapture

use std::time::Instant;

use mail_core::{
    Attachment, HeaderPair, ListThreadsRequest, Mailbox, ParsedMessage, Participant, Tag,
};
use mail_search::parse_query;
use mail_storage::{format_iso8601_utc, AccountRecord, LabelRecord, Storage};

struct Dataset {
    storage: Storage,
    _dir: tempfile::TempDir,
    accounts: Vec<String>,
    label_id: String,
}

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

fn seed_dataset() -> Dataset {
    let started = Instant::now();
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("perf.db");
    let storage = Storage::open(&path).expect("open storage");
    let label_id = "LabelWork".to_string();
    let mut accounts = Vec::new();
    for (ai, account_id) in ["acc-1", "acc-2"].iter().enumerate() {
        let mut account = AccountRecord::new(*account_id, format!("user{ai}@example.com"), "imap");
        account.name = Some(format!("User {ai}"));
        account.is_default = ai == 0;
        storage.upsert_account(&account).expect("account");
        for (mb_id, name, special) in [
            (format!("{account_id}/INBOX"), "INBOX", "\\Inbox"),
            (format!("{account_id}/Sent"), "Sent", "\\Sent"),
            (format!("{account_id}/Archive"), "Archive", "\\Archive"),
        ] {
            let mut mb = Mailbox::new(mb_id, *account_id, name, 1000 + ai as u64);
            mb.special_use = Some(special.to_string());
            storage.upsert_mailbox(&mb).expect("mailbox");
        }
        storage
            .upsert_label(&LabelRecord::new(label_id.clone(), *account_id, "Work"))
            .ok();
        accounts.push(account_id.to_string());
    }

    let base_epoch: i64 = 1_767_225_600; // 2026-01-01T00:00:00Z
    let mut uid_inbox = 0u64;
    let mut uid_sent = 0u64;
    let mut uid_archive = 0u64;
    let mut threads_created = 0usize;
    let mut messages_created = 0usize;
    for (ai, account_id) in accounts.iter().enumerate() {
        let threads_per_account = 2500usize;
        for t in 0..threads_per_account {
            let thread_id = format!("t-{account_id}-{t}");
            let size = if t < 10 {
                55
            } else if t < 2000 {
                4
            } else {
                3
            };
            threads_created += 1;
            let labeled = t % 5 == 0;
            let starred = t % 3 == 0;
            let archived = t % 13 == 0;
            if labeled {
                // Label schema is per-account id; upsert each distinct id.
                let account_label = format!("{}-{label_id}", account_id);
                storage
                    .upsert_label(&LabelRecord::new(account_label.clone(), account_id, "Work"))
                    .ok();
                storage
                    .set_thread_label(account_id, &thread_id, &account_label, true)
                    .expect("label");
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
                    connection_id: Some(account_id.clone()),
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
                storage
                    .upsert_parsed_message(account_id, &mailbox_id, &thread_id, uid, &parsed)
                    .expect("message");
                storage
                    .upsert_body(&id, None, Some(&parsed.processed_html), Some(&body))
                    .expect("body");
                messages_created += 1;
            }
        }
    }
    storage.analyze_messages().expect("analyze");
    eprintln!(
        "seed: {} messages, {} threads in {:.2}s",
        messages_created,
        threads_created,
        started.elapsed().as_secs_f64()
    );
    Dataset {
        storage,
        _dir: dir,
        accounts,
        label_id,
    }
}

fn time<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let out = f();
    eprintln!("{label}: {:.3} ms", start.elapsed().as_secs_f64() * 1000.0);
    out
}

#[test]
#[ignore]
fn perf_harness() {
    let ds = seed_dataset();
    let storage = &ds.storage;
    let acc1 = &ds.accounts[0];

    // 1. list_threads first page / deep page.
    let inbox_req = ListThreadsRequest {
        folder: "inbox".to_string(),
        ..ListThreadsRequest::default()
    };
    let first = time("list_threads inbox first page", || {
        storage
            .list_threads_for_account(acc1, &inbox_req, 50, None)
            .expect("first page")
    });
    eprintln!("  first page rows={}", first.threads.len());
    let deep = time("list_threads inbox deep page offset=1500", || {
        storage
            .list_threads_for_account(acc1, &inbox_req, 50, Some(1500))
            .expect("deep page")
    });
    eprintln!("  deep page rows={}", deep.threads.len());

    // 2. filtered (folder + label).
    let label_for_acc1 = format!("{}-{}", acc1, ds.label_id);
    let filtered_req = ListThreadsRequest {
        folder: "inbox".to_string(),
        label_ids: Some(vec![label_for_acc1]),
        ..ListThreadsRequest::default()
    };
    let filtered = time("list_threads inbox + label first page", || {
        storage
            .list_threads_for_account(acc1, &filtered_req, 50, None)
            .expect("filtered page")
    });
    eprintln!("  filtered rows={}", filtered.threads.len());

    // 3. unified inbox first/deep page (SQL keyset cursor, no 1000 cap).
    let first_page = time("unified inbox first page (keyset)", || {
        storage
            .list_unified_inbox_page(&ds.accounts, 50, None)
            .expect("unified first")
    });
    eprintln!(
        "  unified first rows={} next={}",
        first_page.rows.len(),
        first_page.next_page_token.is_some()
    );
    // Advance to ~offset 1200 with larger pages, then time the next 50.
    let mut cursor = first_page.next_page_token.clone();
    let mut advanced = 50usize;
    while advanced < 1200 {
        let want = ((1200 - advanced) as u32).min(500);
        let page = storage
            .list_unified_inbox_page(&ds.accounts, want, cursor.as_deref())
            .expect("unified advance");
        advanced += page.rows.len();
        cursor = page.next_page_token;
        if cursor.is_none() || page.rows.is_empty() {
            break;
        }
    }
    let deep_page = time("unified inbox deep page offset~1200 (keyset)", || {
        storage
            .list_unified_inbox_page(&ds.accounts, 50, cursor.as_deref())
            .expect("unified deep")
    });
    eprintln!(
        "  unified deep rows={} next={}",
        deep_page.rows.len(),
        deep_page.next_page_token.is_some()
    );

    // 4. unread counts.
    let unread = time("unread_count inbox", || {
        storage.unread_count(acc1, "inbox").expect("unread")
    });
    eprintln!("  unread={unread}");
    let counts = time("count_by_folder", || {
        storage.count_by_folder(acc1).expect("counts")
    });
    eprintln!("  folders={counts:?}");

    // 5. search with NOT/OR and to:/cc: terms (non-fast-path baseline).
    for query in [
        "NOT zebra OR subject:quarterly",
        "to:alice0@example.com",
        "to:alice0@example.com cc:bob0@example.com",
    ] {
        let plan = parse_query(query);
        let results = time(&format!("search execute_search({query:?})"), || {
            execute_search_for_account_harness(storage, &plan, acc1)
        });
        eprintln!("  results={}", results.len());
    }
}

fn execute_search_for_account_harness(
    storage: &Storage,
    plan: &mail_search::SearchPlan,
    account_id: &str,
) -> Vec<String> {
    // Account-scoped production path used by IPC.
    mail_search::execute_search_for_account(storage, plan, account_id).expect("search")
}
