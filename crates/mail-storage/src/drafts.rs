use rusqlite::{params, Row};

use crate::error::{StorageError, StorageResult};
use crate::records::DraftRecord;
use crate::{now_iso8601, Storage};

type DraftRow = (
    String,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
);

fn draft_from_parts(parts: DraftRow) -> StorageResult<DraftRecord> {
    Ok(DraftRecord {
        id: parts.0,
        account_id: parts.1,
        thread_id: parts.2,
        payload: serde_json::from_str(&parts.3)?,
        updated_at: parts.4,
        server_message_id: parts.5,
    })
}

fn row_parts(row: &Row<'_>) -> rusqlite::Result<DraftRow> {
    Ok((
        row.get("id")?,
        row.get("account_id")?,
        row.get("thread_id")?,
        row.get("payload_json")?,
        row.get("updated_at")?,
        row.get("server_message_id")?,
    ))
}

const DRAFT_COLUMNS: &str =
    "id, account_id, thread_id, payload_json, updated_at, server_message_id";

/// One synced server draft message (a `messages` row in the Drafts
/// folder): local row id, its thread, and its RFC Message-ID.
/// Used to (a) dedupe local drafts against their uploaded copies and
/// (b) resolve server drafts in `drafts.forThread`/`drafts.get`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerDraftRef {
    /// Local message row id (`<mailbox>-<uidvalidity>-<uid>`).
    pub message_id: String,
    /// Thread the server draft belongs to.
    pub thread_id: String,
    /// RFC 5322 Message-ID header, when the row carries one.
    pub rfc_message_id: Option<String>,
    /// Subject line, when the row carries one. Used only as a fallback
    /// dedupe key for local rows that carry no server-copy link.
    pub subject: Option<String>,
}

/// Every local row representing one draft, however it was opened or
/// sent (see `Storage::draft_family`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DraftFamily {
    /// Local `drafts` row ids to consume together (exact row first
    /// is not guaranteed; callers delete all of them).
    pub local_draft_ids: Vec<String>,
    /// Resolved stable RFC Message-ID of the uploaded server copy.
    pub server_rfc_id: Option<String>,
    /// Synced server message row id, when the consumed id was one.
    pub server_message_row_id: Option<String>,
    /// Every synced Drafts-folder row carrying the resolved Message-ID (an
    /// edited draft can briefly have an old and a re-uploaded copy), plus the
    /// consumed row itself. Mirror rows to drop as soon as the draft is gone.
    pub server_message_row_ids: Vec<String>,
}

/// Normalizes an RFC Message-ID for comparison: trims whitespace and
/// one pair of angle brackets, lowercases (domain/localpart compare
/// is case-insensitive enough for dedupe purposes here).
pub fn normalize_rfc_id(value: &str) -> String {
    let trimmed = value.trim();
    let inner = trimmed
        .strip_prefix('<')
        .and_then(|s| s.strip_suffix('>'))
        .unwrap_or(trimmed);
    inner.trim().to_ascii_lowercase()
}

/// Normalizes a draft subject for fallback dedupe matching: trimmed
/// and lowercased. Empty subjects carry no identity and never match.
fn normalize_subject(value: &str) -> String {
    value.trim().to_lowercase()
}

/// Merges local drafts into the Drafts-folder thread list.
///
/// `local` is newest-first (list_drafts order); `server_thread_ids`
/// are the thread ids the server-draft rows already produced, in
/// display order. Returns the final ordered list-row ids:
/// local-only rows first (so a just-saved draft is visible at the
/// top), then the server rows.
///
/// A local draft is skipped when
/// - its uploaded server copy has synced back (its stable
///   `server_message_id` matches a server draft's RFC Message-ID) —
///   the server row then represents it, no duplicate;
/// - it IS a synced server draft row (its id matches a server
///   draft's local message id — the adopted-copy row created when a
///   server draft is edited in place), or its payload id names that
///   row / RFC Message-ID;
/// - it carries no server-copy link at all (pre-migration rows and
///   restored snapshots) and a synced server draft has the same
///   subject — the existing duplicated-data case, matched
///   one-to-one so a second same-subject local draft still lists;
///   or
/// - its list id (its thread id for replies, its own draft id for
///   new mail) already has a row — the Drafts folder shows one row
///   per thread and `drafts.forThread` resolves the local draft.
pub fn merge_draft_folder_rows(
    local: &[DraftRecord],
    server_thread_ids: &[String],
    server_refs: &[ServerDraftRef],
) -> Vec<String> {
    let uploaded: std::collections::HashSet<String> = server_refs
        .iter()
        .filter_map(|r| r.rfc_message_id.as_deref())
        .map(normalize_rfc_id)
        .filter(|s| !s.is_empty())
        .collect();
    // normalized RFC -> server ref index (Message-ID fallback key).
    let mut rfc_index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut row_index: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut subject_index: std::collections::HashMap<String, Vec<usize>> =
        std::collections::HashMap::new();
    for (idx, r) in server_refs.iter().enumerate() {
        row_index.insert(r.message_id.clone(), idx);
        if let Some(rfc) = r.rfc_message_id.as_deref() {
            let key = normalize_rfc_id(rfc);
            if !key.is_empty() {
                rfc_index.insert(key, idx);
            }
        }
        if let Some(subject) = r.subject.as_deref() {
            let key = normalize_subject(subject);
            if !key.is_empty() {
                subject_index.entry(key).or_default().push(idx);
            }
        }
    }
    // Server refs already consumed by a dedupe match: each synced
    // server draft hides at most one local row.
    let mut consumed_refs: std::collections::HashSet<usize> = std::collections::HashSet::new();
    let mut out: Vec<String> = Vec::new();
    let mut seen: std::collections::HashSet<String> = server_thread_ids.iter().cloned().collect();
    for draft in local {
        // Adopted-copy row: the local row's id IS the server draft's
        // local message id (editing a server draft in place).
        if let Some(&idx) = row_index.get(&draft.id) {
            consumed_refs.insert(idx);
            continue;
        }
        if let Some(server_id) = draft.server_message_id.as_deref() {
            if uploaded.contains(&normalize_rfc_id(server_id)) {
                continue;
            }
        }
        // Message-ID fallback: the draft id (or its payload id) names a
        // synced server draft's RFC Message-ID directly.
        let id_rfc_hit = rfc_index
            .get(&normalize_rfc_id(&draft.id))
            .or_else(|| {
                draft
                    .payload
                    .id
                    .as_deref()
                    .and_then(|pid| rfc_index.get(&normalize_rfc_id(pid)))
            })
            .or_else(|| {
                draft
                    .payload
                    .id
                    .as_deref()
                    .and_then(|pid| row_index.get(pid))
            });
        if let Some(&idx) = id_rfc_hit {
            consumed_refs.insert(idx);
            continue;
        }
        // Existing duplicated data: unlinked local rows (NULL
        // server identity) whose uploaded copy already synced back.
        // Subject match, one-to-one, so a distinct second draft with
        // the same subject stays listed.
        if draft.server_message_id.is_none() {
            let subject_key = normalize_subject(&draft.payload.subject);
            if !subject_key.is_empty() {
                if let Some(candidates) = subject_index.get(&subject_key) {
                    if let Some(&idx) = candidates.iter().find(|i| !consumed_refs.contains(i)) {
                        consumed_refs.insert(idx);
                        continue;
                    }
                }
            }
        }
        let list_id = draft
            .thread_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(draft.id.as_str())
            .to_string();
        if seen.contains(&list_id) {
            continue;
        }
        seen.insert(list_id.clone());
        out.push(list_id);
    }
    out.extend(server_thread_ids.iter().cloned());
    out
}

/// Whether a local draft row and a synced Drafts-folder row are the same
/// draft: same RFC Message-ID (the stable link the upload stamps), the local
/// row IS the adopted server row, or its payload id names the server row or
/// Message-ID. This is the one pairing rule for the thread view, so a draft
/// renders exactly once however it was opened or saved.
pub fn draft_matches_server_ref(local: &DraftRecord, server: &ServerDraftRef) -> bool {
    if local.id == server.message_id {
        return true;
    }
    let server_key = server
        .rfc_message_id
        .as_deref()
        .map(normalize_rfc_id)
        .filter(|k| !k.is_empty());
    let names_server = |candidate: &str| {
        candidate == server.message_id
            || server_key
                .as_deref()
                .is_some_and(|k| normalize_rfc_id(candidate) == k)
    };
    if let (Some(key), Some(own)) = (server_key.as_deref(), local.server_message_id.as_deref()) {
        if normalize_rfc_id(own) == key {
            return true;
        }
    }
    local.payload.id.as_deref().is_some_and(names_server)
}

fn require_nonempty(field: &str, value: &str) -> StorageResult<()> {
    if value.trim().is_empty() {
        return Err(StorageError::InvalidInput(format!(
            "{field} must not be empty"
        )));
    }
    Ok(())
}

impl Storage {
    /// Inserts or updates a draft by id, serializing its CreateDraftData
    /// payload. An empty updated_at is filled with the current time.
    pub fn upsert_draft(&self, draft: &DraftRecord) -> StorageResult<()> {
        if draft.id.trim().is_empty() {
            return Err(StorageError::InvalidInput(
                "draft.id must not be empty".into(),
            ));
        }
        if draft.account_id.trim().is_empty() {
            return Err(StorageError::InvalidInput(
                "draft.account_id must not be empty".into(),
            ));
        }
        let updated_at = if draft.updated_at.is_empty() {
            now_iso8601()
        } else {
            draft.updated_at.clone()
        };
        let conn = self.lock()?;
        // Ownership guard: a client-supplied id must never overwrite a
        // draft owned by another account (audit R2 P1-11).
        let owner: Option<String> = conn
            .query_row(
                "SELECT account_id FROM drafts WHERE id = ?1",
                params![draft.id],
                |row| row.get(0),
            )
            .ok();
        if let Some(owner_id) = owner {
            if owner_id != draft.account_id {
                return Err(StorageError::InvalidInput(
                    "draft id belongs to another account".into(),
                ));
            }
        }
        conn.execute(
            "INSERT INTO drafts(id, account_id, thread_id, payload_json, updated_at, server_message_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
             ON CONFLICT(id) DO UPDATE SET \
                 account_id = excluded.account_id, \
                 thread_id = excluded.thread_id, \
                 payload_json = excluded.payload_json, \
                 updated_at = excluded.updated_at, \
                 server_message_id = COALESCE(excluded.server_message_id, drafts.server_message_id)",
            params![
                draft.id,
                draft.account_id,
                draft.thread_id,
                serde_json::to_string(&draft.payload)?,
                updated_at,
                draft.server_message_id,
            ],
        )?;
        Ok(())
    }

    /// Fetches one draft by id within an account, or None.
    pub fn get_draft(
        &self,
        account_id: &str,
        draft_id: &str,
    ) -> StorageResult<Option<DraftRecord>> {
        require_nonempty("account_id", account_id)?;
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {DRAFT_COLUMNS} FROM drafts WHERE account_id = ?1 AND id = ?2"
        ))?;
        let mut rows = stmt.query(params![account_id, draft_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(draft_from_parts(row_parts(row)?)?)),
            None => Ok(None),
        }
    }

    /// Lists drafts for an account, most recently updated first.
    pub fn list_drafts(&self, account_id: &str) -> StorageResult<Vec<DraftRecord>> {
        self.list_drafts_where(
            &format!(
                "SELECT {DRAFT_COLUMNS} FROM drafts WHERE account_id = ?1 \
                 ORDER BY updated_at DESC, id ASC"
            ),
            account_id,
        )
    }

    /// Lists drafts belonging to one thread (reply drafts), most recently
    /// updated first.
    pub fn list_thread_drafts(
        &self,
        account_id: &str,
        thread_id: &str,
    ) -> StorageResult<Vec<DraftRecord>> {
        require_nonempty("account_id", account_id)?;
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {DRAFT_COLUMNS} FROM drafts WHERE account_id = ?1 AND thread_id = ?2 \
             ORDER BY updated_at DESC, id ASC"
        ))?;
        let parts: Vec<DraftRow> = stmt
            .query_map(params![account_id, thread_id], row_parts)?
            .collect::<Result<Vec<DraftRow>, rusqlite::Error>>()?;
        drop(stmt);
        parts.into_iter().map(draft_from_parts).collect()
    }

    /// Lists synced server draft messages for an account (messages in
    /// the Drafts folder), newest first.
    pub fn list_server_drafts(&self, account_id: &str) -> StorageResult<Vec<ServerDraftRef>> {
        require_nonempty("account_id", account_id)?;
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, thread_id, message_id, subject FROM messages \
             WHERE account_id = ?1 AND (draft = 1 OR moved_to = 'DRAFT') \
             ORDER BY received_at DESC, id ASC",
        )?;
        let rows = stmt
            .query_map(params![account_id], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                ))
            })?
            .collect::<Result<Vec<(String, String, Option<String>, Option<String>)>, rusqlite::Error>>()?;
        drop(stmt);
        Ok(rows
            .into_iter()
            .map(
                |(message_id, thread_id, rfc_message_id, subject)| ServerDraftRef {
                    message_id,
                    thread_id,
                    rfc_message_id,
                    subject,
                },
            )
            .collect())
    }

    /// Finds a synced server draft's RFC Message-ID by exact subject
    /// match (newest first). Fallback identity for pre-migration local
    /// drafts that carry no `server_message_id`: rows created before
    /// migration 0011 have NULL identity, and their uploaded server
    /// copy can only be located by subject.
    pub fn find_server_draft_rfc_by_subject(
        &self,
        account_id: &str,
        subject: &str,
    ) -> StorageResult<Option<String>> {
        let subject = subject.trim();
        if subject.is_empty() {
            return Ok(None);
        }
        require_nonempty("account_id", account_id)?;
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT message_id FROM messages \
             WHERE account_id = ?1 AND (draft = 1 OR moved_to = 'DRAFT') \
             AND message_id IS NOT NULL AND TRIM(subject) = ?2 \
             ORDER BY received_at DESC, id ASC LIMIT 1",
        )?;
        let mut rows = stmt.query(params![account_id, subject])?;
        match rows.next()? {
            Some(row) => Ok(row.get::<_, Option<String>>(0)?),
            None => Ok(None),
        }
    }

    /// Resolves every local row that represents the same draft as
    /// `draft_id` (which may be a local `draft_…` id, a restored
    /// snapshot id, or a synced server message row id) plus the
    /// server-copy identity to expunge. Used when a draft is sent or
    /// discarded from either list row: consuming only the clicked id
    /// left the linked local/server duplicate behind, where it
    /// resurfaced as a second, sendable Drafts row.
    ///
    /// Linkage, in order: the exact local row; the synced server
    /// draft row when the id IS a message id; any local row sharing
    /// the resolved stable `server_message_id`; for rows with no
    /// stored identity, the subject-matched synced copy; and any
    /// `draft_restored_…` snapshot rows for the same draft (payload
    /// id naming the consumed draft/server row, or — with an exact
    /// local payload at hand — the same subject and recipients).
    pub fn draft_family(&self, account_id: &str, draft_id: &str) -> StorageResult<DraftFamily> {
        require_nonempty("account_id", account_id)?;
        let mut family = DraftFamily::default();
        if draft_id.trim().is_empty() {
            return Ok(family);
        }
        let locals = self.list_drafts(account_id)?;
        let exact = locals.iter().find(|d| d.id == draft_id);
        let server_row = match self.get_message_for_account(account_id, draft_id)? {
            Some(row) if row.draft || row.moved_to.as_deref() == Some("DRAFT") => Some(row),
            _ => None,
        };
        let mut rfc = exact
            .and_then(|d| d.server_message_id.clone())
            .or_else(|| server_row.as_ref().and_then(|r| r.message_id.clone()));
        let fallback_subject = exact
            .map(|d| d.payload.subject.clone())
            .or_else(|| server_row.as_ref().and_then(|r| r.subject.clone()));
        if rfc.is_none() {
            if let Some(subject) = fallback_subject.as_deref() {
                rfc = self.find_server_draft_rfc_by_subject(account_id, subject)?;
            }
        }
        family.server_rfc_id = rfc.clone();
        family.server_message_row_id = server_row.as_ref().map(|r| r.id.clone());
        if let Some(rfc) = rfc.as_deref() {
            family.server_message_row_ids = self.draft_mirror_row_ids(account_id, rfc)?;
        }
        if let Some(id) = family.server_message_row_id.clone() {
            if !family.server_message_row_ids.contains(&id) {
                family.server_message_row_ids.push(id);
            }
        }
        let rfc_key = rfc.as_deref().map(normalize_rfc_id);
        let exact_to = exact.map(|d| normalize_subject(&d.payload.to));
        let subject_key = fallback_subject.as_deref().map(normalize_subject);
        for local in &locals {
            let mut linked = local.id == draft_id;
            if !linked {
                if let (Some(key), Some(own)) =
                    (rfc_key.as_deref(), local.server_message_id.as_deref())
                {
                    linked = normalize_rfc_id(own) == key;
                }
            }
            if !linked && local.id.starts_with("draft_restored_") {
                let payload_id = local.payload.id.as_deref().unwrap_or_default();
                linked = payload_id == draft_id
                    || family
                        .server_message_row_id
                        .as_deref()
                        .is_some_and(|row_id| payload_id == row_id)
                    || match (subject_key.as_deref(), exact_to.as_deref()) {
                        (Some(subject), Some(to)) if !subject.is_empty() => {
                            normalize_subject(&local.payload.subject) == subject
                                && normalize_subject(&local.payload.to) == to
                        }
                        // No exact local payload (send by server id):
                        // the enqueue snapshot in the restored row
                        // still names this draft by subject — unless
                        // its payload id names a different draft.
                        (Some(subject), None) if !subject.is_empty() => {
                            (payload_id.is_empty() || payload_id == draft_id)
                                && normalize_subject(&local.payload.subject) == subject
                        }
                        _ => false,
                    };
            }
            if linked && !family.local_draft_ids.contains(&local.id) {
                family.local_draft_ids.push(local.id.clone());
            }
        }
        Ok(family)
    }

    /// Drafts-folder row count (sidebar badge): distinct synced
    /// server-draft threads merged with local-only drafts, deduped
    /// by uploaded Message-ID — the same merge the folder list shows.
    pub fn draft_folder_count(&self, account_id: &str) -> StorageResult<u64> {
        let local = self.list_drafts(account_id)?;
        let hidden = self.pending_draft_delete_rfcs(account_id)?;
        let refs: Vec<ServerDraftRef> = self
            .list_server_drafts(account_id)?
            .into_iter()
            .filter(|r| {
                !r.rfc_message_id
                    .as_deref()
                    .is_some_and(|rfc| hidden.contains(&normalize_rfc_id(rfc)))
            })
            .collect();
        let mut thread_ids: Vec<String> = refs.iter().map(|r| r.thread_id.clone()).collect();
        thread_ids.sort();
        thread_ids.dedup();
        Ok(merge_draft_folder_rows(&local, &thread_ids, &refs).len() as u64)
    }

    /// Row ids of every synced Drafts-folder message carrying this RFC
    /// Message-ID (angle brackets and case ignored).
    pub fn draft_mirror_row_ids(
        &self,
        account_id: &str,
        rfc_message_id: &str,
    ) -> StorageResult<Vec<String>> {
        let key = normalize_rfc_id(rfc_message_id);
        if key.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id FROM messages \
             WHERE account_id = ?1 AND (draft = 1 OR moved_to = 'DRAFT') \
               AND message_id IS NOT NULL AND lower(trim(message_id, '<> ')) = ?2 \
             ORDER BY received_at DESC, id ASC",
        )?;
        let ids = stmt
            .query_map(params![account_id, key], |row| row.get::<_, String>(0))?
            .collect::<Result<Vec<String>, rusqlite::Error>>()?;
        Ok(ids)
    }

    /// Normalised Message-IDs of discarded drafts: every draft whose server copy
    /// removal is still queued, plus every tombstoned one (a discarded or sent
    /// draft, kept after its `deleteDraft` finished so a late sync cannot bring
    /// the copy back). Their synced mirror rows are hidden everywhere (thread
    /// view, Drafts folder, badge, list pencil) and dropped on ingest, so a
    /// discard stays discarded. A removal that went `dead` is not listed: a copy
    /// that could never be removed becomes visible (and discardable) again.
    pub fn pending_draft_delete_rfcs(
        &self,
        account_id: &str,
    ) -> StorageResult<std::collections::HashSet<String>> {
        require_nonempty("account_id", account_id)?;
        let conn = self.lock()?;
        hidden_draft_keys(&conn, account_id)
    }

    /// Removes every mirror row (a Drafts-folder `messages` copy) of a discarded
    /// draft and refreshes the thread summaries they belonged to. Heals rows that
    /// slipped in before the tombstone existed or after the local cleanup ran.
    /// Server drafts created elsewhere carry no tombstone and are never touched.
    /// Returns the number of rows removed.
    pub fn purge_discarded_draft_mirrors(&self, account_id: &str) -> StorageResult<u64> {
        require_nonempty("account_id", account_id)?;
        let keys = self.pending_draft_delete_rfcs(account_id)?;
        let mut removed = 0;
        for key in keys {
            removed += self.delete_draft_mirror_rows(account_id, &key)?;
        }
        Ok(removed)
    }

    fn list_drafts_where(&self, sql: &str, key: &str) -> StorageResult<Vec<DraftRecord>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(sql)?;
        let parts: Vec<DraftRow> = stmt
            .query_map(params![key], row_parts)?
            .collect::<Result<Vec<DraftRow>, rusqlite::Error>>()?;
        drop(stmt);
        parts.into_iter().map(draft_from_parts).collect()
    }

    /// Deletes a draft by id within an account. Returns whether a row was deleted.
    pub fn delete_draft(&self, account_id: &str, draft_id: &str) -> StorageResult<bool> {
        require_nonempty("account_id", account_id)?;
        let conn = self.lock()?;
        let deleted = conn.execute(
            "DELETE FROM drafts WHERE account_id = ?1 AND id = ?2",
            params![account_id, draft_id],
        )?;
        Ok(deleted > 0)
    }
}

/// Normalised Message-IDs hidden from every draft view: tombstones (minus
/// removals that went `dead`) and removals still queued. One definition shared by
/// the thread view, the Drafts folder, the badge, the list summaries and ingest.
pub(crate) fn hidden_draft_keys(
    conn: &rusqlite::Connection,
    account_id: &str,
) -> StorageResult<std::collections::HashSet<String>> {
    let mut keys = std::collections::HashSet::new();
    let mut stmt = conn.prepare(
        "SELECT d.rfc_key FROM discarded_drafts d \
         WHERE d.account_id = ?1 AND NOT EXISTS ( \
             SELECT 1 FROM outbox o \
             WHERE o.account_id = d.account_id AND o.kind = 'deleteDraft' \
               AND o.state = 'dead' AND o.message_id IS NOT NULL \
               AND lower(trim(o.message_id, '<> ')) = d.rfc_key) \
         UNION \
         SELECT message_id FROM outbox \
         WHERE account_id = ?1 AND kind = 'deleteDraft' \
           AND state IN ('queued', 'sending', 'failed', 'uncertain') \
           AND message_id IS NOT NULL",
    )?;
    let rows = stmt.query_map(params![account_id], |row| row.get::<_, String>(0))?;
    for row in rows {
        keys.insert(normalize_rfc_id(&row?));
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_core::CreateDraftData;

    fn record(id: &str, thread_id: Option<&str>, server_id: Option<&str>) -> DraftRecord {
        DraftRecord {
            id: id.to_string(),
            account_id: "acc-1".to_string(),
            thread_id: thread_id.map(str::to_string),
            payload: CreateDraftData {
                to: "bob@example.com".to_string(),
                cc: None,
                bcc: None,
                subject: "S".to_string(),
                message: "M".to_string(),
                attachments: None,
                id: Some(id.to_string()),
                thread_id: thread_id.map(str::to_string),
                from_email: None,
                in_reply_to: None,
                references: None,
                reply_to_message_id: None,
                is_forward: None,
                is_emayl_suggestion: None,
            },
            updated_at: "2026-01-01T00:00:00Z".to_string(),
            server_message_id: server_id.map(str::to_string),
        }
    }

    fn server_ref(thread: &str, rfc: Option<&str>) -> ServerDraftRef {
        server_ref_with_subject(thread, rfc, None)
    }

    fn server_ref_with_subject(
        thread: &str,
        rfc: Option<&str>,
        subject: Option<&str>,
    ) -> ServerDraftRef {
        ServerDraftRef {
            message_id: format!("mb-1-{thread}"),
            thread_id: thread.to_string(),
            rfc_message_id: rfc.map(str::to_string),
            subject: subject.map(str::to_string),
        }
    }

    #[test]
    fn merge_includes_local_only_drafts_first() {
        let local = vec![
            record("draft-new", None, None),
            record("draft-reply", Some("thread-a"), None),
        ];
        let server_threads = vec!["thread-seeded".to_string()];
        let merged = merge_draft_folder_rows(&local, &server_threads, &[]);
        assert_eq!(merged, vec!["draft-new", "thread-a", "thread-seeded"]);
    }

    #[test]
    fn merge_skips_uploaded_local_draft_once_server_copy_syncs() {
        // Local draft uploaded with stable Message-ID <up@x>; the synced
        // server copy carries the same header Message-ID in thread
        // "up@x" (its own root). The local row must not duplicate it.
        let local = vec![record("draft-up", None, Some("<up@x>"))];
        let server_threads = vec!["up@x".to_string()];
        let refs = vec![server_ref("up@x", Some("<UP@x>"))];
        let merged = merge_draft_folder_rows(&local, &server_threads, &refs);
        assert_eq!(merged, vec!["up@x"]);
    }

    /// Existing duplicated data: a pre-link local row (NULL
    /// `server_message_id`) whose uploaded copy already synced back
    /// must list once — the server row represents it. The match is
    /// one-to-one: a second local draft with the same subject stays.
    #[test]
    fn merge_skips_unlinked_local_by_subject_once_server_copy_syncs() {
        let mut first = record("draft-old", None, None);
        first.payload.subject = "Follow up".to_string();
        let mut second = record("draft-other", None, None);
        second.payload.subject = "Follow up".to_string();
        let local = vec![first, second];
        let server_threads = vec!["thread-up".to_string()];
        let refs = vec![server_ref_with_subject(
            "thread-up",
            Some("<up@x>"),
            Some("follow up "),
        )];
        let merged = merge_draft_folder_rows(&local, &server_threads, &refs);
        assert_eq!(merged, vec!["draft-other", "thread-up"]);
    }

    /// A linked local draft whose minted copy has not synced yet is
    /// NOT hidden behind an unrelated same-subject server draft:
    /// subject fallback applies only to rows with no stored link.
    #[test]
    fn merge_keeps_linked_local_when_only_subject_matches() {
        let mut draft = record("draft-new", None, Some("<minted@x>"));
        draft.payload.subject = "Seeded".to_string();
        let local = vec![draft];
        let server_threads = vec!["thread-seeded".to_string()];
        let refs = vec![server_ref_with_subject(
            "thread-seeded",
            Some("<seeded@x>"),
            Some("Seeded"),
        )];
        let merged = merge_draft_folder_rows(&local, &server_threads, &refs);
        assert_eq!(merged, vec!["draft-new", "thread-seeded"]);
    }

    /// Adopted-copy rows (local id IS the synced server message id)
    /// and Message-ID-named payloads dedupe against their server row.
    #[test]
    fn merge_skips_adopted_server_row_and_rfc_named_payload() {
        let adopted = record("mb-1-thread-a", None, None);
        let mut payload_named = record("draft-x", None, None);
        payload_named.payload.id = Some("<up@x>".to_string());
        let local = vec![adopted, payload_named];
        let server_threads = vec!["thread-a".to_string(), "thread-up".to_string()];
        let refs = vec![
            server_ref("thread-a", Some("<a@x>")),
            server_ref("thread-up", Some("<UP@x>")),
        ];
        let merged = merge_draft_folder_rows(&local, &server_threads, &refs);
        assert_eq!(merged, vec!["thread-a", "thread-up"]);
    }

    #[test]
    fn merge_skips_thread_already_listed_and_duplicate_local_threads() {
        let local = vec![
            record("draft-1", Some("thread-a"), None),
            record("draft-2", Some("thread-a"), None),
            record("draft-3", Some("thread-seeded"), None),
        ];
        let server_threads = vec!["thread-seeded".to_string()];
        let merged = merge_draft_folder_rows(&local, &server_threads, &[]);
        assert_eq!(merged, vec!["thread-a", "thread-seeded"]);
    }

    #[test]
    fn draft_folder_count_includes_local_drafts_deduped_by_thread() {
        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&crate::records::AccountRecord::new(
                "acc-1",
                "alice@example.com",
                "imap",
            ))
            .expect("account");
        assert_eq!(storage.draft_folder_count("acc-1").expect("zero"), 0);
        storage
            .upsert_draft(&record("draft-1", None, None))
            .expect("draft 1");
        storage
            .upsert_draft(&record("draft-2", Some("thread-a"), None))
            .expect("draft 2");
        storage
            .upsert_draft(&record("draft-3", Some("thread-a"), None))
            .expect("draft 3 same thread");
        assert_eq!(
            storage.draft_folder_count("acc-1").expect("count"),
            2,
            "one row per new draft id + one per reply thread"
        );
    }

    #[test]
    fn upsert_preserves_server_message_id_when_update_omits_it() {
        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&crate::records::AccountRecord::new(
                "acc-1",
                "alice@example.com",
                "imap",
            ))
            .expect("account");
        let mut draft = record("draft-1", None, Some("<up@x>"));
        storage.upsert_draft(&draft).expect("insert");
        draft.payload.subject = "edited".to_string();
        draft.server_message_id = None;
        storage.upsert_draft(&draft).expect("update");
        let fetched = storage
            .get_draft("acc-1", "draft-1")
            .expect("get")
            .expect("row");
        assert_eq!(fetched.payload.subject, "edited");
        assert_eq!(
            fetched.server_message_id.as_deref(),
            Some("<up@x>"),
            "stable server identity survives payload-only updates"
        );
    }

    fn seed_account_with_drafts_mailbox(storage: &Storage) {
        storage
            .upsert_account(&crate::records::AccountRecord::new(
                "acc-1",
                "alice@example.com",
                "imap",
            ))
            .expect("account");
        let mut inbox = mail_core::Mailbox::new("mb-inbox", "acc-1", "INBOX", 1);
        inbox.special_use = Some("\\Inbox".to_string());
        storage.upsert_mailbox(&inbox).expect("inbox");
        let mut drafts = mail_core::Mailbox::new("mb-drafts", "acc-1", "Drafts", 1);
        drafts.special_use = Some("\\Drafts".to_string());
        storage.upsert_mailbox(&drafts).expect("drafts");
    }

    fn message(id: &str, rfc: &str, draft: bool) -> mail_core::ParsedMessage {
        mail_core::ParsedMessage {
            id: id.to_string(),
            subject: "Hello".to_string(),
            sender: mail_core::Participant::from_email("alice@example.com"),
            received_on: "2026-12-01T10:00:00Z".to_string(),
            body: "body".to_string(),
            message_id: Some(rfc.to_string()),
            is_draft: draft.then_some(true),
            ..Default::default()
        }
    }

    #[test]
    fn delete_draft_mirror_rows_removes_every_draft_copy_only() {
        let storage = Storage::open_in_memory().expect("open");
        seed_account_with_drafts_mailbox(&storage);
        // Two mirror rows of one draft (replaced copy + re-upload), differing
        // only in bracket/case form, plus a delivered message and another draft.
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-drafts",
                "t-1",
                1,
                &message("d-1", "<Same@x>", true),
            )
            .expect("d1");
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-drafts",
                "t-1",
                2,
                &message("d-2", "same@x", true),
            )
            .expect("d2");
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-drafts",
                "t-2",
                3,
                &message("d-3", "<other@x>", true),
            )
            .expect("other draft");
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-inbox",
                "t-1",
                4,
                &message("m-1", "<same@x>", false),
            )
            .expect("delivered");
        assert_eq!(
            storage
                .draft_mirror_row_ids("acc-1", "<SAME@x>")
                .expect("ids")
                .len(),
            2
        );
        assert_eq!(
            storage
                .delete_draft_mirror_rows("acc-1", "<same@x>")
                .expect("delete"),
            2
        );
        assert!(storage.get_message("d-1").expect("get").is_none());
        assert!(storage.get_message("d-2").expect("get").is_none());
        assert!(
            storage.get_message("d-3").expect("get").is_some(),
            "other draft kept"
        );
        assert!(
            storage.get_message("m-1").expect("get").is_some(),
            "delivered mail kept"
        );
        // t-2 had only the other draft: untouched; t-1 keeps its message.
        assert_eq!(
            storage
                .delete_draft_mirror_rows("acc-1", "")
                .expect("empty"),
            0
        );
        assert_eq!(
            storage
                .delete_draft_mirror_rows("acc-1", "<none@x>")
                .expect("none"),
            0
        );
        // Other accounts are never touched.
        assert_eq!(
            storage
                .delete_draft_mirror_rows("acc-2", "<other@x>")
                .expect("acc"),
            0
        );
        assert!(storage.get_message("d-3").expect("get").is_some());
    }

    #[test]
    fn hidden_draft_ids_list_live_and_finished_removals() {
        let storage = Storage::open_in_memory().expect("open");
        seed_account_with_drafts_mailbox(&storage);
        let enqueue = |rfc: &str| {
            let meta = crate::EnqueueMeta {
                account_id: Some("acc-1".to_string()),
                kind: Some("deleteDraft".to_string()),
                message_id: Some(rfc.to_string()),
                ..crate::EnqueueMeta::default()
            };
            storage
                .enqueue_with_meta(
                    &format!("{{\"kind\":\"deleteDraft\",\"accountId\":\"acc-1\",\"messageId\":\"{rfc}\"}}"),
                    "",
                    &meta,
                )
                .expect("enqueue")
        };
        enqueue("<live@x>");
        let done = enqueue("<done@x>");
        storage.mark_sent(done).expect("mark sent");
        let pending = storage.pending_draft_delete_rfcs("acc-1").expect("pending");
        assert!(pending.contains("live@x"));
        assert!(
            pending.contains("done@x"),
            "a finished removal stays tombstoned so a late sync cannot bring the copy back"
        );
    }

    fn enqueue_draft_op(storage: &Storage, kind: &str, rfc: &str) -> i64 {
        let meta = crate::EnqueueMeta {
            account_id: Some("acc-1".to_string()),
            kind: Some(kind.to_string()),
            message_id: Some(rfc.to_string()),
            ..crate::EnqueueMeta::default()
        };
        storage
            .enqueue_with_meta(
                &format!("{{\"kind\":\"{kind}\",\"accountId\":\"acc-1\",\"messageId\":\"{rfc}\"}}"),
                "",
                &meta,
            )
            .expect("enqueue")
    }

    fn ingest_draft_mirror(storage: &Storage, id: &str, rfc: &str, uid: u64) -> Vec<bool> {
        let parsed = message(id, rfc, true);
        let record = crate::records::MessageRecord::from_parsed(
            "acc-1",
            "mb-drafts",
            "t-1".to_string(),
            uid,
            &parsed,
        )
        .expect("record");
        storage
            .ingest_batch(&[crate::records::IngestMessage {
                record,
                ..Default::default()
            }])
            .expect("ingest")
    }

    fn seed_inbox_message(storage: &Storage) {
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-inbox",
                "t-1",
                1,
                &message("orig", "<orig@x>", false),
            )
            .expect("original");
    }

    fn list_has_draft(storage: &Storage) -> bool {
        storage
            .summaries_for_threads(&[("acc-1".to_string(), "t-1".to_string(), None)])
            .expect("summaries")
            .remove(0)
            .expect("summary")
            .has_draft
    }

    /// The exact race from the field: the draft is saved (append), its server copy
    /// is synced down, the draft is discarded (delete sent) and a sync that began
    /// earlier delivers the copy afterwards. The late mirror row must not survive.
    #[test]
    fn sync_after_discard_does_not_resurrect_the_mirror_row() {
        let storage = Storage::open_in_memory().expect("open");
        seed_account_with_drafts_mailbox(&storage);
        seed_inbox_message(&storage);
        enqueue_draft_op(&storage, "appendDraft", "<late@emayler.com>");
        assert_eq!(
            ingest_draft_mirror(&storage, "DRAFT-12", "<late@emayler.com>", 12),
            [true]
        );
        assert!(list_has_draft(&storage), "saved draft shows the pencil");
        // Discard: the removal is queued, local cleanup runs, then the op is sent.
        let op = enqueue_draft_op(&storage, "deleteDraft", "<late@emayler.com>");
        storage
            .delete_draft_mirror_rows("acc-1", "<late@emayler.com>")
            .expect("cleanup");
        storage.mark_sent(op).expect("sent");
        // The in-flight sync lands now.
        assert_eq!(
            ingest_draft_mirror(&storage, "DRAFT-12", "<late@emayler.com>", 12),
            [false]
        );
        assert!(storage.get_message("DRAFT-12").expect("get").is_none());
        assert!(!list_has_draft(&storage));
        assert!(storage
            .list_server_drafts("acc-1")
            .expect("list")
            .is_empty());
    }

    /// A row that already slipped in (the installed build's state) is hidden at
    /// once and removed by the purge, while a server draft made elsewhere stays.
    #[test]
    fn purge_heals_stale_discarded_rows_and_keeps_foreign_server_drafts() {
        let storage = Storage::open_in_memory().expect("open");
        seed_account_with_drafts_mailbox(&storage);
        seed_inbox_message(&storage);
        ingest_draft_mirror(&storage, "DRAFT-12", "<ours@emayler.com>", 12);
        ingest_draft_mirror(&storage, "DRAFT-13", "<theirs@other-client>", 13);
        let op = enqueue_draft_op(&storage, "deleteDraft", "<ours@emayler.com>");
        storage.mark_sent(op).expect("sent");
        // No pending op any more, yet the discarded copy is hidden everywhere.
        let refs = storage.list_server_drafts("acc-1").expect("list");
        assert_eq!(refs.len(), 2, "rows exist until purged");
        assert!(storage
            .pending_draft_delete_rfcs("acc-1")
            .expect("hidden")
            .contains("ours@emayler.com"));
        assert_eq!(
            storage
                .purge_discarded_draft_mirrors("acc-1")
                .expect("purge"),
            1
        );
        assert!(storage.get_message("DRAFT-12").expect("get").is_none());
        assert!(
            storage.get_message("DRAFT-13").expect("get").is_some(),
            "a draft created in another mail client is a real server draft"
        );
        assert!(list_has_draft(&storage), "the foreign draft still counts");
        assert_eq!(
            storage
                .purge_discarded_draft_mirrors("acc-1")
                .expect("again"),
            0
        );
    }

    /// The list pencil and the thread view read one definition of "the drafts of
    /// this thread": hidden mirror rows never count, local drafts always do.
    #[test]
    fn list_has_draft_agrees_with_hidden_and_local_drafts() {
        let storage = Storage::open_in_memory().expect("open");
        seed_account_with_drafts_mailbox(&storage);
        seed_inbox_message(&storage);
        ingest_draft_mirror(&storage, "DRAFT-12", "<ours@emayler.com>", 12);
        assert!(list_has_draft(&storage));
        // Removal queued but not yet run: the thread view hides the row, so must the list.
        enqueue_draft_op(&storage, "deleteDraft", "<ours@emayler.com>");
        assert!(!list_has_draft(&storage));
        // A local draft of the thread (no server copy yet) is shown by the thread view.
        let mut local = record("draft_local", Some("t-1"), None);
        local.account_id = "acc-1".to_string();
        storage.upsert_draft(&local).expect("local draft");
        assert!(list_has_draft(&storage));
        storage
            .delete_draft("acc-1", "draft_local")
            .expect("delete");
        assert!(!list_has_draft(&storage));
    }

    /// Saving the same draft again after a discard lifts the tombstone.
    #[test]
    fn re_uploading_a_discarded_message_id_lifts_the_tombstone() {
        let storage = Storage::open_in_memory().expect("open");
        seed_account_with_drafts_mailbox(&storage);
        seed_inbox_message(&storage);
        let op = enqueue_draft_op(&storage, "deleteDraft", "<again@x>");
        storage.mark_sent(op).expect("sent");
        enqueue_draft_op(&storage, "appendDraft", "<again@x>");
        assert_eq!(
            ingest_draft_mirror(&storage, "DRAFT-5", "<again@x>", 5),
            [true]
        );
        assert!(list_has_draft(&storage));
    }

    /// A removal that went dead never completed: the copy is still on the server
    /// and must show up (and be discardable) again.
    #[test]
    fn dead_removal_does_not_hide_the_server_copy() {
        let storage = Storage::open_in_memory().expect("open");
        seed_account_with_drafts_mailbox(&storage);
        seed_inbox_message(&storage);
        let op = enqueue_draft_op(&storage, "deleteDraft", "<stuck@x>");
        storage.mark_dead(op).expect("dead");
        assert_eq!(
            ingest_draft_mirror(&storage, "DRAFT-6", "<stuck@x>", 6),
            [true]
        );
        assert!(list_has_draft(&storage));
    }

    #[test]
    fn draft_matches_server_ref_pairs_by_message_id_row_id_or_payload_id() {
        let server = ServerDraftRef {
            message_id: "mb-drafts-1-9".to_string(),
            thread_id: "t".to_string(),
            rfc_message_id: Some("<Abc@x>".to_string()),
            subject: None,
        };
        // Same Message-ID, any bracket/case form.
        assert!(draft_matches_server_ref(
            &record("d1", None, Some("abc@X")),
            &server
        ));
        // The local row IS the adopted server row.
        assert!(draft_matches_server_ref(
            &record("mb-drafts-1-9", None, None),
            &server
        ));
        // Payload id naming the server row or Message-ID.
        let mut named = record("d2", None, None);
        named.payload.id = Some("<abc@x>".to_string());
        assert!(draft_matches_server_ref(&named, &server));
        // Different draft, even with the same subject: no pairing.
        let mut other = record("d3", None, Some("<different@x>"));
        other.payload.subject = "S".to_string();
        assert!(!draft_matches_server_ref(&other, &server));
        // An unlinked draft with no matching id never pairs.
        assert!(!draft_matches_server_ref(
            &record("d4", None, None),
            &server
        ));
    }

    #[test]
    fn draft_family_collects_every_mirror_row() {
        let storage = Storage::open_in_memory().expect("open");
        seed_account_with_drafts_mailbox(&storage);
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-drafts",
                "t-1",
                1,
                &message("d-1", "<fam@x>", true),
            )
            .expect("d1");
        storage
            .upsert_parsed_message(
                "acc-1",
                "mb-drafts",
                "t-1",
                2,
                &message("d-2", "<fam@x>", true),
            )
            .expect("d2");
        storage
            .upsert_draft(&record("draft-1", Some("t-1"), Some("<fam@x>")))
            .expect("local");
        let by_local = storage.draft_family("acc-1", "draft-1").expect("family");
        assert_eq!(by_local.local_draft_ids, vec!["draft-1"]);
        assert_eq!(by_local.server_message_row_ids.len(), 2);
        let by_server = storage.draft_family("acc-1", "d-2").expect("family");
        assert_eq!(by_server.local_draft_ids, vec!["draft-1"]);
        assert_eq!(by_server.server_rfc_id.as_deref(), Some("<fam@x>"));
        assert_eq!(by_server.server_message_row_ids.len(), 2);
    }
}
