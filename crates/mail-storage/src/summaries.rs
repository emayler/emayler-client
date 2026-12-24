//! Stored thread-summary maintenance: finding threads whose
//! threads.summary_json snapshot is missing, so the sync engine can
//! backfill them in bounded batches. Snapshots make list/search reads
//! O(1) per row (no message-body assembly); readers always fall back
//! to live assembly when a snapshot is absent, so a missing snapshot is
//! a performance issue, never a correctness one.

use rusqlite::{params, params_from_iter};

use crate::{now_iso8601, Storage, StorageError, StorageResult};

impl Storage {
    /// Thread ids for an account that have messages but no stored summary
    /// snapshot yet, oldest first, capped at `limit`.
    pub fn threads_missing_summary(
        &self,
        account_id: &str,
        limit: u32,
    ) -> StorageResult<Vec<String>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT m.thread_id FROM messages m \
             WHERE m.account_id = ?1 \
               AND NOT EXISTS (SELECT 1 FROM threads t \
                               WHERE t.id = m.thread_id \
                                 AND t.summary_json IS NOT NULL \
                                 AND t.summary_json <> '') \
             GROUP BY m.thread_id \
             ORDER BY MIN(m.received_at) \
             LIMIT ?2",
        )?;
        let rows = stmt.query_map(params![account_id, i64::from(limit)], |row| {
            row.get::<_, String>(0)
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Distinct thread count for an account (syncStatus importedThreads
    /// mirrors the mock's thread counting, not message rows).
    pub fn count_threads(&self, account_id: &str) -> StorageResult<u64> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(DISTINCT thread_id) FROM messages WHERE account_id = ?1",
            params![account_id],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Persists an account health status ("active" / "auth_failed" /
    /// "disabled"). Surfaced via mail.syncStatus so a revoked password
    /// produces a visible re-auth state instead of silent staleness.
    pub fn set_account_status(&self, account_id: &str, status: &str) -> StorageResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE accounts SET status = ?1, updated_at = ?2 WHERE id = ?3",
            params![status, now_iso8601(), account_id],
        )?;
        Ok(())
    }

    /// Candidate rows for the plain-text repair pass: messages with
    /// multi-paragraph stored HTML, strictly after `after_id` (cursor
    /// pagination), oldest id first. Returns (id, processed_html,
    /// current body_text); the engine recomputes the correct text and
    /// rewrites only on mismatch, advancing its settings cursor — so
    /// the pass terminates via the cursor/done settings, not heuristics.
    pub fn messages_after_for_plain_text_repair(
        &self,
        account_id: &str,
        after_id: &str,
        limit: u32,
    ) -> StorageResult<Vec<(String, String, Option<String>)>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT m.id, b.processed_html, m.body_text FROM messages m \
             JOIN message_blobs b ON b.message_id = m.id \
             WHERE m.account_id = ?1 \
               AND b.processed_html IS NOT NULL \
               AND b.processed_html LIKE '%</p>%' \
               AND m.id > ?2 \
             ORDER BY m.id \
             LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![account_id, after_id, i64::from(limit)], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }

    /// Rewrites one message's plain-text body (body_text column + the
    /// decodedBody/body fields inside parsed_json) with repaired text.
    pub fn repair_message_plain_text(&self, message_id: &str, text: &str) -> StorageResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE messages SET body_text = ?1 WHERE id = ?2",
            params![text, message_id],
        )?;
        let parsed_json: Option<String> = conn.query_row(
            "SELECT parsed_json FROM messages WHERE id = ?1",
            params![message_id],
            |row| row.get(0),
        )?;
        if let Some(json) = parsed_json {
            if let Ok(mut parsed) = serde_json::from_str::<mail_core::ParsedMessage>(&json) {
                parsed.decoded_body = Some(text.to_string());
                if !parsed.body.contains('<') {
                    parsed.body = text.to_string();
                }
                if let Ok(updated) = serde_json::to_string(&parsed) {
                    conn.execute(
                        "UPDATE messages SET parsed_json = ?1 WHERE id = ?2",
                        params![updated, message_id],
                    )?;
                }
            }
        }
        Ok(())
    }

    /// Executes a mail-search compiled query (optional FTS JOINs + WHERE
    /// clause over aliases m/mb) scoped to one account. Returns matching
    /// thread ids, newest matching message first. The account binds as
    /// the final parameter (?{N+1} after the query's own ?1..?N).
    pub fn search_thread_ids(
        &self,
        account_id: &str,
        joins: &[String],
        clause: &str,
        query_params: &[rusqlite::types::Value],
    ) -> StorageResult<Vec<String>> {
        if account_id.trim().is_empty() {
            return Err(StorageError::InvalidInput(
                "account_id must not be empty".to_string(),
            ));
        }
        self.search_thread_ids_optional(Some(account_id), joins, clause, query_params)
    }

    /// Same as search_thread_ids, with an optional account scope (None
    /// searches every account; used by execute_search).
    pub fn search_thread_ids_optional(
        &self,
        account_id: Option<&str>,
        joins: &[String],
        clause: &str,
        query_params: &[rusqlite::types::Value],
    ) -> StorageResult<Vec<String>> {
        let joins_sql = joins.join(" ");
        let mut all_params: Vec<rusqlite::types::Value> = query_params.to_vec();
        let account_clause = if let Some(account_id) = account_id {
            if account_id.trim().is_empty() {
                return Err(StorageError::InvalidInput(
                    "account_id must not be empty".to_string(),
                ));
            }
            all_params.push(rusqlite::types::Value::Text(account_id.to_string()));
            format!(" AND m.account_id = ?{}", all_params.len())
        } else {
            String::new()
        };
        let sql = format!(
            "SELECT m.thread_id FROM messages m JOIN mailboxes mb ON mb.id = m.mailbox_id LEFT JOIN message_meta mm ON mm.message_id = m.id {joins_sql} WHERE ({clause}){account_clause} AND NOT EXISTS (SELECT 1 FROM snoozed_threads st WHERE st.thread_id = m.thread_id AND st.account_id = m.account_id AND st.wake_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now')) AND NOT EXISTS (SELECT 1 FROM thread_labels tl WHERE tl.thread_id = m.thread_id AND tl.account_id = m.account_id AND tl.label_id = 'SNOOZED') GROUP BY m.thread_id ORDER BY MAX(m.received_at) DESC, m.thread_id ASC"
        );
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(all_params.iter().cloned()), |row| {
            row.get::<_, String>(0)
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        Ok(out)
    }
}
