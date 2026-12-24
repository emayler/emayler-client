//! Adversarial tests for the mail-storage SQLite layer.
//!
//! Each test attempts to break a documented behavior: FTS5 query injection,
//! SQL injection through identifiers, malformed timestamps, UIDVALIDITY
//! churn, pagination edges, flag-clobbering upserts, cascade integrity,
//! WAL concurrency, and FTS5 external-content trigger sync.
//!
//! Behavior that is currently consistent but under-specified is locked in
//! here (contract hardening). Genuine defects found by adversarial review
//! are collected at the bottom as regression tests (formerly ignored
//! finding tests; fixed in the storage layer).

use std::collections::BTreeSet;
use std::time::Instant;

use mail_core::{ListThreadsRequest, Mailbox, ParsedMessage, Participant, Tag, ThreadListSummary};
use mail_storage::{AccountRecord, DraftRecord, ImapSettings, MessageRecord, Storage};
use tempfile::TempDir;

// ---------------------------------------------------------------------------
// helpers
// ---------------------------------------------------------------------------

fn parsed(id: &str, received_on: &str) -> ParsedMessage {
    ParsedMessage {
        id: id.to_string(),
        title: "Alice".to_string(),
        subject: format!("subject {id}"),
        tags: vec![Tag::system("INBOX", "Inbox")],
        sender: Participant::new("Alice", "alice@example.com"),
        to: vec![Participant::from_email("me@example.com")],
        received_on: received_on.to_string(),
        unread: true,
        body: format!("body {id}"),
        processed_html: format!("<p>body {id}</p>"),
        ..ParsedMessage::default()
    }
}

/// In-memory database with one account and two mailboxes.
fn seeded() -> Storage {
    let storage = Storage::open_in_memory().expect("open in-memory db");
    storage
        .upsert_account(&AccountRecord::new("acc-1", "me@example.com", "imap"))
        .expect("account");
    storage
        .upsert_mailbox(&Mailbox::new("mb-in", "acc-1", "INBOX", 1))
        .expect("inbox");
    storage
        .upsert_mailbox(&Mailbox::new("mb-arch", "acc-1", "Archive", 1))
        .expect("archive");
    storage
}

fn list_request(folder: &str) -> ListThreadsRequest {
    ListThreadsRequest {
        folder: folder.to_string(),
        ..ListThreadsRequest::default()
    }
}

// ---------------------------------------------------------------------------
// 1. FTS5 query injection
// ---------------------------------------------------------------------------

#[test]
fn fts5_hostile_queries_do_not_error_and_leave_data_intact() {
    let storage = seeded();
    let mut seeded_message = parsed("1-1", "2026-01-01T00:00:00Z");
    seeded_message.subject = "zebra subject".to_string();
    seeded_message.decoded_body = Some("zebra body".to_string());
    storage
        .upsert_parsed_message("acc-1", "mb-in", "t-1", 1, &seeded_message)
        .expect("seed message");

    let hostile = [
        "\"",       // bare quote
        "\"zebra",  // unbalanced quote
        "\"\"\"\"", // quote soup
        "*",        // prefix operator alone
        "zeb*",     // prefix operator on a term
        "NEAR(",    // column/operator syntax
        "NEAR(zebra banana, 5)",
        "^zebra",          // column filter
        "subject : zebra", // column-scoped search
        "AND",             // boolean keyword alone
        "OR NOT",
        "zebra AND banana",
        "(zebra", // unbalanced group
        "zebra)",
        "((((zebra))))",
        "-zebra",
        "--", // SQL comment
        ";",  // SQL statement separator
        "%'", // SQL LIKE fragment
        "a%'; DROP TABLE messages;--",
        "'; DELETE FROM message_fts;--",
        "zebra\u{00A0}banana", // NBSP-separated terms
        "zebra\u{2028}banana", // unicode line separator
        "zebra\u{3000}banana", // ideographic space
        "\u{feff}zebra",       // BOM prefix
        "zebra\\",             // trailing backslash
        "zebra\u{0007}",       // control character
    ];
    for query in hostile {
        let result = storage.search_messages(query);
        assert!(
            result.is_ok(),
            "search must not error on {query:?}: {:?}",
            result.err()
        );
    }

    // The same hostile text must also be safe through mail.list.
    for query in hostile {
        let mut request = list_request("inbox");
        request.query = Some(query.to_string());
        assert!(
            storage.list_threads(&request, 10, None).is_ok(),
            "list_threads must not error on query {query:?}"
        );
    }

    // Nothing was dropped, deleted, or corrupted by any of the above.
    assert_eq!(storage.count_messages("acc-1").expect("count"), 1);
    let hits = storage.search_messages("zebra").expect("search intact");
    assert_eq!(hits.len(), 1, "index still returns the live row");
    assert_eq!(hits[0].id, "1-1");
}

#[test]
fn fts5_pathological_query_sizes_stay_bounded() {
    let storage = seeded();
    storage
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "t-1",
            1,
            &parsed("1-1", "2026-01-01T00:00:00Z"),
        )
        .expect("seed message");

    // A single 10k-character term: must be quoted/bound, never spliced.
    let long_term = "a".repeat(10_000);
    // 500 whitespace-separated terms: must stay linear-ish, not explode.
    let many_terms = (0..500)
        .map(|i| format!("term{i}"))
        .collect::<Vec<_>>()
        .join(" ");
    let whitespace = " ".repeat(5_000) + "zebra";

    let started = Instant::now();
    assert!(storage.search_messages(&long_term).is_ok());
    assert!(storage.search_messages(&many_terms).is_ok());
    assert!(storage.search_messages(&whitespace).is_ok());
    let elapsed = started.elapsed();
    assert!(
        elapsed < std::time::Duration::from_secs(30),
        "pathological queries took {elapsed:?}; expected bounded work"
    );
    assert_eq!(storage.count_messages("acc-1").expect("count"), 1);
}

// ---------------------------------------------------------------------------
// 2. SQL injection through identifiers and folder strings
// ---------------------------------------------------------------------------

#[test]
fn sql_injection_in_ids_and_folders_is_inert() {
    let storage = Storage::open_in_memory().expect("open");
    let evil_account = "acc-1'; DROP TABLE messages;--";
    let evil_mailbox = "mb-1\"; DELETE FROM message_blobs;--";
    let evil_thread = "thread-1'); DELETE FROM threads;--";

    storage
        .upsert_account(&AccountRecord::new(
            evil_account,
            "evil@example.com",
            "imap",
        ))
        .expect("account with quoted id is a bound value");
    let stored_mailbox = storage
        .upsert_mailbox(&Mailbox::new(evil_mailbox, evil_account, "INBOX", 1))
        .expect("mailbox with quoted id");
    assert_eq!(stored_mailbox, evil_mailbox, "id is stored verbatim");
    let mut message = parsed("evil-1", "2026-01-01T00:00:00Z");
    message.subject = "injection probe zebra".to_string();
    message.decoded_body = Some("injection probe body".to_string());
    storage
        .upsert_parsed_message(evil_account, &stored_mailbox, evil_thread, 1, &message)
        .expect("message with quoted ids");

    // Every read path must work and return the row rather than executing SQL.
    let thread = storage
        .get_thread(evil_account, evil_thread)
        .expect("get_thread with quoted ids");
    assert_eq!(thread.messages.len(), 1);
    assert_eq!(thread.messages[0].id, "evil-1");
    let listed = storage
        .list_threads_for_account(evil_account, &list_request("inbox"), 10, None)
        .expect("list_threads with quoted account id");
    assert_eq!(listed.threads.len(), 1);
    assert_eq!(listed.threads[0].id, evil_thread);
    assert_eq!(storage.count_messages(evil_account).expect("count"), 1);
    assert_eq!(
        storage.unread_count(evil_account, "inbox").expect("unread"),
        1
    );

    // Folder strings are bound (custom-folder branch) and cannot widen or
    // drop anything; a quoted folder simply matches no mailbox.
    for folder in [
        "inbox'; DROP TABLE messages;--",
        "x' OR '1'='1",
        "\"; DELETE FROM mailboxes;--",
        evil_thread,
    ] {
        let result = storage
            .list_threads_for_account(evil_account, &list_request(folder), 10, None)
            .expect("folder string is a bound parameter");
        assert!(
            result.threads.is_empty(),
            "folder {folder:?} must not match rows"
        );
    }

    // Account-level mutations with quoted ids are no-ops, not statements.
    assert!(!storage
        .delete_account("acc'; DROP TABLE accounts;--")
        .expect("delete"));
    assert!(!storage
        .delete_mailbox("mb'; DROP TABLE messages;--")
        .expect("delete"));
    assert_eq!(storage.count_messages(evil_account).expect("count"), 1);

    // Tables still exist and are queryable after all of the above.
    assert_eq!(storage.schema_version().expect("schema"), 12);
    assert_eq!(storage.list_accounts().expect("accounts").len(), 1);
    assert_eq!(
        storage
            .list_mailboxes(evil_account)
            .expect("mailboxes")
            .len(),
        1
    );
    assert_eq!(storage.search_messages("injection").expect("fts").len(), 1);
}

#[test]
fn like_wildcards_in_folder_names_do_not_widen_matches() {
    let storage = seeded();
    for i in 0..3u64 {
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-in",
                &format!("t-{i}"),
                i,
                &parsed(&format!("1-{i}"), "2026-01-01T00:00:00Z"),
            )
            .expect("seed");
    }
    // Custom folders go through equality, not LIKE: "%" and "_" are literals.
    for folder in ["%", "_", "%%%%", "in%box", "____"] {
        let listed = storage
            .list_threads(&list_request(folder), 10, None)
            .expect("list custom folder");
        assert!(
            listed.threads.is_empty(),
            "folder {folder:?} must be an exact name, not a LIKE pattern"
        );
        assert_eq!(storage.unread_count("acc-1", folder).expect("count"), 0);
    }
    assert_eq!(
        storage
            .list_threads(&list_request("INBOX"), 10, None)
            .expect("inbox")
            .threads
            .len(),
        3,
        "case-insensitive system folder still matches"
    );
}

// ---------------------------------------------------------------------------
// 3. Malformed reception timestamps
// ---------------------------------------------------------------------------

#[test]
fn malformed_received_at_rejects_only_empty_and_sorts_lexicographically() {
    let storage = seeded();
    let malformed = [
        ("t-1", "msg-not-a-date", "not-a-date"),
        ("t-2", "msg-year", "99999-01-01T00:00:00Z"),
        ("t-3", "msg-negative", "-0001-01-01T00:00:00Z"),
    ];
    for (index, (thread, id, date)) in malformed.iter().enumerate() {
        let record = MessageRecord {
            id: (*id).to_string(),
            account_id: "acc-1".to_string(),
            mailbox_id: "mb-in".to_string(),
            uid: 900 + index as u64,
            thread_id: (*thread).to_string(),
            received_at: (*date).to_string(),
            ..MessageRecord::default()
        };
        storage
            .upsert_message(&record)
            .unwrap_or_else(|error| panic!("{date:?} should be accepted as opaque text: {error}"));
        let stored = storage.get_message(id).expect("get").expect("stored");
        assert_eq!(stored.received_at, *date, "timestamps are stored verbatim");
    }
    // Empty is the only rejected value (require_nonempty in upsert_message).
    let empty = MessageRecord {
        id: "msg-empty".to_string(),
        account_id: "acc-1".to_string(),
        mailbox_id: "mb-in".to_string(),
        uid: 999,
        thread_id: "t-empty".to_string(),
        received_at: String::new(),
        ..MessageRecord::default()
    };
    assert!(storage.upsert_message(&empty).is_err());

    // HARDENING NOTE: received_at is not ISO-validated, and list ordering is
    // `ORDER BY MAX(m.received_at) DESC` on TEXT, so garbage sorts by byte
    // value. Seed one valid timestamp to pin the resulting contract:
    storage
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "t-0",
            1,
            &parsed("msg-valid", "2026-01-01T00:00:00Z"),
        )
        .expect("valid timestamp");
    let listed = storage
        .list_threads(&list_request("inbox"), 10, None)
        .expect("listed");
    let order: Vec<&str> = listed
        .threads
        .iter()
        .map(|thread| thread.id.as_str())
        .collect();
    assert_eq!(
        order,
        vec!["t-1", "t-2", "t-0", "t-3"],
        "'not-a-date' > '99999-...' > '2026-...' > '-0001-...' in byte order"
    );

    // Garbage timestamps must not break search or thread assembly.
    assert!(storage.search_messages("is:unread").is_ok());
    let thread = storage.get_thread("acc-1", "t-1").expect("thread");
    assert_eq!(thread.messages[0].received_on, "not-a-date");
}

// ---------------------------------------------------------------------------
// 4. UIDVALIDITY churn
// ---------------------------------------------------------------------------

#[test]
fn uidvalidity_churn_updates_in_place_and_cascades_blob() {
    let storage = seeded();
    let first = parsed("1-101", "2026-01-01T00:00:00Z");
    storage
        .upsert_parsed_message("acc-1", "mb-in", "t-1", 101, &first)
        .expect("generation 1");
    storage
        .upsert_body(
            "1-101",
            Some(b"raw-1"),
            Some("<p>g1</p>"),
            Some("generation one body"),
        )
        .expect("blob generation 1");

    for (generation, uidvalidity) in [(2u64, 2u64), (3, 3)] {
        storage
            .update_sync_state("mb-in", uidvalidity, 101, Some("2026-01-02T00:00:00Z"))
            .expect("sync state");
        let id = format!("{uidvalidity}-101");
        let mut message = parsed(&id, "2026-01-01T00:00:00Z");
        message.subject = format!("generation {generation}");
        storage
            .upsert_parsed_message("acc-1", "mb-in", "t-1", 101, &message)
            .expect("re-upsert same uid");

        // Exactly one row per (mailbox, uid): the id is rewritten in place.
        assert_eq!(storage.count_messages("acc-1").expect("count"), 1);
        assert_eq!(
            storage
                .get_message(&id)
                .expect("get new id")
                .expect("exists")
                .uid,
            101
        );
        // message_blobs follows ON UPDATE CASCADE, so the body stays attached.
        let blob = storage
            .get_blob(&id)
            .expect("blob lookup")
            .expect("blob follows the message id");
        assert_eq!(blob.message_id, id);
        assert_eq!(blob.processed_html.as_deref(), Some("<p>g1</p>"));
    }

    // Generation 1 rows are gone, FTS has exactly one row, thread intact.
    assert!(storage.get_message("1-101").expect("old id").is_none());
    assert!(storage.get_blob("1-101").expect("old blob").is_none());
    // Each generation rewrote the subject, and the update trigger re-indexed
    // it exactly once: one FTS row, pointing at the surviving message.
    let hits = storage.search_messages("generation").expect("fts");
    assert_eq!(hits.len(), 1, "no duplicate FTS rows after 3 generations");
    assert_eq!(hits[0].id, "3-101");
    assert_eq!(
        storage
            .get_thread("acc-1", "t-1")
            .expect("thread")
            .messages
            .len(),
        1
    );
}

// ---------------------------------------------------------------------------
// 5. Pagination contract
// ---------------------------------------------------------------------------

#[test]
fn pagination_page_size_and_token_contract_is_locked_in() {
    let storage = seeded();
    for i in 0..60u64 {
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-in",
                &format!("t-{i:02}"),
                i,
                &parsed(
                    &format!("1-{i}"),
                    &format!("2026-01-01T00:00:{:02}Z", i % 60),
                ),
            )
            .expect("seed");
    }

    // page_size 0 falls back to maxResults, then the 50-row default.
    let default_page = storage
        .list_threads(&list_request("inbox"), 0, None)
        .expect("default page");
    assert_eq!(default_page.threads.len(), 50);
    assert_eq!(default_page.next_page_token.as_deref(), Some("50"));

    let mut request = list_request("inbox");
    request.max_results = Some(7);
    let capped = storage
        .list_threads(&request, 0, None)
        .expect("max_results page");
    assert_eq!(capped.threads.len(), 7);
    assert_eq!(capped.next_page_token.as_deref(), Some("7"));

    // page_size 0 with maxResults 0 is a defined error, not an empty page.
    request.max_results = Some(0);
    assert!(
        storage.list_threads(&request, 0, None).is_err(),
        "zero effective page size must be InvalidInput"
    );

    // Non-zero page_size wins over maxResults.
    request.max_results = Some(7);
    let overridden = storage
        .list_threads(&request, 3, None)
        .expect("page_size wins");
    assert_eq!(overridden.threads.len(), 3);

    // Tokens are numeric offsets; garbage is rejected, blank means first page.
    let mut request = list_request("inbox");
    request.page_token = Some("not-a-number".to_string());
    assert!(storage.list_threads(&request, 10, None).is_err());
    request.page_token = Some("   ".to_string());
    assert_eq!(
        storage
            .list_threads(&request, 10, None)
            .expect("blank token")
            .threads
            .len(),
        10,
        "blank request token is treated as offset 0"
    );
    request.page_token = Some("5".to_string());
    let via_request = storage
        .list_threads(&request, 5, None)
        .expect("request token");
    let via_argument = storage
        .list_threads(&list_request("inbox"), 5, Some(5))
        .expect("argument token");
    let ids = |page: &mail_core::ListThreadsResponse| {
        page.threads
            .iter()
            .map(|thread| thread.id.clone())
            .collect::<Vec<_>>()
    };
    assert_eq!(ids(&via_request), ids(&via_argument));

    // Some(0) and None both mean "first page", and the argument token wins
    // over the request token.
    let first = storage
        .list_threads(&list_request("inbox"), 5, None)
        .expect("none");
    let zero = storage
        .list_threads(&list_request("inbox"), 5, Some(0))
        .expect("zero");
    assert_eq!(first.threads, zero.threads);
    assert_eq!(first.next_page_token.as_deref(), Some("5"));
    assert_eq!(zero.next_page_token.as_deref(), Some("5"));
    let arg_wins = storage
        .list_threads(&request, 5, Some(0))
        .expect("argument token overrides request token");
    assert_eq!(ids(&arg_wins), ids(&first));
}

#[test]
fn pagination_beyond_data_is_empty_without_next_token() {
    let storage = seeded();
    for i in 0..3u64 {
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-in",
                &format!("t-{i}"),
                i,
                &parsed(&format!("1-{i}"), "2026-01-01T00:00:00Z"),
            )
            .expect("seed");
    }
    for offset in [3u64, 4, 1_000, u64::MAX] {
        let page = storage
            .list_threads(&list_request("inbox"), 2, Some(offset))
            .expect("page beyond data");
        assert!(
            page.threads.is_empty(),
            "offset {offset} is beyond the data"
        );
        assert_eq!(page.next_page_token, None, "no dangling next token");
    }
    // Exactly the last partial page still has no next token.
    let tail = storage
        .list_threads(&list_request("inbox"), 2, Some(2))
        .expect("tail page");
    assert_eq!(tail.threads.len(), 1);
    assert_eq!(tail.next_page_token, None);
}

// ---------------------------------------------------------------------------
// 6. unread / flagged preservation
// ---------------------------------------------------------------------------

#[test]
fn upsert_never_clobbers_unread_or_flagged() {
    let storage = seeded();
    let mut first = parsed("1-1", "2026-01-01T00:00:00Z");
    first.unread = true;
    storage
        .upsert_parsed_message("acc-1", "mb-in", "t-1", 1, &first)
        .expect("first upsert");
    assert!(
        storage
            .get_message("1-1")
            .expect("get")
            .expect("row")
            .unread
    );
    assert!(
        !storage
            .get_message("1-1")
            .expect("get")
            .expect("row")
            .flagged
    );

    // Local state flips: read + starred.
    storage.mark_read(&["t-1".to_string()]).expect("mark read");
    storage
        .set_flagged(&["1-1".to_string()], true)
        .expect("flag");

    // A conflicting sync upsert (unread=true, flagged=false) must not win.
    let mut conflicting = parsed("1-1", "2026-01-02T00:00:00Z");
    conflicting.unread = true;
    let record =
        MessageRecord::from_parsed("acc-1", "mb-in", "t-1", 1, &conflicting).expect("record");
    storage.upsert_message(&record).expect("conflicting upsert");
    let stored = storage.get_message("1-1").expect("get").expect("row");
    assert!(!stored.unread, "read state survives a sync re-upsert");
    assert!(stored.flagged, "starred state survives a sync re-upsert");
    assert_eq!(
        stored.received_at, "2026-01-02T00:00:00Z",
        "envelope columns are still refreshed"
    );

    // mark_unread then re-upserting a read envelope keeps it unread.
    storage
        .mark_unread(&["t-1".to_string()])
        .expect("mark unread");
    let mut read_envelope = parsed("1-1", "2026-01-03T00:00:00Z");
    read_envelope.unread = false;
    storage
        .upsert_parsed_message("acc-1", "mb-in", "t-1", 1, &read_envelope)
        .expect("read envelope upsert");
    assert!(
        storage
            .get_message("1-1")
            .expect("get")
            .expect("row")
            .unread,
        "unread state survives a read-envelope upsert"
    );
    // The same is true for the derived wire message.
    let thread = storage.get_thread("acc-1", "t-1").expect("thread");
    assert!(thread.messages[0].unread);
    assert!(thread.has_unread);
}

// ---------------------------------------------------------------------------
// 7. Cascade integrity
// ---------------------------------------------------------------------------

#[test]
fn delete_account_cascades_every_owned_row() {
    let storage = seeded();
    storage
        .upsert_imap_settings(&ImapSettings {
            account_id: "acc-1".to_string(),
            imap_host: "imap.example.com".to_string(),
            imap_port: 993,
            imap_security: "tls".to_string(),
            imap_username: "me@example.com".to_string(),
            smtp_host: "smtp.example.com".to_string(),
            smtp_port: 465,
            smtp_security: "tls".to_string(),
            smtp_username: "me@example.com".to_string(),
            auth_method: "password".to_string(),
            server_saves_sent: false,
        })
        .expect("imap settings");

    for (thread, id, uid) in [("t-1", "1-1", 1u64), ("t-1", "1-2", 2), ("t-2", "1-3", 3)] {
        let mut message = parsed(id, "2026-01-01T00:00:00Z");
        message.decoded_body = Some(format!("cascade token {id}"));
        storage
            .upsert_parsed_message("acc-1", "mb-in", thread, uid, &message)
            .expect("message");
        storage
            .upsert_body(id, Some(b"raw"), Some("<p>x</p>"), Some("cascade body"))
            .expect("blob");
    }
    let thread = storage.get_thread("acc-1", "t-1").expect("thread");
    storage
        .upsert_thread_summary(
            "acc-1",
            "t-1",
            &ThreadListSummary::from_thread(&thread).expect("summary"),
        )
        .expect("thread snapshot");
    storage
        .upsert_draft(&DraftRecord {
            id: "draft-1".to_string(),
            account_id: "acc-1".to_string(),
            thread_id: Some("t-1".to_string()),
            payload: serde_json::from_str(r#"{"to":"a@b","subject":"S","message":"M","id":null,"threadId":null,"fromEmail":null}"#)
                .expect("payload"),
            updated_at: String::new(),
            server_message_id: None,
        })
        .expect("draft");
    // Outbox is global (not account-scoped) and must survive the cascade.
    let outbox_id = storage
        .enqueue(r#"{"subject":"queued"}"#, "2026-01-01T00:00:00Z")
        .expect("outbox");

    assert!(storage.delete_account("acc-1").expect("delete account"));

    assert!(storage.get_account("acc-1").expect("account").is_none());
    assert!(storage.get_imap_settings("acc-1").expect("imap").is_none());
    assert!(storage
        .list_mailboxes("acc-1")
        .expect("mailboxes")
        .is_empty());
    assert_eq!(storage.count_messages("acc-1").expect("messages"), 0);
    for id in ["1-1", "1-2", "1-3"] {
        assert!(
            storage.get_message(id).expect("get message").is_none(),
            "{id}"
        );
        assert!(
            storage.get_blob(id).expect("get blob").is_none(),
            "{id} blob"
        );
    }
    assert!(storage
        .get_stored_summary_json("acc-1", "t-1")
        .expect("thread row")
        .is_none());
    assert!(storage.list_drafts("acc-1").expect("drafts").is_empty());
    assert!(storage.get_thread("acc-1", "t-1").is_err());
    assert_eq!(storage.unread_count("acc-1", "inbox").expect("unread"), 0);
    assert!(storage.search_messages("cascade").expect("fts").is_empty());
    assert!(
        storage
            .get_outbox_entry(outbox_id)
            .expect("outbox")
            .is_some(),
        "outbox is global state and is not account-cascaded"
    );
}

// ---------------------------------------------------------------------------
// 8. WAL concurrency smoke test
// ---------------------------------------------------------------------------

/// DOCUMENTED BEHAVIOR: one `Storage` owns one connection, but WAL lets two
/// handles on the same file interoperate. Writes commit transactionally and
/// are visible to the other handle on its next read. This is a smoke test of
/// the documented design, not a stress test.
#[test]
fn two_handles_share_one_wal_database() {
    let dir = TempDir::new().expect("tempdir");
    let path = dir.path().join("mail.db");
    let writer = Storage::open(&path).expect("open first handle");
    let reader = Storage::open(&path).expect("open second handle");
    assert_eq!(writer.schema_version().expect("version"), 12);
    assert_eq!(reader.schema_version().expect("version"), 12);

    writer
        .upsert_account(&AccountRecord::new("acc-1", "me@example.com", "imap"))
        .expect("account");
    writer
        .upsert_mailbox(&Mailbox::new("mb-in", "acc-1", "INBOX", 1))
        .expect("mailbox");
    assert_eq!(reader.list_accounts().expect("reader accounts").len(), 1);

    let mut message = parsed("1-1", "2026-01-01T00:00:00Z");
    message.subject = "wal visibility zebra".to_string();
    writer
        .upsert_parsed_message("acc-1", "mb-in", "t-1", 1, &message)
        .expect("write from writer");
    assert_eq!(reader.count_messages("acc-1").expect("reader count"), 1);
    assert_eq!(
        reader.search_messages("zebra").expect("reader fts").len(),
        1
    );

    // The reverse direction works too on the same file and journal mode.
    reader
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "t-2",
            2,
            &parsed("1-2", "2026-01-02T00:00:00Z"),
        )
        .expect("write from reader");
    assert_eq!(writer.count_messages("acc-1").expect("writer count"), 2);
    assert_eq!(
        writer
            .list_threads(&list_request("inbox"), 10, None)
            .expect("writer list")
            .threads
            .len(),
        2
    );
}

// ---------------------------------------------------------------------------
// 9. FTS5 trigger integrity
// ---------------------------------------------------------------------------

#[test]
fn fts_index_tracks_live_rows_after_delete_and_body_cycles() {
    let storage = seeded();
    for i in 0..5u64 {
        let mut message = parsed(&format!("1-{i}"), &format!("2026-01-01T00:00:{i:02}Z"));
        message.subject = "common subject word".to_string();
        message.decoded_body = Some(format!("originaltoken{i}"));
        storage
            .upsert_parsed_message("acc-1", "mb-in", &format!("t-{i}"), i, &message)
            .expect("seed");
    }
    let live_ids = |storage: &Storage| -> BTreeSet<String> {
        storage
            .search_messages("common")
            .expect("search live rows")
            .into_iter()
            .map(|message| message.id)
            .collect()
    };
    assert_eq!(live_ids(&storage).len(), 5);

    // Delete two rows straight through the message repository.
    assert_eq!(
        storage
            .delete_messages(&["1-0".to_string(), "1-1".to_string()])
            .expect("delete"),
        2
    );
    assert_eq!(
        live_ids(&storage),
        BTreeSet::from(["1-2".to_string(), "1-3".to_string(), "1-4".to_string()])
    );
    assert!(
        storage
            .search_messages("originaltoken0")
            .expect("fts")
            .is_empty(),
        "deleted rows leave no stale FTS entries"
    );
    assert!(storage
        .search_messages("originaltoken1")
        .expect("fts")
        .is_empty());

    // Two body rewrites on one row: only the newest text may be indexed.
    storage
        .upsert_body("1-2", None, Some("<p>cycle</p>"), Some("cycletoken first"))
        .expect("body rewrite 1");
    storage
        .upsert_body("1-2", None, None, Some("cycletoken second"))
        .expect("body rewrite 2");
    assert_eq!(storage.search_messages("cycletoken").expect("fts").len(), 1);
    let hit = storage.search_messages("cycletoken").expect("fts");
    assert_eq!(hit[0].id, "1-2");
    assert!(
        storage
            .search_messages("originaltoken2")
            .expect("fts")
            .is_empty(),
        "the replaced body token is removed from the index"
    );
    assert!(
        storage
            .search_messages("cycletoken first")
            .expect("fts")
            .is_empty(),
        "intermediate body text is not left behind"
    );
    // Rewriting only processed_html must not disturb the text index.
    storage
        .upsert_body("1-3", None, Some("<p>html only</p>"), None)
        .expect("html only");
    assert_eq!(
        storage
            .search_messages("originaltoken3")
            .expect("fts")
            .len(),
        1
    );

    // Deleting a row that never had body text must not corrupt the index.
    storage
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "t-null",
            9,
            &parsed("1-null", "2026-01-01T00:00:09Z"),
        )
        .expect("null body row");
    assert_eq!(
        storage
            .delete_messages(&["1-null".to_string()])
            .expect("delete null body"),
        1
    );
    assert_eq!(
        live_ids(&storage),
        BTreeSet::from(["1-2".to_string(), "1-3".to_string(), "1-4".to_string()])
    );
    // And the live count matches exactly, not just as a superset.
    assert_eq!(storage.count_messages("acc-1").expect("count"), 3);
}

// ---------------------------------------------------------------------------
// 10. Other identity / batching edges
// ---------------------------------------------------------------------------

#[test]
fn mailbox_name_conflict_keeps_the_existing_id() {
    // DOCUMENTED BEHAVIOR: (account_id, name) is the unique key; a second
    // mailbox row with the same name returns the first id and never orphans
    // message rows that point at it.
    let storage = seeded();
    let mut replay = Mailbox::new("mb-replayed", "acc-1", "INBOX", 42);
    replay.special_use = Some("\\Inbox".to_string());
    assert_eq!(
        storage.upsert_mailbox(&replay).expect("conflict upsert"),
        "mb-in"
    );
    assert_eq!(storage.list_mailboxes("acc-1").expect("mailboxes").len(), 2);
    let stored = storage.get_mailbox("mb-in").expect("get").expect("row");
    assert_eq!(stored.uidvalidity, 42, "sync columns still refresh");
    assert!(storage.get_mailbox("mb-replayed").expect("get").is_none());
}

#[test]
fn unscoped_list_groups_by_thread_id_which_is_only_unique_per_account() {
    // HARDENING NOTE: messages.thread_id is not account-scoped, and the
    // unscoped list groups by thread_id alone. Two accounts that happen to
    // use the same thread id collapse into one row; the scoped listing keeps
    // them apart. Callers must namespace thread ids per account.
    let storage = seeded();
    storage
        .upsert_account(&AccountRecord::new("acc-2", "two@example.com", "imap"))
        .expect("second account");
    storage
        .upsert_mailbox(&Mailbox::new("mb-2", "acc-2", "INBOX", 1))
        .expect("second inbox");
    storage
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "shared-thread",
            1,
            &parsed("1-1", "2026-01-01T00:00:00Z"),
        )
        .expect("first");
    let mut second = parsed("1-1", "2026-01-02T00:00:00Z");
    second.id = "2-1".to_string();
    storage
        .upsert_parsed_message("acc-2", "mb-2", "shared-thread", 1, &second)
        .expect("second");

    let unscoped = storage
        .list_threads(&list_request("inbox"), 10, None)
        .expect("unscoped");
    assert_eq!(
        unscoped.threads.len(),
        1,
        "unscoped listing merges the shared thread id"
    );
    let scoped_one = storage
        .list_threads_for_account("acc-1", &list_request("inbox"), 10, None)
        .expect("scoped one");
    let scoped_two = storage
        .list_threads_for_account("acc-2", &list_request("inbox"), 10, None)
        .expect("scoped two");
    assert_eq!(scoped_one.threads.len(), 1);
    assert_eq!(scoped_two.threads.len(), 1);
    assert_eq!(
        scoped_two.threads[0]
            .summary
            .as_ref()
            .expect("summary")
            .latest
            .id,
        "2-1"
    );
}

#[test]
fn id_batches_below_the_sqlite_parameter_limit_work_and_above_fail_cleanly() {
    let storage = seeded();
    storage
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "t-1",
            1,
            &parsed("1-1", "2026-01-01T00:00:00Z"),
        )
        .expect("seed");

    // A realistic sync batch (5k thread ids) is fine.
    let batch: Vec<String> = (0..5_000).map(|i| format!("thread-{i}")).collect();
    assert_eq!(storage.mark_read(&batch).expect("5k ids"), 0);
    assert_eq!(storage.set_flagged(&batch, true).expect("5k ids"), 0);
    assert_eq!(storage.delete_messages(&batch).expect("5k ids"), 0);

    // DOCUMENTED LIMIT: statements bind one placeholder per id, so a batch
    // past SQLite's 32766-variable ceiling returns a StorageError instead of
    // panicking or partially applying.
    let oversized: Vec<String> = (0..33_000).map(|i| format!("thread-{i}")).collect();
    assert!(storage.mark_read(&oversized).is_err());
    assert!(storage.set_flagged(&oversized, true).is_err());
    assert!(storage.delete_messages(&oversized).is_err());
    assert_eq!(
        storage.count_messages("acc-1").expect("count"),
        1,
        "failed oversized statements must not delete or mutate rows"
    );
    assert_eq!(storage.unread_count("acc-1", "inbox").expect("unread"), 1);
}

// ===========================================================================
// FINDINGS — defects found by adversarial review, now fixed in src/ and
// kept here as regression tests. Do not delete.
// ===========================================================================

#[test]
fn finding_upsert_message_cannot_reuse_an_id_under_another_mailbox_or_account() {
    let storage = seeded();
    storage
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "t-1",
            101,
            &parsed("1-101", "2026-01-01T00:00:00Z"),
        )
        .expect("first store");
    // Local state that a move must preserve.
    storage.mark_read(&["t-1".to_string()]).expect("mark read");
    storage
        .set_flagged(&["1-101".to_string()], true)
        .expect("flag");

    // IMAP MOVE: same id, new mailbox, same uid.
    let moved = storage.upsert_parsed_message(
        "acc-1",
        "mb-arch",
        "t-1",
        101,
        &parsed("1-101", "2026-01-01T00:00:00Z"),
    );
    assert!(moved.is_ok(), "move re-upsert failed: {:?}", moved.err());
    let moved_row = storage.get_message("1-101").expect("get").expect("row");
    assert_eq!(
        moved_row.mailbox_id, "mb-arch",
        "the row moves to the new mailbox"
    );
    assert_eq!(moved_row.account_id, "acc-1");
    assert!(!moved_row.unread, "read state survives the move");
    assert!(moved_row.flagged, "flagged state survives the move");
    assert_eq!(
        storage.count_messages("acc-1").expect("count"),
        1,
        "a move never duplicates"
    );

    // A second account whose mailbox state produces the same id.
    storage
        .upsert_account(&AccountRecord::new("acc-2", "two@example.com", "imap"))
        .expect("account");
    storage
        .upsert_mailbox(&Mailbox::new("mb-2", "acc-2", "INBOX", 1))
        .expect("mailbox");
    let other_account = storage.upsert_parsed_message(
        "acc-2",
        "mb-2",
        "t-2",
        101,
        &parsed("1-101", "2026-01-01T00:00:00Z"),
    );
    assert!(
        other_account.is_ok(),
        "cross-account id collision failed: {:?}",
        other_account.err()
    );
    // The single id row now lives under the second account (move semantics
    // for a globally-unique id); no duplicate is created.
    let relocated = storage.get_message("1-101").expect("get").expect("row");
    assert_eq!(relocated.account_id, "acc-2");
    assert_eq!(relocated.mailbox_id, "mb-2");
    assert_eq!(storage.count_messages("acc-2").expect("count"), 1);
    assert_eq!(storage.count_messages("acc-1").expect("count"), 0);
}

#[test]
fn finding_envelope_only_resync_keeps_stale_is_draft_true() {
    let storage = seeded();
    let mut draft = parsed("1-1", "2026-01-01T00:00:00Z");
    draft.is_draft = Some(true);
    storage
        .upsert_parsed_message("acc-1", "mb-in", "t-1", 1, &draft)
        .expect("draft stored");

    // Sync later writes header/envelope columns only (the server moved the
    // sent draft out of the drafts mailbox, so draft = false).
    let envelope = MessageRecord {
        id: "1-1".to_string(),
        account_id: "acc-1".to_string(),
        mailbox_id: "mb-in".to_string(),
        uid: 1,
        thread_id: "t-1".to_string(),
        subject: Some("subject 1-1".to_string()),
        received_at: "2026-01-02T00:00:00Z".to_string(),
        draft: false,
        parsed_json: None,
        ..MessageRecord::default()
    };
    storage.upsert_message(&envelope).expect("envelope resync");

    let row = storage.get_message("1-1").expect("get").expect("row");
    assert!(!row.draft);
    let wire = row.to_parsed_message(None).expect("wire message");
    assert_ne!(
        wire.is_draft,
        Some(true),
        "wire message must not claim a non-draft row is a draft"
    );

    let thread = storage.get_thread("acc-1", "t-1").expect("thread");
    assert_eq!(thread.total_replies, 1, "the message counts as a reply");
    assert_eq!(
        thread.latest.map(|latest| latest.id),
        Some("1-1".to_string()),
        "a non-draft message must be eligible as latest"
    );
}

#[test]
fn finding_stored_summary_serves_a_deleted_latest_message() {
    let storage = seeded();
    storage
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "t-1",
            101,
            &parsed("1-101", "2026-01-01T00:00:00Z"),
        )
        .expect("older");
    storage
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "t-1",
            102,
            &parsed("1-102", "2026-01-02T00:00:00Z"),
        )
        .expect("newer");
    let thread = storage.get_thread("acc-1", "t-1").expect("thread");
    let summary = ThreadListSummary::from_thread(&thread).expect("summary");
    assert_eq!(summary.latest.id, "1-102");
    storage
        .upsert_thread_summary("acc-1", "t-1", &summary)
        .expect("snapshot");

    storage
        .delete_messages(&["1-102".to_string()])
        .expect("delete latest");
    assert!(storage.get_message("1-102").expect("get").is_none());

    let listed = storage
        .list_threads(&list_request("inbox"), 10, None)
        .expect("listed");
    let latest_id = listed.threads[0]
        .summary
        .as_ref()
        .expect("summary")
        .latest
        .id
        .clone();
    assert_eq!(
        latest_id, "1-101",
        "list must fall back to the live latest, not the deleted message"
    );
}

#[test]
fn finding_threads_summary_json_rejects_documented_stored_thread_summary_v1() {
    let storage = seeded();
    storage
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "t-1",
            1,
            &parsed("1-1", "2026-01-01T00:00:00Z"),
        )
        .expect("message");
    let upstream_v1 = serde_json::json!({
        "v": 1,
        "latest": serde_json::to_value(parsed("1-1", "2026-01-01T00:00:00Z")).expect("message json"),
        "messages": [{"id": "1-1", "isDraft": false}]
    })
    .to_string();
    let stored = storage.upsert_thread_summary_json("acc-1", "t-1", &upstream_v1);
    assert!(
        stored.is_ok(),
        "documented StoredThreadSummary v1 rejected: {:?}",
        stored.err()
    );
    // The v1 snapshot round-trips and is served by mail.list (previously
    // accepted-or-dropped silently).
    let raw = storage
        .get_stored_summary_json("acc-1", "t-1")
        .expect("stored json")
        .expect("snapshot row");
    assert!(raw.contains("\"v\":1"), "{raw}");
    let listed = storage
        .list_threads(&list_request("inbox"), 10, None)
        .expect("listed");
    assert_eq!(listed.threads.len(), 1);
    assert_eq!(
        listed.threads[0]
            .summary
            .as_ref()
            .expect("summary")
            .latest
            .id,
        "1-1"
    );
}

#[test]
fn finding_label_filter_treats_like_wildcards_as_metacharacters() {
    let storage = seeded();
    for i in 0..3u64 {
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-in",
                &format!("t-{i}"),
                i,
                &parsed(&format!("1-{i}"), "2026-01-01T00:00:00Z"),
            )
            .expect("seed");
    }
    let mut request = list_request("inbox");
    request.label_ids = Some(vec!["%".to_string()]);
    let listed = storage.list_threads(&request, 10, None).expect("listed");
    assert!(
        listed.threads.is_empty(),
        "label id % must be a literal, but matched {} thread(s)",
        listed.threads.len()
    );
    // Underscore is a literal too, and a real label id still matches.
    let mut underscore = list_request("inbox");
    underscore.label_ids = Some(vec!["_".to_string()]);
    assert!(storage
        .list_threads(&underscore, 10, None)
        .expect("underscore listed")
        .threads
        .is_empty());
    let mut real = list_request("inbox");
    real.label_ids = Some(vec!["INBOX".to_string()]);
    assert_eq!(
        storage
            .list_threads(&real, 10, None)
            .expect("real label")
            .threads
            .len(),
        3,
        "literal label matching still finds real tags"
    );
}

#[test]
fn finding_nul_byte_in_search_query_errors() {
    let storage = seeded();
    storage
        .upsert_parsed_message(
            "acc-1",
            "mb-in",
            "t-1",
            1,
            &parsed("1-1", "2026-01-01T00:00:00Z"),
        )
        .expect("seed");
    let result = storage.search_messages("zebra\u{0000}banana");
    assert!(
        result.is_ok(),
        "NUL-containing query rejected: {:?}",
        result.err()
    );
    // The mail.list query path sanitizes the same way.
    let mut request = list_request("inbox");
    request.query = Some("zebra\u{0000}banana".to_string());
    assert!(
        storage.list_threads(&request, 10, None).is_ok(),
        "NUL-containing list query must not error"
    );
}
