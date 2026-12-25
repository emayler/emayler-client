use mail_core::{
    Attachment, CreateDraftData, HeaderPair, ListThreadsRequest, Mailbox, ParsedMessage,
    Participant, Tag,
};
use mail_storage::{AccountRecord, DraftRecord, ImapSettings, MessageRecord, Storage};
use tempfile::TempDir;

fn base_message(id: &str, received_on: &str) -> ParsedMessage {
    ParsedMessage {
        id: id.to_string(),
        title: "Alice".to_string(),
        subject: String::new(),
        tags: vec![Tag::system("INBOX", "Inbox")],
        sender: Participant::new("Alice", "alice@example.com"),
        to: vec![Participant::from_email("me@example.com")],
        received_on: received_on.to_string(),
        ..ParsedMessage::default()
    }
}

fn seed_messages(storage: &Storage) {
    // Thread A: two inbox messages plus a trailing draft in Drafts.
    let mut m1 = base_message("1001-101", "2026-01-01T10:00:00Z");
    m1.subject = "Hello zebra".to_string();
    m1.unread = true;
    m1.body = "raw zebra body".to_string();
    m1.processed_html = "<p>raw zebra body</p>".to_string();
    m1.decoded_body = Some("the zebra sleeps quietly".to_string());
    m1.message_id = Some("<m1@example.com>".to_string());
    m1.attachments = Some(vec![Attachment {
        attachment_id: "att-1".to_string(),
        filename: "report.pdf".to_string(),
        mime_type: "application/pdf".to_string(),
        size: 42,
        body: "aGVsbG8=".to_string(),
        headers: vec![HeaderPair {
            name: None,
            value: Some("odd".to_string()),
        }],
    }]);
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-a", 101, &m1)
        .expect("upsert m1");

    let mut m2 = base_message("1001-102", "2026-01-02T10:00:00Z");
    m2.subject = "Re: Hello zebra".to_string();
    m2.sender = Participant::new("Me", "me@example.com");
    m2.to = vec![
        Participant::from_email("alice@example.com"),
        Participant::from_email("bob@example.com"),
    ];
    m2.unread = true;
    m2.body = "second reply".to_string();
    m2.processed_html = "<p>second reply</p>".to_string();
    m2.decoded_body = Some("second message banana".to_string());
    m2.references = Some("<m1@example.com>".to_string());
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-a", 102, &m2)
        .expect("upsert m2");

    let mut draft = base_message("1001-105", "2026-01-03T10:00:00Z");
    draft.subject = "(Draft) Re: Hello zebra".to_string();
    draft.is_draft = Some(true);
    draft.body = "draft body".to_string();
    draft.decoded_body = Some("draft body".to_string());
    storage
        .upsert_parsed_message("acc-1", "mb-draft", "thread-a", 105, &draft)
        .expect("upsert draft message");

    // Thread B: read inbox message whose body arrives later via upsert_body.
    let mut m3 = base_message("1001-103", "2026-01-04T10:00:00Z");
    m3.title = "Billing".to_string();
    m3.sender = Participant::new("Billing", "billing@shop.example.com");
    m3.subject = "Invoice payment".to_string();
    m3.unread = false;
    m3.body = "initial".to_string();
    m3.decoded_body = Some("initial body".to_string());
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-b", 103, &m3)
        .expect("upsert m3");
    storage
        .upsert_body(
            "1001-103",
            None,
            Some("<p>payment due now please</p>"),
            Some("payment due now please"),
        )
        .expect("upsert m3 body");

    // Thread C: one sent message.
    let mut m4 = base_message("1001-201", "2026-01-05T10:00:00Z");
    m4.sender = Participant::new("Me", "me@example.com");
    m4.title = "Me".to_string();
    m4.to = vec![Participant::from_email("carol@example.com")];
    m4.tags = vec![Tag::system("SENT", "Sent")];
    m4.subject = "Sent hello".to_string();
    m4.unread = false;
    m4.body = "outgoing mail".to_string();
    m4.decoded_body = Some("outgoing mail".to_string());
    storage
        .upsert_parsed_message("acc-1", "mb-sent", "thread-c", 201, &m4)
        .expect("upsert m4");
}

fn seed(storage: &Storage) {
    let mut account = AccountRecord::new("acc-1", "me@example.com", "imap");
    account.name = Some("Me".to_string());
    account.is_default = true;
    storage.upsert_account(&account).expect("upsert account");

    let settings = ImapSettings {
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
    };
    storage
        .upsert_imap_settings(&settings)
        .expect("imap settings");

    let mut inbox = Mailbox::new("mb-inbox", "acc-1", "INBOX", 1001);
    inbox.special_use = Some("\\Inbox".to_string());
    inbox.delimiter = Some(".".to_string());
    assert_eq!(
        storage.upsert_mailbox(&inbox).expect("inbox mailbox"),
        "mb-inbox"
    );

    let mut sent = Mailbox::new("mb-sent", "acc-1", "Sent", 1001);
    sent.special_use = Some("\\Sent".to_string());
    storage.upsert_mailbox(&sent).expect("sent mailbox");

    let mut drafts = Mailbox::new("mb-draft", "acc-1", "Drafts", 1001);
    drafts.special_use = Some("\\Drafts".to_string());
    storage.upsert_mailbox(&drafts).expect("drafts mailbox");

    seed_messages(storage);
}

fn open_seeded() -> (TempDir, Storage) {
    let dir = tempfile::tempdir().expect("tempdir");
    let storage = Storage::open(dir.path().join("mail.db")).expect("open storage");
    seed(&storage);
    (dir, storage)
}

fn list_request(folder: &str) -> ListThreadsRequest {
    ListThreadsRequest {
        folder: folder.to_string(),
        ..ListThreadsRequest::default()
    }
}

#[test]
fn seeded_thread_round_trip_json_shapes() {
    let (_dir, storage) = open_seeded();

    let thread = storage
        .get_thread("acc-1", "thread-a")
        .expect("get thread-a");
    let ids: Vec<&str> = thread.messages.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, vec!["1001-101", "1001-102", "1001-105"]);
    assert_eq!(
        thread.latest.as_ref().map(|m| m.id.as_str()),
        Some("1001-102"),
        "latest is last non-draft, not the trailing draft"
    );
    assert_eq!(thread.total_replies, 2);
    assert!(thread.has_unread);
    assert_eq!(thread.is_latest_draft, Some(true));
    assert!(
        thread.labels.iter().any(|l| l.id == "INBOX"),
        "labels: {:?}",
        thread.labels
    );

    let json = serde_json::to_string(&thread).expect("serialize thread");
    assert!(json.contains("\"processedHtml\""), "{json}");
    assert!(json.contains("\"mimeType\":\"application/pdf\""), "{json}");
    assert!(json.contains("\"cc\":null"), "{json}");
    assert!(json.contains("\"name\":null"), "{json}");
    assert!(json.contains("\"totalReplies\":2"), "{json}");
    assert!(json.contains("\"isLatestDraft\":true"), "{json}");

    let back: mail_core::ThreadResponse = serde_json::from_str(&json).expect("deserialize thread");
    assert_eq!(back.messages.len(), 3);

    // Blob overlay: m3 processedHtml comes from upsert_body.
    let thread_b = storage.get_thread("acc-1", "thread-b").expect("thread-b");
    assert_eq!(
        thread_b.messages[0].processed_html,
        "<p>payment due now please</p>"
    );
    assert_eq!(storage.count_messages("acc-1").expect("count"), 5);
}

#[test]
fn list_threads_pagination_folders_query_and_summary() {
    let (_dir, storage) = open_seeded();

    let page1 = storage
        .list_threads(&list_request("inbox"), 1, None)
        .expect("page1");
    assert_eq!(page1.threads.len(), 1);
    assert_eq!(page1.threads[0].id, "thread-b");
    assert_eq!(page1.next_page_token.as_deref(), Some("1"));
    assert_eq!(page1.threads[0].history_id, None);
    let summary_b = page1.threads[0].summary.as_ref().expect("summary b");
    assert_eq!(summary_b.latest.id, "1001-103");
    assert_eq!(summary_b.latest.body, "");
    assert_eq!(summary_b.latest.processed_html, "");
    assert!(!summary_b.has_draft);

    let page2 = storage
        .list_threads(&list_request("inbox"), 1, Some(1))
        .expect("page2");
    assert_eq!(page2.threads[0].id, "thread-a");
    assert_eq!(page2.next_page_token, None);
    let summary_a = page2.threads[0].summary.as_ref().expect("summary a");
    assert_eq!(summary_a.latest.id, "1001-102");
    assert!(summary_a.has_draft, "draft message in thread");
    assert!(summary_a.is_group_thread, "latest has 2 recipients");
    assert!(summary_a.has_unread);
    assert_eq!(summary_a.total_replies, 2);
    assert_eq!(summary_a.latest.decoded_body, None);
    assert_eq!(summary_a.latest.attachments, None);

    // Page token via the request struct (size falls back to maxResults/50).
    let mut request = list_request("inbox");
    request.page_token = Some("1".to_string());
    let via_request = storage
        .list_threads(&request, 0, None)
        .expect("via request token");
    assert_eq!(via_request.threads.len(), 1);
    assert_eq!(via_request.threads[0].id, "thread-a");

    // Folder filters.
    let drafts = storage
        .list_threads(&list_request("draft"), 10, None)
        .expect("drafts");
    assert_eq!(drafts.threads.len(), 1);
    assert_eq!(drafts.threads[0].id, "thread-a");

    let sent = storage
        .list_threads(&list_request("sent"), 10, None)
        .expect("sent");
    assert_eq!(sent.threads[0].id, "thread-c");

    // FTS query through list.
    let mut query_request = list_request("inbox");
    query_request.query = Some("zebra".to_string());
    let queried = storage
        .list_threads(&query_request, 10, None)
        .expect("query list");
    assert_eq!(queried.threads.len(), 1);
    assert_eq!(queried.threads[0].id, "thread-a");

    // Response wire shape: historyId/nextPageToken nulls when absent.
    let json = serde_json::to_string(&page2).expect("serialize page2");
    assert!(json.contains("\"historyId\":null"), "{json}");
    assert!(json.contains("\"nextPageToken\":null"), "{json}");
}

/// The row shows the thread's latest non-draft time, including a reply that
/// lives in Sent. Inbox order has to follow that same instant: sorting by
/// the newest message that happens to sit in Inbox leaves the reply's
/// thread under older rows.
#[test]
fn inbox_list_sorts_by_latest_non_draft_across_folders() {
    let (_dir, storage) = open_seeded();

    let mut started = base_message("1001-401", "2026-01-06T10:00:00Z");
    started.subject = "Thread start".to_string();
    started.unread = true;
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-d", 401, &started)
        .expect("inbox start");

    let mut reply = base_message("1001-402", "2026-01-08T22:00:00Z");
    reply.subject = "Re: Thread start".to_string();
    reply.sender = Participant::new("Me", "me@example.com");
    reply.to = vec![Participant::from_email("alice@example.com")];
    reply.tags = vec![Tag::system("SENT", "Sent")];
    reply.unread = false;
    storage
        .upsert_parsed_message("acc-1", "mb-sent", "thread-d", 402, &reply)
        .expect("sent reply");

    let mut newer_inbox = base_message("1001-403", "2026-01-07T10:00:00Z");
    newer_inbox.subject = "Newer inbox only".to_string();
    newer_inbox.unread = true;
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-e", 403, &newer_inbox)
        .expect("newer inbox");

    // A draft newer than everything must not lift the row: the list date
    // ignores drafts, and the order has to match the date on the row.
    let mut draft = base_message("1001-404", "2026-01-09T10:00:00Z");
    draft.subject = "(Draft) Newer inbox only".to_string();
    draft.is_draft = Some(true);
    storage
        .upsert_parsed_message("acc-1", "mb-draft", "thread-e", 404, &draft)
        .expect("newer draft");

    let listed = storage
        .list_threads_for_account("acc-1", &list_request("inbox"), 10, None)
        .expect("list inbox");
    let ids: Vec<&str> = listed
        .threads
        .iter()
        .map(|thread| thread.id.as_str())
        .collect();
    let reply_thread = ids
        .iter()
        .position(|id| *id == "thread-d")
        .expect("thread-d");
    let inbox_only = ids
        .iter()
        .position(|id| *id == "thread-e")
        .expect("thread-e");
    assert!(
        reply_thread < inbox_only,
        "sent reply should sort above a newer inbox-only thread: {ids:?}"
    );
    let summary = listed.threads[reply_thread]
        .summary
        .as_ref()
        .expect("summary");
    assert_eq!(summary.latest.received_on, "2026-01-08T22:00:00Z");
    assert_eq!(summary.latest.id, "1001-402");
}

#[test]
fn unread_flag_mutations_survive_reupsert() {
    let (_dir, storage) = open_seeded();

    // Folder counts are THREAD counts (sidebar badges count conversations):
    // thread-a has 2 unread messages but is one unread thread.
    assert_eq!(
        storage
            .unread_count("acc-1", "inbox")
            .expect("unread inbox"),
        1
    );
    assert_eq!(
        storage
            .unread_count("acc-1", "draft")
            .expect("unread draft"),
        0
    );
    // Sidebar badges show unread thread counts (except draft, which shows total drafts).
    let counts = storage.count_by_folder("acc-1").expect("count_by_folder");
    assert_eq!(
        counts,
        vec![
            ("inbox".to_string(), 1),
            ("sent".to_string(), 0),
            ("draft".to_string(), 1),
            ("trash".to_string(), 0),
            ("archive".to_string(), 0),
            ("spam".to_string(), 0),
            ("starred".to_string(), 0),
        ]
    );

    // Flag m3 and m1, then mark thread-a read.
    assert_eq!(
        storage
            .set_flagged(&["1001-103".to_string()], true)
            .expect("flag m3"),
        1
    );
    let starred = storage
        .list_threads(&list_request("starred"), 10, None)
        .expect("starred");
    assert_eq!(starred.threads.len(), 1);
    assert_eq!(starred.threads[0].id, "thread-b");

    assert_eq!(
        storage
            .mark_read(&["thread-a".to_string()])
            .expect("mark_read"),
        3
    );
    assert_eq!(
        storage
            .unread_count("acc-1", "inbox")
            .expect("unread after read"),
        0
    );
    assert!(
        !storage
            .get_thread("acc-1", "thread-a")
            .expect("thread")
            .has_unread
    );

    // Re-upserting the original unread envelope must not clobber read state
    // or the flagged bit set on m1 below.
    storage
        .set_flagged(&["1001-101".to_string()], true)
        .expect("flag m1");
    let mut again = base_message("1001-101", "2026-01-01T10:00:00Z");
    again.subject = "Hello zebra (updated)".to_string();
    again.unread = true;
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-a", 101, &again)
        .expect("re-upsert m1");
    let record = storage
        .get_message("1001-101")
        .expect("get m1")
        .expect("m1 exists");
    assert!(!record.unread, "unread preserved across upsert");
    assert!(record.flagged, "flagged preserved across upsert");
    assert_eq!(record.subject.as_deref(), Some("Hello zebra (updated)"));

    storage
        .mark_unread(&["thread-b".to_string()])
        .expect("mark_unread thread-b");
    assert_eq!(
        storage
            .unread_count("acc-1", "inbox")
            .expect("unread again"),
        1
    );

    // Delete: messages and their blobs go away.
    assert_eq!(
        storage
            .delete_messages(&["1001-201".to_string()])
            .expect("delete m4"),
        1
    );
    assert_eq!(
        storage.count_messages("acc-1").expect("count after delete"),
        4
    );
    assert!(storage.get_thread("acc-1", "thread-c").is_err());
}

#[test]
fn fts_search_hits_subject_body_and_sender() {
    let (_dir, storage) = open_seeded();

    let zebra = storage.search_messages("zebra").expect("search zebra");
    assert_eq!(
        zebra.len(),
        3,
        "m1, m2, and the draft subject mention zebra"
    );
    assert!(zebra
        .iter()
        .all(|m| m.thread_id.as_deref() == Some("thread-a")));

    let quietly = storage
        .search_messages("quietly")
        .expect("search body word");
    assert_eq!(quietly.len(), 1);
    assert_eq!(quietly[0].id, "1001-101");

    let banana = storage.search_messages("banana").expect("search banana");
    assert_eq!(banana.len(), 1);
    assert_eq!(banana[0].id, "1001-102");

    // "due" only exists in the body stored later via upsert_body.
    let due = storage.search_messages("due").expect("search due");
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, "1001-103");

    let sender = storage
        .search_messages("billing@shop.example.com")
        .expect("search sender");
    // FTS tokenizes the address; at least the billing message must hit and
    // every hit must be a real message row.
    assert!(
        sender.iter().any(|m| m.id == "1001-103"),
        "sender hits: {sender:?}"
    );

    assert!(storage
        .search_messages("nonexistentword")
        .expect("search miss")
        .is_empty());
    assert!(!storage
        .search_messages("is:unread zebra")
        .expect("is filter")
        .is_empty());
}

#[test]
fn uidvalidity_change_reupsert_does_not_duplicate() {
    let (_dir, storage) = open_seeded();
    storage
        .update_sync_state("mb-inbox", 2002, 105, Some("2026-01-06T00:00:00Z"))
        .expect("update sync state");
    let mailbox = storage
        .get_mailbox("mb-inbox")
        .expect("mailbox")
        .expect("exists");
    assert_eq!(mailbox.uidvalidity, 2002);
    assert_eq!(mailbox.last_uid, 105);

    // Same (mailbox, uid) with the new uidvalidity-flavored id.
    let mut reimported = base_message("2002-101", "2026-01-01T10:00:00Z");
    reimported.subject = "Hello zebra".to_string();
    reimported.unread = true;
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-a", 101, &reimported)
        .expect("re-upsert after uidvalidity change");

    assert_eq!(
        storage.count_messages("acc-1").expect("count"),
        5,
        "no duplicate row"
    );
    assert!(storage.get_message("1001-101").expect("old id").is_none());
    let replacement = storage
        .get_message("2002-101")
        .expect("new id")
        .expect("exists");
    assert_eq!(replacement.uid, 101);
    assert_eq!(replacement.mailbox_id, "mb-inbox");
    let zebra = storage.search_messages("zebra").expect("search zebra");
    assert_eq!(
        zebra.len(),
        3,
        "re-imported m1 plus m2 and draft, no duplicate zebra rows"
    );
    assert_eq!(
        zebra.iter().filter(|m| m.id == "2002-101").count(),
        1,
        "exactly one uid-101 row after re-import"
    );
    let thread = storage.get_thread("acc-1", "thread-a").expect("thread-a");
    assert_eq!(thread.messages.len(), 3);
    assert_eq!(thread.messages[0].id, "2002-101");
}

#[test]
fn drafts_crud() {
    let (_dir, storage) = open_seeded();
    let payload: CreateDraftData = serde_json::from_str(
        r#"{"to":"carol@example.com","subject":"Draft hi","message":"<p>body</p>","threadId":"thread-a"}"#,
    )
    .expect("payload parse");
    let mut draft = DraftRecord {
        id: "draft-1".to_string(),
        account_id: "acc-1".to_string(),
        thread_id: Some("thread-a".to_string()),
        payload: payload.clone(),
        updated_at: "2026-01-07T00:00:00Z".to_string(),
        server_message_id: None,
    };
    storage.upsert_draft(&draft).expect("upsert draft");
    let fetched = storage
        .get_draft("acc-1", "draft-1")
        .expect("get draft")
        .expect("exists");
    assert_eq!(fetched.payload.subject, "Draft hi");
    assert_eq!(fetched.thread_id.as_deref(), Some("thread-a"));

    draft.payload.subject = "Draft hi (edited)".to_string();
    draft.updated_at = "2026-01-07T01:00:00Z".to_string();
    storage.upsert_draft(&draft).expect("update draft");
    assert_eq!(
        storage
            .get_draft("acc-1", "draft-1")
            .expect("get")
            .expect("exists")
            .payload
            .subject,
        "Draft hi (edited)"
    );

    let list = storage.list_drafts("acc-1").expect("list drafts");
    assert_eq!(list.len(), 1);
    assert_eq!(
        storage
            .list_thread_drafts("acc-1", "thread-a")
            .expect("thread drafts")
            .len(),
        1
    );
    assert!(storage
        .delete_draft("acc-1", "draft-1")
        .expect("delete draft"));
    assert!(storage
        .get_draft("acc-1", "draft-1")
        .expect("get deleted")
        .is_none());
    assert!(!storage
        .delete_draft("acc-1", "draft-1")
        .expect("delete again"));
}

#[test]
fn outbox_queue_order_and_backoff() {
    let (_dir, storage) = open_seeded();
    let a = storage
        .enqueue(r#"{"n":1}"#, "2026-01-01T00:00:00Z")
        .expect("enqueue a");
    let b = storage
        .enqueue(r#"{"n":2}"#, "2026-01-01T00:01:00Z")
        .expect("enqueue b");
    let c = storage
        .enqueue(r#"{"n":3}"#, "2026-01-01T00:02:00Z")
        .expect("enqueue c");
    assert!(a < b && b < c);

    let due = storage
        .dequeue_next_due("2026-01-01T00:02:00Z")
        .expect("due")
        .expect("a due");
    assert_eq!(due.id, a);
    storage.mark_sent(a).expect("mark a sent");

    let next = storage
        .dequeue_next_due("2026-01-01T00:02:00Z")
        .expect("due")
        .expect("b due");
    assert_eq!(next.id, b);

    let failed = storage
        .mark_failed(b, "2026-01-01T00:03:00Z")
        .expect("mark b failed");
    assert_eq!(failed.attempts, 1);
    assert_eq!(
        failed.next_attempt_at.as_deref(),
        Some("2026-01-01T00:04:00Z")
    );
    assert_eq!(failed.state, "failed");

    // B is not due yet at 00:03:30, so C comes next.
    let at_three_thirty = storage
        .dequeue_next_due("2026-01-01T00:03:30Z")
        .expect("due")
        .expect("c due");
    assert_eq!(at_three_thirty.id, c);

    // At 00:04:00 B is due again and (older created_at) wins.
    let at_four = storage
        .dequeue_next_due("2026-01-01T00:04:00Z")
        .expect("due")
        .expect("b due again");
    assert_eq!(at_four.id, b);

    storage.mark_sent(b).expect("mark b sent");
    storage.mark_sent(c).expect("mark c sent");
    assert!(storage
        .dequeue_next_due("2026-01-01T00:05:00Z")
        .expect("due")
        .is_none());
    assert!(storage.mark_sent(9999).is_err(), "unknown outbox id errors");
    assert!(storage.enqueue("not json", "2026-01-01T00:00:00Z").is_err());
}

#[test]
fn account_cascade_settings_and_reopen_persistence() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("mail.db");
    {
        let storage = Storage::open(&path).expect("open");
        assert_eq!(storage.schema_version().expect("version"), 12);
        seed(&storage);
        storage
            .set_setting("theme", &serde_json::json!({"mode": "dark"}))
            .expect("set setting");

        // A draft that must cascade with the account.
        let payload: CreateDraftData =
            serde_json::from_str(r#"{"to":"x@y","subject":"S","message":"M"}"#).expect("payload");
        storage
            .upsert_draft(&DraftRecord {
                id: "draft-x".to_string(),
                account_id: "acc-1".to_string(),
                thread_id: None,
                payload,
                updated_at: String::new(),
                server_message_id: None,
            })
            .expect("draft");

        // Default-account bookkeeping.
        let mut second = AccountRecord::new("acc-2", "two@example.com", "gmail");
        storage.upsert_account(&second).expect("acc2");
        storage.set_default_account("acc-2").expect("set default");
        let accounts = storage.list_accounts().expect("list accounts");
        assert_eq!(accounts[0].id, "acc-2", "default sorts first");
        assert!(!accounts[1].is_default);
        second.is_default = true;
        storage
            .upsert_account(&second)
            .expect("re-upsert acc2 default");
        assert!(
            !storage
                .get_account("acc-1")
                .expect("acc1")
                .expect("exists")
                .is_default
        );

        // Reopen the same file: data and version survive, migrations no-op.
    }
    let storage = Storage::open(&path).expect("reopen");
    assert_eq!(storage.schema_version().expect("version"), 12);
    assert_eq!(storage.list_accounts().expect("accounts").len(), 2);
    assert_eq!(storage.count_messages("acc-1").expect("messages"), 5);
    assert_eq!(
        storage.get_setting("theme").expect("setting"),
        Some(serde_json::json!({"mode": "dark"}))
    );

    assert!(storage.delete_account("acc-1").expect("delete acc-1"));
    assert!(storage.list_accounts().expect("accounts").len() == 1);
    assert!(storage.get_imap_settings("acc-1").expect("imap").is_none());
    assert!(storage
        .list_mailboxes("acc-1")
        .expect("mailboxes")
        .is_empty());
    assert_eq!(storage.count_messages("acc-1").expect("messages"), 0);
    assert!(storage.list_drafts("acc-1").expect("drafts").is_empty());
    assert!(storage.get_thread("acc-1", "thread-a").is_err());
    assert!(!storage.delete_account("acc-1").expect("delete again"));
    // Settings are global, not account-scoped: they survive the cascade.
    assert!(storage.get_setting("theme").expect("setting").is_some());

    // Invalid provider rejected before touching SQLite CHECK.
    let bad = AccountRecord::new("acc-3", "bad@example.com", "carrier-pigeon");
    assert!(storage.upsert_account(&bad).is_err());
    // fob: MessageRecord import sanity (used through storage helpers above).
    let _record_type = MessageRecord::default();
}

#[test]
fn cross_account_thread_key_isolation() {
    // Audit R2 P0-2: thread keys are content-derived, so the same key
    // can exist in two accounts. Star/snooze/label/summary state must
    // never bleed across accounts, and deleting one account must leave
    // the other's rows (and queued payloads) intact/clean respectively.
    let (_dir, storage) = open_seeded();
    storage
        .upsert_account(&AccountRecord::new("acc-2", "two@example.com", "imap"))
        .expect("acc-2");
    storage
        .upsert_mailbox(&mail_core::Mailbox::new("mb2-inbox", "acc-2", "INBOX", 1))
        .expect("mb2");
    for (acc, mb, mid) in [
        ("acc-1", "mb-inbox", "9001-1"),
        ("acc-2", "mb2-inbox", "9002-1"),
    ] {
        let mut m = base_message(mid, "2026-01-07T10:00:00Z");
        m.subject = format!("shared {acc}");
        m.unread = true;
        storage
            .upsert_parsed_message(acc, mb, "shared-t", 1, &m)
            .expect("upsert shared thread");
    }
    // Star only touches acc-1's copy.
    storage
        .modify_thread_labels(
            "acc-1",
            &["shared-t".to_string()],
            &["STARRED".to_string()],
            &[],
        )
        .expect("star acc-1");
    assert!(storage
        .list_thread_labels("acc-1", "shared-t")
        .expect("labels1")
        .contains(&"STARRED".to_string()));
    assert!(storage
        .list_thread_labels("acc-2", "shared-t")
        .expect("labels2")
        .is_empty());
    assert!(
        !storage
            .get_message("9002-1")
            .expect("m2")
            .expect("row")
            .flagged
    );
    // Snooze only acc-1.
    storage
        .snooze_thread("acc-1", "shared-t", "2999-01-01T00:00:00Z")
        .expect("snooze");
    assert!(storage
        .list_snoozed_thread_ids("acc-1")
        .expect("snoozed1")
        .contains(&"shared-t".to_string()));
    assert!(storage
        .list_snoozed_thread_ids("acc-2")
        .expect("snoozed2")
        .is_empty());
    // Summaries are per-account: writing acc-1's snapshot leaves acc-2 empty.
    let thread1 = storage.get_thread("acc-1", "shared-t").expect("thread1");
    let summary1 = mail_core::ThreadListSummary::from_thread(&thread1).expect("summary");
    storage
        .upsert_thread_summary("acc-1", "shared-t", &summary1)
        .expect("put sum1");
    assert!(storage
        .get_stored_summary_json("acc-1", "shared-t")
        .expect("sum1")
        .is_some());
    assert!(storage
        .get_stored_summary_json("acc-2", "shared-t")
        .expect("sum2")
        .is_none());
    // Outbox purge on account delete removes only that account's payloads.
    storage
        .enqueue(
            &serde_json::json!({"accountId":"acc-1","message":{}}).to_string(),
            "",
        )
        .expect("enqueue1");
    storage
        .enqueue(
            &serde_json::json!({"accountId":"acc-2","message":{}}).to_string(),
            "",
        )
        .expect("enqueue2");
    // Draft ops carry snake_case keys; they must be purged too.
    for (acc, kind) in [("acc-1", "appendDraft"), ("acc-1", "deleteDraft"), ("acc-2", "deleteDraft")] {
        storage
            .enqueue(
                &serde_json::json!({"kind":kind,"account_id":acc,"message_id":"m","raw":"body"}).to_string(),
                "",
            )
            .expect("enqueue draft op");
    }
    assert!(storage.delete_account("acc-1").expect("delete acc-1"));
    let remaining = storage.list_outbox(None).expect("outbox");
    assert_eq!(
        remaining.len(),
        2,
        "only acc-2 payloads survive: {remaining:?}"
    );
    assert!(remaining.iter().all(|r| r.payload_json.contains("acc-2")));
    assert!(storage
        .get_message("9002-1")
        .expect("m2 survives")
        .is_some());
}

#[test]
fn smashed_plain_text_repair_round_trip() {
    let (_dir, storage) = open_seeded();
    // Simulate a pre-fix row: multi-paragraph HTML blob, smashed body_text.
    let mut smashed = base_message("1001-999", "2026-01-06T10:00:00Z");
    smashed.subject = "Smashed".to_string();
    smashed.body = "<p>First para here.</p><p>Second para follows.</p>".to_string();
    smashed.decoded_body = Some("First para here.Second para follows.".to_string());
    storage
        .upsert_parsed_message("acc-1", "mb-inbox", "thread-a", 999, &smashed)
        .expect("upsert smashed");
    storage
        .upsert_body(
            "1001-999",
            None,
            Some("<p>First para here.</p><p>Second para follows.</p>"),
            Some("First para here.Second para follows."),
        )
        .expect("upsert body");

    let rows = storage
        .messages_after_for_plain_text_repair("acc-1", "", 50)
        .expect("find candidates");
    assert!(
        rows.iter().any(|(id, _, _)| id == "1001-999"),
        "smashed row found among {rows:?}"
    );

    // Engine passes html_to_text(processed_html) here (tested in
    // mail-protocol); the storage contract is just the rewrite.
    let repaired = "First para here.\n\nSecond para follows.";
    storage
        .repair_message_plain_text("1001-999", repaired)
        .expect("repair");
    let record = storage.get_message("1001-999").expect("get").expect("row");
    assert!(
        record.body_text.as_deref().unwrap_or("").contains('\n'),
        "body_text repaired: {:?}",
        record.body_text
    );
    // Cursor pagination: rows at/before the cursor are excluded.
    assert!(storage
        .messages_after_for_plain_text_repair("acc-1", "1001-999", 50)
        .expect("after cursor")
        .iter()
        .all(|(id, _, _)| id != "1001-999"));
}

#[test]
fn permanent_delete_only_expunges_mail_already_in_the_bin() {
    let (_dir, storage) = open_seeded();

    let refused = storage
        .expunge_thread("acc-1", "thread-b")
        .expect_err("inbox mail is not deleted forever");
    assert!(
        refused.to_string().to_ascii_lowercase().contains("bin"),
        "refusal names the bin: {refused}"
    );
    assert!(storage.get_message("1001-103").expect("get").is_some());

    let mut trash = Mailbox::new("mb-trash", "acc-1", "Trash", 1001);
    trash.special_use = Some("\\Trash".to_string());
    storage.upsert_mailbox(&trash).expect("trash mailbox");
    let mut gone = base_message("1001-501", "2026-01-10T10:00:00Z");
    gone.subject = "Throw this away".to_string();
    gone.message_id = Some("<gone@example.com>".to_string());
    storage
        .upsert_parsed_message("acc-1", "mb-trash", "thread-gone", 501, &gone)
        .expect("upsert trash message");

    let deleted = storage
        .expunge_thread("acc-1", "thread-gone")
        .expect("expunge binned thread");
    assert_eq!(deleted, 1);
    assert!(storage.get_message("1001-501").expect("get").is_none());

    let queued = storage.list_outbox(Some("queued")).expect("outbox");
    let expunge = queued
        .iter()
        .find(|entry| entry.kind.as_deref() == Some("expunge"))
        .expect("expunge queued");
    let payload: serde_json::Value =
        serde_json::from_str(&expunge.payload_json).expect("payload json");
    assert_eq!(payload["kind"], "expunge");
    assert_eq!(payload["mailbox"], "Trash");
    assert_eq!(payload["uidValidity"], 1001);
    assert_eq!(payload["uids"][0], 501);
    assert_eq!(payload["messageIds"][0], "<gone@example.com>");
}

#[test]
fn permanent_delete_replaces_a_pending_move_into_the_bin() {
    let (_dir, storage) = open_seeded();
    storage
        .move_thread("acc-1", "thread-b", "TRASH")
        .expect("move to bin");
    assert!(
        storage
            .list_outbox(Some("queued"))
            .expect("outbox")
            .iter()
            .any(|entry| entry.kind.as_deref() == Some("move")),
        "the move is queued before permanent delete"
    );

    storage
        .expunge_thread("acc-1", "thread-b")
        .expect("expunge after local move");
    assert!(storage.get_message("1001-103").expect("get").is_none());

    let queued = storage.list_outbox(Some("queued")).expect("outbox");
    assert!(
        queued
            .iter()
            .all(|entry| entry.kind.as_deref() != Some("move")),
        "pending move must not run after delete forever: {queued:?}"
    );
    let expunge = queued
        .iter()
        .find(|entry| entry.kind.as_deref() == Some("expunge"))
        .expect("expunge queued for the origin mailbox");
    let payload: serde_json::Value =
        serde_json::from_str(&expunge.payload_json).expect("payload json");
    assert_eq!(payload["mailbox"], "INBOX");
    assert_eq!(payload["uids"][0], 103);
}

#[test]
fn empty_trash_leaves_everything_outside_the_bin() {
    let (_dir, storage) = open_seeded();
    let mut trash = Mailbox::new("mb-trash", "acc-1", "Trash", 1001);
    trash.special_use = Some("\\Trash".to_string());
    storage.upsert_mailbox(&trash).expect("trash mailbox");
    // An old message of a conversation whose newer mail is in the inbox.
    let mut old = base_message("1001-501", "2020-01-10T10:00:00Z");
    old.message_id = Some("<old@example.com>".to_string());
    storage
        .upsert_parsed_message("acc-1", "mb-trash", "thread-b", 501, &old)
        .expect("binned message");
    // A pending move of another conversation, with the same UID elsewhere.
    let other = base_message("1001-777", "2026-01-11T10:00:00Z");
    let inbox = storage.get_message("1001-103").expect("get").expect("row").mailbox_id;
    storage
        .upsert_parsed_message("acc-1", &inbox, "thread-other", 501, &other)
        .expect("inbox message");
    storage
        .move_thread("acc-1", "thread-other", "ARCHIVE")
        .expect("archive");

    assert_eq!(storage.empty_trash("acc-1").expect("empty"), 1);
    assert!(storage.get_message("1001-501").expect("get").is_none());
    assert!(storage.get_message("1001-103").expect("get").is_some());
    let queued = storage.list_outbox(Some("queued")).expect("outbox");
    let find = |kind: &str| queued.iter().find(|e| e.kind.as_deref() == Some(kind));
    assert!(find("move").is_some(), "the archive move still runs");
    let payload: serde_json::Value =
        serde_json::from_str(&find("expunge").expect("expunge").payload_json).expect("payload");
    assert_eq!(payload["uids"], serde_json::json!([501]));
    assert_eq!(payload["messageIds"], serde_json::json!(["<old@example.com>"]));
    assert_eq!(storage.empty_trash("acc-1").expect("again"), 0);
}

#[test]
fn spam_destination_prefers_mapped_quarantine_over_name_fallback() {
    let (_dir, storage) = open_seeded();
    assert_eq!(storage.system_mailbox_for_label("acc-1", "SPAM"), None);
    let mut quarantine = Mailbox::new("mb-spam", "acc-1", "Quarantine", 1001);
    quarantine.special_use = Some("SPAM".to_string());
    storage.upsert_mailbox(&quarantine).unwrap();
    for label in ["SPAM", "JUNK"] {
        assert_eq!(
            storage.system_mailbox_for_label("acc-1", label).as_deref(),
            Some("Quarantine")
        );
    }
    storage
        .upsert_mailbox(&Mailbox::new("mb-junk", "acc-1", "Junk", 1001))
        .unwrap();
    assert_eq!(
        storage.system_mailbox_for_label("acc-1", "SPAM").as_deref(),
        Some("Quarantine")
    );
    assert_eq!(storage.system_mailbox_for_label("acc-2", "SPAM"), None);
}
