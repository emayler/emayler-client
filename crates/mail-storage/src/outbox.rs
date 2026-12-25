use mail_core::OutgoingMessage;
use rusqlite::{params, Row};

use crate::error::{StorageError, StorageResult};
use crate::records::OutboxEntry;
use crate::{format_iso8601_utc, now_iso8601, parse_iso8601_seconds, Storage};

fn entry_from_row(row: &Row<'_>) -> rusqlite::Result<OutboxEntry> {
    Ok(OutboxEntry {
        id: row.get("id")?,
        payload_json: row.get("payload_json")?,
        state: row.get("state")?,
        account_id: row.get("account_id")?,
        kind: row.get("kind")?,
        source_draft_id: row.get("source_draft_id")?,
        message_id: row.get("message_id")?,
        error: row.get("error")?,
        sending_started_at: row.get("sending_started_at")?,
        draft_snapshot_json: row.get("draft_snapshot_json")?,
        attempts: u32::try_from(row.get::<_, i64>("attempts")?).unwrap_or(0),
        next_attempt_at: row.get("next_attempt_at")?,
        created_at: row.get("created_at")?,
    })
}

const OUTBOX_COLUMNS: &str = "id, payload_json, state, account_id, kind, source_draft_id, \
     message_id, error, sending_started_at, draft_snapshot_json, attempts, next_attempt_at, created_at";

/// Bounds a stored outbox error message (secret-free by construction:
/// callers pass transport/storage error text only).
fn bound_error(message: &str) -> String {
    let bounded: String = message.chars().take(500).collect();
    if message.chars().count() > 500 {
        format!("{bounded}…")
    } else {
        bounded
    }
}

/// `error` value on a `held` row that is a scheduled send (no schema change, so an
/// older build can still open the database; it would park such a row as not sent).
pub const SCHEDULED_MARK: &str = "scheduled";
/// A scheduled send released more than this long after its time counts as late.
const SCHEDULED_LATE_GRACE_SECONDS: i64 = 300;
/// Settings key counting scheduled sends that went out late and were not yet announced.
const SCHEDULED_LATE_KEY: &str = "scheduledLateCount";

/// Caller-supplied outbox column overrides for enqueue_with_meta.
#[derive(Debug, Clone, Default)]
pub struct EnqueueMeta {
    /// Owning account (wins over the payload-derived value).
    pub account_id: Option<String>,
    /// Payload kind override (send|move|flagStore).
    pub kind: Option<String>,
    /// Source draft id for sends.
    pub source_draft_id: Option<String>,
    /// Stable Message-ID override.
    pub message_id: Option<String>,
    /// CreateDraftData snapshot JSON for later draft restore.
    pub draft_snapshot_json: Option<String>,
    /// Undo-send window end (ISO 8601 UTC). When set the entry is stored
    /// in state `held` (visible in Outbox, never claimed by the worker)
    /// until `release_due_held` moves it to `queued` at this time.
    pub hold_until: Option<String>,
    /// Marks the `hold_until` entry as a user-scheduled send (send later) rather
    /// than an undo window: it survives restarts instead of being parked as
    /// `closed_before_send`, and is never released before its time.
    pub scheduled: bool,
    /// Local draft rows of `account_id` deleted in the same transaction as
    /// the insert (a send consuming its source draft), so the message is
    /// never both queued and still an editable draft.
    pub consume_drafts: Vec<String>,
}

/// Derives (account_id, kind, source_draft_id, message_id) from a
/// payload document: wrapped sends carry $.accountId + $.sourceDraftId
/// and $.message.{messageId}, flag/move ops carry $.kind + $.accountId,
/// bare sends carry only $.messageId. Anything unprovable stays None.
fn derive_meta(
    payload_json: &str,
) -> (
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
) {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(payload_json) else {
        return (None, None, None, None);
    };
    let text = |v: &serde_json::Value, key: &str| -> Option<String> {
        v.get(key)
            .and_then(|x| x.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    };
    let account_id = text(&value, "accountId");
    let kind = match text(&value, "kind") {
        Some(k) => Some(k),
        None => Some("send".to_string()),
    };
    let message = value.get("message");
    let source_draft_id = text(&value, "sourceDraftId")
        .or_else(|| text(&value, "draftId"))
        .or_else(|| message.and_then(|m| text(m, "sourceDraftId")));
    let message_id = message
        .and_then(|m| text(m, "messageId"))
        .or_else(|| text(&value, "messageId"));
    (account_id, kind, source_draft_id, message_id)
}

/// Rebuilds an editable draft payload from a queued outgoing message
/// (restore fallback when no snapshot was captured at enqueue).
fn draft_from_outgoing(message: &mail_core::OutgoingMessage) -> mail_core::CreateDraftData {
    let join = |list: &Option<Vec<mail_core::Participant>>| -> Option<String> {
        list.as_ref().map(|v| {
            v.iter()
                .map(|p| p.email.clone())
                .collect::<Vec<_>>()
                .join(", ")
        })
    };
    mail_core::CreateDraftData {
        to: message
            .to
            .iter()
            .map(|p| p.email.clone())
            .collect::<Vec<_>>()
            .join(", "),
        cc: join(&message.cc),
        bcc: join(&message.bcc),
        subject: message.subject.clone(),
        message: if !message.body_html.is_empty() {
            message.body_html.clone()
        } else {
            message.body_text.clone()
        },
        attachments: if message.attachments.is_empty() {
            None
        } else {
            Some(message.attachments.clone())
        },
        id: None,
        thread_id: message.thread_id.clone(),
        from_email: message.from_email.clone(),
        in_reply_to: message.in_reply_to.clone(),
        references: message.references.clone(),
        reply_to_message_id: None,
        is_forward: None,
        is_emayl_suggestion: None,
    }
}

/// Retry delay in seconds after the given number of failed attempts:
/// exponential backoff starting at 30s (30 * 2^attempts), capped at one
/// hour. attempts = 0 yields 30s, 1 yields 60s, 2 yields 120s.
pub fn retry_backoff(attempts: u32) -> u64 {
    let exponent = attempts.min(20);
    let seconds = 30u64.saturating_mul(1u64 << exponent);
    seconds.min(3600)
}

impl Storage {
    /// Enqueues a JSON payload for later delivery, returning its row id.
    /// `now` is the ISO 8601 enqueue timestamp; empty means current time.
    /// Payload text is validated as JSON before storing.
    pub fn enqueue(&self, payload_json: &str, now: &str) -> StorageResult<i64> {
        self.enqueue_with_meta(payload_json, now, &EnqueueMeta::default())
    }

    /// Enqueues with explicit recovery metadata (account, kind, source
    /// draft, stable Message-ID, draft snapshot). Meta values win over
    /// payload-derived ones; the payload is validated as JSON first.
    pub fn enqueue_with_meta(
        &self,
        payload_json: &str,
        now: &str,
        meta: &EnqueueMeta,
    ) -> StorageResult<i64> {
        let _: serde_json::Value = serde_json::from_str(payload_json)?;
        // Canonical UTC form: the release query compares lexically.
        let hold_until: Option<String> = match meta.hold_until.as_deref() {
            Some(raw) => Some(crate::format_iso8601_utc(crate::parse_iso8601_seconds(raw)?)),
            None => None,
        };
        let created_at = if now.trim().is_empty() {
            now_iso8601()
        } else {
            now.to_string()
        };
        let (derived_account, derived_kind, derived_draft, derived_message) =
            derive_meta(payload_json);
        let account_id = meta.account_id.clone().or(derived_account);
        let kind = meta.kind.clone().or(derived_kind);
        let source_draft_id = meta.source_draft_id.clone().or(derived_draft);
        let message_id = meta.message_id.clone().or(derived_message);
        // Check-and-insert atomicity for the one-live-send-per-draft
        // invariant: the duplicate guard must hold inside the same
        // immediate transaction as the insert, or two concurrent
        // submits from the same draft both enqueue (each with its own
        // Message-ID, undetectable downstream). The IPC pre-check is
        // only a friendly fast path; this is the authoritative guard.
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if kind.as_deref() == Some("send") {
            if let (Some(account), Some(draft)) = (&account_id, &source_draft_id) {
                let exists: bool = tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM outbox \
                     WHERE account_id = ?1 AND source_draft_id = ?2 AND kind = 'send' \
                       AND state IN ('held', 'queued', 'sending', 'failed', 'uncertain'))",
                    params![account, draft],
                    |row| row.get(0),
                )?;
                if exists {
                    return Err(StorageError::InvalidInput(
                        "draft already has a live outbox entry; retry or restore it \
                         from Outbox instead of sending again"
                            .to_string(),
                    ));
                }
            }
        }
        tx.execute(
            "INSERT INTO outbox(payload_json, state, account_id, kind, source_draft_id, \
                message_id, draft_snapshot_json, attempts, next_attempt_at, created_at, error) \
             VALUES (?1, ?9, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?2, ?10)",
            params![
                payload_json,
                created_at,
                account_id,
                kind,
                source_draft_id,
                message_id,
                meta.draft_snapshot_json,
                hold_until,
                if hold_until.is_some() { "held" } else { "queued" },
                if hold_until.is_some() && meta.scheduled { Some(SCHEDULED_MARK) } else { None },
            ],
        )?;
        let id = tx.last_insert_rowid();
        if let Some(account) = &account_id {
            // Only consume a row that still equals the enqueue snapshot: a
            // newer edit (another composer, an autosave between the snapshot
            // read and this commit) is kept, like mark_sent_and_consume_draft.
            let snapshot = meta
                .draft_snapshot_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<serde_json::Value>(s).ok());
            for draft in &meta.consume_drafts {
                let stored: Option<String> = tx
                    .query_row(
                        "SELECT payload_json FROM drafts WHERE account_id = ?1 AND id = ?2",
                        params![account, draft],
                        |row| row.get(0),
                    )
                    .ok();
                let Some(stored) = stored else { continue };
                // Rows tied to the same server message (not the composer's own
                // row) hold older copies of the same draft: consumed as-is.
                if snapshot.is_some() && meta.source_draft_id.as_deref() == Some(draft.as_str()) {
                    let stored = serde_json::from_str::<serde_json::Value>(&stored).ok();
                    if stored.is_none() || stored != snapshot {
                        continue;
                    }
                }
                tx.execute(
                    "DELETE FROM drafts WHERE account_id = ?1 AND id = ?2",
                    params![account, draft],
                )?;
            }
        }
        // Tombstone in the same transaction as the removal: a Drafts sync that
        // lands after this point drops the copy instead of resurrecting it, and
        // uploading the same Message-ID again (a re-saved draft) lifts it.
        if let (Some(account), Some(rfc)) = (&account_id, &message_id) {
            let key = crate::drafts::normalize_rfc_id(rfc);
            if !key.is_empty() {
                match kind.as_deref() {
                    Some("deleteDraft") => {
                        tx.execute(
                            "INSERT INTO discarded_drafts(account_id, rfc_key, discarded_at) \
                             VALUES (?1, ?2, ?3) \
                             ON CONFLICT(account_id, rfc_key) DO UPDATE SET \
                                 discarded_at = excluded.discarded_at",
                            params![account, key, created_at],
                        )?;
                    }
                    Some("appendDraft") => {
                        tx.execute(
                            "DELETE FROM discarded_drafts WHERE account_id = ?1 AND rfc_key = ?2",
                            params![account, key],
                        )?;
                    }
                    _ => {}
                }
            }
        }
        tx.commit()?;
        Ok(id)
    }

    /// Enqueues a typed outgoing message as JSON (bare payload: the
    /// account is NOT recorded here because this legacy helper does
    /// not know it). Returns the row id. The outbox worker assigns a
    /// stable Message-ID/Date and persists the resolved account on
    /// the row before the first attempt; prefer enqueue_with_meta (or
    /// a wrapped payload) for account-scoped recovery.
    pub fn enqueue_outgoing(&self, message: &OutgoingMessage, now: &str) -> StorageResult<i64> {
        self.enqueue(&serde_json::to_string(message)?, now)
    }

    /// Backfills recovery columns on rows that predate migration 0008
    /// (or were inserted without metadata). Version-gated and one-time:
    /// the whole read+backfill runs inside a single IMMEDIATE transaction
    /// and records a completion marker in settings, so later opens and
    /// account-scoped reads are cheap no-ops. Bare send payloads keep a
    /// NULL account on purpose: an unprovable account is never guessed.
    pub fn repair_outbox_columns(&self) -> StorageResult<()> {
        const MARKER_KEY: &str = "outbox_columns_repair_v1";
        let conn = self.lock()?;
        // Fast path (the common case on every open): a plain read of the
        // completion marker, no write transaction. The IMMEDIATE
        // transaction below is only taken when the backfill still has
        // work to do; it re-checks the marker under the write lock.
        let already_done: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key = ?1 AND value_json = '1')",
            params![MARKER_KEY],
            |row| row.get(0),
        )?;
        if already_done {
            return Ok(());
        }
        drop(conn);
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let done: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key = ?1 AND value_json = '1')",
            params![MARKER_KEY],
            |row| row.get(0),
        )?;
        if done {
            return Ok(());
        }
        let entries = {
            let mut stmt = tx.prepare(&format!(
                "SELECT {OUTBOX_COLUMNS} FROM outbox \
                 WHERE account_id IS NULL OR kind IS NULL OR message_id IS NULL \
                   OR source_draft_id IS NULL"
            ))?;
            let rows = stmt
                .query_map([], entry_from_row)?
                .collect::<Result<Vec<OutboxEntry>, rusqlite::Error>>()?;
            rows
        };
        for entry in &entries {
            let (account_id, kind, source_draft_id, message_id) = derive_meta(&entry.payload_json);
            tx.execute(
                "UPDATE outbox SET \
                    account_id = COALESCE(account_id, ?2), \
                    kind = COALESCE(kind, ?3), \
                    source_draft_id = COALESCE(source_draft_id, ?4), \
                    message_id = COALESCE(message_id, ?5) \
                 WHERE id = ?1",
                params![entry.id, account_id, kind, source_draft_id, message_id],
            )?;
            // Legacy parking (pre-0008 rows: kind was never recorded
            // by the old schema, unlike rows enqueued by current code
            // which always carry a derived kind). The old worker made
            // no claim and recorded mark_failed on ANY sender error,
            // including post-DATA ambiguity, and a crash mid-send left
            // the row simply `queued` — so a pre-upgrade queued/failed
            // send may already have been accepted, yet carries no
            // stable Message-ID to dedupe a re-send. Park those as
            // uncertain (manual retry only) instead of inheriting a
            // definite-failure assumption. Move/flagStore payloads are
            // idempotent server ops and keep flowing.
            if entry.kind.is_none()
                && kind.as_deref() == Some("send")
                && matches!(entry.state.as_str(), "queued" | "failed")
            {
                tx.execute(
                    "UPDATE outbox SET state = 'uncertain', next_attempt_at = NULL, \
                        sending_started_at = NULL, \
                        error = COALESCE(error, 'pre-upgrade send outcome unknown') \
                     WHERE id = ?1 AND state IN ('queued', 'failed')",
                    params![entry.id],
                )?;
            }
        }
        tx.execute(
            "INSERT INTO settings(key, value_json) VALUES (?1, '1') \
             ON CONFLICT(key) DO UPDATE SET value_json = '1'",
            params![MARKER_KEY],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Persists a rewritten payload (for example after the worker
    /// assigns the stable Message-ID/Date) without disturbing queue
    /// state. Also refreshes payload-derived columns.
    pub fn update_outbox_payload(&self, id: i64, payload_json: &str) -> StorageResult<()> {
        let _: serde_json::Value = serde_json::from_str(payload_json)?;
        let (account_id, kind, source_draft_id, message_id) = derive_meta(payload_json);
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE outbox SET payload_json = ?2, \
                account_id = COALESCE(?3, account_id), \
                kind = COALESCE(?4, kind), \
                source_draft_id = COALESCE(?5, source_draft_id), \
                message_id = COALESCE(?6, message_id) \
             WHERE id = ?1",
            params![
                id,
                payload_json,
                account_id,
                kind,
                source_draft_id,
                message_id
            ],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("outbox entry {id}")));
        }
        Ok(())
    }

    /// Records the resolved account for a claimed entry (worker-side
    /// resolution persisted so later reads stay account-scoped).
    pub fn set_outbox_account(&self, id: i64, account_id: &str) -> StorageResult<()> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE outbox SET account_id = ?2 WHERE id = ?1 AND account_id IS NULL",
            params![id, account_id],
        )?;
        Ok(())
    }

    /// Returns the oldest entry due for delivery at `now` (state queued, or
    /// failed with next_attempt_at in the past), without removing it. The
    /// caller claims work by sending, then marks the outcome with
    /// mark_sent or mark_failed. An empty `now` means current time.
    pub fn dequeue_next_due(&self, now: &str) -> StorageResult<Option<OutboxEntry>> {
        let now = if now.trim().is_empty() {
            now_iso8601()
        } else {
            now.to_string()
        };
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {OUTBOX_COLUMNS} FROM outbox \
             WHERE state IN ('queued', 'failed') \
               AND (next_attempt_at IS NULL OR next_attempt_at <= ?1) \
             ORDER BY created_at ASC, id ASC LIMIT 1"
        ))?;
        let mut rows = stmt.query(params![now])?;
        match rows.next()? {
            Some(row) => Ok(Some(entry_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Atomically claims a due entry for one delivery attempt:
    /// queued/failed(due) -> sending with `sending_started_at = now`.
    /// Returns the claimed row, or None when the row is missing, not
    /// due, or already claimed by another worker. A crash while
    /// sending leaves the row in `sending` for sweep_stale_sending.
    pub fn claim_outbox_entry(&self, id: i64, now: &str) -> StorageResult<Option<OutboxEntry>> {
        let now = if now.trim().is_empty() {
            now_iso8601()
        } else {
            now.to_string()
        };
        let claimed = {
            let conn = self.lock()?;
            conn.execute(
                "UPDATE outbox SET state = 'sending', sending_started_at = ?2 \
                 WHERE id = ?1 AND state IN ('queued', 'failed') \
                   AND (next_attempt_at IS NULL OR next_attempt_at <= ?2)",
                params![id, now],
            )?
        };
        if claimed == 0 {
            return Ok(None);
        }
        self.get_outbox_entry(id)
    }

    /// Recovers rows stuck in `sending` (app crash or worker death
    /// mid-attempt). Send entries become `uncertain` — the attempt may
    /// have reached the server, so automatic re-send would risk a
    /// duplicate; move/flagStore/expunge entries are idempotent server ops
    /// and appendSent filing retries are at-least-once, so both return to
    /// `queued`. Only claims older than `max_age_secs`
    /// relative to `now` are swept, so a live slow attempt is left
    /// alone. Returns how many rows were swept.
    pub fn sweep_stale_sending(&self, now: &str, max_age_secs: i64) -> StorageResult<u64> {
        let now = if now.trim().is_empty() {
            now_iso8601()
        } else {
            now.to_string()
        };
        let cutoff = format_iso8601_utc(parse_iso8601_seconds(&now)? - max_age_secs.max(0));
        let conn = self.lock()?;
        let uncertain = conn.execute(
            "UPDATE outbox SET state = 'uncertain', sending_started_at = NULL, \
                error = COALESCE(error, 'send interrupted; delivery outcome unknown'), \
                next_attempt_at = NULL \
             WHERE state = 'sending' \
               AND (sending_started_at IS NULL OR sending_started_at <= ?1) \
               AND (kind IS NULL OR kind = 'send')",
            params![cutoff],
        )?;
        let requeued = conn.execute(
            "UPDATE outbox SET state = 'queued', sending_started_at = NULL, next_attempt_at = NULL \
             WHERE state = 'sending' \
               AND (sending_started_at IS NULL OR sending_started_at <= ?1) \
               AND kind IN ('move', 'flagStore', 'expunge', 'appendSent', 'appendDraft', 'deleteDraft')",
            params![cutoff],
        )?;
        Ok(u64::try_from(uncertain + requeued).unwrap_or(0))
    }

    /// Lists recovery-relevant entries for one account (queued,
    /// sending, failed, uncertain, dead; oldest first). Sent and
    /// restored rows are terminal and excluded. Account scoping is
    /// exact: rows with a NULL account (legacy bare payloads) never
    /// appear under any account.
    pub fn list_outbox_for_account(&self, account_id: &str) -> StorageResult<Vec<OutboxEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {OUTBOX_COLUMNS} FROM outbox \
             WHERE account_id = ?1 AND state IN ('held', 'queued', 'sending', 'failed', 'uncertain', 'dead') \
             ORDER BY created_at ASC, id ASC"
        ))?;
        let entries = stmt
            .query_map(params![account_id], entry_from_row)?
            .collect::<Result<Vec<OutboxEntry>, rusqlite::Error>>()?;
        Ok(entries)
    }

    /// Fetches one entry scoped to an account, or None (wrong-account
    /// ids are indistinguishable from missing ones).
    pub fn get_outbox_entry_for_account(
        &self,
        account_id: &str,
        id: i64,
    ) -> StorageResult<Option<OutboxEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {OUTBOX_COLUMNS} FROM outbox WHERE account_id = ?1 AND id = ?2"
        ))?;
        let mut rows = stmt.query(params![account_id, id])?;
        match rows.next()? {
            Some(row) => Ok(Some(entry_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Finds a live (queued/sending/failed/uncertain) send entry for a
    /// source draft within an account, used to refuse a duplicate
    /// mail.send from a retained/reopened draft. Dead/restored/sent
    /// entries do not block a fresh send.
    pub fn find_live_entry_for_draft(
        &self,
        account_id: &str,
        draft_id: &str,
    ) -> StorageResult<Option<OutboxEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {OUTBOX_COLUMNS} FROM outbox \
             WHERE account_id = ?1 AND source_draft_id = ?2 \
               AND kind = 'send' \
               AND state IN ('held', 'queued', 'sending', 'failed', 'uncertain') \
             ORDER BY created_at ASC, id ASC LIMIT 1"
        ))?;
        let mut rows = stmt.query(params![account_id, draft_id])?;
        match rows.next()? {
            Some(row) => Ok(Some(entry_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Explicit user retry (account-scoped): failed/dead/uncertain ->
    /// queued with a fresh attempt budget, clearing the error and due
    /// time. The stable Message-ID is preserved. Retrying an
    /// `uncertain` entry is the user's explicit acknowledgement that
    /// the message may be delivered twice, so it additionally requires
    /// `acknowledge_uncertain`; without it the retry is refused and no
    /// queued write occurs (failed/dead retries need no acknowledgement).
    /// Automatic paths never retry uncertain entries. Wrong-account ids
    /// return NotFound.
    pub fn retry_outbox_entry(
        &self,
        account_id: &str,
        id: i64,
        acknowledge_uncertain: bool,
    ) -> StorageResult<OutboxEntry> {
        let uncertain_refusal = format!(
            "outbox entry {id} is uncertain (delivery unconfirmed); \
             retrying may send a duplicate — confirm the resend first"
        );
        let entry = self
            .get_outbox_entry_for_account(account_id, id)?
            .ok_or_else(|| StorageError::NotFound(format!("outbox entry {id}")))?;
        if entry.state == "uncertain" && !acknowledge_uncertain {
            return Err(StorageError::InvalidInput(uncertain_refusal));
        }
        if !matches!(entry.state.as_str(), "failed" | "dead" | "uncertain") {
            return Err(StorageError::InvalidInput(format!(
                "outbox entry {id} in state {} cannot be retried",
                entry.state
            )));
        }
        // A send parked at startup (`closed_before_send`) whose source draft
        // still exists must not be sent as a second copy: the user edits the
        // draft instead (restoring it reuses that row).
        if entry.state == "dead" && entry.error.as_deref() == Some("closed_before_send") {
            if let Some(draft) = entry.source_draft_id.as_deref() {
                let conn = self.lock()?;
                let retained: bool = conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM drafts WHERE id = ?1 AND account_id = ?2)",
                    params![draft, account_id],
                    |row| row.get(0),
                )?;
                if retained {
                    return Err(StorageError::InvalidInput(format!(
                        "outbox entry {id} still has its draft; edit the draft \
                         instead of sending it again"
                    )));
                }
            }
        }
        let conn = self.lock()?;
        // The acknowledgement check lives in the UPDATE itself, so a
        // worker parking the entry as uncertain between the pre-read
        // above and this write cannot be requeued without it.
        let updated = conn.execute(
            "UPDATE outbox SET state = 'queued', attempts = 0, next_attempt_at = NULL, \
                error = NULL, sending_started_at = NULL \
             WHERE id = ?1 AND account_id = ?2 \
               AND (state IN ('failed', 'dead') \
                    OR (state = 'uncertain' AND ?3 <> 0)) \
               AND NOT (state = 'dead' AND error = 'closed_before_send' \
                    AND EXISTS(SELECT 1 FROM drafts d \
                               WHERE d.id = outbox.source_draft_id AND d.account_id = ?2))",
            params![id, account_id, acknowledge_uncertain as i64],
        )?;
        drop(conn);
        if updated == 0 {
            if let Ok(Some(current)) = self.get_outbox_entry_for_account(account_id, id) {
                if current.state == "dead" && current.error.as_deref() == Some("closed_before_send") {
                    return Err(StorageError::InvalidInput(format!(
                        "outbox entry {id} still has its draft; edit the draft \
                         instead of sending it again"
                    )));
                }
            }
            if !acknowledge_uncertain {
                if let Ok(Some(current)) = self.get_outbox_entry_for_account(account_id, id) {
                    if current.state == "uncertain" {
                        return Err(StorageError::InvalidInput(uncertain_refusal));
                    }
                }
            }
            return Err(StorageError::InvalidInput(format!(
                "outbox entry {id} changed state; retry again"
            )));
        }
        self.get_outbox_entry_for_account(account_id, id)?
            .ok_or_else(|| StorageError::NotFound(format!("outbox entry {id}")))
    }

    /// Restores a definite-failed send (failed/dead) to an editable
    /// draft (account-scoped) and consumes the outbox entry
    /// (-> restored, never auto-sent again). Reuses the retained
    /// source draft when present; otherwise rebuilds from the
    /// enqueue-time snapshot, else from the outgoing payload —
    /// attachments survive in all three paths. Uncertain, queued,
    /// sending, sent, and already-restored entries are refused:
    /// restoring those could duplicate a delivered message. Returns
    /// the draft id.
    pub fn restore_outbox_draft(&self, account_id: &str, id: i64) -> StorageResult<String> {
        self.restore_outbox_draft_in(account_id, id, &["failed", "dead"])
    }

    /// Undo send: restores a `held` send (still inside its undo window,
    /// never claimed by the worker) to an editable draft and consumes the
    /// entry. Refuses anything the worker already released, so a message
    /// that started sending can never also be restored.
    pub fn undo_held_send(&self, account_id: &str, id: i64) -> StorageResult<String> {
        self.restore_outbox_draft_in(account_id, id, &["held"])
    }

    fn restore_outbox_draft_in(
        &self,
        account_id: &str,
        id: i64,
        allowed: &[&str],
    ) -> StorageResult<String> {
        // Friendly pre-read for error quality only; the authoritative
        // state check re-runs inside the transaction below, because
        // the worker may claim a due failed entry concurrently. The
        // draft insert and the conditional consume UPDATE commit or
        // roll back together, so a lost race can neither orphan a
        // restored draft nor overwrite a worker's `sending` claim.
        let entry = self
            .get_outbox_entry_for_account(account_id, id)?
            .ok_or_else(|| StorageError::NotFound(format!("outbox entry {id}")))?;
        if entry.kind.as_deref() != Some("send") {
            return Err(StorageError::InvalidInput(
                "only send entries can be restored as drafts".into(),
            ));
        }
        if !allowed.contains(&entry.state.as_str()) {
            // Undo is idempotent: a repeat (lost response, double click)
            // of an already restored entry returns the same draft id.
            if allowed == ["held"] && entry.state == "restored" {
                if let Some(draft) = entry.source_draft_id.clone().filter(|d| !d.is_empty()) {
                    let conn = self.lock()?;
                    let exists: bool = conn.query_row(
                        "SELECT EXISTS(SELECT 1 FROM drafts WHERE id = ?1 AND account_id = ?2)",
                        params![draft, account_id],
                        |row| row.get(0),
                    )?;
                    if exists {
                        return Ok(draft);
                    }
                }
            }
            return Err(StorageError::InvalidInput(format!(
                "outbox entry {id} in state {} cannot be restored as a draft \
                 (only definite failures can)",
                entry.state
            )));
        }
        // Fallback draft content, computed before the transaction
        // (pure): snapshot first, payload reconstruction second.
        let fallback: mail_core::CreateDraftData = match entry
            .draft_snapshot_json
            .as_deref()
            .filter(|s| !s.trim().is_empty())
        {
            Some(snapshot) => serde_json::from_str(snapshot)?,
            None => {
                let value: serde_json::Value = serde_json::from_str(&entry.payload_json)?;
                let message_value = value.get("message").cloned().unwrap_or(value);
                let message: mail_core::OutgoingMessage = serde_json::from_value(message_value)?;
                draft_from_outgoing(&message)
            }
        };

        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // Authoritative re-read + state gate inside the transaction.
        let (state, kind, source_draft_id): (String, Option<String>, Option<String>) = match tx
            .query_row(
                "SELECT state, kind, source_draft_id FROM outbox \
                 WHERE id = ?1 AND account_id = ?2",
                params![id, account_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            ) {
            Ok(row) => row,
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                return Err(StorageError::NotFound(format!("outbox entry {id}")))
            }
            Err(err) => return Err(err.into()),
        };
        if kind.as_deref() != Some("send") {
            return Err(StorageError::InvalidInput(
                "only send entries can be restored as drafts".into(),
            ));
        }
        if !allowed.contains(&state.as_str()) {
            // A concurrent undo committed first: same idempotent answer as the
            // pre-read above.
            if allowed == ["held"] && state == "restored" {
                if let Some(draft) = source_draft_id.clone().filter(|d| !d.is_empty()) {
                    let exists: bool = tx.query_row(
                        "SELECT EXISTS(SELECT 1 FROM drafts WHERE id = ?1 AND account_id = ?2)",
                        params![draft, account_id],
                        |row| row.get(0),
                    )?;
                    if exists {
                        return Ok(draft);
                    }
                }
            }
            return Err(StorageError::InvalidInput(format!(
                "outbox entry {id} in state {state} cannot be restored as a draft \
                 (only definite failures can)"
            )));
        }
        // Retained source draft still present: reuse it verbatim.
        if let Some(source_id) = &source_draft_id {
            let retained: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM drafts WHERE id = ?1 AND account_id = ?2)",
                params![source_id, account_id],
                |row| row.get(0),
            )?;
            if retained {
                let updated = tx.execute(
                    "UPDATE outbox SET state = 'restored', sending_started_at = NULL, \
                        next_attempt_at = NULL \
                     WHERE id = ?1 AND account_id = ?2 AND state IN ('failed', 'dead', 'held')",
                    params![id, account_id],
                )?;
                if updated == 0 {
                    return Err(StorageError::InvalidInput(format!(
                        "outbox entry {id} changed state; restore again"
                    )));
                }
                tx.commit()?;
                return Ok(source_id.clone());
            }
        }
        // Rebuild a draft row inside the same transaction as the
        // conditional consume, so a racing claim rolls the insert back.
        let mut candidate = format!("draft_restored_{id}");
        let mut suffix = 0u32;
        loop {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM drafts WHERE id = ?1)",
                params![candidate],
                |row| row.get(0),
            )?;
            if !exists {
                break;
            }
            suffix += 1;
            candidate = format!("draft_restored_{id}_{suffix}");
            if suffix > 1000 {
                return Err(StorageError::InvalidInput(
                    "could not allocate a restored draft id".into(),
                ));
            }
        }
        // Link the snapshot to the original draft's uploaded server
        // copy when one is still synced (by source message row, else
        // by subject): the Drafts merge then hides this row behind
        // that copy until it is expunged, and sending/discarding
        // either row consumes both via `draft_family`.
        let restored_server_id: Option<String> = match source_draft_id.as_deref() {
            Some(source) if !source.trim().is_empty() => tx
                .query_row(
                    "SELECT message_id FROM messages \
                     WHERE id = ?1 AND account_id = ?2 AND message_id IS NOT NULL \
                     AND (draft = 1 OR moved_to = 'DRAFT')",
                    params![source, account_id],
                    |row| row.get::<_, Option<String>>(0),
                )
                .ok()
                .flatten()
                .or_else(|| {
                    let subject = fallback.subject.trim();
                    if subject.is_empty() {
                        return None;
                    }
                    tx.query_row(
                        "SELECT message_id FROM messages \
                         WHERE account_id = ?1 AND (draft = 1 OR moved_to = 'DRAFT') \
                         AND message_id IS NOT NULL AND TRIM(subject) = ?2 \
                         ORDER BY received_at DESC, id ASC LIMIT 1",
                        params![account_id, subject],
                        |row| row.get::<_, Option<String>>(0),
                    )
                    .ok()
                    .flatten()
                }),
            _ => None,
        };
        tx.execute(
            "INSERT INTO drafts(id, account_id, thread_id, payload_json, updated_at, server_message_id) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                candidate,
                account_id,
                fallback.thread_id,
                serde_json::to_string(&fallback)?,
                now_iso8601(),
                restored_server_id,
            ],
        )?;
        let updated = tx.execute(
            "UPDATE outbox SET state = 'restored', sending_started_at = NULL, \
                next_attempt_at = NULL, source_draft_id = ?3 \
             WHERE id = ?1 AND account_id = ?2 AND state IN ('failed', 'dead', 'held')",
            params![id, account_id, candidate],
        )?;
        if updated == 0 {
            return Err(StorageError::InvalidInput(format!(
                "outbox entry {id} changed state; restore again"
            )));
        }
        tx.commit()?;
        Ok(candidate)
    }

    /// Moves every `held` send whose undo window has elapsed to `queued`
    /// so the outbox worker (the single dispatcher) delivers it. Returns
    /// how many entries were released. An empty `now` means current time.
    pub fn release_due_held(&self, now: &str) -> StorageResult<u64> {
        let now = if now.trim().is_empty() {
            now_iso8601()
        } else {
            // Same canonical UTC form as the stored hold deadline.
            crate::format_iso8601_utc(crate::parse_iso8601_seconds(now)?)
        };
        let late_cutoff =
            crate::format_iso8601_utc(crate::parse_iso8601_seconds(&now)? - SCHEDULED_LATE_GRACE_SECONDS);
        let (n, late) = {
            let conn = self.lock()?;
            let late: i64 = conn.query_row(
                "SELECT COUNT(*) FROM outbox \
                 WHERE state = 'held' AND error = ?1 AND next_attempt_at <= ?2",
                params![SCHEDULED_MARK, late_cutoff],
                |row| row.get(0),
            )?;
            let n = conn.execute(
                "UPDATE outbox SET state = 'queued', next_attempt_at = NULL, \
                    error = CASE WHEN error = ?2 THEN NULL ELSE error END \
                 WHERE state = 'held' AND (next_attempt_at IS NULL OR next_attempt_at <= ?1)",
                params![now, SCHEDULED_MARK],
            )?;
            (n, late)
        };
        if late > 0 {
            let total = self
                .get_setting(SCHEDULED_LATE_KEY)?
                .and_then(|v| v.as_i64())
                .unwrap_or(0)
                + late;
            self.set_setting(SCHEDULED_LATE_KEY, &serde_json::json!(total))?;
        }
        Ok(n as u64)
    }

    /// How many scheduled sends went out after their time (OpenMayl was closed or
    /// asleep) since the last call; resets the count so each is announced once.
    pub fn take_scheduled_late(&self) -> StorageResult<u64> {
        let count = self
            .get_setting(SCHEDULED_LATE_KEY)?
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
            .max(0);
        if count > 0 {
            self.set_setting(SCHEDULED_LATE_KEY, &serde_json::json!(0))?;
        }
        Ok(count as u64)
    }

    /// "Send now": ends the undo window of one held send immediately
    /// (account-scoped). The worker then delivers it like any queued send.
    pub fn release_held_entry(&self, account_id: &str, id: i64) -> StorageResult<()> {
        let conn = self.lock()?;
        let n = conn.execute(
            "UPDATE outbox SET state = 'queued', next_attempt_at = NULL, \
                error = CASE WHEN error = ?3 THEN NULL ELSE error END \
             WHERE id = ?1 AND account_id = ?2 AND state = 'held'",
            params![id, account_id, SCHEDULED_MARK],
        )?;
        if n == 0 {
            return Err(StorageError::InvalidInput(format!(
                "outbox entry {id} is not waiting in its undo window"
            )));
        }
        Ok(())
    }

    /// Startup recovery: a `held` row found when the database opens lost
    /// its in-process undo window (the app quit mid-delay). It was never
    /// attempted, so it is parked as definite `dead` ("Not sent") with the
    /// `closed_before_send` code: never silently dropped, never sent
    /// automatically (so never sent twice), and the user chooses
    /// Send now (retry) or Edit (restore draft) from Outbox. Scheduled
    /// sends are exempt: they wait for their time across restarts.
    pub fn park_held_sends(&self) -> StorageResult<u64> {
        let conn = self.lock()?;
        let n = conn.execute(
            "UPDATE outbox SET state = 'dead', next_attempt_at = NULL, \
                sending_started_at = NULL, error = 'closed_before_send' \
             WHERE state = 'held' AND COALESCE(error, '') <> ?1",
            params![SCHEDULED_MARK],
        )?;
        Ok(n as u64)
    }

    /// Fetches one outbox entry by id, or None.
    pub fn get_outbox_entry(&self, id: i64) -> StorageResult<Option<OutboxEntry>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(&format!(
            "SELECT {OUTBOX_COLUMNS} FROM outbox WHERE id = ?1"
        ))?;
        let mut rows = stmt.query(params![id])?;
        match rows.next()? {
            Some(row) => Ok(Some(entry_from_row(row)?)),
            None => Ok(None),
        }
    }

    /// Lists outbox entries in the given state (all states when None),
    /// oldest first.
    pub fn list_outbox(&self, state: Option<&str>) -> StorageResult<Vec<OutboxEntry>> {
        let conn = self.lock()?;
        let (sql, values): (String, Vec<rusqlite::types::Value>) = match state {
            Some(state) => (
                format!(
                    "SELECT {OUTBOX_COLUMNS} FROM outbox WHERE state = ?1 \
                     ORDER BY created_at ASC, id ASC"
                ),
                vec![rusqlite::types::Value::Text(state.to_string())],
            ),
            None => (
                format!(
                    "SELECT {OUTBOX_COLUMNS} FROM outbox \
                     ORDER BY created_at ASC, id ASC"
                ),
                Vec::new(),
            ),
        };
        let mut stmt = conn.prepare(&sql)?;
        let entries = stmt
            .query_map(rusqlite::params_from_iter(values), entry_from_row)?
            .collect::<Result<Vec<OutboxEntry>, rusqlite::Error>>()?;
        Ok(entries)
    }

    /// Indexed COUNT(*) of outbox entries in one state (uses
    /// idx_outbox_state; no payload rows loaded).
    pub fn count_outbox_in_state(&self, state: &str) -> StorageResult<u64> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM outbox WHERE state = ?1",
            params![state],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Indexed COUNT(*) of queued + failed outbox entries (the pending
    /// outbox depth reported by sync status). Scheduled sends waiting for
    /// their time are not pending work and are excluded. No payload rows
    /// loaded.
    pub fn count_outbox_queued_and_failed(&self) -> StorageResult<u64> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM outbox WHERE state IN ('held', 'queued', 'failed') \
             AND NOT (state = 'held' AND COALESCE(error, '') = 'scheduled')",
            [],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Indexed COUNT(*) of one account's outbox entries in a state
    /// (uses idx_outbox_account_state).
    pub fn count_outbox_for_account_in_state(
        &self,
        account_id: &str,
        state: &str,
    ) -> StorageResult<u64> {
        let conn = self.lock()?;
        let count: i64 = conn.query_row(
            "SELECT COUNT(*) FROM outbox WHERE account_id = ?1 AND state = ?2",
            params![account_id, state],
            |row| row.get(0),
        )?;
        Ok(u64::try_from(count).unwrap_or(0))
    }

    /// Latest persisted error among an account's dead outbox entries,
    /// used to surface persistent outbox failures in sync status.
    pub fn latest_dead_outbox_error(&self, account_id: &str) -> StorageResult<Option<String>> {
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT error FROM outbox \
             WHERE account_id = ?1 AND state = 'dead' AND error IS NOT NULL \
             ORDER BY id DESC LIMIT 1",
        )?;
        let mut rows = stmt.query(params![account_id])?;
        match rows.next()? {
            Some(row) => Ok(row.get(0)?),
            None => Ok(None),
        }
    }

    /// Lightweight due-entry heads (id + stored account_id) for
    /// concurrent per-account outbox scheduling; payloads are loaded
    /// only after an entry is claimed.
    pub fn list_due_outbox_heads(&self, now: &str) -> StorageResult<Vec<(i64, Option<String>)>> {
        let now = if now.trim().is_empty() {
            now_iso8601()
        } else {
            now.to_string()
        };
        let conn = self.lock()?;
        let mut stmt = conn.prepare(
            "SELECT id, account_id FROM outbox \
             WHERE state IN ('queued', 'failed') \
               AND (next_attempt_at IS NULL OR next_attempt_at <= ?1) \
             ORDER BY created_at ASC, id ASC",
        )?;
        let rows = stmt
            .query_map(params![now], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<(i64, Option<String>)>, rusqlite::Error>>()?;
        Ok(rows)
    }

    /// Marks an entry as sent: state becomes sent and it leaves the due
    /// queue (the row is retained for audit). Conditional: only a
    /// deliverable row (queued/sending/failed) transitions, so a
    /// racing restore/retry cannot be silently overwritten. NotFound
    /// for unknown ids, InvalidInput for rows in another state.
    pub fn mark_sent(&self, id: i64) -> StorageResult<()> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE outbox SET state = 'sent', next_attempt_at = NULL, error = NULL, \
                sending_started_at = NULL WHERE id = ?1 \
                AND state IN ('queued', 'sending', 'failed')",
            params![id],
        )?;
        if updated == 0 {
            return Err(self.outbox_transition_error(&conn, id));
        }
        Ok(())
    }

    /// Confirmed-send completion in ONE transaction: conditional
    /// sent transition plus source-draft cleanup. The draft row is
    /// deleted only when its stored payload still matches the
    /// enqueue-time snapshot; post-enqueue edits are preserved (the
    /// user edited a retained draft — deleting it under their
    /// composer would lose work, and keeping it is safe because the
    /// sent entry no longer blocks a fresh, edited send). Without a
    /// snapshot the draft is kept (unchanged cannot be proven).
    pub fn mark_sent_and_consume_draft(
        &self,
        id: i64,
        account_id: &str,
        source_draft_id: Option<&str>,
        draft_snapshot_json: Option<&str>,
    ) -> StorageResult<()> {
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let updated = tx.execute(
            "UPDATE outbox SET state = 'sent', next_attempt_at = NULL, error = NULL, \
                sending_started_at = NULL WHERE id = ?1 \
                AND state IN ('queued', 'sending', 'failed')",
            params![id],
        )?;
        if updated == 0 {
            return Err(
                match tx.query_row(
                    "SELECT state FROM outbox WHERE id = ?1",
                    params![id],
                    |row| row.get::<_, String>(0),
                ) {
                    Ok(state) => StorageError::InvalidInput(format!(
                        "outbox entry {id} in state {state} cannot be marked sent"
                    )),
                    Err(rusqlite::Error::QueryReturnedNoRows) => {
                        StorageError::NotFound(format!("outbox entry {id}"))
                    }
                    Err(err) => err.into(),
                },
            );
        }
        if let (Some(draft_id), Some(snapshot)) = (source_draft_id, draft_snapshot_json) {
            let stored: Option<String> = tx
                .query_row(
                    "SELECT payload_json FROM drafts WHERE id = ?1 AND account_id = ?2",
                    params![draft_id, account_id],
                    |row| row.get(0),
                )
                .ok();
            if let Some(stored) = stored {
                let unchanged = serde_json::from_str::<serde_json::Value>(&stored).ok()
                    == serde_json::from_str::<serde_json::Value>(snapshot).ok()
                    && serde_json::from_str::<serde_json::Value>(&stored).is_ok();
                if unchanged {
                    tx.execute(
                        "DELETE FROM drafts WHERE id = ?1 AND account_id = ?2",
                        params![draft_id, account_id],
                    )?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Distinguishes missing rows from wrong-state rows after a
    /// conditional transition matched nothing.
    fn outbox_transition_error(&self, conn: &rusqlite::Connection, id: i64) -> StorageError {
        match conn.query_row(
            "SELECT state FROM outbox WHERE id = ?1",
            params![id],
            |row| row.get::<_, String>(0),
        ) {
            Ok(state) => StorageError::InvalidInput(format!(
                "outbox entry {id} in state {state} cannot transition"
            )),
            Err(_) => StorageError::NotFound(format!("outbox entry {id}")),
        }
    }

    /// Records a failed delivery attempt at time `now` (ISO 8601): attempts
    /// increments, state becomes failed, and next_attempt_at is scheduled
    /// retry_backoff(new_attempts) seconds later. Returns the updated
    /// entry. Conditional on a deliverable state (queued/sending) and
    /// atomic (read+update in one immediate transaction), so a racing
    /// user retry/restore cannot be clobbered. NotFound/InvalidInput
    /// for missing/wrong-state rows.
    pub fn mark_failed(&self, id: i64, now: &str) -> StorageResult<OutboxEntry> {
        self.mark_failed_inner(id, now, None)
    }

    /// Like mark_failed, but records the failure detail (bounded) in
    /// the same conditional update. Definite failures only: the
    /// message is known not to have been accepted, so backoff retry
    /// is safe.
    pub fn mark_failed_with_error(
        &self,
        id: i64,
        now: &str,
        error: Option<&str>,
    ) -> StorageResult<OutboxEntry> {
        self.mark_failed_inner(id, now, error)
    }

    fn mark_failed_inner(
        &self,
        id: i64,
        now: &str,
        error: Option<&str>,
    ) -> StorageResult<OutboxEntry> {
        let now_time = if now.trim().is_empty() {
            now_iso8601()
        } else {
            now.to_string()
        };
        let base = parse_iso8601_seconds(&now_time)?;
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let current: (i64, String) = match tx.query_row(
            "SELECT attempts, state FROM outbox WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        ) {
            Ok(row) => row,
            Err(rusqlite::Error::QueryReturnedNoRows) => {
                return Err(StorageError::NotFound(format!("outbox entry {id}")))
            }
            Err(err) => return Err(err.into()),
        };
        if !matches!(current.1.as_str(), "queued" | "sending") {
            return Err(StorageError::InvalidInput(format!(
                "outbox entry {id} in state {} cannot be marked failed",
                current.1
            )));
        }
        let attempts = u32::try_from(current.0).unwrap_or(0) + 1;
        let next_attempt_at = format_iso8601_utc(base + retry_backoff(attempts) as i64);
        tx.execute(
            "UPDATE outbox SET state = 'failed', attempts = ?2, next_attempt_at = ?3, \
                sending_started_at = NULL, error = COALESCE(?4, error) \
             WHERE id = ?1 AND state IN ('queued', 'sending')",
            params![
                id,
                i64::from(attempts),
                next_attempt_at,
                error.map(bound_error)
            ],
        )?;
        tx.commit()?;
        drop(conn);
        self.get_outbox_entry(id)?
            .ok_or_else(|| StorageError::NotFound(format!("outbox entry {id}")))
    }

    /// Marks an entry uncertain: the attempt may have been accepted
    /// by the server (ambiguous SMTP outcome or crash while sending),
    /// so automatic re-send is forbidden. The entry leaves the due
    /// queue permanently until the user explicitly retries it
    /// (accepting possible duplication) — it is neither assumed
    /// delivered nor assumed failed. Conditional on queued/sending.
    /// NotFound for unknown ids, InvalidInput for wrong-state rows.
    pub fn mark_uncertain(&self, id: i64, error: Option<&str>) -> StorageResult<OutboxEntry> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE outbox SET state = 'uncertain', attempts = attempts + 1, \
                next_attempt_at = NULL, sending_started_at = NULL, error = ?2 \
             WHERE id = ?1 AND state IN ('queued', 'sending')",
            params![id, error.map(bound_error)],
        )?;
        if updated == 0 {
            return Err(self.outbox_transition_error(&conn, id));
        }
        drop(conn);
        self.get_outbox_entry(id)?
            .ok_or_else(|| StorageError::NotFound(format!("outbox entry {id}")))
    }

    /// Marks an entry dead (attempts exhausted): state becomes 'dead'
    /// and it leaves the due queue permanently. Conditional: terminal
    /// rows (sent/restored/uncertain) refuse. NotFound for unknown ids.
    pub fn mark_dead(&self, id: i64) -> StorageResult<()> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE outbox SET state = 'dead', next_attempt_at = NULL, \
                sending_started_at = NULL WHERE id = ?1 \
                AND state IN ('queued', 'sending', 'failed', 'dead')",
            params![id],
        )?;
        if updated == 0 {
            return Err(self.outbox_transition_error(&conn, id));
        }
        Ok(())
    }

    /// Immediately dead-letters an entry with a visible error (no
    /// further automatic retries): used for permanent SMTP recipient
    /// rejections and server-unsupported keyword pushes. Conditional on
    /// a live deliverable state so a racing terminal row is untouched.
    pub fn mark_dead_with_error(&self, id: i64, error: &str) -> StorageResult<()> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE outbox SET state = 'dead', attempts = attempts + 1, \
                next_attempt_at = NULL, sending_started_at = NULL, error = ?2 \
             WHERE id = ?1 AND state IN ('queued', 'sending', 'failed')",
            params![id, bound_error(error)],
        )?;
        if updated == 0 {
            return Err(self.outbox_transition_error(&conn, id));
        }
        Ok(())
    }

    /// Dead-letters only if the row is still failed with attempts at
    /// or beyond `max_attempts` — one conditional update, so a user
    /// retry landing between mark_failed and dead-lettering is never
    /// silently killed. Returns whether the row transitioned.
    pub fn mark_dead_if_exhausted(&self, id: i64, max_attempts: u32) -> StorageResult<bool> {
        let conn = self.lock()?;
        let updated = conn.execute(
            "UPDATE outbox SET state = 'dead', next_attempt_at = NULL, \
                sending_started_at = NULL \
             WHERE id = ?1 AND state = 'failed' AND attempts >= ?2",
            params![id, i64::from(max_attempts)],
        )?;
        Ok(updated > 0)
    }

    /// Deletes an outbox entry outright. Returns whether a row was deleted.
    pub fn delete_outbox_entry(&self, id: i64) -> StorageResult<bool> {
        let conn = self.lock()?;
        let deleted = conn.execute("DELETE FROM outbox WHERE id = ?1", params![id])?;
        Ok(deleted > 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::{AccountRecord, DraftRecord};
    use mail_core::{CreateDraftData, DraftAttachment, OutgoingMessage, Participant};

    #[test]
    fn backoff_schedule() {
        assert_eq!(retry_backoff(0), 30);
        assert_eq!(retry_backoff(1), 60);
        assert_eq!(retry_backoff(2), 120);
        assert_eq!(retry_backoff(3), 240);
        assert_eq!(retry_backoff(100), 3600, "capped at one hour");
    }

    fn storage_with(id: &str, email: &str) -> Storage {
        let storage = Storage::open_in_memory().expect("open");
        storage
            .upsert_account(&AccountRecord::new(id, email, "imap"))
            .expect("account");
        storage
    }

    fn outgoing(subject: &str) -> OutgoingMessage {
        OutgoingMessage {
            to: vec![Participant::from_email("bob@test.emayl")],
            subject: subject.to_string(),
            body_text: "hello".to_string(),
            body_html: "<p>hello</p>".to_string(),
            ..OutgoingMessage::default()
        }
    }

    fn wrapped(account: &str, message: &OutgoingMessage) -> String {
        serde_json::json!({ "accountId": account, "message": message }).to_string()
    }

    #[test]
    fn durable_identity_and_claim_lifecycle() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        let mut message = outgoing("identity-1");
        message.message_id = Some("<identity-1@test.emayl>".to_string());
        message.date = Some("Thu, 10 Dec 2026 12:00:00 +0000".to_string());
        let id = storage
            .enqueue_with_meta(
                &wrapped("acc-1", &message),
                "2026-12-10T12:00:00Z",
                &EnqueueMeta {
                    account_id: Some("acc-1".to_string()),
                    kind: Some("send".to_string()),
                    ..EnqueueMeta::default()
                },
            )
            .expect("enqueue");
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.account_id.as_deref(), Some("acc-1"));
        assert_eq!(entry.kind.as_deref(), Some("send"));
        assert_eq!(entry.message_id.as_deref(), Some("<identity-1@test.emayl>"));
        // Claim moves to sending exactly once.
        let claimed = storage
            .claim_outbox_entry(id, "2026-12-10T12:00:00Z")
            .expect("claim")
            .expect("row");
        assert_eq!(claimed.state, "sending");
        assert_eq!(
            claimed.sending_started_at.as_deref(),
            Some("2026-12-10T12:00:00Z")
        );
        assert!(
            storage
                .claim_outbox_entry(id, "2026-12-10T12:00:00Z")
                .expect("reclaim")
                .is_none(),
            "second claim refused"
        );
        // Stale sweep: send -> uncertain, identity preserved, no due.
        let swept = storage
            .sweep_stale_sending("2026-12-10T13:00:00Z", 120)
            .expect("sweep");
        assert_eq!(swept, 1);
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "uncertain");
        assert_eq!(entry.message_id.as_deref(), Some("<identity-1@test.emayl>"));
        assert!(storage
            .dequeue_next_due("2026-12-11T00:00:00Z")
            .expect("due")
            .is_none());
        // Explicit retry revives with the same identity.
        let retried = storage
            .retry_outbox_entry("acc-1", id, true)
            .expect("retry");
        assert_eq!(retried.state, "queued");
        assert_eq!(
            retried.message_id.as_deref(),
            Some("<identity-1@test.emayl>")
        );
        assert_eq!(retried.attempts, 0);
    }

    #[test]
    fn account_scoping_is_exact_for_list_retry_and_restore() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        storage
            .upsert_account(&AccountRecord::new("acc-2", "carol@test.emayl", "imap"))
            .expect("acc-2");
        let id1 = storage
            .enqueue(&wrapped("acc-1", &outgoing("one")), "2026-12-10T12:00:00Z")
            .expect("enqueue1");
        let id2 = storage
            .enqueue(&wrapped("acc-2", &outgoing("two")), "2026-12-10T12:00:00Z")
            .expect("enqueue2");
        let list1 = storage.list_outbox_for_account("acc-1").expect("list1");
        assert_eq!(list1.len(), 1);
        assert_eq!(list1[0].id, id1);
        let list2 = storage.list_outbox_for_account("acc-2").expect("list2");
        assert_eq!(list2.len(), 1);
        assert_eq!(list2[0].id, id2);
        assert!(storage
            .get_outbox_entry_for_account("acc-2", id1)
            .expect("cross get")
            .is_none());
        // Fail acc-1's entry; acc-2 must not retry/restore it.
        storage
            .mark_failed_with_error(id1, "2026-12-10T12:00:00Z", Some("connect failed"))
            .expect("fail");
        assert!(matches!(
            storage.retry_outbox_entry("acc-2", id1, false),
            Err(StorageError::NotFound(_))
        ));
        assert!(matches!(
            storage.restore_outbox_draft("acc-2", id1),
            Err(StorageError::NotFound(_))
        ));
        let entry = storage.get_outbox_entry(id1).expect("get").expect("row");
        assert_eq!(
            entry.state, "failed",
            "cross-account attempts changed nothing"
        );
        assert_eq!(entry.error.as_deref(), Some("connect failed"));
    }

    #[test]
    fn uncertain_retry_without_acknowledgement_does_not_queue() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        let id = storage
            .enqueue(
                &wrapped("acc-1", &outgoing("maybe-sent")),
                "2026-12-10T12:00:00Z",
            )
            .expect("enqueue");
        storage
            .mark_uncertain(id, Some("connection reset during DATA"))
            .expect("uncertain");
        // A stale UI that still shows the entry as failed must not be
        // able to acknowledge a duplicate by retrying without the flag:
        // the retry is refused and no queued write occurs.
        assert!(matches!(
            storage.retry_outbox_entry("acc-1", id, false),
            Err(StorageError::InvalidInput(ref message)) if message.contains("uncertain")
        ));
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "uncertain", "no queued write without ack");
        // Explicit acknowledgement requeues; a definite failure then
        // retries with no acknowledgement needed.
        let retried = storage
            .retry_outbox_entry("acc-1", id, true)
            .expect("acknowledged retry");
        assert_eq!(retried.state, "queued");
        storage
            .mark_failed_with_error(id, "2026-12-10T12:05:00Z", Some("connect failed"))
            .expect("fail");
        let retried = storage
            .retry_outbox_entry("acc-1", id, false)
            .expect("failed retry needs no acknowledgement");
        assert_eq!(retried.state, "queued");
    }

    #[test]
    fn restore_failed_send_rebuilds_editable_draft_with_attachments() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        let mut message = outgoing("restore-me");
        message.attachments = vec![DraftAttachment {
            name: "notes.txt".to_string(),
            r#type: "text/plain".to_string(),
            size: 5,
            last_modified: 1,
            base64: "aGVsbG8=".to_string(),
        }];
        let snapshot = serde_json::to_string(&CreateDraftData {
            to: "bob@test.emayl".to_string(),
            cc: None,
            bcc: None,
            subject: "restore-me".to_string(),
            message: "<p>hello</p>".to_string(),
            attachments: Some(message.attachments.clone()),
            id: None,
            thread_id: None,
            from_email: None,
            in_reply_to: None,
            references: None,
            reply_to_message_id: None,
            is_forward: None,
            is_emayl_suggestion: None,
        })
        .expect("snapshot");
        let id = storage
            .enqueue_with_meta(
                &wrapped("acc-1", &message),
                "2026-12-10T12:00:00Z",
                &EnqueueMeta {
                    account_id: Some("acc-1".to_string()),
                    kind: Some("send".to_string()),
                    draft_snapshot_json: Some(snapshot),
                    ..EnqueueMeta::default()
                },
            )
            .expect("enqueue");
        // Queued and uncertain entries refuse restore; failed allows it.
        assert!(storage.restore_outbox_draft("acc-1", id).is_err());
        storage
            .mark_uncertain(id, Some("ambiguous"))
            .expect("uncertain");
        assert!(matches!(
            storage.restore_outbox_draft("acc-1", id),
            Err(StorageError::InvalidInput(_))
        ));
        storage
            .retry_outbox_entry("acc-1", id, true)
            .expect("retry");
        storage
            .mark_failed_with_error(id, "2026-12-10T12:05:00Z", Some("connect failed"))
            .expect("fail");
        let draft_id = storage.restore_outbox_draft("acc-1", id).expect("restore");
        let draft = storage
            .get_draft("acc-1", &draft_id)
            .expect("get draft")
            .expect("draft row");
        assert_eq!(draft.payload.subject, "restore-me");
        assert_eq!(draft.payload.attachments.as_ref().map(Vec::len), Some(1));
        assert_eq!(
            draft.payload.attachments.as_ref().expect("atts")[0].name,
            "notes.txt"
        );
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "restored");
        assert!(
            storage.restore_outbox_draft("acc-1", id).is_err(),
            "restore consumes"
        );
        assert!(storage
            .list_outbox_for_account("acc-1")
            .expect("list")
            .is_empty());
    }

    #[test]
    fn restore_reuses_retained_source_draft() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        storage
            .upsert_draft(&DraftRecord {
                id: "draft-9".to_string(),
                account_id: "acc-1".to_string(),
                thread_id: None,
                payload: CreateDraftData {
                    to: "bob@test.emayl".to_string(),
                    cc: None,
                    bcc: None,
                    subject: "kept".to_string(),
                    message: "<p>kept</p>".to_string(),
                    attachments: None,
                    id: Some("draft-9".to_string()),
                    thread_id: None,
                    from_email: None,
                    in_reply_to: None,
                    references: None,
                    reply_to_message_id: None,
                    is_forward: None,
                    is_emayl_suggestion: None,
                },
                updated_at: String::new(),
                server_message_id: None,
            })
            .expect("draft");
        let payload = serde_json::json!({
            "accountId": "acc-1",
            "sourceDraftId": "draft-9",
            "message": outgoing("kept"),
        })
        .to_string();
        let id = storage
            .enqueue(&payload, "2026-12-10T12:00:00Z")
            .expect("enqueue");
        assert!(storage
            .find_live_entry_for_draft("acc-1", "draft-9")
            .expect("live")
            .is_some());
        assert!(storage
            .find_live_entry_for_draft("acc-2", "draft-9")
            .expect("live cross")
            .is_none());
        storage
            .mark_failed_with_error(id, "2026-12-10T12:01:00Z", Some("connect failed"))
            .expect("fail");
        let draft_id = storage.restore_outbox_draft("acc-1", id).expect("restore");
        assert_eq!(draft_id, "draft-9", "retained draft reused, not cloned");
    }

    #[test]
    fn enqueue_keeps_a_draft_edited_after_the_snapshot() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        let old = draft_record("d-1", "acc-1", "old");
        storage.upsert_draft(&old).expect("draft");
        let snapshot = serde_json::to_string(&old.payload).unwrap();
        // A newer edit lands between the snapshot read and the enqueue.
        storage.upsert_draft(&draft_record("d-1", "acc-1", "newer")).expect("edit");
        let meta = EnqueueMeta {
            account_id: Some("acc-1".into()),
            kind: Some("send".into()),
            source_draft_id: Some("d-1".into()),
            draft_snapshot_json: Some(snapshot),
            consume_drafts: vec!["d-1".into()],
            ..EnqueueMeta::default()
        };
        storage
            .enqueue_with_meta(&wrapped("acc-1", &outgoing("old")), "", &meta)
            .expect("enqueue");
        assert!(storage.get_draft("acc-1", "d-1").unwrap().is_some(), "newer edit kept");

        // An unchanged draft is consumed.
        let same = draft_record("d-2", "acc-1", "same");
        storage.upsert_draft(&same).expect("draft");
        let meta = EnqueueMeta {
            source_draft_id: Some("d-2".into()),
            draft_snapshot_json: Some(serde_json::to_string(&same.payload).unwrap()),
            consume_drafts: vec!["d-2".into()],
            ..meta
        };
        storage
            .enqueue_with_meta(&wrapped("acc-1", &outgoing("same")), "", &meta)
            .expect("enqueue");
        assert!(storage.get_draft("acc-1", "d-2").unwrap().is_none());
    }

    fn draft_record(id: &str, account: &str, subject: &str) -> DraftRecord {
        DraftRecord {
            id: id.to_string(),
            account_id: account.to_string(),
            thread_id: None,
            payload: CreateDraftData {
                to: "bob@test.emayl".to_string(),
                cc: None,
                bcc: None,
                subject: subject.to_string(),
                message: format!("<p>{subject}</p>"),
                attachments: None,
                id: Some(id.to_string()),
                thread_id: None,
                from_email: None,
                in_reply_to: None,
                references: None,
                reply_to_message_id: None,
                is_forward: None,
                is_emayl_suggestion: None,
            },
            updated_at: String::new(),
            server_message_id: None,
        }
    }

    #[test]
    fn enqueue_dedupe_is_transactional_per_draft() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        storage
            .upsert_account(&AccountRecord::new("acc-2", "carol@test.emayl", "imap"))
            .expect("acc-2");
        let payload = |account: &str| {
            serde_json::json!({
                "accountId": account,
                "sourceDraftId": "draft-dup",
                "message": outgoing("dup"),
            })
            .to_string()
        };
        let first = storage.enqueue(&payload("acc-1"), "").expect("first");
        // Second submit from the same draft (even via the plain
        // enqueue path) is refused by the storage-level guard.
        assert!(matches!(
            storage.enqueue(&payload("acc-1"), ""),
            Err(StorageError::InvalidInput(_))
        ));
        // Same draft id under another account is a different send.
        storage
            .enqueue(&payload("acc-2"), "")
            .expect("other account");
        // Once the first entry leaves live states, the draft may send again.
        storage
            .mark_sent_and_consume_draft(first, "acc-1", None, None)
            .expect("sent");
        storage.enqueue(&payload("acc-1"), "").expect("after sent");
    }

    #[test]
    fn restore_refused_while_worker_claimed_no_orphan_draft() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        let id = storage
            .enqueue(&wrapped("acc-1", &outgoing("race")), "2026-12-10T12:00:00Z")
            .expect("enqueue");
        storage
            .mark_failed_with_error(id, "2026-12-10T12:00:00Z", Some("rejected"))
            .expect("fail");
        // Worker claims the due failed entry; restore must lose cleanly.
        let claimed = storage
            .claim_outbox_entry(id, "2026-12-10T12:02:00Z")
            .expect("claim")
            .expect("claimed");
        assert_eq!(claimed.state, "sending");
        assert!(matches!(
            storage.restore_outbox_draft("acc-1", id),
            Err(StorageError::InvalidInput(_))
        ));
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "sending", "claim not overwritten by restore");
        assert!(
            storage.list_drafts("acc-1").expect("drafts").is_empty(),
            "no orphan restored draft from the lost race"
        );
    }

    #[test]
    fn dead_letter_if_exhausted_never_kills_a_user_retry() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        let exhaust = |storage: &Storage, id: i64| {
            let base = parse_iso8601_seconds("2026-12-10T00:00:00Z").expect("base");
            for i in 0..8i64 {
                let now = crate::format_iso8601_utc(base + i * 7200);
                assert!(
                    storage
                        .claim_outbox_entry(id, &now)
                        .expect("claim")
                        .is_some(),
                    "claim {i}"
                );
                storage.mark_failed(id, &now).expect("fail");
            }
        };
        let id = storage
            .enqueue(
                &wrapped("acc-1", &outgoing("doomed")),
                "2026-12-10T00:00:00Z",
            )
            .expect("enqueue");
        exhaust(&storage, id);
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!((entry.state.as_str(), entry.attempts), ("failed", 8));
        // User retry lands first: dead-letter must refuse.
        storage
            .retry_outbox_entry("acc-1", id, false)
            .expect("retry");
        assert!(!storage.mark_dead_if_exhausted(id, 8).expect("dead check"));
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "queued", "retry survives the dead-letter");
        // Genuinely exhausted rows still dead-letter in one step.
        let id2 = storage
            .enqueue(
                &wrapped("acc-1", &outgoing("doomed-2")),
                "2026-12-10T00:00:00Z",
            )
            .expect("enqueue2");
        exhaust(&storage, id2);
        assert!(storage
            .mark_dead_if_exhausted(id2, 8)
            .expect("dead check 2"));
        assert_eq!(
            storage
                .get_outbox_entry(id2)
                .expect("get")
                .expect("row")
                .state,
            "dead"
        );
    }

    #[test]
    fn sent_consume_preserves_post_enqueue_draft_edits() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        let original = draft_record("draft-e", "acc-1", "original");
        storage.upsert_draft(&original).expect("draft");
        let snapshot = serde_json::to_string(&original.payload).expect("snapshot");
        let payload = serde_json::json!({
            "accountId": "acc-1",
            "sourceDraftId": "draft-e",
            "message": outgoing("original"),
        })
        .to_string();
        let id = storage
            .enqueue_with_meta(
                &payload,
                "",
                &EnqueueMeta {
                    account_id: Some("acc-1".to_string()),
                    kind: Some("send".to_string()),
                    source_draft_id: Some("draft-e".to_string()),
                    draft_snapshot_json: Some(snapshot.clone()),
                    ..EnqueueMeta::default()
                },
            )
            .expect("enqueue");
        // User edits the retained draft after enqueue.
        storage
            .upsert_draft(&draft_record("draft-e", "acc-1", "edited after enqueue"))
            .expect("edit");
        storage
            .claim_outbox_entry(id, "2026-12-10T12:00:00Z")
            .expect("claim")
            .expect("claimed");
        storage
            .mark_sent_and_consume_draft(id, "acc-1", Some("draft-e"), Some(&snapshot))
            .expect("sent");
        let draft = storage
            .get_draft("acc-1", "draft-e")
            .expect("get")
            .expect("edited draft preserved");
        assert_eq!(draft.payload.subject, "edited after enqueue");
        // Unedited drafts are still consumed.
        let clean = draft_record("draft-c", "acc-1", "clean");
        storage.upsert_draft(&clean).expect("draft2");
        let clean_snapshot = serde_json::to_string(&clean.payload).expect("snapshot2");
        let id2 = storage
            .enqueue_with_meta(
                &serde_json::json!({
                    "accountId": "acc-1",
                    "sourceDraftId": "draft-c",
                    "message": outgoing("clean"),
                })
                .to_string(),
                "",
                &EnqueueMeta {
                    account_id: Some("acc-1".to_string()),
                    kind: Some("send".to_string()),
                    source_draft_id: Some("draft-c".to_string()),
                    draft_snapshot_json: Some(clean_snapshot.clone()),
                    ..EnqueueMeta::default()
                },
            )
            .expect("enqueue2");
        storage
            .mark_sent_and_consume_draft(id2, "acc-1", Some("draft-c"), Some(&clean_snapshot))
            .expect("sent2");
        assert!(storage
            .get_draft("acc-1", "draft-c")
            .expect("get2")
            .is_none());
    }

    #[test]
    fn legacy_pre0008_send_rows_park_uncertain_new_rows_do_not() {
        let storage = storage_with("acc-1", "alice@test.emayl");
        // Rows enqueued by current code (kind recorded).
        let fresh = storage
            .enqueue(
                &wrapped("acc-1", &outgoing("fresh")),
                "2026-12-10T12:00:00Z",
            )
            .expect("fresh");
        // Simulate pre-0008 rows: columns never recorded.
        let legacy_queued = storage
            .enqueue(
                &wrapped("acc-1", &outgoing("legacy-q")),
                "2026-12-10T11:00:00Z",
            )
            .expect("legacy q");
        let legacy_failed = storage
            .enqueue(
                &wrapped("acc-1", &outgoing("legacy-f")),
                "2026-12-10T11:00:00Z",
            )
            .expect("legacy f");
        let legacy_move = storage
            .enqueue(
                &serde_json::json!({
                    "kind": "move", "accountId": "acc-1",
                    "mailbox": "INBOX", "uids": [7], "toMailbox": "Trash", "target": "TRASH",
                })
                .to_string(),
                "2026-12-10T11:00:00Z",
            )
            .expect("legacy move");
        {
            let conn = storage.lock().expect("lock");
            for (id, state, attempts) in [
                (legacy_queued, "queued", 0i64),
                (legacy_failed, "failed", 2i64),
                (legacy_move, "queued", 0i64),
            ] {
                conn.execute(
                    "UPDATE outbox SET kind = NULL, account_id = NULL, \
                        source_draft_id = NULL, message_id = NULL, state = ?2, attempts = ?3 \
                     WHERE id = ?1",
                    rusqlite::params![id, state, attempts],
                )
                .expect("simulate legacy");
            }
        }
        // The open-time repair marker already ran on this fresh DB;
        // clear it so the simulated pre-0008 rows are backfilled.
        {
            let conn = storage.lock().expect("lock");
            conn.execute(
                "DELETE FROM settings WHERE key = 'outbox_columns_repair_v1'",
                [],
            )
            .expect("clear marker");
        }
        storage.repair_outbox_columns().expect("repair");
        let get = |id: i64| storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(get(legacy_queued).state, "uncertain");
        assert_eq!(get(legacy_failed).state, "uncertain");
        assert!(
            get(legacy_queued)
                .error
                .as_deref()
                .unwrap_or("")
                .contains("pre-upgrade"),
            "{:?}",
            get(legacy_queued)
        );
        assert_eq!(
            get(legacy_move).state,
            "queued",
            "idempotent ops keep flowing"
        );
        assert_eq!(get(fresh).state, "queued", "current-code rows unaffected");
        // Parked rows are not due and cannot be restored.
        assert!(matches!(
            storage.restore_outbox_draft("acc-1", legacy_queued),
            Err(StorageError::InvalidInput(_))
        ));
    }
}
