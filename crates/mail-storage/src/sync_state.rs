//! Folder sync state, the new-mail queue, and per-location message
//! helpers used by the sync engine (migration 0002).
//!
//! folder_sync_state holds the per-folder IMAP sync state that does not
//! fit the mailboxes table (uidvalidity / last_uid live there):
//! uid_next, backfill_cursor, backfill_done, polls, highest_modseq,
//! messages, system_label, skip. new_mail_queue is the storage-backed
//! queue of live incoming threads (upstream imap_new_mail), drained by
//! take_new_mail_threads. The remaining helpers answer the per-folder
//! location queries the engine ladder needs (known / recent /
//! uncategorized UIDs, expunge deletes, flag updates) against the
//! messages table.

use rusqlite::{params, Connection, OptionalExtension, Row};

use crate::error::{StorageError, StorageResult};
use crate::records::MessageRecord;
use crate::{now_iso8601, Storage};

fn invalid(message: impl Into<String>) -> StorageError {
    StorageError::InvalidInput(message.into())
}

fn require_nonempty(field: &str, value: &str) -> StorageResult<()> {
    if value.trim().is_empty() {
        return Err(invalid(format!("{field} must not be empty")));
    }
    Ok(())
}

fn to_i64(value: u64, field: &str) -> StorageResult<i64> {
    i64::try_from(value).map_err(|_| invalid(format!("{field} exceeds i64 range")))
}

fn to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

/// One row of the folder_sync_state table: per-mailbox sync state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FolderSyncStateRecord {
    /// Owning mailbox identifier (primary key, cascades with the mailbox).
    pub mailbox_id: String,
    /// Next expected UID (IMAP UIDNEXT as last observed / advanced).
    pub uid_next: u64,
    /// Lowest UID the backfill has reached; 0 = not started.
    pub backfill_cursor: u64,
    /// Whether the newest-first backfill pass has completed.
    pub backfill_done: bool,
    /// How many sync passes have polled this folder.
    pub polls: u64,
    /// CONDSTORE high-water mark (HIGHESTMODSEQ), 0 when unknown.
    pub highest_modseq: u64,
    /// Message count last reported by STATUS/SELECT.
    pub messages: u64,
    /// Mapped system label (INBOX, SENT, ...), None for user folders.
    pub system_label: Option<String>,
    /// True for folders the engine never syncs.
    pub skip: bool,
}

const STATE_COLUMNS: &str = "mailbox_id, uid_next, backfill_cursor, backfill_done, \
    polls, highest_modseq, messages, system_label, skip";

fn state_from_row(row: &Row<'_>) -> rusqlite::Result<FolderSyncStateRecord> {
    Ok(FolderSyncStateRecord {
        mailbox_id: row.get("mailbox_id")?,
        uid_next: to_u64(row.get::<_, i64>("uid_next")?),
        backfill_cursor: to_u64(row.get::<_, i64>("backfill_cursor")?),
        backfill_done: row.get::<_, i64>("backfill_done")? != 0,
        polls: to_u64(row.get::<_, i64>("polls")?),
        highest_modseq: to_u64(row.get::<_, i64>("highest_modseq")?),
        messages: to_u64(row.get::<_, i64>("messages")?),
        system_label: row.get("system_label")?,
        skip: row.get::<_, i64>("skip")? != 0,
    })
}

fn cleanup_empty_threads(
    conn: &Connection,
    account_id: &str,
    thread_ids: &[String],
) -> StorageResult<()> {
    for thread_id in thread_ids {
        conn.execute(
            "DELETE FROM threads WHERE account_id = ?1 AND id = ?2 \
             AND NOT EXISTS (SELECT 1 FROM messages \
                 WHERE account_id = threads.account_id AND thread_id = threads.id)",
            params![account_id, thread_id],
        )?;
    }
    Ok(())
}

/// Owning account of a mailbox, or None when the mailbox does not exist.
fn mailbox_account_id(conn: &Connection, mailbox_id: &str) -> StorageResult<Option<String>> {
    Ok(conn
        .query_row(
            "SELECT account_id FROM mailboxes WHERE id = ?1",
            params![mailbox_id],
            |row| row.get::<_, String>(0),
        )
        .optional()?)
}

/// Legacy fallback for is_known_contact / known_contacts_among while the
/// migration 0010 contacts backfill is still pending: lowercased recipient
/// addresses from every Sent message envelope for the account, extracted
/// from parsed_json exactly like the backfill does.
fn sent_recipient_emails_conn(conn: &Connection, account_id: &str) -> StorageResult<Vec<String>> {
    let mut stmt = conn.prepare(
        r#"SELECT DISTINCT lower(coalesce(json_extract(r.value, '$.email'), ''))
           FROM messages m
           JOIN mailboxes mb ON mb.id = m.mailbox_id
           LEFT JOIN folder_sync_state s ON s.mailbox_id = mb.id
           JOIN json_each(CASE WHEN json_valid(m.parsed_json)
                               THEN m.parsed_json ELSE '{}' END) f
           JOIN json_each(CASE WHEN f.key IN ('to', 'cc', 'bcc') AND f.type = 'array'
                               THEN f.value ELSE '[]' END) r
           WHERE m.account_id = ?1
             AND (s.system_label = 'SENT'
                  OR lower(coalesce(mb.special_use, '')) LIKE '%sent%'
                  OR lower(mb.name) IN ('sent', 'sent mail', 'sent items'))
             AND f.key IN ('to', 'cc', 'bcc') AND f.type = 'array'
             AND r.type = 'object'"#,
    )?;
    let rows = stmt.query_map(params![account_id], |row| row.get::<_, String>(0))?;
    let mut out = Vec::new();
    for row in rows {
        let email = row?;
        if !email.is_empty() {
            out.push(email);
        }
    }
    Ok(out)
}

impl Storage {
    /// Inserts or updates the sync state for one mailbox, keyed by
    /// mailbox_id. The mailbox row must exist (foreign key).
    pub fn upsert_folder_sync_state(&self, state: &FolderSyncStateRecord) -> StorageResult<()> {
        require_nonempty("folder_sync_state.mailbox_id", &state.mailbox_id)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO folder_sync_state(mailbox_id, uid_next, backfill_cursor, \
                 backfill_done, polls, highest_modseq, messages, system_label, skip) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9) \
             ON CONFLICT(mailbox_id) DO UPDATE SET \
                 uid_next = excluded.uid_next, \
                 backfill_cursor = excluded.backfill_cursor, \
                 backfill_done = excluded.backfill_done, \
                 polls = excluded.polls, \
                 highest_modseq = excluded.highest_modseq, \
                 messages = excluded.messages, \
                 system_label = excluded.system_label, \
                 skip = excluded.skip",
            params![
                state.mailbox_id,
                to_i64(state.uid_next, "uid_next")?,
                to_i64(state.backfill_cursor, "backfill_cursor")?,
                i64::from(state.backfill_done),
                to_i64(state.polls, "polls")?,
                to_i64(state.highest_modseq, "highest_modseq")?,
                to_i64(state.messages, "messages")?,
                state.system_label,
                i64::from(state.skip),
            ],
        )?;
        Ok(())
    }

    /// Fetches the sync state for one mailbox, or None when none was
    /// recorded yet (for example a mailbox row predating migration 0002).
    pub fn get_folder_sync_state(
        &self,
        mailbox_id: &str,
    ) -> StorageResult<Option<FolderSyncStateRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {STATE_COLUMNS} FROM folder_sync_state WHERE mailbox_id = ?1"
        ))?;
        let mut rows = stmt.query(params![mailbox_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(state_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Lists sync states for every mailbox of an account, mailbox name
    /// order. Mailboxes without a state row are omitted.
    pub fn list_folder_sync_states(
        &self,
        account_id: &str,
    ) -> StorageResult<Vec<FolderSyncStateRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT s.mailbox_id, s.uid_next, s.backfill_cursor, s.backfill_done, \
                    s.polls, s.highest_modseq, s.messages, s.system_label, s.skip \
             FROM folder_sync_state s \
             JOIN mailboxes mb ON mb.id = s.mailbox_id \
             WHERE mb.account_id = ?1 ORDER BY mb.name ASC",
        )?;
        let states = stmt
            .query_map(params![account_id], state_from_row)?
            .collect::<Result<Vec<FolderSyncStateRecord>, rusqlite::Error>>()?;
        Ok(states)
    }

    /// Resets one folder's sync state: deletes the folder_sync_state row
    /// and zeroes the mailbox sync columns (uidvalidity, last_uid,
    /// last_sync_at). Message rows are NOT deleted here; callers doing a
    /// UIDVALIDITY reset delete them first (delete_messages_in_mailbox).
    /// Returns whether a mailbox row was reset.
    pub fn reset_folder_state(&self, mailbox_id: &str) -> StorageResult<bool> {
        require_nonempty("mailbox_id", mailbox_id)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        tx.execute(
            "DELETE FROM folder_sync_state WHERE mailbox_id = ?1",
            params![mailbox_id],
        )?;
        let updated = tx.execute(
            "UPDATE mailboxes SET uidvalidity = 0, last_uid = 0, last_sync_at = NULL \
             WHERE id = ?1",
            params![mailbox_id],
        )?;
        tx.commit()?;
        Ok(updated > 0)
    }

    /// Queues a thread that received live incoming mail for the
    /// notification/AI workflow. Duplicate queues for the same
    /// (account, thread) are ignored, mirroring upstream recordNewMail.
    pub fn record_new_mail(&self, account_id: &str, thread_id: &str) -> StorageResult<()> {
        require_nonempty("account_id", account_id)?;
        require_nonempty("thread_id", thread_id)?;
        let conn = self.lock()?;
        conn.execute(
            "INSERT OR IGNORE INTO new_mail_queue(account_id, thread_id, created_at) \
             VALUES (?1, ?2, ?3)",
            params![account_id, thread_id, now_iso8601()],
        )?;
        Ok(())
    }

    /// Returns and clears the queued new-mail thread ids for an account,
    /// oldest first (upstream takeNewMail). Survives restarts: rows are
    /// only removed when drained.
    pub fn take_new_mail_threads(&self, account_id: &str) -> StorageResult<Vec<String>> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let ids: Vec<String> = {
            let mut stmt = tx.prepare(
                "SELECT thread_id FROM new_mail_queue WHERE account_id = ?1 ORDER BY id ASC",
            )?;
            let collected = stmt
                .query_map(params![account_id], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<String>, rusqlite::Error>>()?;
            collected
        };
        tx.execute(
            "DELETE FROM new_mail_queue WHERE account_id = ?1",
            params![account_id],
        )?;
        tx.commit()?;
        Ok(ids)
    }

    /// Counts queued new-mail threads for an account without draining.
    pub fn new_mail_queue_len(&self, account_id: &str) -> StorageResult<u64> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM new_mail_queue WHERE account_id = ?1",
            params![account_id],
            |row| row.get(0),
        )?;
        Ok(to_u64(count))
    }

    /// All known UIDs in a mailbox, ascending (upstream knownUids).
    pub fn known_uids(&self, mailbox_id: &str) -> StorageResult<Vec<u64>> {
        let conn = self.lock()?;
        let mut stmt =
            conn.prepare("SELECT uid FROM messages WHERE mailbox_id = ?1 ORDER BY uid ASC")?;
        let uids = stmt
            .query_map(params![mailbox_id], |row| Ok(to_u64(row.get::<_, i64>(0)?)))?
            .collect::<Result<Vec<u64>, rusqlite::Error>>()?;
        Ok(uids)
    }

    /// Newest known UIDs in a mailbox, descending, capped at limit
    /// (upstream recentUids, for flag rescans without CONDSTORE).
    pub fn recent_uids(&self, mailbox_id: &str, limit: u64) -> StorageResult<Vec<u64>> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT uid FROM messages WHERE mailbox_id = ?1 ORDER BY uid DESC LIMIT ?2")?;
        let uids = stmt
            .query_map(params![mailbox_id, to_i64(limit, "limit")?], |row| {
                Ok(to_u64(row.get::<_, i64>(0)?))
            })?
            .collect::<Result<Vec<u64>, rusqlite::Error>>()?;
        Ok(uids)
    }

    /// UIDs in a mailbox whose category has not been assigned yet,
    /// newest first (upstream uncategorizedUids, for the categorize
    /// backfill). limit 0 returns no rows.
    pub fn uncategorized_uids(&self, mailbox_id: &str, limit: u64) -> StorageResult<Vec<u64>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT uid FROM messages WHERE mailbox_id = ?1 AND category IS NULL \
             ORDER BY uid DESC LIMIT ?2",
        )?;
        let uids = stmt
            .query_map(params![mailbox_id, to_i64(limit, "limit")?], |row| {
                Ok(to_u64(row.get::<_, i64>(0)?))
            })?
            .collect::<Result<Vec<u64>, rusqlite::Error>>()?;
        Ok(uids)
    }

    /// Fetches the message row at one (mailbox, uid) location, if any.
    pub fn message_at(&self, mailbox_id: &str, uid: u64) -> StorageResult<Option<MessageRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, account_id, mailbox_id, uid, message_id, thread_id, subject, \
                    sender_name, sender_email, received_at, unread, flagged, size, \
                    category, draft, body_text, parsed_json, moved_to, important \
             FROM messages WHERE mailbox_id = ?1 AND uid = ?2",
        )?;
        let mut rows = stmt.query(params![mailbox_id, to_i64(uid, "uid")?])?;
        match rows.next()? {
            Some(row) => Ok(Some(MessageRecord {
                id: row.get("id")?,
                account_id: row.get("account_id")?,
                mailbox_id: row.get("mailbox_id")?,
                uid: to_u64(row.get::<_, i64>("uid")?),
                message_id: row.get("message_id")?,
                thread_id: row.get("thread_id")?,
                subject: row.get("subject")?,
                sender_name: row.get("sender_name")?,
                sender_email: row.get("sender_email")?,
                received_at: row.get("received_at")?,
                unread: row.get::<_, i64>("unread")? != 0,
                flagged: row.get::<_, i64>("flagged")? != 0,
                size: to_u64(row.get::<_, i64>("size")?),
                category: row.get("category")?,
                draft: row.get::<_, i64>("draft")? != 0,
                body_text: row.get("body_text")?,
                parsed_json: row.get("parsed_json")?,
                moved_to: row.get("moved_to")?,
                important: row.get::<_, i64>("important")? != 0,
            })),
            None => Ok(None),
        }
    }

    /// Deletes every message in a mailbox (UIDVALIDITY reset). Thread
    /// summaries left with no messages are removed too. Returns the
    /// number of message rows deleted.
    pub fn delete_messages_in_mailbox(&self, mailbox_id: &str) -> StorageResult<u64> {
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let account_id = mailbox_account_id(&tx, mailbox_id)?;
        let thread_ids: Vec<String> = {
            let mut stmt =
                tx.prepare("SELECT DISTINCT thread_id FROM messages WHERE mailbox_id = ?1")?;
            let collected = stmt
                .query_map(params![mailbox_id], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<String>, rusqlite::Error>>()?;
            collected
        };
        let deleted = tx.execute(
            "DELETE FROM messages WHERE mailbox_id = ?1",
            params![mailbox_id],
        )?;
        if let Some(account_id) = account_id {
            cleanup_empty_threads(&tx, &account_id, &thread_ids)?;
        }
        tx.commit()?;
        Ok(to_u64(i64::try_from(deleted).unwrap_or(0)))
    }

    /// Deletes messages at the given UIDs in one mailbox (expunge diff).
    /// Returns the number of message rows deleted.
    pub fn delete_messages_at(&self, mailbox_id: &str, uids: &[u64]) -> StorageResult<u64> {
        if uids.is_empty() {
            return Ok(0);
        }
        let mut conn = self.lock()?;
        let tx = conn.transaction()?;
        let account_id = mailbox_account_id(&tx, mailbox_id)?;
        let mut deleted: u64 = 0;
        let mut thread_ids: Vec<String> = Vec::new();
        for uid in uids {
            let uid_i = to_i64(*uid, "uid")?;
            if let Ok(thread_id) = tx.query_row(
                "SELECT thread_id FROM messages WHERE mailbox_id = ?1 AND uid = ?2",
                params![mailbox_id, uid_i],
                |row| row.get::<_, String>(0),
            ) {
                thread_ids.push(thread_id);
            }
            let n = tx.execute(
                "DELETE FROM messages WHERE mailbox_id = ?1 AND uid = ?2",
                params![mailbox_id, uid_i],
            )?;
            deleted += to_u64(i64::try_from(n).unwrap_or(0));
        }
        thread_ids.sort();
        thread_ids.dedup();
        if let Some(account_id) = account_id {
            cleanup_empty_threads(&tx, &account_id, &thread_ids)?;
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// Sets unread/flagged on the message at one location (flag rescan /
    /// CONDSTORE updateFlags). Returns whether a row was updated.
    pub fn update_flags_at(
        &self,
        mailbox_id: &str,
        uid: u64,
        unread: bool,
        flagged: bool,
        important: bool,
    ) -> StorageResult<bool> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE messages SET unread = ?3, flagged = ?4, important = ?5 \
             WHERE mailbox_id = ?1 AND uid = ?2",
            params![
                mailbox_id,
                to_i64(uid, "uid")?,
                i64::from(unread),
                i64::from(flagged),
                i64::from(important)
            ],
        )?;
        Ok(updated > 0)
    }

    /// Whether any stored row for the account already carries this exact
    /// RFC Message-ID header value (bracketed form as stored). Used to
    /// decide whether an ingested location is a never-seen message for
    /// the new-mail queue (upstream created = threadOf(key) is none).
    pub fn message_id_exists(&self, account_id: &str, message_id: &str) -> StorageResult<bool> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE account_id = ?1 AND message_id = ?2",
            params![account_id, message_id],
            |row| row.get(0),
        )?;
        Ok(count > 0)
    }

    /// Whether the address appears as a recipient on any stored Sent
    /// message for the account (upstream imap_contacts). Backed by the
    /// indexed contacts table populated on Sent ingest (migration 0010),
    /// replacing the old instr() scan over every Sent envelope. While the
    /// migration's background backfill is incomplete, scans Sent envelopes
    /// directly so results stay correct.
    pub fn is_known_contact(&self, account_id: &str, email: &str) -> StorageResult<bool> {
        let email_lower = email.trim().to_lowercase();
        if email_lower.is_empty() {
            return Ok(false);
        }
        let conn = self.lock()?;
        if !crate::schema::search_index_complete_conn(&conn)? {
            return Ok(sent_recipient_emails_conn(&conn, account_id)?.contains(&email_lower));
        }
        let exists: i64 = conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM contacts WHERE account_id = ?1 AND email_lower = ?2)",
            params![account_id, email_lower],
            |row| row.get(0),
        )?;
        Ok(exists != 0)
    }

    /// Batch form of is_known_contact: returns the lowercased addresses
    /// from `emails` that are known Sent recipients for the account, using
    /// one indexed IN lookup per chunk instead of one query per message.
    pub fn known_contacts_among(
        &self,
        account_id: &str,
        emails: &[String],
    ) -> StorageResult<Vec<String>> {
        let mut unique: Vec<String> = emails
            .iter()
            .map(|email| email.trim().to_lowercase())
            .filter(|email| !email.is_empty())
            .collect();
        unique.sort();
        unique.dedup();
        if unique.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        if !crate::schema::search_index_complete_conn(&conn)? {
            let known: std::collections::HashSet<String> =
                sent_recipient_emails_conn(&conn, account_id)?
                    .into_iter()
                    .collect();
            return Ok(unique
                .into_iter()
                .filter(|email| known.contains(email))
                .collect());
        }
        let mut found = Vec::new();
        for chunk in unique.chunks(400) {
            let placeholders = (2..=(chunk.len() + 1))
                .map(|i| format!("?{i}"))
                .collect::<Vec<String>>()
                .join(", ");
            let sql = format!(
                "SELECT email_lower FROM contacts WHERE account_id = ?1 AND email_lower IN ({placeholders})"
            );
            let mut values: Vec<rusqlite::types::Value> =
                vec![rusqlite::types::Value::Text(account_id.to_string())];
            values.extend(
                chunk
                    .iter()
                    .map(|email| rusqlite::types::Value::Text(email.clone())),
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(rusqlite::params_from_iter(values.iter().cloned()), |row| {
                    row.get::<_, String>(0)
                })?;
            for row in rows {
                found.push(row?);
            }
        }
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::{AccountRecord, MessageRecord};
    use mail_core::Mailbox;

    fn seeded() -> Storage {
        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&AccountRecord::new("acc-1", "a@example.com", "imap"))
            .expect("account");
        let mb = Mailbox::new("mb-in", "acc-1", "INBOX", 7);
        storage.upsert_mailbox(&mb).expect("mailbox");
        storage
    }

    #[test]
    fn folder_state_crud_and_reset() {
        let storage = seeded();
        let state = FolderSyncStateRecord {
            mailbox_id: "mb-in".to_string(),
            uid_next: 42,
            backfill_cursor: 10,
            backfill_done: true,
            polls: 3,
            highest_modseq: 99,
            messages: 5,
            system_label: Some("INBOX".to_string()),
            skip: false,
        };
        storage.upsert_folder_sync_state(&state).expect("upsert");
        assert_eq!(
            storage.get_folder_sync_state("mb-in").expect("get"),
            Some(state.clone())
        );
        assert_eq!(
            storage.list_folder_sync_states("acc-1").expect("list"),
            vec![state.clone()]
        );
        let mut updated = state;
        updated.polls = 4;
        storage
            .upsert_folder_sync_state(&updated)
            .expect("re-upsert");
        assert_eq!(
            storage
                .get_folder_sync_state("mb-in")
                .expect("get")
                .expect("row")
                .polls,
            4
        );
        assert!(storage.reset_folder_state("mb-in").expect("reset"));
        assert_eq!(storage.get_folder_sync_state("mb-in").expect("get"), None);
        let mb = storage.get_mailbox("mb-in").expect("mailbox").expect("row");
        assert_eq!(mb.uidvalidity, 0);
        assert_eq!(mb.last_uid, 0);
    }

    #[test]
    fn new_mail_queue_dedupes_and_drains() {
        let storage = seeded();
        storage.record_new_mail("acc-1", "t-1").expect("record");
        storage
            .record_new_mail("acc-1", "t-1")
            .expect("dup ignored");
        storage.record_new_mail("acc-1", "t-2").expect("record2");
        assert_eq!(storage.new_mail_queue_len("acc-1").expect("len"), 2);
        assert_eq!(
            storage.take_new_mail_threads("acc-1").expect("take"),
            vec!["t-1".to_string(), "t-2".to_string()]
        );
        assert!(storage
            .take_new_mail_threads("acc-1")
            .expect("take2")
            .is_empty());
    }

    #[test]
    fn location_helpers() {
        let storage = seeded();
        for (uid, category) in [(1u64, None), (2, Some("personal")), (3, None)] {
            let record = MessageRecord {
                id: format!("m-{uid}"),
                account_id: "acc-1".to_string(),
                mailbox_id: "mb-in".to_string(),
                uid,
                thread_id: format!("t-{uid}"),
                received_at: "2026-01-01T00:00:00Z".to_string(),
                category: category.map(str::to_string),
                message_id: Some(format!("<mid{uid}@x>")),
                ..MessageRecord::default()
            };
            storage.upsert_message(&record).expect("insert");
        }
        assert_eq!(storage.known_uids("mb-in").expect("known"), vec![1, 2, 3]);
        assert_eq!(storage.recent_uids("mb-in", 2).expect("recent"), vec![3, 2]);
        assert_eq!(
            storage.uncategorized_uids("mb-in", 10).expect("uncat"),
            vec![3, 1]
        );
        assert!(storage
            .message_id_exists("acc-1", "<mid2@x>")
            .expect("exists"));
        assert!(!storage
            .message_id_exists("acc-1", "<nope@x>")
            .expect("missing"));
        assert!(storage
            .update_flags_at("mb-in", 2, false, true, false)
            .expect("flags"));
        let row = storage.message_at("mb-in", 2).expect("at").expect("row");
        assert!(!row.unread && row.flagged);
        assert_eq!(
            storage.delete_messages_at("mb-in", &[1, 99]).expect("del"),
            1
        );
        assert_eq!(storage.known_uids("mb-in").expect("known"), vec![2, 3]);
        assert_eq!(
            storage.delete_messages_in_mailbox("mb-in").expect("wipe"),
            2
        );
        assert!(storage.known_uids("mb-in").expect("known").is_empty());
    }
    #[test]
    fn sent_upsert_populates_indexed_contacts_for_known_contact_lookup() {
        use mail_core::ParsedMessage;
        let storage = seeded();
        let mut sent = Mailbox::new("mb-sent", "acc-1", "Sent", 7);
        sent.special_use = Some("\\Sent".to_string());
        storage.upsert_mailbox(&sent).expect("sent");
        let parsed = ParsedMessage {
            id: "sent-1".to_string(),
            title: "Me".to_string(),
            subject: "Hello".to_string(),
            sender: mail_core::Participant::new("Me", "me@example.com"),
            to: vec![mail_core::Participant::new(
                "Contact",
                "Contact@Example.com",
            )],
            cc: Some(vec![mail_core::Participant::from_email("cc@example.com")]),
            bcc: Some(vec![mail_core::Participant::from_email(
                "hidden@example.com",
            )]),
            received_on: "2026-01-01T00:00:00Z".to_string(),
            ..ParsedMessage::default()
        };
        storage
            .upsert_parsed_message("acc-1", "mb-sent", "t-sent", 1, &parsed)
            .expect("sent msg");
        assert!(storage
            .is_known_contact("acc-1", "contact@example.com")
            .expect("known"));
        assert!(storage
            .is_known_contact("acc-1", "CC@example.com")
            .expect("known cc"));
        assert!(storage
            .is_known_contact("acc-1", " hidden@example.com ")
            .expect("known bcc"));
        assert!(!storage
            .is_known_contact("acc-1", "nobody@example.com")
            .expect("unknown"));
        let known = storage
            .known_contacts_among(
                "acc-1",
                &[
                    "contact@example.com".to_string(),
                    "NOPE@example.com".to_string(),
                    "hidden@example.com".to_string(),
                ],
            )
            .expect("batch");
        assert_eq!(
            known,
            vec![
                "contact@example.com".to_string(),
                "hidden@example.com".to_string()
            ]
        );
        // Inbox mail does not add contacts.
        let inbox = mail_core::ParsedMessage {
            id: "in-1".to_string(),
            title: "Other".to_string(),
            subject: "Hi".to_string(),
            sender: mail_core::Participant::new("Other", "other@example.com"),
            to: vec![mail_core::Participant::new("X", "inbox-only@example.com")],
            received_on: "2026-01-02T00:00:00Z".to_string(),
            ..ParsedMessage::default()
        };
        storage
            .upsert_parsed_message("acc-1", "mb-in", "t-in", 2, &inbox)
            .expect("inbox msg");
        assert!(!storage
            .is_known_contact("acc-1", "inbox-only@example.com")
            .expect("not sent contact"));
    }
}
