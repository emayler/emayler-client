//! Cross-account regression tests for account-scoped empty-thread cleanup
//! (E-22).

use mail_core::{Mailbox, ParsedMessage, ThreadListSummary};
use mail_storage::{AccountRecord, MessageRecord, Storage};

fn add_account(storage: &Storage, account_id: &str, mailbox_id: &str, mailbox_name: &str) {
    let account = AccountRecord::new(account_id, format!("{account_id}@example.com"), "imap");
    storage.upsert_account(&account).expect("upsert account");
    let mailbox = Mailbox::new(mailbox_id, account_id, mailbox_name, 1000);
    storage.upsert_mailbox(&mailbox).expect("upsert mailbox");
}

fn add_message(
    storage: &Storage,
    id: &str,
    account_id: &str,
    mailbox_id: &str,
    uid: u64,
    thread_id: &str,
) {
    let record = MessageRecord {
        id: id.to_string(),
        account_id: account_id.to_string(),
        mailbox_id: mailbox_id.to_string(),
        uid,
        thread_id: thread_id.to_string(),
        received_at: "2026-01-01T00:00:00Z".to_string(),
        moved_to: Some("TRASH".to_string()),
        ..MessageRecord::default()
    };
    storage.upsert_message(&record).expect("upsert message");
}

fn store_summary(storage: &Storage, account_id: &str, thread_id: &str) {
    let summary = ThreadListSummary {
        latest: ParsedMessage {
            id: format!("latest-{account_id}-{thread_id}"),
            ..ParsedMessage::default()
        },
        labels: Vec::new(),
        has_unread: false,
        total_replies: 1,
        has_draft: false,
        is_group_thread: false,
    };
    storage
        .upsert_thread_summary(account_id, thread_id, &summary)
        .expect("store thread summary");
}

fn has_summary(storage: &Storage, account_id: &str, thread_id: &str) -> bool {
    storage
        .get_stored_summary_json(account_id, thread_id)
        .expect("read thread summary")
        .is_some()
}

/// Three accounts share the content-derived thread id "shared": accounts A
/// and B have live messages plus summary rows, and account C only has a
/// summary row. Deleting A's message must drop only A's summary; deleting
/// B's message must drop only B's summary and leave C's alone.
fn seed_shared_thread(storage: &Storage) {
    add_account(storage, "acc-a", "mb-a", "INBOX");
    add_account(storage, "acc-b", "mb-b", "INBOX");
    storage
        .upsert_account(&AccountRecord::new("acc-c", "acc-c@example.com", "imap"))
        .expect("account c");
    add_message(storage, "m-a", "acc-a", "mb-a", 1, "shared");
    add_message(storage, "m-b", "acc-b", "mb-b", 1, "shared");
    store_summary(storage, "acc-a", "shared");
    store_summary(storage, "acc-b", "shared");
    store_summary(storage, "acc-c", "shared");
}

fn assert_after_deleting_a(storage: &Storage) {
    assert!(
        !has_summary(storage, "acc-a", "shared"),
        "account A's empty thread summary must be removed"
    );
    assert!(
        has_summary(storage, "acc-b", "shared"),
        "account B's live thread summary must be preserved"
    );
    assert!(
        has_summary(storage, "acc-c", "shared"),
        "account C's summary must not be touched by account A's cleanup"
    );
    assert!(
        storage.get_thread("acc-b", "shared").is_ok(),
        "account B's messages must be preserved"
    );
}

fn assert_after_deleting_b(storage: &Storage) {
    assert!(
        !has_summary(storage, "acc-b", "shared"),
        "account B's empty thread summary must be removed"
    );
    assert!(
        has_summary(storage, "acc-c", "shared"),
        "account C's summary must survive B's cleanup"
    );
}

#[test]
fn delete_messages_in_mailbox_cleanup_is_account_scoped() {
    let storage = Storage::open_in_memory().expect("open");
    seed_shared_thread(&storage);
    assert_eq!(
        storage
            .delete_messages_in_mailbox("mb-a")
            .expect("delete mailbox a"),
        1
    );
    assert_after_deleting_a(&storage);
    assert_eq!(
        storage
            .delete_messages_in_mailbox("mb-b")
            .expect("delete mailbox b"),
        1
    );
    assert_after_deleting_b(&storage);
}

#[test]
fn delete_messages_at_cleanup_is_account_scoped() {
    let storage = Storage::open_in_memory().expect("open");
    seed_shared_thread(&storage);
    assert_eq!(
        storage
            .delete_messages_at("mb-a", &[1])
            .expect("delete uid from mailbox a"),
        1
    );
    assert_after_deleting_a(&storage);
    assert_eq!(
        storage
            .delete_messages_at("mb-b", &[1])
            .expect("delete uid from mailbox b"),
        1
    );
    assert_after_deleting_b(&storage);
}

#[test]
fn delete_messages_cleanup_is_account_scoped() {
    let storage = Storage::open_in_memory().expect("open");
    seed_shared_thread(&storage);
    assert_eq!(
        storage
            .delete_messages(&["m-a".to_string()])
            .expect("delete message a"),
        1
    );
    assert_after_deleting_a(&storage);
    assert_eq!(
        storage
            .delete_messages(&["m-b".to_string()])
            .expect("delete message b"),
        1
    );
    assert_after_deleting_b(&storage);
}

#[test]
fn expunge_thread_cleanup_is_account_scoped() {
    let storage = Storage::open_in_memory().expect("open");
    seed_shared_thread(&storage);
    assert_eq!(
        storage
            .expunge_thread("acc-a", "shared")
            .expect("expunge thread from account a"),
        1
    );
    assert_after_deleting_a(&storage);
    assert_eq!(
        storage
            .expunge_thread("acc-b", "shared")
            .expect("expunge thread from account b"),
        1
    );
    assert_after_deleting_b(&storage);
}
