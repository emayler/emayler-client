use rusqlite::{params, Connection, OptionalExtension};

use crate::error::{StorageError, StorageResult};
use crate::now_iso8601;

/// One numbered schema migration. Migrations are applied once, in version
/// order, and recorded in the _migrations table.
#[derive(Debug, Clone, Copy)]
pub struct Migration {
    /// Monotonic migration version.
    pub version: u32,
    /// Short human-readable migration name.
    pub name: &'static str,
    /// SQL executed atomically for this migration.
    pub sql: &'static str,
}

/// All migrations known to this crate, in ascending version order.
pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial_schema",
        sql: MIGRATION_0001,
    },
    Migration {
        version: 2,
        name: "folder_sync_state_and_new_mail_queue",
        sql: MIGRATION_0002,
    },
    Migration {
        version: 3,
        name: "imap_settings_security_plain",
        sql: MIGRATION_0003,
    },
    Migration {
        version: 4,
        name: "labels_thread_labels_snooze_moves",
        sql: MIGRATION_0004,
    },
    Migration {
        version: 5,
        name: "notes_and_email_templates",
        sql: MIGRATION_0005,
    },
    Migration {
        version: 6,
        name: "thread_assembly_index",
        sql: MIGRATION_0006,
    },
    Migration {
        version: 7,
        name: "account_scoped_thread_keys",
        sql: MIGRATION_0007,
    },
    Migration {
        version: 8,
        name: "outbox_recovery_columns",
        sql: MIGRATION_0008,
    },
    Migration {
        version: 9,
        name: "outbox_state_index",
        sql: MIGRATION_0009,
    },
    Migration {
        version: 10,
        name: "message_search_index_and_contacts",
        sql: MIGRATION_0010,
    },
    Migration {
        version: 11,
        name: "drafts_server_message_id",
        sql: MIGRATION_0011,
    },
    Migration {
        version: 12,
        name: "discarded_draft_tombstones",
        sql: MIGRATION_0012,
    },
];

/// Discarded-draft tombstones (migration 0012).
///
/// A discarded draft's server copy is expunged by Message-ID, but a Drafts sync
/// that was already in flight (or its mirror row) can land after the local
/// cleanup and bring the copy back as a ghost mirror row. The tombstone keeps the
/// normalised Message-ID of every draft we discarded so ingest drops matching
/// mirror rows and a purge heals ones that already slipped in. It is cleared when
/// the same Message-ID is uploaded again (a re-saved draft). The backfill covers
/// builds that already completed a `deleteDraft` without ever recording it: every
/// finished `deleteDraft` with no later `appendDraft` for the same Message-ID.
const MIGRATION_0012: &str = r#"
CREATE TABLE discarded_drafts (
    account_id TEXT NOT NULL,
    rfc_key TEXT NOT NULL,
    discarded_at TEXT NOT NULL,
    PRIMARY KEY (account_id, rfc_key)
);

INSERT OR IGNORE INTO discarded_drafts(account_id, rfc_key, discarded_at)
SELECT o.account_id, lower(trim(o.message_id, '<> ')), MAX(o.created_at)
FROM outbox o
WHERE o.kind = 'deleteDraft'
  AND o.state = 'sent'
  AND o.account_id IS NOT NULL
  AND o.message_id IS NOT NULL
  AND trim(o.message_id, '<> ') <> ''
  AND NOT EXISTS (
      SELECT 1 FROM outbox a
      WHERE a.kind = 'appendDraft'
        AND a.account_id = o.account_id
        AND a.id > o.id
        AND lower(trim(a.message_id, '<> ')) = lower(trim(o.message_id, '<> '))
  )
GROUP BY o.account_id, lower(trim(o.message_id, '<> '));
"#;

/// Draft server-copy identity (migration 0011).
///
/// Local drafts upload to the IMAP Drafts mailbox via APPEND. APPENDUID
/// is not surfaced by the protocol layer, so the uploaded copy is
/// identified by a stable RFC Message-ID instead: the column holds the
/// Message-ID stamped into every uploaded copy of this draft, letting
/// the upload worker find and replace/delete the previous server copy
/// (and the Drafts-folder merge dedupe local rows against synced
/// server rows carrying the same Message-ID). NULL until first upload
/// (or adoption of a server draft, which carries its existing id).
const MIGRATION_0011: &str = r#"
ALTER TABLE drafts ADD COLUMN server_message_id TEXT;
"#;

/// Initial schema (migration 0001). Two deliberate additions to the sketch
/// in docs/DATA_CONTRACTS.md, both required by the task spec:
/// messages.body_text (so the external-content FTS5 table can sync body
/// text through triggers) and messages.parsed_json (the serialized
/// ParsedMessage envelope, so get_thread can faithfully reconstruct
/// recipients, tags, threading headers, and attachments that have no
/// dedicated columns).
const MIGRATION_0001: &str = r#"
CREATE TABLE accounts (
    id TEXT PRIMARY KEY,
    email TEXT NOT NULL,
    name TEXT,
    provider_id TEXT NOT NULL CHECK (provider_id IN ('imap', 'gmail', 'microsoft')),
    status TEXT NOT NULL DEFAULT 'active',
    is_default INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE imap_settings (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    imap_host TEXT NOT NULL,
    imap_port INTEGER NOT NULL,
    imap_security TEXT NOT NULL CHECK (imap_security IN ('tls', 'starttls')),
    imap_username TEXT NOT NULL,
    smtp_host TEXT NOT NULL,
    smtp_port INTEGER NOT NULL,
    smtp_security TEXT NOT NULL CHECK (smtp_security IN ('tls', 'starttls')),
    smtp_username TEXT NOT NULL,
    auth_method TEXT NOT NULL CHECK (auth_method IN ('password', 'xoauth2')),
    server_saves_sent INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE mailboxes (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    delimiter TEXT,
    special_use TEXT,
    uidvalidity INTEGER NOT NULL,
    last_uid INTEGER NOT NULL DEFAULT 0,
    last_sync_at TEXT,
    UNIQUE (account_id, name)
);

CREATE TABLE messages (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    mailbox_id TEXT NOT NULL REFERENCES mailboxes(id) ON DELETE CASCADE,
    uid INTEGER NOT NULL,
    message_id TEXT,
    thread_id TEXT NOT NULL,
    subject TEXT,
    sender_name TEXT,
    sender_email TEXT,
    received_at TEXT NOT NULL,
    unread INTEGER NOT NULL DEFAULT 1,
    flagged INTEGER NOT NULL DEFAULT 0,
    size INTEGER NOT NULL DEFAULT 0,
    category TEXT,
    draft INTEGER NOT NULL DEFAULT 0,
    body_text TEXT,
    parsed_json TEXT,
    UNIQUE (mailbox_id, uid)
);

CREATE INDEX idx_messages_thread ON messages(thread_id);
CREATE INDEX idx_messages_account_received ON messages(account_id, received_at DESC);
CREATE INDEX idx_messages_account_thread ON messages(account_id, thread_id);

CREATE TABLE message_blobs (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE ON UPDATE CASCADE,
    raw_mime BLOB,
    processed_html TEXT,
    body_text TEXT
);

CREATE TABLE threads (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    summary_json TEXT
);

CREATE TABLE drafts (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    thread_id TEXT,
    payload_json TEXT NOT NULL,
    updated_at TEXT NOT NULL
);

CREATE TABLE outbox (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    payload_json TEXT NOT NULL,
    state TEXT NOT NULL DEFAULT 'queued',
    attempts INTEGER NOT NULL DEFAULT 0,
    next_attempt_at TEXT,
    created_at TEXT NOT NULL
);

CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL
);

CREATE VIRTUAL TABLE message_fts USING fts5(
    subject,
    body_text,
    sender_email,
    content = 'messages',
    content_rowid = 'rowid'
);

CREATE TRIGGER messages_ai AFTER INSERT ON messages BEGIN
    INSERT INTO message_fts(rowid, subject, body_text, sender_email)
    VALUES (new.rowid, new.subject, new.body_text, new.sender_email);
END;

CREATE TRIGGER messages_ad AFTER DELETE ON messages BEGIN
    INSERT INTO message_fts(message_fts, rowid, subject, body_text, sender_email)
    VALUES ('delete', old.rowid, old.subject, old.body_text, old.sender_email);
END;

CREATE TRIGGER messages_au AFTER UPDATE ON messages BEGIN
    INSERT INTO message_fts(message_fts, rowid, subject, body_text, sender_email)
    VALUES ('delete', old.rowid, old.subject, old.body_text, old.sender_email);
    INSERT INTO message_fts(rowid, subject, body_text, sender_email)
    VALUES (new.rowid, new.subject, new.body_text, new.sender_email);
END;
"#;

/// Folder sync state plus the new-mail queue (migration 0002).
///
/// folder_sync_state holds per-folder sync state beyond the mailboxes
/// table (uid_next, backfill cursor/done, polls, CONDSTORE high-water
/// modseq, last message count, mapped system label / skip flag).
/// new_mail_queue is the storage-backed imap_new_mail table: live
/// incoming threads queued for notifications/AI, drained by
/// take_new_mail_threads. UNIQUE (account_id, thread_id) mirrors
/// upstream INSERT OR IGNORE so a thread is queued at most once.
const MIGRATION_0002: &str = r#"
CREATE TABLE folder_sync_state (
    mailbox_id TEXT PRIMARY KEY REFERENCES mailboxes(id) ON DELETE CASCADE,
    uid_next INTEGER NOT NULL DEFAULT 0,
    backfill_cursor INTEGER NOT NULL DEFAULT 0,
    backfill_done INTEGER NOT NULL DEFAULT 0,
    polls INTEGER NOT NULL DEFAULT 0,
    highest_modseq INTEGER NOT NULL DEFAULT 0,
    messages INTEGER NOT NULL DEFAULT 0,
    system_label TEXT,
    skip INTEGER NOT NULL DEFAULT 0
);

CREATE TABLE new_mail_queue (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL,
    created_at TEXT NOT NULL,
    UNIQUE (account_id, thread_id)
);
CREATE INDEX idx_new_mail_queue_account ON new_mail_queue(account_id, id);
"#;

/// Migration 0003: widen imap_settings' security CHECK to include 'plain'.
/// 'plain' exists for dev/test builds only (cargo feature dev-greenmail on
/// the client; docs/SECURITY_MODEL.md T4): the real enforcement point is the
/// transport layer, where release builds refuse plaintext sockets outright.
/// SQLite cannot ALTER a CHECK, so the table is rebuilt and copied.
const MIGRATION_0003: &str = r#"
CREATE TABLE imap_settings_new (
    account_id TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    imap_host TEXT NOT NULL,
    imap_port INTEGER NOT NULL,
    imap_security TEXT NOT NULL CHECK (imap_security IN ('tls', 'starttls', 'plain')),
    imap_username TEXT NOT NULL,
    smtp_host TEXT NOT NULL,
    smtp_port INTEGER NOT NULL,
    smtp_security TEXT NOT NULL CHECK (smtp_security IN ('tls', 'starttls', 'plain')),
    smtp_username TEXT NOT NULL,
    auth_method TEXT NOT NULL CHECK (auth_method IN ('password', 'xoauth2')),
    server_saves_sent INTEGER NOT NULL DEFAULT 0
);
INSERT INTO imap_settings_new (account_id, imap_host, imap_port, imap_security, imap_username,
    smtp_host, smtp_port, smtp_security, smtp_username, auth_method, server_saves_sent)
SELECT account_id, imap_host, imap_port, imap_security, imap_username,
    smtp_host, smtp_port, smtp_security, smtp_username, auth_method, server_saves_sent
FROM imap_settings;
DROP TABLE imap_settings;
ALTER TABLE imap_settings_new RENAME TO imap_settings;
"#;

/// Labels, thread-label membership, snooze state, and local thread moves
/// (migration 0004).
///
/// - labels: one row per user/system label per account; color is the
///   JSON {backgroundColor, textColor} pair or NULL.
/// - thread_labels: generic label membership for a thread (user labels
///   plus reserved system ids such as IMPORTANT/STARRED/SNOOZED). No
///   foreign key to threads: thread rows are optional summaries, while
///   messages are the authoritative thread membership.
/// - snoozed_threads: wake_at normalized to YYYY-MM-DDTHH:MM:SSZ so the
///   read-time filter (wake_at > now) is a plain string comparison.
///   Expired rows are ignored by readers; no background waker exists.
/// - messages.moved_to: canonical system label (INBOX/SENT/DRAFT/
///   TRASH/ARCHIVE/SPAM) when the thread was locally moved. The origin
///   mailbox_id/uid stay untouched (uids are per-mailbox), and folder
///   filters treat moved_to as authoritative when present.
/// - messages.important: mirrors the reserved IMPORTANT thread label
///   for cheap folder/search filtering.
const MIGRATION_0004: &str = r#"
CREATE TABLE labels (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    color TEXT,
    type TEXT NOT NULL DEFAULT 'user' CHECK (type IN ('user', 'system')),
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (account_id, name)
);
CREATE INDEX idx_labels_account ON labels(account_id);

CREATE TABLE thread_labels (
    thread_id TEXT NOT NULL,
    label_id TEXT NOT NULL,
    PRIMARY KEY (thread_id, label_id)
);
CREATE INDEX idx_thread_labels_label ON thread_labels(label_id);

CREATE TABLE snoozed_threads (
    thread_id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    wake_at TEXT NOT NULL
);
CREATE INDEX idx_snoozed_threads_account ON snoozed_threads(account_id);

ALTER TABLE messages ADD COLUMN moved_to TEXT;
ALTER TABLE messages ADD COLUMN important INTEGER NOT NULL DEFAULT 0;
CREATE INDEX idx_messages_moved_to ON messages(moved_to);
CREATE INDEX idx_messages_important ON messages(important);
"#;

/// Per-thread notes and per-account email templates (migration 0005).
///
/// Mirrors the upstream note / email_template tables (upstream
/// schema.ts) with the account as the ownership scope: notes are
/// attached to a thread id (no FK: thread rows are optional summaries,
/// messages are authoritative) and sort_order is the wire field
/// upstream calls "order" (ORDER is a SQL keyword). Templates carry
/// their to/cc/bcc recipient lists as JSON string arrays (NULL when
/// unset) and are unique per (account, name) like upstream.
const MIGRATION_0005: &str = r#"
CREATE TABLE notes (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL,
    content TEXT NOT NULL,
    color TEXT NOT NULL DEFAULT 'default',
    is_pinned INTEGER NOT NULL DEFAULT 0,
    sort_order INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE INDEX idx_notes_account_thread ON notes(account_id, thread_id);

CREATE TABLE email_templates (
    id TEXT PRIMARY KEY,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    subject TEXT,
    body TEXT,
    to_json TEXT,
    cc_json TEXT,
    bcc_json TEXT,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    UNIQUE (account_id, name)
);
CREATE INDEX idx_email_templates_account ON email_templates(account_id);
"#;

/// Thread-assembly composite index (migration 0006).
///
/// assemble_thread filters (account_id, thread_id) and orders by
/// (received_at, uid, id); without this index (and without ANALYZE
/// statistics) the planner scans every message in the account and sorts
/// the survivors (~400x slower at 10k messages).
const MIGRATION_0006: &str = r#"
CREATE INDEX idx_messages_acct_thread_recv
    ON messages(account_id, thread_id, received_at, uid, id);
"#;

/// Account-scoped thread keys (migration 0007, audit R2 P0).
///
/// Thread ids are content-derived (root Message-ID / subject), so the
/// same key legitimately exists in two accounts. Previously `threads`
/// PK was id alone (upsert stole the other account's row),
/// `snoozed_threads` PK was thread_id alone, and `thread_labels` had
/// no account column at all — cross-account corruption/leakage. All
/// three become composite (account_id, ...) keys. thread_labels rows
/// are backfilled from messages; rows with no attributable account
/// (thread has no messages anywhere) are dropped.
const MIGRATION_0007: &str = r#"
CREATE TABLE threads_v7 (
    id TEXT NOT NULL,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    summary_json TEXT,
    PRIMARY KEY (account_id, id)
);
INSERT INTO threads_v7(id, account_id, summary_json)
    SELECT id, account_id, summary_json FROM threads;
DROP TABLE threads;
ALTER TABLE threads_v7 RENAME TO threads;

CREATE TABLE snoozed_v7 (
    thread_id TEXT NOT NULL,
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    wake_at TEXT NOT NULL,
    PRIMARY KEY (account_id, thread_id)
);
INSERT INTO snoozed_v7(thread_id, account_id, wake_at)
    SELECT thread_id, account_id, wake_at FROM snoozed_threads;
DROP TABLE snoozed_threads;
ALTER TABLE snoozed_v7 RENAME TO snoozed_threads;
CREATE INDEX idx_snoozed_threads_account ON snoozed_threads(account_id);

CREATE TABLE thread_labels_v7 (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL,
    label_id TEXT NOT NULL,
    PRIMARY KEY (account_id, thread_id, label_id)
);
INSERT INTO thread_labels_v7(account_id, thread_id, label_id)
    SELECT DISTINCT m.account_id, tl.thread_id, tl.label_id
    FROM thread_labels tl JOIN messages m ON m.thread_id = tl.thread_id;
DROP TABLE thread_labels;
ALTER TABLE thread_labels_v7 RENAME TO thread_labels;
CREATE INDEX idx_thread_labels_label ON thread_labels(label_id);
"#;

/// Outbox recovery columns (migration 0008).
///
/// The outbox previously keyed work only by an autoincrement id and an
/// unscoped payload: account/kind/draft/Message-ID lived only inside
/// payload_json (or nowhere, for bare payloads), so recovery listing,
/// retry, and draft restore could not be account-scoped and a bare
/// payload could be sent from the default account. These nullable
/// columns mirror the payload facts (backfilled in Rust by
/// Storage::repair_outbox_columns on open, which also handles rows
/// the SQL cannot classify) and support the `sending` claim plus the
/// terminal `uncertain`/`restored` states:
///
/// - account_id: owning account (NULL = unprovable, never guessed).
/// - kind: send|move|flagStore.
/// - source_draft_id: draft consumed by a send (kept until sent).
/// - message_id: stable Message-ID persisted at enqueue.
/// - error: last failure/ambiguity detail.
/// - sending_started_at: claim timestamp for crash sweeps.
/// - draft_snapshot_json: CreateDraftData snapshot for restore.
const MIGRATION_0008: &str = r#"
ALTER TABLE outbox ADD COLUMN account_id TEXT;
ALTER TABLE outbox ADD COLUMN kind TEXT;
ALTER TABLE outbox ADD COLUMN source_draft_id TEXT;
ALTER TABLE outbox ADD COLUMN message_id TEXT;
ALTER TABLE outbox ADD COLUMN error TEXT;
ALTER TABLE outbox ADD COLUMN sending_started_at TEXT;
ALTER TABLE outbox ADD COLUMN draft_snapshot_json TEXT;
CREATE INDEX idx_outbox_account_state ON outbox(account_id, state);
CREATE INDEX idx_outbox_source_draft ON outbox(source_draft_id);
"#;

/// Outbox state index (migration 0009).
///
/// Sync status counts queued/failed/dead entries with `COUNT(*) WHERE
/// state = ?`; without an index on the leading state column that scan
/// reads every outbox row (and previously loaded every payload). This
/// makes the depth counters cheap indexed lookups.
const MIGRATION_0009: &str = r#"
CREATE INDEX idx_outbox_state ON outbox(state);
"#;

/// Structured search index + known contacts (migration 0010, audit
/// E-06/E-19/E-25):
///
/// - message_meta holds lightweight per-message projections of parsed_json
///   (tags_json, has_attachment, has_image) in a small side table so list
///   summaries, label filters, and has: predicates never touch the huge
///   messages row payload / blobs.
/// - message_recipients indexes to/cc/bcc participants per message so
///   to:/cc:/bcc: search is field-exact (matching the in-memory
///   evaluator) instead of one LIKE across all of parsed_json.
/// - contacts holds the lowercased recipient addresses of Sent mail per
///   account, replacing the per-message instr() scan in
///   is_known_contact with an indexed primary-key lookup.
/// - idx_messages_account_message_id makes message_id_exists indexed.
///
/// The migration itself only creates the empty tables and a pending
/// marker; a background job backfills existing rows in bounded chunks
/// (see `Storage::backfill_message_search_index_chunk`) so upgrading a
/// large mailbox never blocks app startup. Secondary indexes and the
/// aggregate contacts table are built after the bulk inserts complete.
/// While the marker is pending, readers fall back to parsed_json for
/// rows without index data.
const MIGRATION_0010: &str = r#"
CREATE TABLE message_meta (
    message_id TEXT PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE ON UPDATE CASCADE,
    account_id TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    has_attachment INTEGER NOT NULL DEFAULT 0,
    has_image INTEGER NOT NULL DEFAULT 0,
    tags_json TEXT
);

CREATE TABLE message_recipients (
    message_id TEXT NOT NULL REFERENCES messages(id) ON DELETE CASCADE ON UPDATE CASCADE,
    field TEXT NOT NULL CHECK (field IN ('to', 'cc', 'bcc')),
    email_lower TEXT NOT NULL,
    name_lower TEXT NOT NULL DEFAULT '',
    PRIMARY KEY (message_id, field, email_lower, name_lower)
);

CREATE TABLE contacts (
    account_id TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    email_lower TEXT NOT NULL,
    PRIMARY KEY (account_id, email_lower)
);

INSERT INTO settings(key, value_json)
VALUES ('message_search_index_backfill_v1', '{"complete":false,"last_rowid":0}')
ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json;
"#;

/// Settings key recording migration 0010's background backfill progress.
pub(crate) const SEARCH_INDEX_BACKFILL_KEY: &str = "message_search_index_backfill_v1";

/// Reads the migration 0010 backfill marker: (complete, last_rowid). A
/// missing or unreadable marker is treated as pending from rowid 0.
fn read_backfill_state(conn: &Connection) -> StorageResult<(bool, i64)> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT value_json FROM settings WHERE key = ?1",
            params![SEARCH_INDEX_BACKFILL_KEY],
            |row| row.get(0),
        )
        .optional()?;
    let Some(raw) = raw else {
        return Ok((false, 0));
    };
    let value: serde_json::Value = serde_json::from_str(&raw).unwrap_or(serde_json::Value::Null);
    let complete = value
        .get("complete")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    let last_rowid = value
        .get("last_rowid")
        .and_then(serde_json::Value::as_i64)
        .unwrap_or(0);
    Ok((complete, last_rowid))
}

/// Whether migration 0010's search/contact index has finished backfilling.
pub(crate) fn search_index_complete_conn(conn: &Connection) -> StorageResult<bool> {
    Ok(read_backfill_state(conn)?.0)
}

/// Creates the secondary indexes and the aggregate contacts table after
/// the migration 0010 bulk inserts, then marks the backfill complete.
/// Must run inside the caller's transaction.
fn complete_search_index_backfill_conn(conn: &Connection) -> StorageResult<()> {
    conn.execute_batch(
        "INSERT OR IGNORE INTO contacts(account_id, email_lower)
         SELECT DISTINCT m.account_id, r.email_lower
         FROM message_recipients r
         JOIN messages m ON m.id = r.message_id
         JOIN mailboxes mb ON mb.id = m.mailbox_id
         LEFT JOIN folder_sync_state s ON s.mailbox_id = mb.id
         WHERE r.email_lower <> ''
           AND (s.system_label = 'SENT'
                OR lower(coalesce(mb.special_use, '')) LIKE '%sent%'
                OR lower(mb.name) IN ('sent', 'sent mail', 'sent items'));
         CREATE INDEX IF NOT EXISTS idx_message_meta_account_thread
             ON message_meta(account_id, thread_id);
         CREATE INDEX IF NOT EXISTS idx_messages_account_message_id
             ON messages(account_id, message_id);",
    )?;
    conn.execute(
        "INSERT INTO settings(key, value_json) VALUES (?1, ?2) \
         ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
        params![
            SEARCH_INDEX_BACKFILL_KEY,
            r#"{"complete":true,"last_rowid":0}"#
        ],
    )?;
    Ok(())
}

/// Inserts message_meta and message_recipients rows for every message whose
/// rowid falls in (start_rowid, end_rowid]. Both statements read parsed_json
/// directly in one pass (no temp copy of the envelopes) and rely on the
/// tables' primary-key constraints / OR IGNORE rather than maintaining the
/// secondary indexes per row while bulk filling.
fn apply_search_index_rows_conn(
    conn: &Connection,
    start_rowid: i64,
    end_rowid: i64,
) -> StorageResult<()> {
    conn.execute(
        r#"INSERT OR IGNORE INTO message_meta(
               message_id, account_id, thread_id, has_attachment, has_image, tags_json)
           SELECT m.id, m.account_id, m.thread_id,
                  CASE WHEN json_valid(m.parsed_json)
                            AND json_type(m.parsed_json, '$.attachments') = 'array'
                            AND json_array_length(m.parsed_json, '$.attachments') > 0
                       THEN 1 ELSE 0 END,
                  CASE WHEN json_valid(m.parsed_json)
                            AND json_type(m.parsed_json, '$.attachments') = 'array'
                            AND EXISTS (
                                SELECT 1 FROM json_each(m.parsed_json, '$.attachments') AS att
                                WHERE json_type(att.value) = 'object'
                                  AND substr(lower(coalesce(json_extract(att.value, '$.mimeType'), '')), 1, 6) = 'image/'
                            )
                       THEN 1 ELSE 0 END,
                  CASE WHEN json_valid(m.parsed_json)
                            AND json_type(m.parsed_json, '$.tags') = 'array'
                       THEN json_extract(m.parsed_json, '$.tags') ELSE NULL END
           FROM messages m
           WHERE m.rowid > ?1 AND m.rowid <= ?2"#,
        params![start_rowid, end_rowid],
    )?;
    conn.execute(
        r#"INSERT OR IGNORE INTO message_recipients(
               message_id, field, email_lower, name_lower)
           SELECT m.id, f.key,
                  lower(coalesce(json_extract(r.value, '$.email'), '')),
                  lower(coalesce(json_extract(r.value, '$.name'), ''))
           FROM messages m
           JOIN json_each(CASE WHEN json_valid(m.parsed_json)
                               THEN m.parsed_json ELSE '{}' END) f
           JOIN json_each(CASE WHEN f.key IN ('to', 'cc', 'bcc') AND f.type = 'array'
                               THEN f.value ELSE '[]' END) r
           WHERE m.rowid > ?1 AND m.rowid <= ?2
             AND f.key IN ('to', 'cc', 'bcc') AND f.type = 'array'
             AND r.type = 'object'"#,
        params![start_rowid, end_rowid],
    )?;
    Ok(())
}

impl crate::Storage {
    /// Whether the migration 0010 search/contact index is fully backfilled.
    pub fn message_search_index_complete(&self) -> StorageResult<bool> {
        let conn = self.lock()?;
        search_index_complete_conn(&conn)
    }

    /// Backfills up to `chunk_size` legacy messages into message_meta and
    /// message_recipients in one IMMEDIATE transaction, advancing the
    /// persisted rowid cursor. Returns `Ok(true)` once the backfill is
    /// complete (including the final contacts/table-index build), or
    /// `Ok(false)` when more chunks remain. Safe to call on every launch:
    /// an already-completed index returns `Ok(true)` without writing.
    pub fn backfill_message_search_index_chunk(&self, chunk_size: u32) -> StorageResult<bool> {
        let chunk_size = i64::from(chunk_size.max(1));
        let mut conn = self.lock()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (complete, last_rowid) = read_backfill_state(&tx)?;
        if complete {
            tx.commit()?;
            return Ok(true);
        }
        let (end_rowid, scanned): (i64, i64) = tx.query_row(
            "SELECT COALESCE(MAX(rowid), 0), COUNT(*) FROM ( \
                 SELECT rowid FROM messages WHERE rowid > ?1 \
                 ORDER BY rowid LIMIT ?2)",
            params![last_rowid, chunk_size],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if scanned > 0 {
            apply_search_index_rows_conn(&tx, last_rowid, end_rowid)?;
        }
        let is_last = scanned < chunk_size;
        if is_last {
            complete_search_index_backfill_conn(&tx)?;
        } else {
            let state = serde_json::json!({
                "complete": false,
                "last_rowid": end_rowid,
            })
            .to_string();
            tx.execute(
                "INSERT INTO settings(key, value_json) VALUES (?1, ?2) \
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json",
                params![SEARCH_INDEX_BACKFILL_KEY, state],
            )?;
        }
        tx.commit()?;
        Ok(is_last)
    }
}

/// Creates the _migrations bookkeeping table if needed and returns the set
/// of already-applied migration versions.
fn applied_versions(conn: &Connection) -> StorageResult<Vec<i64>> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS _migrations (\
             version INTEGER PRIMARY KEY, \
             name TEXT NOT NULL, \
             applied_at TEXT NOT NULL\
         );",
    )?;
    let mut stmt = conn.prepare("SELECT version FROM _migrations ORDER BY version")?;
    let versions = stmt
        .query_map([], |row| row.get::<_, i64>(0))?
        .collect::<Result<Vec<i64>, rusqlite::Error>>()?;
    Ok(versions)
}

/// The highest applied migration version, or 0 for a fresh database.
pub fn schema_version(conn: &Connection) -> StorageResult<u32> {
    let versions = applied_versions(conn)?;
    Ok(versions.last().copied().unwrap_or(0).max(0) as u32)
}

fn ensure_versions_supported(applied: &[i64]) -> StorageResult<()> {
    let supported = MIGRATIONS
        .iter()
        .map(|migration| migration.version)
        .max()
        .unwrap_or(0);
    if let Some(&newest) = applied.last() {
        if newest > i64::from(supported) {
            return Err(StorageError::SchemaTooNew {
                found: u32::try_from(newest).unwrap_or(u32::MAX),
                supported,
            });
        }
    }
    Ok(())
}

/// Refuses a database whose applied migration is newer than any migration
/// this build knows, before the caller applies write-shaped pragmas or
/// migrations.
pub fn ensure_compatible(conn: &Connection) -> StorageResult<()> {
    let applied = applied_versions(conn)?;
    ensure_versions_supported(&applied)
}

/// Applies every pending migration in order. Each migration runs in its own
/// transaction together with its _migrations record, so a crash mid-way
/// leaves the database at the previous version. Safe to call on every open.
pub fn run_migrations(conn: &mut Connection) -> StorageResult<()> {
    let applied = applied_versions(conn)?;
    ensure_versions_supported(&applied)?;
    for migration in MIGRATIONS {
        if applied.contains(&(migration.version as i64)) {
            continue;
        }
        let tx = conn.transaction()?;
        tx.execute_batch(migration.sql)?;
        if migration.version == 10 {
            // A fresh database has no legacy mail to backfill: finish the
            // index setup immediately (cheap on empty tables) so only
            // existing-mailbox upgrades need the background chunked pass.
            let has_messages: bool =
                tx.query_row("SELECT EXISTS (SELECT 1 FROM messages)", [], |row| {
                    row.get(0)
                })?;
            if !has_messages {
                complete_search_index_backfill_conn(&tx)?;
            }
        }
        tx.execute(
            "INSERT INTO _migrations(version, name, applied_at) VALUES (?1, ?2, ?3)",
            rusqlite::params![migration.version as i64, migration.name, now_iso8601()],
        )?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migrations_are_idempotent_and_versioned() {
        let mut conn = Connection::open_in_memory().expect("open memory db");
        assert_eq!(schema_version(&conn).expect("version"), 0);
        run_migrations(&mut conn).expect("migrate");
        assert_eq!(schema_version(&conn).expect("version"), 12);
        // Second run applies nothing and keeps version 11.
        run_migrations(&mut conn).expect("migrate again");
        assert_eq!(schema_version(&conn).expect("version"), 12);

        let names: Vec<String> = {
            let mut stmt = conn
                .prepare("SELECT name FROM _migrations ORDER BY version")
                .expect("prepare");
            stmt.query_map([], |row| row.get::<_, String>(0))
                .expect("query")
                .collect::<Result<Vec<String>, rusqlite::Error>>()
                .expect("rows")
        };
        assert_eq!(
            names,
            vec![
                "initial_schema".to_string(),
                "folder_sync_state_and_new_mail_queue".to_string(),
                "imap_settings_security_plain".to_string(),
                "labels_thread_labels_snooze_moves".to_string(),
                "notes_and_email_templates".to_string(),
                "thread_assembly_index".to_string(),
                "account_scoped_thread_keys".to_string(),
                "outbox_recovery_columns".to_string(),
                "outbox_state_index".to_string(),
                "message_search_index_and_contacts".to_string(),
                "drafts_server_message_id".to_string(),
                "discarded_draft_tombstones".to_string()
            ]
        );
    }

    /// An installed build (schema 11) that already finished `deleteDraft` ops: the
    /// upgrade tombstones those Message-IDs (unless the draft was uploaded again
    /// afterwards), so the stale mirror row left behind is hidden and healed.
    #[test]
    fn upgrade_backfills_tombstones_from_finished_draft_removals() {
        use crate::Storage;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("legacy-v11.db");
        {
            let conn = Connection::open(&path).expect("open v11 db");
            conn.execute_batch(
                "CREATE TABLE _migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL);",
            )
            .expect("bookkeeping");
            for migration in MIGRATIONS.iter().take(11) {
                conn.execute_batch(migration.sql).expect("legacy migration");
                conn.execute(
                    "INSERT INTO _migrations(version, name, applied_at) VALUES (?1, ?2, '2026-01-01T00:00:00Z')",
                    rusqlite::params![migration.version as i64, migration.name],
                )
                .expect("record");
            }
            let op = |kind: &str, state: &str, rfc: &str| {
                conn.execute(
                    "INSERT INTO outbox(payload_json, state, account_id, kind, message_id, created_at) \
                     VALUES ('{}', ?1, 'acc', ?2, ?3, '2026-01-01T00:00:00Z')",
                    rusqlite::params![state, kind, rfc],
                )
                .expect("op");
            };
            op("deleteDraft", "sent", "<gone@x>");
            op("appendDraft", "sent", "<resaved@x>");
            op("deleteDraft", "sent", "<resaved@x>");
            op("appendDraft", "sent", "<resaved@x>");
            op("deleteDraft", "dead", "<stuck@x>");
        }
        let storage = Storage::open(&path).expect("upgrade v11");
        let hidden = storage.pending_draft_delete_rfcs("acc").expect("hidden");
        assert!(hidden.contains("gone@x"));
        assert!(!hidden.contains("resaved@x"), "uploaded again afterwards");
        assert!(!hidden.contains("stuck@x"), "never completed");
    }

    #[test]
    fn previous_version_database_upgrades_and_parks_legacy_sends() {
        use crate::Storage;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "emayl-v7-upgrade-{}-{nanos}.db",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        // Build a version-7 database by hand: migrations 1..=7 plus
        // their bookkeeping rows, then legacy outbox rows as the old
        // worker left them (no claim, no stable identity).
        {
            let conn = Connection::open(&path).expect("open v7 db");
            conn.execute_batch(
                "CREATE TABLE _migrations (version INTEGER PRIMARY KEY,                  name TEXT NOT NULL, applied_at TEXT NOT NULL);",
            )
            .expect("bookkeeping");
            for migration in MIGRATIONS.iter().take(7) {
                conn.execute_batch(migration.sql)
                    .expect("apply legacy migration");
                conn.execute(
                    "INSERT INTO _migrations(version, name, applied_at) VALUES (?1, ?2, '2026-01-01T00:00:00Z')",
                    rusqlite::params![migration.version as i64, migration.name],
                )
                .expect("record");
            }
            assert_eq!(schema_version(&conn).expect("v7"), 7);
            for (payload, state, attempts) in [
                (
                    r#"{"to":[{"email":"bob@test.emayl"}],"subject":"bare","bodyText":"x"}"#,
                    "queued",
                    0i64,
                ),
                (
                    r#"{"accountId":"acc-1","message":{"to":[{"email":"bob@test.emayl"}],"subject":"wrapped","bodyText":"x"}}"#,
                    "failed",
                    3i64,
                ),
                (
                    r#"{"kind":"move","accountId":"acc-1","mailbox":"INBOX","uids":[7],"toMailbox":"Trash"}"#,
                    "queued",
                    0i64,
                ),
                (
                    r#"{"accountId":"acc-1","message":{"to":[{"email":"bob@test.emayl"}],"subject":"done","bodyText":"x"}}"#,
                    "sent",
                    1i64,
                ),
            ] {
                conn.execute(
                    "INSERT INTO outbox(payload_json, state, attempts, next_attempt_at, created_at)                      VALUES (?1, ?2, ?3, NULL, '2026-01-01T00:00:00Z')",
                    rusqlite::params![payload, state, attempts],
                )
                .expect("legacy row");
            }
        }
        // Reopen through Storage: migration 0008 + repair run on open.
        let storage = Storage::open(&path).expect("reopen upgraded");
        assert_eq!(storage.schema_version().expect("v11"), 12);
        let rows = storage.list_outbox(None).expect("rows");
        let by_subject = |needle: &str| {
            rows.iter()
                .find(|r| r.payload_json.contains(needle))
                .unwrap_or_else(|| panic!("row {needle} missing"))
                .clone()
        };
        assert_eq!(by_subject("bare").state, "uncertain");
        assert_eq!(by_subject("wrapped").state, "uncertain");
        assert_eq!(by_subject("move").state, "queued");
        assert_eq!(by_subject("done").state, "sent");
        drop(storage);
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("db-wal"));
        let _ = std::fs::remove_file(path.with_extension("db-shm"));
    }

    #[test]
    fn refuses_newer_schema_without_writing() {
        let mut conn = Connection::open_in_memory().expect("open memory db");
        conn.execute_batch(
            "CREATE TABLE _migrations (version INTEGER PRIMARY KEY,                  name TEXT NOT NULL, applied_at TEXT NOT NULL);                  INSERT INTO _migrations(version, name, applied_at) VALUES (999, 'from_the_future', '2026-01-01T00:00:00Z');",
        )
        .expect("future bookkeeping");
        let supported = MIGRATIONS
            .iter()
            .map(|migration| migration.version)
            .max()
            .unwrap_or(0);
        let error = run_migrations(&mut conn).expect_err("newer schema must be refused");
        assert!(
            matches!(
                error,
                StorageError::SchemaTooNew { found: 999, supported: s } if s == supported
            ),
            "unexpected error: {error:?}"
        );
        // The refused database was not migrated or modified.
        let versions: Vec<i64> = {
            let mut stmt = conn
                .prepare("SELECT version FROM _migrations ORDER BY version")
                .expect("prepare");
            stmt.query_map([], |row| row.get(0))
                .expect("query")
                .collect::<Result<Vec<_>, _>>()
                .expect("rows")
        };
        assert_eq!(versions, vec![999]);
        let tables: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'accounts'",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(tables, 0);
    }

    #[test]
    fn storage_open_refuses_newer_schema_file() {
        use crate::{Storage, StorageError};
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("emayl.db");
        {
            let conn = Connection::open(&path).expect("open future db");
            conn.execute_batch(
                "CREATE TABLE _migrations (version INTEGER PRIMARY KEY,                  name TEXT NOT NULL, applied_at TEXT NOT NULL);                  INSERT INTO _migrations(version, name, applied_at) VALUES (999, 'from_the_future', '2026-01-01T00:00:00Z');",
            )
            .expect("future bookkeeping");
        }
        let error = match Storage::open(&path) {
            Ok(_) => panic!("newer schema file must not open"),
            Err(error) => error,
        };
        assert!(
            matches!(error, StorageError::SchemaTooNew { found: 999, .. }),
            "unexpected error: {error:?}"
        );
        // Reopen raw: the file still records only the future version and
        // none of this build's migrations were applied to it.
        let conn = Connection::open(&path).expect("reopen raw");
        let versions: Vec<i64> = {
            let mut stmt = conn
                .prepare("SELECT version FROM _migrations ORDER BY version")
                .expect("prepare");
            stmt.query_map([], |row| row.get(0))
                .expect("query")
                .collect::<Result<Vec<_>, _>>()
                .expect("rows")
        };
        assert_eq!(versions, vec![999]);
        let tables: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'accounts'",
                [],
                |row| row.get(0),
            )
            .expect("count");
        assert_eq!(tables, 0);
    }

    #[test]
    fn migration_0001_creates_expected_tables() {
        let mut conn = Connection::open_in_memory().expect("open memory db");
        run_migrations(&mut conn).expect("migrate");
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_schema WHERE type IN ('table', 'virtual table') \
                 AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .expect("prepare");
        let tables: Vec<String> = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .expect("query")
            .collect::<Result<Vec<String>, rusqlite::Error>>()
            .expect("rows");
        for expected in [
            "_migrations",
            "accounts",
            "drafts",
            "imap_settings",
            "mailboxes",
            "message_blobs",
            "message_fts",
            "messages",
            "outbox",
            "settings",
            "threads",
            "folder_sync_state",
            "new_mail_queue",
            "labels",
            "thread_labels",
            "snoozed_threads",
            "notes",
            "email_templates",
        ] {
            assert!(
                tables.contains(&expected.to_string()),
                "missing {expected}: {tables:?}"
            );
        }
    }
    #[test]
    fn migration_0010_backfills_recipients_attachments_tags_and_contacts() {
        use crate::Storage;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("legacy-v9.db");
        {
            let conn = Connection::open(&path).expect("open v9 db");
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
            .expect("seed rows");
            let parsed = r#"{
              "id":"m1","title":"Me","subject":"Hi",
              "tags":[{"id":"SENT","name":"Sent","type":"system"}],
              "sender":{"name":"Me","email":"me@example.com"},
              "to":[{"name":"Alice","email":"Alice@Example.com"}],
              "cc":[{"email":"carol@example.com"}],
              "bcc":[{"email":"hidden@example.com"}],
              "tls":false,"receivedOn":"2026-01-01T00:00:00Z","unread":false,
              "body":"","processedHtml":"","blobUrl":"",
              "attachments":[{"attachmentId":"a","filename":"x.png","mimeType":"image/png","size":1,"body":"","headers":[]}]
            }"#;
            conn.execute(
                "INSERT INTO messages(id, account_id, mailbox_id, uid, message_id, thread_id, subject, sender_name, sender_email, received_at, unread, flagged, size, category, draft, body_text, parsed_json, moved_to, important)
                 VALUES ('m1','acc','mb-sent',1,'<m1@x>','t1','Hi','Me','me@example.com','2026-01-01T00:00:00Z',0,0,0,NULL,0,NULL,?1,NULL,0)",
                rusqlite::params![parsed],
            )
            .expect("legacy message");
            conn.execute(
                "INSERT INTO messages(id, account_id, mailbox_id, uid, message_id, thread_id, subject, sender_name, sender_email, received_at, unread, flagged, size, category, draft, body_text, parsed_json, moved_to, important)
                 VALUES ('m2','acc','mb-in',2,NULL,'t2','No envelope','Me','me@example.com','2026-01-02T00:00:00Z',1,0,0,NULL,0,NULL,NULL,NULL,0)",
                [],
            )
            .expect("legacy message without parsed_json");
        }
        let storage = Storage::open(&path).expect("upgrade v9");
        assert_eq!(storage.schema_version().expect("v11"), 12);
        // Existing mailbox upgrade leaves the backfill pending for the
        // background job, but reads fall back to parsed_json meanwhile.
        assert!(!storage
            .message_search_index_complete()
            .expect("index pending"));
        assert!(storage
            .is_known_contact("acc", "ALICE@example.com")
            .expect("known (fallback)"));
        assert!(storage
            .is_known_contact("acc", "hidden@example.com")
            .expect("known bcc (fallback)"));
        let known = storage
            .known_contacts_among(
                "acc",
                &[
                    "alice@example.com".to_string(),
                    "hidden@example.com".to_string(),
                    "nobody@example.com".to_string(),
                ],
            )
            .expect("batch fallback");
        assert_eq!(
            known,
            vec![
                "alice@example.com".to_string(),
                "hidden@example.com".to_string()
            ]
        );
        // Folder/label listing also falls back to parsed_json while pending.
        let sent_request = mail_core::ListThreadsRequest {
            folder: "sent".to_string(),
            label_ids: Some(vec!["SENT".to_string()]),
            ..mail_core::ListThreadsRequest::default()
        };
        let listed = storage
            .list_threads_for_account("acc", &sent_request, 50, None)
            .expect("list pending fallback");
        assert_eq!(listed.threads.len(), 1);
        let summary = listed.threads[0].summary.as_ref().expect("summary");
        assert!(summary.labels.iter().any(|label| label.id == "SENT"));
        {
            let conn = storage.lock().expect("lock");
            let count: i64 = conn
                .query_row("SELECT COUNT(*) FROM message_meta", [], |row| row.get(0))
                .expect("count");
            assert_eq!(count, 0, "tables start empty until chunked backfill");
        }
        // Exercise the chunked path one row per transaction.
        assert!(!storage
            .backfill_message_search_index_chunk(1)
            .expect("chunk 1"));
        assert!(!storage
            .backfill_message_search_index_chunk(1)
            .expect("chunk 2"));
        assert!(storage
            .backfill_message_search_index_chunk(1)
            .expect("final chunk"));
        assert!(storage
            .message_search_index_complete()
            .expect("index complete"));
        assert!(storage
            .backfill_message_search_index_chunk(1)
            .expect("idempotent complete"));
        assert!(storage
            .is_known_contact("acc", "ALICE@example.com")
            .expect("known"));
        assert!(storage
            .is_known_contact("acc", "hidden@example.com")
            .expect("known bcc"));
        {
            let conn = storage.lock().expect("lock");
            let (has_attachment, has_image, tags_json): (i64, i64, Option<String>) = conn
                .query_row(
                    "SELECT has_attachment, has_image, tags_json FROM message_meta WHERE message_id = 'm1'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .expect("flags");
            assert_eq!(has_attachment, 1);
            assert_eq!(has_image, 1);
            assert!(tags_json.expect("tags").contains("SENT"));
            let recipients: Vec<(String, String, String)> = {
                let mut stmt = conn
                    .prepare(
                        "SELECT field, email_lower, name_lower FROM message_recipients WHERE message_id = 'm1' ORDER BY field, email_lower",
                    )
                    .expect("prepare");
                stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
                    .expect("query")
                    .collect::<Result<Vec<_>, _>>()
                    .expect("rows")
            };
            assert_eq!(
                recipients,
                vec![
                    (
                        "bcc".to_string(),
                        "hidden@example.com".to_string(),
                        "".to_string()
                    ),
                    (
                        "cc".to_string(),
                        "carol@example.com".to_string(),
                        "".to_string()
                    ),
                    (
                        "to".to_string(),
                        "alice@example.com".to_string(),
                        "alice".to_string()
                    ),
                ]
            );
            let (has_attachment, has_image, tags_json): (i64, i64, Option<String>) = conn
                .query_row(
                    "SELECT has_attachment, has_image, tags_json FROM message_meta WHERE message_id = 'm2'",
                    [],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .expect("m2 flags");
            assert_eq!((has_attachment, has_image), (0, 0));
            assert_eq!(tags_json, None);
            let indexes: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'index' AND name IN \
                     ('idx_message_meta_account_thread', 'idx_messages_account_message_id')",
                    [],
                    |row| row.get(0),
                )
                .expect("indexes");
            assert_eq!(indexes, 2, "secondary indexes built after bulk backfill");
        }
    }
}
