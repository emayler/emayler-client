//! End-to-end search tests: seed mail-storage through its public API,
//! then verify every operator through execute_search (Storage handle)
//! and a representative subset through execute_search_sql (compiled
//! SQL + FTS5 on a second connection to the same temp-file database).

use std::path::Path;

use mail_core::{Attachment, Category, Mailbox, ParsedMessage, Participant, Tag};
use mail_search::{execute_search, execute_search_sql, parse_query};
use mail_storage::{AccountRecord, Storage};

/// Test fixture builder: one place to set every ParsedMessage field the
/// search paths read; the argument count keeps call sites one-line.
#[allow(clippy::too_many_arguments)]
fn parsed(
    id: &str,
    subject: &str,
    from_name: &str,
    from_email: &str,
    to_email: &str,
    received_on: &str,
    unread: bool,
    body: &str,
    tags: Vec<Tag>,
) -> ParsedMessage {
    ParsedMessage {
        id: id.to_string(),
        title: from_name.to_string(),
        subject: subject.to_string(),
        tags,
        sender: Participant::new(from_name, from_email),
        to: vec![Participant::from_email(to_email)],
        received_on: received_on.to_string(),
        unread,
        body: body.to_string(),
        processed_html: format!("<p>{body}</p>"),
        decoded_body: Some(body.to_string()),
        ..ParsedMessage::default()
    }
}

fn seed(storage: &Storage) {
    let mut account = AccountRecord::new("acc-1", "me@example.com", "imap");
    account.name = Some("Me".to_string());
    account.is_default = true;
    storage.upsert_account(&account).expect("account");

    let mailboxes: Vec<(&str, &str, &str)> = vec![
        ("mb-inbox", "INBOX", "\\Inbox"),
        ("mb-sent", "Sent", "\\Sent"),
        ("mb-draft", "Drafts", "\\Drafts"),
        ("mb-spam", "Spam", "\\Junk"),
        ("mb-trash", "Trash", "\\Trash"),
        ("mb-archive", "Archive", "\\Archive"),
    ];
    for (id, name, special) in mailboxes {
        let mut mailbox = Mailbox::new(id, "acc-1", name, 1001);
        mailbox.special_use = Some(special.to_string());
        storage.upsert_mailbox(&mailbox).expect("mailbox");
    }

    // t1: unread personal inbox mail, attachment, keyword label K_dGVzdA ("test").
    let mut m1 = parsed(
        "m1",
        "Quarterly report zebra",
        "Alice",
        "alice@example.com",
        "me@example.com",
        "2026-01-05T10:00:00Z",
        true,
        "the quarterly report is ready and the zebra stripes are painted",
        vec![
            Tag::system("INBOX", "Inbox"),
            Tag {
                id: "Personal".to_string(),
                name: "Personal".to_string(),
                r#type: "category".to_string(),
            },
            Tag::label("K_dGVzdA", "test"),
        ],
    );
    m1.attachments = Some(vec![Attachment {
        attachment_id: "att-1".to_string(),
        filename: "report.pdf".to_string(),
        mime_type: "application/pdf".to_string(),
        size: 42,
        body: "aGVsbG8=".to_string(),
        headers: Vec::new(),
    }]);
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-t1", 101, &m1)
        .expect("m1");

    // t2: read, starred, updates category.
    let m2 = parsed(
        "m2",
        "Invoice payment due",
        "Billing",
        "billing@shop.example.com",
        "me@example.com",
        "2026-01-20T10:00:00Z",
        false,
        "payment due now please pay the invoice",
        vec![
            Tag::system("INBOX", "Inbox"),
            Tag::system("STARRED", "Starred"),
            Tag {
                id: "Updates".to_string(),
                name: "Updates".to_string(),
                r#type: "category".to_string(),
            },
        ],
    );
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-t2", 102, &m2)
        .expect("m2");

    // t3: sent, read.
    let mut m3 = parsed(
        "m3",
        "Sent hello zebra",
        "Me",
        "me@example.com",
        "carol@example.com",
        "2026-02-01T10:00:00Z",
        false,
        "outgoing zebra mail",
        vec![Tag::system("SENT", "Sent")],
    );
    m3.title = "Me".to_string();
    storage
        .upsert_parsed_message("acc-1", "mb-sent", "thread-t3", 201, &m3)
        .expect("m3");

    // t4: draft, read.
    let mut m4 = parsed(
        "m4",
        "Draft note",
        "Me",
        "me@example.com",
        "bob@example.com",
        "2026-02-10T10:00:00Z",
        false,
        "draft zebra plans",
        vec![Tag::system("DRAFT", "Draft")],
    );
    m4.is_draft = Some(true);
    storage
        .upsert_parsed_message("acc-1", "mb-draft", "thread-t4", 301, &m4)
        .expect("m4");

    // t5: unread promotions in spam.
    let m5 = parsed(
        "m5",
        "You won a prize",
        "Winner",
        "winner@promo.example.com",
        "me@example.com",
        "2026-03-01T10:00:00Z",
        true,
        "claim your prize free money now",
        vec![
            Tag::system("SPAM", "Spam"),
            Tag {
                id: "Promotions".to_string(),
                name: "Promotions".to_string(),
                r#type: "category".to_string(),
            },
        ],
    );
    storage
        .upsert_parsed_message("acc-1", "mb-spam", "thread-t5", 401, &m5)
        .expect("m5");

    // t6: important (category) inbox, read.
    let m6 = parsed(
        "m6",
        "Urgent milestone",
        "Boss",
        "boss@example.com",
        "me@example.com",
        "2026-03-15T10:00:00Z",
        false,
        "milestone reached quietly today",
        vec![
            Tag::system("INBOX", "Inbox"),
            Tag {
                id: "Important".to_string(),
                name: "Important".to_string(),
                r#type: "category".to_string(),
            },
        ],
    );
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-t6", 103, &m6)
        .expect("m6");

    // t7: archived old mail.
    let m7 = parsed(
        "m7",
        "Old newsletter",
        "News",
        "news@example.com",
        "me@example.com",
        "2025-12-31T10:00:00Z",
        false,
        "archive me please",
        vec![Tag::system("ARCHIVE", "Archive")],
    );
    storage
        .upsert_parsed_message("acc-1", "mb-archive", "thread-t7", 501, &m7)
        .expect("m7");

    // t8: trashed, read.
    let m8 = parsed(
        "m8",
        "Deleted offer",
        "Deals",
        "deals@example.com",
        "me@example.com",
        "2026-03-20T10:00:00Z",
        false,
        "trash me now",
        vec![Tag::system("TRASH", "Trash")],
    );
    storage
        .upsert_parsed_message("acc-1", "mb-trash", "thread-t8", 601, &m8)
        .expect("m8");
}

fn open_seeded_memory() -> Storage {
    let storage = Storage::open_in_memory().expect("open in memory");
    seed(&storage);
    storage
}

fn search(storage: &Storage, query: &str) -> Vec<String> {
    execute_search(storage, &parse_query(query)).expect("execute search")
}

#[test]
fn label_operators_end_to_end() {
    let storage = open_seeded_memory();
    assert_eq!(
        search(&storage, "is:unread"),
        vec!["thread-t5", "thread-t1"]
    );
    assert_eq!(
        search(&storage, "is:read"),
        vec![
            "thread-t8",
            "thread-t6",
            "thread-t4",
            "thread-t3",
            "thread-t2",
            "thread-t7"
        ]
    );
    assert_eq!(search(&storage, "is:starred"), vec!["thread-t2"]);
    assert_eq!(
        search(&storage, "is:inbox"),
        vec!["thread-t6", "thread-t2", "thread-t1"]
    );
    assert_eq!(search(&storage, "in:sent"), vec!["thread-t3"]);
    assert_eq!(search(&storage, "in:draft"), vec!["thread-t4"]);
    assert_eq!(search(&storage, "in:drafts"), vec!["thread-t4"]);
    assert_eq!(search(&storage, "in:spam"), vec!["thread-t5"]);
    assert_eq!(search(&storage, "in:trash"), vec!["thread-t8"]);
    assert_eq!(search(&storage, "in:bin"), vec!["thread-t8"]);
    assert_eq!(search(&storage, "in:archive"), vec!["thread-t7"]);
    assert_eq!(search(&storage, "is:draft"), vec!["thread-t4"]);
    assert_eq!(search(&storage, "is:sent"), vec!["thread-t3"]);
}

#[test]
fn field_and_text_operators_end_to_end() {
    let storage = open_seeded_memory();
    assert_eq!(
        search(&storage, "from:alice@example.com"),
        vec!["thread-t1"]
    );
    assert_eq!(search(&storage, "from:billing"), vec!["thread-t2"]);
    assert_eq!(
        search(&storage, "subject:\"quarterly report\""),
        vec!["thread-t1"]
    );
    assert_eq!(search(&storage, "\"quarterly report\""), vec!["thread-t1"]);
    assert_eq!(
        search(&storage, "zebra"),
        vec!["thread-t4", "thread-t3", "thread-t1"]
    );
    assert_eq!(search(&storage, "has:attachment"), vec!["thread-t1"]);
    assert_eq!(search(&storage, "to:carol@example.com"), vec!["thread-t3"]);
    // Upstream LOCAL_LABEL_TERMS: to:me never matches locally.
    assert_eq!(search(&storage, "to:me"), Vec::<String>::new());
    // Keyword label stored only in parsed_json tags.
    assert_eq!(search(&storage, "label:K_dGVzdA"), vec!["thread-t1"]);
    // Combined conjunction.
    assert_eq!(
        search(&storage, "from:alice is:unread zebra"),
        vec!["thread-t1"]
    );
    // Negated label over text.
    assert_eq!(
        search(&storage, "zebra -is:unread"),
        vec!["thread-t4", "thread-t3"]
    );
    // OR of subjects.
    assert_eq!(
        search(&storage, "subject:milestone OR subject:invoice"),
        vec!["thread-t6", "thread-t2"]
    );
}

#[test]
fn date_windows_end_to_end() {
    let storage = open_seeded_memory();
    assert_eq!(
        search(&storage, "after:2026/02/01"),
        vec![
            "thread-t8",
            "thread-t6",
            "thread-t5",
            "thread-t4",
            "thread-t3"
        ]
    );
    assert_eq!(
        search(&storage, "before:2026-01-10"),
        vec!["thread-t1", "thread-t7"]
    );
    assert_eq!(
        search(&storage, "after:2026-01-01 before:2026-02-01"),
        vec!["thread-t2", "thread-t1"]
    );
}

#[test]
fn default_category_search_values_end_to_end() {
    let storage = open_seeded_memory();
    let expected: Vec<(Category, Vec<&str>)> = vec![
        // Important includes flagged mail (mail-storage definition):
        // t6 (category Important) + t2 (starred).
        (Category::Important, vec!["thread-t6", "thread-t2"]),
        // All Mail: non-draft inbox (sent-to-me branch is empty upstream).
        (
            Category::AllMail,
            vec!["thread-t6", "thread-t2", "thread-t1"],
        ),
        (Category::Personal, vec!["thread-t1"]),
        (Category::Promotions, vec!["thread-t5"]),
        (Category::Updates, vec!["thread-t2"]),
        (Category::Unread, vec!["thread-t5", "thread-t1"]),
    ];
    for (category, want) in expected {
        let got = search(&storage, category.search_value());
        assert_eq!(
            got,
            want.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            "category {} query {:?}",
            category.as_str(),
            category.search_value()
        );
    }
}

#[test]
fn empty_query_matches_every_thread_newest_first() {
    let storage = open_seeded_memory();
    assert_eq!(
        search(&storage, ""),
        vec![
            "thread-t8",
            "thread-t6",
            "thread-t5",
            "thread-t4",
            "thread-t3",
            "thread-t2",
            "thread-t1",
            "thread-t7",
        ]
    );
}

#[test]
fn sql_path_matches_evaluator_on_subset() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("mail.db");
    let storage = seed_file(&path);
    let conn = rusqlite::Connection::open(&path).expect("second connection");
    let cases: Vec<(&str, Vec<&str>)> = vec![
        ("is:unread", vec!["thread-t5", "thread-t1"]),
        ("\"quarterly report\"", vec!["thread-t1"]),
        ("has:attachment", vec!["thread-t1"]),
        ("from:alice@example.com", vec!["thread-t1"]),
        ("subject:\"quarterly report\"", vec!["thread-t1"]),
        ("zebra -is:unread", vec!["thread-t4", "thread-t3"]),
        (
            "after:2026-01-01 before:2026-02-01",
            vec!["thread-t2", "thread-t1"],
        ),
        ("label:K_dGVzdA", vec!["thread-t1"]),
        ("in:spam", vec!["thread-t5"]),
        (
            Category::AllMail.search_value(),
            vec!["thread-t6", "thread-t2", "thread-t1"],
        ),
        (
            Category::Important.search_value(),
            vec!["thread-t6", "thread-t2"],
        ),
        (Category::Promotions.search_value(), vec!["thread-t5"]),
        ("to:me", vec![]),
    ];
    for (query, want) in cases {
        let got = execute_search_sql(&conn, &parse_query(query))
            .unwrap_or_else(|err| panic!("sql search {query:?}: {err}"));
        assert_eq!(
            got,
            want.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
            "sql query {query:?}"
        );
        // And the Storage-handle path agrees.
        let via_storage = search(&storage, query);
        assert_eq!(got, via_storage, "evaluator/sql disagreement on {query:?}");
    }
}

fn seed_file(path: &Path) -> Storage {
    let storage = Storage::open(path).expect("open file storage");
    seed(&storage);
    storage
}

#[test]
fn pending_migration_0010_index_falls_back_for_legacy_rows() {
    use mail_storage::MIGRATIONS;
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("legacy-v9.db");
    {
        let conn = rusqlite::Connection::open(&path).expect("open v9");
        conn.execute_batch(
            "CREATE TABLE _migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL);",
        )
        .expect("bookkeeping");
        for migration in MIGRATIONS.iter().take(9) {
            conn.execute_batch(migration.sql).expect("legacy migration");
            conn.execute(
                "INSERT INTO _migrations(version, name, applied_at) VALUES (?1, ?2, '2026-01-01T00:00:00Z')",
                rusqlite::params![migration.version as i64, migration.name],
            )
            .expect("record");
        }
        conn.execute_batch(
            "INSERT INTO accounts(id, email, name, provider_id, status, is_default, created_at, updated_at)
             VALUES ('acc', 'me@example.com', NULL, 'imap', 'active', 1, '2026-01-01T00:00:00Z', '2026-01-01T00:00:00Z');
             INSERT INTO mailboxes(id, account_id, name, delimiter, special_use, uidvalidity, last_uid)
             VALUES ('mb-sent', 'acc', 'Sent', NULL, '\\Sent', 1, 0),
                    ('mb-in', 'acc', 'INBOX', NULL, '\\Inbox', 1, 0);",
        )
        .expect("seed mailboxes");
        let sent_json = r#"{
          "id":"m1","title":"Me","subject":"Legacy zebra",
          "tags":[{"id":"K_legacy","name":"Legacy","type":"user"}],
          "sender":{"name":"Me","email":"me@example.com"},
          "to":[{"name":"Alice","email":"Alice@Example.com"}],
          "cc":[{"email":"carol@example.com"}],
          "bcc":[{"email":"hidden@example.com"}],
          "tls":false,"receivedOn":"2026-01-01T00:00:00Z","unread":false,
          "body":"legacy body","processedHtml":"","blobUrl":"",
          "attachments":[{"attachmentId":"a","filename":"x.png","mimeType":"image/png","size":1,"body":"","headers":[]}]
        }"#;
        conn.execute(
            "INSERT INTO messages(id, account_id, mailbox_id, uid, message_id, thread_id, subject, sender_name, sender_email, received_at, unread, flagged, size, category, draft, body_text, parsed_json, moved_to, important)
             VALUES ('m1','acc','mb-sent',1,'<m1@x>','t-sent','Legacy zebra','Me','me@example.com','2026-01-01T00:00:00Z',0,0,0,NULL,0,'legacy body',?1,NULL,0)",
            rusqlite::params![sent_json],
        )
        .expect("legacy sent message");
    }
    let storage = Storage::open(&path).expect("upgrade v9");
    assert!(!storage.message_search_index_complete().expect("pending"));
    let cases: Vec<(&str, Vec<&str>)> = vec![
        ("to:alice@example.com", vec!["t-sent"]),
        ("cc:carol@example.com", vec!["t-sent"]),
        ("bcc:hidden@example.com", vec!["t-sent"]),
        ("has:attachment", vec!["t-sent"]),
        ("has:image", vec!["t-sent"]),
        ("label:K_legacy", vec!["t-sent"]),
        ("is:sent", vec!["t-sent"]),
    ];
    let check = |storage: &Storage, phase: &str| {
        for (query, want) in &cases {
            let got = execute_search(storage, &parse_query(query)).expect("search");
            assert_eq!(
                got,
                want.iter().map(|s| s.to_string()).collect::<Vec<_>>(),
                "{phase} query {query:?}"
            );
        }
    };
    check(&storage, "pending fallback");
    while !storage
        .backfill_message_search_index_chunk(10)
        .expect("backfill")
    {}
    assert!(storage.message_search_index_complete().expect("complete"));
    check(&storage, "backfilled");
}
