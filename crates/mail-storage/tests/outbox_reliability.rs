//! Outbox reliability storage tests (audit findings E-14/E-15/E-21/E-23/E-30).

use mail_core::{OutgoingMessage, Participant};
use mail_storage::records::AccountRecord;
use mail_storage::Storage;

fn outgoing(subject: &str) -> OutgoingMessage {
    OutgoingMessage {
        to: vec![Participant::from_email("bob@test.emayl")],
        subject: subject.to_string(),
        body_text: "hello".to_string(),
        ..OutgoingMessage::default()
    }
}

fn wrapped(account: &str, subject: &str) -> String {
    serde_json::json!({ "accountId": account, "message": outgoing(subject) }).to_string()
}

fn seeded() -> Storage {
    let storage = Storage::open_in_memory().expect("open");
    for (id, email) in [("acc-1", "alice@test.emayl"), ("acc-2", "carol@test.emayl")] {
        storage
            .upsert_account(&AccountRecord::new(id, email, "imap"))
            .expect("account");
    }
    storage
}

#[test]
fn indexed_count_helpers_and_due_heads_are_account_scoped() {
    let storage = seeded();
    let q1 = storage
        .enqueue(&wrapped("acc-1", "queued-1"), "2026-01-01T00:00:00Z")
        .expect("q1");
    let q2 = storage
        .enqueue(&wrapped("acc-2", "queued-2"), "2026-01-01T00:00:01Z")
        .expect("q2");
    let f1 = storage
        .enqueue(&wrapped("acc-1", "failed-1"), "2026-01-01T00:00:02Z")
        .expect("f1");
    let d1 = storage
        .enqueue(&wrapped("acc-1", "dead-1"), "2026-01-01T00:00:03Z")
        .expect("d1");
    storage
        .mark_failed_with_error(f1, "2026-01-01T00:00:04Z", Some("temporary"))
        .expect("fail");
    storage
        .mark_dead_with_error(d1, "550 bad recipient")
        .expect("dead");

    assert_eq!(storage.count_outbox_in_state("queued").expect("count"), 2);
    assert_eq!(storage.count_outbox_in_state("failed").expect("count"), 1);
    assert_eq!(storage.count_outbox_in_state("dead").expect("count"), 1);
    assert_eq!(storage.count_outbox_queued_and_failed().expect("depth"), 3);
    assert_eq!(
        storage
            .count_outbox_for_account_in_state("acc-1", "dead")
            .expect("dead count"),
        1
    );
    assert_eq!(
        storage
            .count_outbox_for_account_in_state("acc-2", "dead")
            .expect("dead count 2"),
        0
    );
    assert_eq!(
        storage.latest_dead_outbox_error("acc-1").expect("err"),
        Some("550 bad recipient".to_string())
    );
    assert_eq!(
        storage.latest_dead_outbox_error("acc-2").expect("err"),
        None
    );

    // Lightweight due heads are ordered oldest-first and carry account_id.
    // f1 is backed off until 00:01:04, so only the two queued rows are due.
    let heads = storage
        .list_due_outbox_heads("2026-01-01T00:00:03Z")
        .expect("heads");
    assert_eq!(
        heads,
        vec![
            (q1, Some("acc-1".to_string())),
            (q2, Some("acc-2".to_string()))
        ]
    );
    // Dead rows are never due.
    assert!(!heads.iter().any(|(id, _)| *id == d1));
    // Failed rows become due at their backoff time (00:01:04 here: 30*2^1=60s).
    let later = storage
        .list_due_outbox_heads("2026-01-01T00:02:00Z")
        .expect("later heads");
    assert_eq!(later.len(), 3);
    assert!(later.iter().any(|(id, _)| *id == f1));
}

#[test]
fn mark_dead_with_error_is_visible_terminal_and_retryable() {
    let storage = seeded();
    let id = storage
        .enqueue(&wrapped("acc-1", "rejected"), "2026-01-01T00:00:00Z")
        .expect("enqueue");
    storage
        .claim_outbox_entry(id, "2026-01-01T00:00:00Z")
        .expect("claim")
        .expect("row");
    storage
        .mark_dead_with_error(id, "recipient(s) rejected permanently: bad@test.emayl")
        .expect("dead");
    let entry = storage.get_outbox_entry(id).expect("get").expect("row");
    assert_eq!(entry.state, "dead");
    assert_eq!(entry.attempts, 1);
    assert_eq!(entry.next_attempt_at, None);
    assert_eq!(entry.sending_started_at, None);
    assert!(entry
        .error
        .as_deref()
        .unwrap_or("")
        .contains("bad@test.emayl"));
    // Dead entries are not due and can still be explicitly retried/restored.
    assert!(storage
        .dequeue_next_due("2026-01-02T00:00:00Z")
        .expect("due")
        .is_none());
    let retried = storage
        .retry_outbox_entry("acc-1", id, false)
        .expect("retry");
    assert_eq!(retried.state, "queued");
}

#[test]
fn repair_runs_once_behind_a_version_marker() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("mail.db");
    let storage = Storage::open(&path).expect("open");
    storage
        .upsert_account(&AccountRecord::new("acc-1", "alice@test.emayl", "imap"))
        .expect("account");
    // The open-time repair records its completion marker.
    assert_eq!(
        storage
            .get_setting("outbox_columns_repair_v1")
            .expect("setting"),
        Some(serde_json::json!(1))
    );
    let id = storage
        .enqueue(&wrapped("acc-1", "legacy"), "2026-01-01T00:00:00Z")
        .expect("enqueue");
    // Simulate a legacy row after the marker was set: a second repair call
    // is a gated no-op, so account-scoped reads no longer repair on demand.
    {
        let conn = rusqlite::Connection::open(&path).expect("raw open");
        conn.execute(
            "UPDATE outbox SET account_id = NULL, kind = NULL, source_draft_id = NULL, \
                message_id = NULL WHERE id = ?1",
            rusqlite::params![id],
        )
        .expect("corrupt metadata");
    }
    storage.repair_outbox_columns().expect("gated repair");
    let entry = storage.get_outbox_entry(id).expect("get").expect("row");
    assert_eq!(entry.kind, None, "one-time marker skips re-repair");
    // Clearing the marker (fresh migration gate) lets the single
    // IMMEDIATE transaction backfill and park legacy rows again.
    {
        let conn = rusqlite::Connection::open(&path).expect("raw open");
        conn.execute(
            "DELETE FROM settings WHERE key = 'outbox_columns_repair_v1'",
            [],
        )
        .expect("clear marker");
    }
    storage.repair_outbox_columns().expect("repair");
    let entry = storage.get_outbox_entry(id).expect("get").expect("row");
    assert_eq!(entry.kind.as_deref(), Some("send"));
    assert_eq!(entry.account_id.as_deref(), Some("acc-1"));
    assert_eq!(entry.state, "uncertain", "legacy queued send parked");
}

#[test]
fn state_count_query_uses_state_index() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("mail.db");
    let _storage = Storage::open(&path).expect("open");
    let conn = rusqlite::Connection::open(&path).expect("raw open");
    let mut stmt = conn
        .prepare("EXPLAIN QUERY PLAN SELECT COUNT(*) FROM outbox WHERE state = 'queued'")
        .expect("prepare");
    let details: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(3))
        .expect("plan")
        .collect::<Result<Vec<_>, _>>()
        .expect("rows");
    assert!(
        details.iter().any(|d| d.contains("idx_outbox_state")),
        "count query must use idx_outbox_state: {details:?}"
    );
}

// ---- Undo-send window (held sends) -------------------------------------

fn held_meta(account: &str, until: &str) -> mail_storage::EnqueueMeta {
    let snapshot = mail_core::CreateDraftData {
        to: "bob@test.emayl".into(),
        subject: "held".into(),
        message: "<p>hello</p>".into(),
        attachments: Some(vec![mail_core::DraftAttachment {
            name: "a.txt".into(),
            r#type: "text/plain".into(),
            size: 2,
            last_modified: 0,
            base64: "aGk=".into(),
        }]),
        from_email: Some("alice@test.emayl".into()),
        cc: None,
        bcc: None,
        id: None,
        thread_id: None,
        in_reply_to: None,
        references: None,
        reply_to_message_id: None,
        is_forward: None,
        is_emayl_suggestion: None,
    };
    mail_storage::EnqueueMeta {
        account_id: Some(account.into()),
        kind: Some("send".into()),
        draft_snapshot_json: Some(serde_json::to_string(&snapshot).unwrap()),
        hold_until: Some(until.into()),
        ..Default::default()
    }
}

#[test]
fn held_send_is_listed_but_never_dispatched_until_released() {
    let storage = seeded();
    let id = storage
        .enqueue_with_meta(
            &wrapped("acc-1", "held"),
            "2026-01-01T00:00:00Z",
            &held_meta("acc-1", "2026-01-01T00:00:05Z"),
        )
        .expect("enqueue held");
    let listed = storage.list_outbox_for_account("acc-1").expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].state, "held");
    // The worker never sees it, even after its window.
    assert!(storage.dequeue_next_due("2026-01-01T01:00:00Z").unwrap().is_none());
    assert!(storage.list_due_outbox_heads("2026-01-01T01:00:00Z").unwrap().is_empty());
    // Not released before the window ends.
    assert_eq!(storage.release_due_held("2026-01-01T00:00:04Z").unwrap(), 0);
    assert_eq!(storage.release_due_held("2026-01-01T00:00:05Z").unwrap(), 1);
    assert_eq!(storage.release_due_held("2026-01-01T00:00:06Z").unwrap(), 0);
    let due = storage.dequeue_next_due("2026-01-01T00:00:05Z").unwrap().expect("due");
    assert_eq!(due.id, id);
    assert_eq!(due.state, "queued");
}

#[test]
fn held_send_blocks_a_second_send_from_the_same_draft() {
    let storage = seeded();
    let mut meta = held_meta("acc-1", "2026-01-01T00:00:05Z");
    meta.source_draft_id = Some("draft-1".into());
    storage
        .enqueue_with_meta(&wrapped("acc-1", "held"), "2026-01-01T00:00:00Z", &meta)
        .expect("first");
    assert!(storage
        .enqueue_with_meta(&wrapped("acc-1", "held"), "2026-01-01T00:00:01Z", &meta)
        .is_err());
    assert!(storage.find_live_entry_for_draft("acc-1", "draft-1").unwrap().is_some());
}

#[test]
fn undo_restores_the_full_draft_once_and_only_inside_the_window() {
    let storage = seeded();
    let id = storage
        .enqueue_with_meta(
            &wrapped("acc-1", "held"),
            "2026-01-01T00:00:00Z",
            &held_meta("acc-1", "2026-01-01T00:00:05Z"),
        )
        .expect("enqueue");
    // Wrong account cannot undo it.
    assert!(storage.undo_held_send("acc-2", id).is_err());
    let draft_id = storage.undo_held_send("acc-1", id).expect("undo");
    let draft = storage.get_draft("acc-1", &draft_id).unwrap().expect("draft");
    assert_eq!(draft.payload.subject, "held");
    assert_eq!(draft.payload.from_email.as_deref(), Some("alice@test.emayl"));
    assert_eq!(draft.payload.attachments.as_ref().map(Vec::len), Some(1));
    // Consumed: nothing left to dispatch. A repeat undo (lost response) is
    // idempotent: the same draft id, no second draft.
    assert_eq!(storage.undo_held_send("acc-1", id).expect("repeat"), draft_id);
    assert_eq!(storage.list_drafts("acc-1").unwrap().len(), 1);
    assert!(storage.undo_held_send("acc-2", id).is_err());
    storage.release_due_held("2027-01-01T00:00:00Z").unwrap();
    assert!(storage.dequeue_next_due("2027-01-01T00:00:00Z").unwrap().is_none());

    // Once the worker owns it (released + claimed) undo is "too late".
    let id2 = storage
        .enqueue_with_meta(
            &wrapped("acc-1", "held2"),
            "2026-01-01T00:00:00Z",
            &held_meta("acc-1", "2026-01-01T00:00:05Z"),
        )
        .expect("enqueue 2");
    storage.release_due_held("2026-01-01T00:00:06Z").unwrap();
    storage.claim_outbox_entry(id2, "2026-01-01T00:00:06Z").unwrap().expect("claim");
    assert!(storage.undo_held_send("acc-1", id2).is_err());
}

#[test]
fn held_send_survives_restart_as_not_sent_and_is_never_auto_sent() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("emayl.db");
    let id = {
        let storage = Storage::open(&path).expect("open");
        storage
            .upsert_account(&AccountRecord::new("acc-1", "alice@test.emayl", "imap"))
            .unwrap();
        storage
            .enqueue_with_meta(
                &wrapped("acc-1", "held"),
                "2026-01-01T00:00:00Z",
                &held_meta("acc-1", "2026-01-01T00:00:05Z"),
            )
            .expect("enqueue")
    };
    // "Relaunch": reopening the database parks the interrupted window.
    let storage = Storage::open(&path).expect("reopen");
    let entry = storage.get_outbox_entry(id).unwrap().expect("kept");
    assert_eq!(entry.state, "dead");
    assert_eq!(entry.error.as_deref(), Some("closed_before_send"));
    // Not silently dropped (still listed) and not auto-sent.
    assert_eq!(storage.list_outbox_for_account("acc-1").unwrap().len(), 1);
    assert_eq!(storage.release_due_held("2030-01-01T00:00:00Z").unwrap(), 0);
    assert!(storage.dequeue_next_due("2030-01-01T00:00:00Z").unwrap().is_none());
    // Reopening again does not change or duplicate anything.
    drop(storage);
    let storage = Storage::open(&path).expect("reopen 2");
    assert_eq!(storage.list_outbox_for_account("acc-1").unwrap().len(), 1);
    // Send now = explicit retry: queued exactly once.
    storage.retry_outbox_entry("acc-1", id, false).expect("send now");
    assert_eq!(storage.list_due_outbox_heads("2030-01-01T00:00:00Z").unwrap().len(), 1);
    // Edit = restore draft works on a different entry; verify here too.
    let id2 = storage
        .enqueue_with_meta(
            &wrapped("acc-1", "held-b"),
            "2026-01-01T00:00:00Z",
            &held_meta("acc-1", "2026-01-01T00:00:05Z"),
        )
        .unwrap();
    drop(storage);
    let storage = Storage::open(&path).expect("reopen 3");
    let draft_id = storage.restore_outbox_draft("acc-1", id2).expect("edit");
    assert!(storage.get_draft("acc-1", &draft_id).unwrap().is_some());
}

fn draft_payload(id: &str) -> mail_core::CreateDraftData {
    mail_core::CreateDraftData {
        to: "bob@test.emayl".into(),
        subject: "held".into(),
        message: "<p>hello</p>".into(),
        id: Some(id.into()),
        cc: None,
        bcc: None,
        attachments: None,
        thread_id: None,
        from_email: None,
        in_reply_to: None,
        references: None,
        reply_to_message_id: None,
        is_forward: None,
        is_emayl_suggestion: None,
    }
}

fn seed_draft(storage: &Storage, account: &str, id: &str) {
    storage
        .upsert_draft(&mail_storage::records::DraftRecord {
            id: id.into(),
            account_id: account.into(),
            thread_id: None,
            payload: draft_payload(id),
            updated_at: String::new(),
            server_message_id: None,
        })
        .expect("draft");
}

#[test]
fn enqueue_consumes_source_draft_in_the_same_transaction() {
    let storage = seeded();
    let mut meta = held_meta("acc-1", "2026-01-01T00:00:05Z");
    meta.source_draft_id = Some("draft-1".into());
    meta.consume_drafts = vec!["draft-1".into()];
    // The stored draft equals the enqueue snapshot (nothing edited since).
    let mut v: serde_json::Value = serde_json::from_str(meta.draft_snapshot_json.as_deref().unwrap()).unwrap();
    v["id"] = "draft-1".into();
    meta.draft_snapshot_json = Some(v.to_string());
    let snapshot_payload: mail_core::CreateDraftData = serde_json::from_value(v).unwrap();
    let seed_snapshot = |storage: &Storage| {
        storage
            .upsert_draft(&mail_storage::records::DraftRecord {
                id: "draft-1".into(),
                account_id: "acc-1".into(),
                thread_id: None,
                payload: snapshot_payload.clone(),
                updated_at: String::new(),
                server_message_id: None,
            })
            .expect("draft");
    };
    seed_snapshot(&storage);
    storage
        .enqueue_with_meta(&wrapped("acc-1", "held"), "2026-01-01T00:00:00Z", &meta)
        .expect("enqueue");
    assert!(storage.get_draft("acc-1", "draft-1").unwrap().is_none());
    // A refused enqueue (live entry exists) must leave the draft untouched.
    seed_snapshot(&storage);
    assert!(storage
        .enqueue_with_meta(&wrapped("acc-1", "held"), "2026-01-01T00:00:01Z", &meta)
        .is_err());
    assert!(storage.get_draft("acc-1", "draft-1").unwrap().is_some());
}

#[test]
fn parked_send_with_surviving_draft_cannot_be_sent_now() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("emayl.db");
    let id = {
        let storage = Storage::open(&path).expect("open");
        storage
            .upsert_account(&AccountRecord::new("acc-1", "alice@test.emayl", "imap"))
            .unwrap();
        seed_draft(&storage, "acc-1", "draft-1");
        let mut meta = held_meta("acc-1", "2026-01-01T00:00:05Z");
        meta.source_draft_id = Some("draft-1".into());
        storage
            .enqueue_with_meta(&wrapped("acc-1", "held"), "2026-01-01T00:00:00Z", &meta)
            .expect("enqueue")
    };
    let storage = Storage::open(&path).expect("reopen");
    assert_eq!(storage.get_outbox_entry(id).unwrap().unwrap().state, "dead");
    // The draft still exists: Send now would create a second copy.
    assert!(storage.retry_outbox_entry("acc-1", id, false).is_err());
    assert_eq!(storage.get_outbox_entry(id).unwrap().unwrap().state, "dead");
    // Edit reuses the surviving draft, never duplicating it.
    assert_eq!(storage.restore_outbox_draft("acc-1", id).unwrap(), "draft-1");
    // Without the draft, Send now works.
    let mut meta = held_meta("acc-1", "2026-01-01T00:00:05Z");
    meta.source_draft_id = Some("draft-2".into());
    let id2 = storage
        .enqueue_with_meta(&wrapped("acc-1", "held2"), "2026-01-01T00:00:00Z", &meta)
        .unwrap();
    drop(storage);
    let storage = Storage::open(&path).expect("reopen 2");
    storage.retry_outbox_entry("acc-1", id2, false).expect("send now");
}

#[test]
fn hold_deadline_and_release_clock_compare_in_utc() {
    let storage = seeded();
    // Offset timestamps normalize to canonical UTC on write.
    let id = storage
        .enqueue_with_meta(
            &wrapped("acc-1", "held"),
            "2026-01-01T00:00:00Z",
            &held_meta("acc-1", "2026-01-01T02:00:05+02:00"),
        )
        .expect("enqueue");
    assert_eq!(
        storage.get_outbox_entry(id).unwrap().unwrap().next_attempt_at.as_deref(),
        Some("2026-01-01T00:00:05Z")
    );
    // An offset release clock is normalized too (00:00:04Z is too early).
    assert_eq!(storage.release_due_held("2026-01-01T01:00:04+01:00").unwrap(), 0);
    assert_eq!(storage.release_due_held("2026-01-01T01:00:05+01:00").unwrap(), 1);
    // Garbage deadlines are refused instead of stored.
    assert!(storage
        .enqueue_with_meta(
            &wrapped("acc-1", "bad"),
            "2026-01-01T00:00:00Z",
            &held_meta("acc-1", "soon"),
        )
        .is_err());
}

fn scheduled_meta(account: &str, at: &str) -> mail_storage::EnqueueMeta {
    mail_storage::EnqueueMeta {
        scheduled: true,
        ..held_meta(account, at)
    }
}

#[test]
fn scheduled_send_is_never_released_early_and_is_released_exactly_on_time() {
    let storage = seeded();
    let id = storage
        .enqueue_with_meta(
            &wrapped("acc-1", "later"),
            "2026-01-01T00:00:00Z",
            &scheduled_meta("acc-1", "2026-01-02T09:00:00Z"),
        )
        .expect("schedule");
    let entry = storage.get_outbox_entry(id).unwrap().unwrap();
    assert_eq!(entry.state, "held");
    assert_eq!(entry.error.as_deref(), Some("scheduled"));
    assert_eq!(entry.next_attempt_at.as_deref(), Some("2026-01-02T09:00:00Z"));
    // One second early: still waiting, and the worker cannot see it.
    assert_eq!(storage.release_due_held("2026-01-02T08:59:59Z").unwrap(), 0);
    assert!(storage.dequeue_next_due("2026-01-02T08:59:59Z").unwrap().is_none());
    // An offset timestamp for the same instant is not early either.
    assert_eq!(storage.release_due_held("2026-01-02T01:59:59-07:00").unwrap(), 0);
    assert_eq!(storage.release_due_held("2026-01-02T02:00:00-07:00").unwrap(), 1);
    let due = storage.dequeue_next_due("2026-01-02T09:00:00Z").unwrap().expect("due");
    assert_eq!((due.id, due.state.as_str()), (id, "queued"));
    // The marker is cleared once released, so a later failure shows its own error.
    assert_eq!(due.error, None);
    // On time: not late.
    assert_eq!(storage.take_scheduled_late().unwrap(), 0);
}

#[test]
fn scheduled_send_survives_restart_while_undo_holds_are_parked() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("emayl.db");
    let (scheduled, undo) = {
        let storage = Storage::open(&path).expect("open");
        storage
            .upsert_account(&AccountRecord::new("acc-1", "alice@test.emayl", "imap"))
            .unwrap();
        let scheduled = storage
            .enqueue_with_meta(
                &wrapped("acc-1", "scheduled"),
                "2026-01-01T00:00:00Z",
                &scheduled_meta("acc-1", "2026-01-02T09:00:00Z"),
            )
            .unwrap();
        let undo = storage
            .enqueue_with_meta(
                &wrapped("acc-1", "undo"),
                "2026-01-01T00:00:00Z",
                &held_meta("acc-1", "2026-01-01T00:00:05Z"),
            )
            .unwrap();
        (scheduled, undo)
    };
    let storage = Storage::open(&path).expect("reopen");
    let kept = storage.get_outbox_entry(scheduled).unwrap().unwrap();
    assert_eq!(kept.state, "held");
    assert_eq!(kept.next_attempt_at.as_deref(), Some("2026-01-02T09:00:00Z"));
    assert_eq!(storage.get_outbox_entry(undo).unwrap().unwrap().state, "dead");
    // Reopening again is stable.
    drop(storage);
    let storage = Storage::open(&path).expect("reopen 2");
    assert_eq!(storage.get_outbox_entry(scheduled).unwrap().unwrap().state, "held");
}

#[test]
fn scheduled_send_missed_while_closed_goes_out_at_next_launch_and_is_reported_once() {
    let dir = tempfile::tempdir().expect("tmp");
    let path = dir.path().join("emayl.db");
    let id = {
        let storage = Storage::open(&path).expect("open");
        storage
            .upsert_account(&AccountRecord::new("acc-1", "alice@test.emayl", "imap"))
            .unwrap();
        storage
            .enqueue_with_meta(
                &wrapped("acc-1", "missed"),
                "2026-01-01T00:00:00Z",
                &scheduled_meta("acc-1", "2026-01-02T09:00:00Z"),
            )
            .unwrap()
    };
    // Relaunched two days later.
    let storage = Storage::open(&path).expect("reopen");
    assert_eq!(storage.release_due_held("2026-01-04T09:00:00Z").unwrap(), 1);
    assert_eq!(storage.dequeue_next_due("2026-01-04T09:00:00Z").unwrap().unwrap().id, id);
    assert_eq!(storage.take_scheduled_late().unwrap(), 1);
    assert_eq!(storage.take_scheduled_late().unwrap(), 0);
    // A few seconds past the time (worker tick) is not "late".
    let id2 = storage
        .enqueue_with_meta(
            &wrapped("acc-1", "tick"),
            "2026-01-05T00:00:00Z",
            &scheduled_meta("acc-1", "2026-01-06T09:00:00Z"),
        )
        .unwrap();
    assert_eq!(storage.release_due_held("2026-01-06T09:00:02Z").unwrap(), 1);
    assert!(id2 > id);
    assert_eq!(storage.take_scheduled_late().unwrap(), 0);
}

#[test]
fn scheduled_send_can_be_cancelled_to_a_draft_or_sent_now() {
    let storage = seeded();
    let a = storage
        .enqueue_with_meta(
            &wrapped("acc-1", "a"),
            "2026-01-01T00:00:00Z",
            &scheduled_meta("acc-1", "2026-01-02T09:00:00Z"),
        )
        .unwrap();
    let b = storage
        .enqueue_with_meta(
            &wrapped("acc-1", "b"),
            "2026-01-01T00:00:00Z",
            &scheduled_meta("acc-1", "2026-01-02T09:00:00Z"),
        )
        .unwrap();
    // Cancel/edit: back to an editable draft, never sent.
    let draft = storage.undo_held_send("acc-1", a).unwrap();
    assert!(storage.get_draft("acc-1", &draft).unwrap().is_some());
    assert_eq!(storage.release_due_held("2030-01-01T00:00:00Z").unwrap(), 1);
    assert_eq!(storage.dequeue_next_due("2030-01-01T00:00:00Z").unwrap().unwrap().id, b);
    // Send now releases a different scheduled row immediately.
    let c = storage
        .enqueue_with_meta(
            &wrapped("acc-1", "c"),
            "2026-01-01T00:00:00Z",
            &scheduled_meta("acc-1", "2026-06-02T09:00:00Z"),
        )
        .unwrap();
    storage.release_held_entry("acc-1", c).unwrap();
    let entry = storage.get_outbox_entry(c).unwrap().unwrap();
    assert_eq!((entry.state.as_str(), entry.error), ("queued", None));
}

#[test]
fn scheduled_sends_do_not_count_as_pending_outbox_work() {
    use mail_storage::EnqueueMeta;
    let storage = seeded();
    let scheduled = EnqueueMeta {
        account_id: Some("acc-1".into()),
        hold_until: Some("2099-01-01T00:00:00Z".into()),
        scheduled: true,
        ..EnqueueMeta::default()
    };
    storage
        .enqueue_with_meta(&wrapped("acc-1", "later"), "2026-01-01T00:00:00Z", &scheduled)
        .expect("scheduled");
    assert_eq!(storage.count_outbox_queued_and_failed().expect("depth"), 0);
    // A short undo-window hold and a queued send still count.
    let undo = EnqueueMeta {
        account_id: Some("acc-1".into()),
        hold_until: Some("2099-01-01T00:00:05Z".into()),
        ..EnqueueMeta::default()
    };
    storage
        .enqueue_with_meta(&wrapped("acc-1", "undo"), "2026-01-01T00:00:01Z", &undo)
        .expect("undo hold");
    storage
        .enqueue(&wrapped("acc-1", "now"), "2026-01-01T00:00:02Z")
        .expect("queued");
    assert_eq!(storage.count_outbox_queued_and_failed().expect("depth"), 2);
}
