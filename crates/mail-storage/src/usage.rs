//! Per-account storage accounting, the safe "clear cache" action, and the
//! new-mail notification candidate query.
//!
//! "Cache" means only the cached raw MIME copy of a synced message, which
//! is write-only (never read back for display, download or forwarding).
//! Attachment payloads stored in a message's envelope are NOT cache: the
//! forward and download paths read them, and the server copy may be gone,
//! so clearing them could lose the only copy. Drafts, the outbox,
//! local-only or locally moved messages, settings, bodies, attachments and
//! the search index are never touched.

use rusqlite::params;
use serde::Serialize;

use crate::error::StorageResult;
use crate::Storage;

/// Rows rewritten per lock acquisition while clearing, so sync and the UI
/// are never blocked behind one long transaction.
const CLEAR_CHUNK: usize = 100;

/// Real bytes stored for one account (SQLite payload bytes, not page
/// overhead; the database file is shared by every account).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StorageUsage {
    pub messages: i64,
    /// Message envelopes, bodies and rendered HTML (without attachments).
    pub mail_bytes: i64,
    /// Attachment payloads plus cached raw copies of messages.
    pub cache_bytes: i64,
    /// This account's share of the search index (estimate).
    pub index_bytes: i64,
    /// Drafts and unsent outgoing mail (never cleared).
    pub local_bytes: i64,
    pub total_bytes: i64,
    /// Part of `cache_bytes` that "clear cache" would remove (cached raw
    /// message copies only; attachments are kept).
    pub clearable_bytes: i64,
}

/// A fresh, unread, notifiable message for a notification preview.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMailCandidate {
    pub thread_id: String,
    pub sender_name: Option<String>,
    pub sender_email: Option<String>,
    pub subject: Option<String>,
}

/// SQL predicate (alias `m`) for rows whose cached data can be fetched
/// from the server again.
const REFETCHABLE: &str =
    "m.uid > 0 AND m.draft = 0 AND m.moved_to IS NULL";

impl Storage {
    /// Accurate per-account storage usage.
    pub fn storage_usage(&self, account_id: &str) -> StorageResult<StorageUsage> {
        let conn = self.lock()?;
        let (messages, message_bytes): (i64, i64) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(\
               LENGTH(CAST(COALESCE(parsed_json,'') AS BLOB)) \
             + LENGTH(CAST(COALESCE(subject,'') AS BLOB)) \
             + LENGTH(CAST(COALESCE(body_text,'') AS BLOB))), 0) \
             FROM messages WHERE account_id = ?1",
            params![account_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let (text_bytes, raw_bytes): (i64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(\
               LENGTH(CAST(COALESCE(b.processed_html,'') AS BLOB)) \
             + LENGTH(CAST(COALESCE(b.body_text,'') AS BLOB))), 0), \
             COALESCE(SUM(LENGTH(COALESCE(b.raw_mime, X''))), 0) \
             FROM message_blobs b JOIN messages m ON m.id = b.message_id \
             WHERE m.account_id = ?1",
            params![account_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let attachment_bytes = attachment_bytes(&conn, account_id, "1 = 1")?;
        let clearable_raw: i64 = conn.query_row(
            &format!(
                "SELECT COALESCE(SUM(LENGTH(COALESCE(b.raw_mime, X''))), 0) \
                 FROM message_blobs b JOIN messages m ON m.id = b.message_id \
                 WHERE m.account_id = ?1 AND {REFETCHABLE}"
            ),
            params![account_id],
            |row| row.get(0),
        )?;
        let total_messages: i64 =
            conn.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))?;
        let fts_total: i64 = conn
            .query_row(
                "SELECT COALESCE(SUM(LENGTH(block)), 0) FROM message_fts_data",
                [],
                |row| row.get(0),
            )
            .unwrap_or(0);
        let index_bytes = if total_messages > 0 {
            (fts_total as i128 * messages as i128 / total_messages as i128) as i64
        } else {
            0
        };
        let drafts: i64 = conn.query_row(
            "SELECT COALESCE(SUM(LENGTH(CAST(payload_json AS BLOB))), 0) \
             FROM drafts WHERE account_id = ?1",
            params![account_id],
            |row| row.get(0),
        )?;
        let outbox: i64 = conn.query_row(
            "SELECT COALESCE(SUM(LENGTH(CAST(payload_json AS BLOB))), 0) FROM outbox \
             WHERE account_id = ?1 OR json_extract(payload_json, '$.accountId') = ?1 \
             OR json_extract(payload_json, '$.account_id') = ?1",
            params![account_id],
            |row| row.get(0),
        )?;
        let mail_bytes = (message_bytes - attachment_bytes).max(0) + text_bytes;
        let cache_bytes = attachment_bytes + raw_bytes;
        let local_bytes = drafts + outbox;
        Ok(StorageUsage {
            messages,
            mail_bytes,
            cache_bytes,
            index_bytes,
            local_bytes,
            total_bytes: mail_bytes + cache_bytes + index_bytes + local_bytes,
            clearable_bytes: clearable_raw,
        })
    }

    /// Removes the cached raw MIME copies of synced, non-draft, non-moved
    /// messages for one account and returns the bytes released. Attachment
    /// payloads are never touched.
    pub fn clear_account_cache(&self, account_id: &str) -> StorageResult<i64> {
        let before = self.storage_usage(account_id)?.clearable_bytes;
        // Raw MIME copies are write-only caches.
        loop {
            let conn = self.lock()?;
            let changed = conn.execute(
                &format!(
                    "UPDATE message_blobs SET raw_mime = NULL WHERE message_id IN (\
                       SELECT m.id FROM messages m JOIN message_blobs b ON b.message_id = m.id \
                       WHERE m.account_id = ?1 AND b.raw_mime IS NOT NULL AND {REFETCHABLE} \
                       LIMIT {CLEAR_CHUNK})"
                ),
                params![account_id],
            )?;
            if changed == 0 {
                break;
            }
        }
        let after = self.storage_usage(account_id)?.clearable_bytes;
        Ok((before - after).max(0))
    }

    /// For a batch of freshly arrived threads, returns the newest unread
    /// message per thread that is still worth a notification: not a draft,
    /// not already read (e.g. on another device), and not in Trash or Spam.
    pub fn new_mail_candidates(
        &self,
        account_id: &str,
        thread_ids: &[String],
    ) -> StorageResult<Vec<NewMailCandidate>> {
        if thread_ids.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT m.thread_id, m.sender_name, m.sender_email, m.subject \
             FROM messages m LEFT JOIN mailboxes mb ON mb.id = m.mailbox_id \
             WHERE m.account_id = ?1 \
               AND m.thread_id IN (SELECT value FROM json_each(?2)) \
               AND m.unread = 1 AND m.draft = 0 \
               AND UPPER(COALESCE(m.moved_to, '')) NOT IN ('TRASH', 'SPAM', 'BIN', 'JUNK') \
               AND NOT (m.moved_to IS NULL AND UPPER(COALESCE(mb.special_use, '')) \
                    IN ('TRASH', 'SPAM', 'BIN', 'JUNK', '\\TRASH', '\\JUNK', '\\SPAM')) \
             ORDER BY m.received_at DESC, m.uid DESC",
        )?;
        let rows = stmt
            .query_map(params![account_id, serde_json::to_string(thread_ids)?], |row| {
                Ok(NewMailCandidate {
                    thread_id: row.get(0)?,
                    sender_name: row.get(1)?,
                    sender_email: row.get(2)?,
                    subject: row.get(3)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let mut seen = std::collections::HashSet::new();
        Ok(rows
            .into_iter()
            .filter(|row| seen.insert(row.thread_id.clone()))
            .collect())
    }
}

fn attachment_bytes(
    conn: &rusqlite::Connection,
    account_id: &str,
    extra: &str,
) -> StorageResult<i64> {
    Ok(conn.query_row(
        &format!(
            "SELECT COALESCE(SUM(LENGTH(CAST(json_extract(a.value, '$.body') AS BLOB))), 0) \
             FROM messages m, json_each(m.parsed_json, '$.attachments') a \
             WHERE m.account_id = ?1 AND m.parsed_json IS NOT NULL \
             AND json_valid(m.parsed_json) \
             AND json_type(m.parsed_json, '$.attachments') = 'array' AND {extra}"
        ),
        params![account_id],
        |row| row.get(0),
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::{AccountRecord, IngestMessage, MessageRecord};
    use mail_core::{Attachment, Mailbox, ParsedMessage, Participant};

    fn setup() -> Storage {
        let storage = Storage::open_in_memory().expect("open");
        for acc in ["acc", "other"] {
            storage
                .upsert_account(&AccountRecord::new(acc, &format!("{acc}@example.com"), "imap"))
                .expect("account");
            for (id, name, special) in [("in", "INBOX", "INBOX"), ("trash", "Trash", "TRASH"), ("spam", "Spam", "SPAM")] {
                let mut mailbox = Mailbox::new(&format!("{acc}-{id}"), acc, name, 1);
                mailbox.special_use = Some(special.to_string());
                storage.upsert_mailbox(&mailbox).expect("mailbox");
            }
        }
        storage
    }

    fn ingest(
        storage: &Storage,
        account: &str,
        mailbox: &str,
        id: &str,
        uid: u64,
        unread: bool,
        attachment: Option<&str>,
    ) {
        let parsed = ParsedMessage {
            id: id.to_string(),
            title: "Ann".to_string(),
            subject: format!("Subject {id}"),
            sender: Participant::new("Ann", "ann@example.com"),
            received_on: format!("2026-01-02T10:00:{uid:02}Z"),
            unread,
            body: "hello".to_string(),
            attachments: attachment.map(|body| {
                vec![Attachment {
                    filename: "a.bin".to_string(),
                    mime_type: "application/octet-stream".to_string(),
                    size: body.len() as u64,
                    attachment_id: "att".to_string(),
                    body: body.to_string(),
                    headers: vec![]
                }]
            }),
            ..ParsedMessage::default()
        };
        let record = MessageRecord::from_parsed(
            account,
            &format!("{account}-{mailbox}"),
            format!("t-{id}"),
            uid,
            &parsed,
        )
        .expect("record");
        storage
            .ingest_batch(&[IngestMessage {
                record,
                raw_mime: Some(
                    (0..4000u32)
                        .scan(12345u32, |x, _| {
                            *x = x.wrapping_mul(1664525).wrapping_add(1013904223);
                            Some((*x >> 24) as u8)
                        })
                        .collect(),
                ),
                processed_html: Some("<p>hello</p>".to_string()),
                body_text: Some("hello".to_string()),
                queue_new_mail: false,
            }])
            .expect("ingest");
    }

    #[test]
    fn usage_counts_real_bytes_per_account() {
        let storage = setup();
        let payload = "A".repeat(10_000);
        ingest(&storage, "acc", "in", "m1", 1, false, Some(&payload));
        ingest(&storage, "other", "in", "m2", 1, false, None);
        let usage = storage.storage_usage("acc").expect("usage");
        assert_eq!(usage.messages, 1);
        assert!(usage.cache_bytes >= 10_000 + 3000, "{usage:?}");
        assert!(usage.mail_bytes > 0 && usage.mail_bytes < 5_000, "{usage:?}");
        assert!(usage.total_bytes >= usage.cache_bytes + usage.mail_bytes);
        assert!(
            (3_000..10_000).contains(&usage.clearable_bytes),
            "only raw copies are clearable: {usage:?}"
        );
        let other = storage.storage_usage("other").expect("other usage");
        assert_eq!(other.messages, 1);
        assert!(other.cache_bytes < 5_000, "other account unaffected: {other:?}");
        assert_eq!(
            storage.storage_usage("missing").expect("empty"),
            StorageUsage::default()
        );
    }

    #[test]
    fn clear_cache_only_removes_refetchable_data() {
        let storage = setup();
        let payload = "A".repeat(10_000);
        ingest(&storage, "acc", "in", "keep-other", 1, false, None);
        ingest(&storage, "acc", "in", "m1", 2, false, Some(&payload));
        // A local-only row (uid 0) must be left alone.
        ingest(&storage, "acc", "in", "local", 0, false, Some(&payload));
        // Another account must be left alone.
        ingest(&storage, "other", "in", "o1", 1, false, Some(&payload));
        let other_before = storage.storage_usage("other").expect("before");
        // Draft payload, outbox and settings must survive.
        storage
            .set_setting("userSettings", &serde_json::json!({"colorTheme": "dark"}))
            .expect("settings");
        {
            let conn = storage.lock().expect("lock");
            conn.execute(
                "INSERT INTO drafts(id, account_id, thread_id, payload_json, updated_at) \
                 VALUES ('d1', 'acc', NULL, '{\"to\":\"x\"}', '2026-01-01T00:00:00Z')",
                [],
            )
            .expect("draft");
        }
        let freed = storage.clear_account_cache("acc").expect("clear");
        assert!((3_000..10_000).contains(&freed), "raw copies only, freed {freed}");
        let after = storage.storage_usage("acc").expect("after");
        assert_eq!(after.clearable_bytes, 0, "{after:?}");
        assert!(after.local_bytes > 0, "draft kept: {after:?}");
        // Cleared message keeps its metadata and its attachment payload.
        let thread = storage.get_thread("acc", "t-m1").expect("thread");
        assert_eq!(thread.messages.len(), 1);
        assert_eq!(thread.messages[0].subject, "Subject m1");
        let record = storage
            .get_message_for_account("acc", "m1")
            .expect("get")
            .expect("row");
        let parsed = record.to_parsed_message(None).expect("parsed");
        let att = &parsed.attachments.expect("attachments")[0];
        assert!(att.body.len() == 10_000 && att.size == 10_000, "attachment survives clear cache");
        // Local-only row keeps its attachment payload and raw copy.
        let local = storage
            .get_message_for_account("acc", "local")
            .expect("get")
            .expect("row");
        let att = &local.to_parsed_message(None).expect("parsed").attachments.expect("a")[0];
        assert_eq!(att.body.len(), 10_000);
        assert!(storage.get_blob("local").expect("blob").expect("row").raw_mime.is_some());
        assert!(storage.get_blob("m1").expect("blob").expect("row").raw_mime.is_none());
        // Bodies stay readable; settings untouched; other account identical.
        assert_eq!(
            storage.get_blob("m1").expect("blob").expect("row").body_text.as_deref(),
            Some("hello")
        );
        assert_eq!(
            storage.get_setting("userSettings").expect("setting"),
            Some(serde_json::json!({"colorTheme": "dark"}))
        );
        let other_after = storage.storage_usage("other").expect("other");
        assert_eq!(
            (other_after.mail_bytes, other_after.cache_bytes, other_after.clearable_bytes),
            (other_before.mail_bytes, other_before.cache_bytes, other_before.clearable_bytes)
        );
        // Idempotent.
        assert_eq!(storage.clear_account_cache("acc").expect("again"), 0);
    }

    #[test]
    fn clear_cache_keeps_attachment_payloads_for_forwarding() {
        let storage = setup();
        let payload = "B".repeat(5_000);
        ingest(&storage, "acc", "in", "fwd", 1, false, Some(&payload));
        storage.clear_account_cache("acc").expect("clear");
        let record = storage
            .get_message_for_account("acc", "fwd")
            .expect("get")
            .expect("row");
        let parsed = record.to_parsed_message(None).expect("parsed");
        assert_eq!(parsed.attachments.expect("attachments")[0].body, payload);
        assert!(storage.get_blob("fwd").expect("blob").expect("row").raw_mime.is_none());
    }

    #[test]
    fn new_mail_candidates_use_production_special_use_values() {
        let storage = setup();
        ingest(&storage, "acc", "spam", "junk", 1, true, None);
        ingest(&storage, "acc", "trash", "bin", 2, true, None);
        ingest(&storage, "acc", "in", "inbox", 3, true, None);
        // A message moved back out of Trash stays notifiable.
        ingest(&storage, "acc", "trash", "restored", 4, true, None);
        {
            let conn = storage.lock().expect("lock");
            conn.execute("UPDATE messages SET moved_to = 'INBOX' WHERE id = 'restored'", [])
                .expect("move");
        }
        let ids: Vec<String> = ["junk", "bin", "inbox", "restored"]
            .iter()
            .map(|id| format!("t-{id}"))
            .collect();
        let mut found: Vec<String> = storage
            .new_mail_candidates("acc", &ids)
            .expect("candidates")
            .into_iter()
            .map(|c| c.thread_id)
            .collect();
        found.sort();
        assert_eq!(found, ["t-inbox", "t-restored"]);
    }

    #[test]
    fn new_mail_candidates_skip_read_trash_and_drafts() {
        let storage = setup();
        ingest(&storage, "acc", "in", "unread", 1, true, None);
        ingest(&storage, "acc", "in", "read-elsewhere", 2, false, None);
        ingest(&storage, "acc", "trash", "trashed", 3, true, None);
        ingest(&storage, "other", "in", "foreign", 1, true, None);
        let ids: Vec<String> = ["unread", "read-elsewhere", "trashed", "foreign"]
            .iter()
            .map(|id| format!("t-{id}"))
            .collect();
        let found = storage.new_mail_candidates("acc", &ids).expect("candidates");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].thread_id, "t-unread");
        assert_eq!(found[0].subject.as_deref(), Some("Subject unread"));
        assert!(storage.new_mail_candidates("acc", &[]).expect("empty").is_empty());
    }
}
