//! Outbox worker: drains the storage outbox in enqueue order.
//!
//! Each due entry is parsed as an OutgoingMessage (either the bare
//! shape stored by Storage::enqueue_outgoing, or the wrapped
//! OutboxPayload { accountId, message } shape). The account resolves
//! in that order: payload accountId, the worker bound account (when
//! constructed with one), else the storage default account. Settings
//! come from imap_settings; the secret comes from the injected
//! SecretStore (OS keychain in production, MemoryStore in tests) and
//! is never logged.
//!
//! Delivery: build_outgoing -> smtp::send (Bcc stripped from headers,
//! kept in the envelope). On SMTP success the entry is marked sent and,
//! unless the server saves sent copies itself, the raw message is
//! APPENDed to the Sent folder. If that APPEND fails or times out after
//! SMTP acceptance, a durable `appendSent` outbox op is enqueued so the
//! Sent copy is retried without ever re-sending SMTP. Permanent 5xx
//! recipient rejections fail the entry immediately (naming the rejected
//! addresses); transient 4xx replies stay on the retry ladder. On
//! failure the entry goes through storage mark_failed (exponential
//! retry_backoff); after MAX_OUTBOX_ATTEMPTS (8) failures it is marked
//! dead and the account emits AccountStatus::OutboxDegraded (never
//! Offline) until no dead entries remain for that account.
//!
//! The worker loop schedules due entries per account concurrently (at
//! most one in flight per account), preserving per-account order while a
//! slow send for one account never blocks another account's queue.
//!
//! Sends queued while offline are delivered on reconnect in
//! due-time order (dequeue_next_due): a backed-off retry does not
//! block later due entries, so strict enqueue order is NOT guaranteed
//! across failures (audit R2 P2-18).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use mail_core::{OutgoingMessage, Participant};
use mail_protocol::imap::{AuthSecret, ImapConnection, TlsMode};
use mail_protocol::mime;
use mail_protocol::smtp::{self, Envelope, SmtpSecurity};
use mail_security::secrets::{Secret, SecretStore};
use mail_storage::{ImapSettings, Storage};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::engine::{SyncError, SyncResult};
use crate::manager::secret_to_auth;
use crate::watcher::{AccountStatus, SyncEvents};

/// Runs one synchronous Storage call on a blocking thread so Tokio workers
/// never stall on the single SQLite connection mutex (E-20).
async fn storage_task<T: Send + 'static>(
    storage: &Arc<Storage>,
    f: impl FnOnce(&Storage) -> SyncResult<T> + Send + 'static,
) -> SyncResult<T> {
    let storage = storage.clone();
    tokio::task::spawn_blocking(move || f(&storage))
        .await
        .map_err(|err| SyncError::Transport(format!("storage task failed: {err}")))?
}

/// Server move operation carried in the outbox:
/// `{\"kind\":\"move\", accountId, mailbox, uids, toMailbox, target}`.
/// `target` is the canonical system label (TRASH, ARCHIVE, ...),
/// used to resolve `toMailbox` at execution time when it was empty
/// at enqueue (destination folder not yet known locally).
/// Queued by Storage::move_thread whenever a local folder move happens,
/// so delete/archive/spam reach the server (audit R2 P1-5) through the
/// same durable queue as sends and flag pushes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveOp {
    /// Owning account.
    pub account_id: String,
    /// Origin IMAP mailbox path the UIDs live in.
    pub mailbox: String,
    /// Missing in older queues. Never replay unverified UIDs.
    #[serde(default)]
    pub uid_validity: u64,
    /// Message UIDs in the origin mailbox.
    pub uids: Vec<u32>,
    /// Destination IMAP mailbox path (resolved at enqueue time).
    pub to_mailbox: String,
    /// Canonical target system label, when the destination path was
    /// not resolvable at enqueue time. Empty for legacy payloads.
    #[serde(default)]
    pub target: String,
}

/// Server expunge for mail the user deleted forever from the bin:
/// `{"kind":"expunge", accountId, mailbox, uidValidity, uids, messageIds, trashMailbox}`.
/// `uids` are the origin locations still stored locally. `messageIds`
/// let the worker also remove a Trash copy created by an earlier move,
/// which receives a new UID the local row never recorded.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpungeOp {
    /// Owning account.
    pub account_id: String,
    /// Mailbox the stored UIDs belong to.
    pub mailbox: String,
    /// Missing in a hand-built payload. Never replay unverified UIDs.
    #[serde(default)]
    pub uid_validity: u64,
    /// Message UIDs to mark deleted and UID EXPUNGE.
    #[serde(default)]
    pub uids: Vec<u32>,
    /// RFC Message-IDs used to find a Trash copy under a different UID.
    #[serde(default)]
    pub message_ids: Vec<String>,
    /// Trash mailbox path. Empty when the account has no Trash folder yet.
    #[serde(default)]
    pub trash_mailbox: String,
}

async fn fetch_move_body(conn: &mut ImapConnection, uid: u32) -> SyncResult<Option<Vec<u8>>> {
    Ok(conn
        .uid_fetch_raw(&[uid])
        .await?
        .into_iter()
        .find(|item| item.uid == uid)
        .and_then(|item| item.body)
        .filter(|body| !body.is_empty()))
}

/// Expunges every copy in `mailbox` carrying the given RFC
/// Message-ID (the previous server copy of a local draft). A missing
/// mailbox or no match is success: there is nothing to replace.
/// UID EXPUNGE is required (no plain EXPUNGE), matching the other
/// durable delete ops.
async fn expunge_by_message_id(
    conn: &mut ImapConnection,
    mailbox: &str,
    rfc_message_id: &str,
) -> SyncResult<()> {
    let Some(id) = mime::normalize_message_id(Some(rfc_message_id)) else {
        return Ok(());
    };
    if !id.contains('@') {
        return Ok(());
    }
    if conn.select(mailbox, false, None).await.is_err() {
        return Ok(());
    }
    conn.require_uid_expunge()?;
    let Some(quoted) = mail_protocol::search::imap_quoted(&format!("<{id}>")) else {
        return Ok(());
    };
    let found = conn
        .uid_search(&format!("HEADER Message-ID {quoted}"))
        .await?;
    if found.is_empty() {
        return Ok(());
    }
    conn.uid_store(
        &found,
        mail_protocol::imap::StoreMode::Add,
        &["\\Deleted".to_string()],
    )
    .await?;
    conn.uid_expunge(&found).await?;
    Ok(())
}

fn verify_uid_validity(expected: u64, actual: u64) -> SyncResult<()> {
    if expected == 0 || expected != actual {
        return Err(SyncError::InvalidInput(
            "Mailbox changed or UIDVALIDITY is unknown. Sync and repeat the action.".into(),
        ));
    }
    Ok(())
}

/// Failed attempts after which an outbox entry is dead-lettered.
pub const MAX_OUTBOX_ATTEMPTS: u32 = 8;

/// A `sending` claim older than this (relative to the tick time) is
/// treated as a crashed attempt by sweep_stale_sending: sends become
/// `uncertain`, idempotent move/flag ops requeue. SMTP submission
/// itself times out at 30s, so 120s leaves a wide live-attempt margin.
pub const STALE_SENDING_SECS: i64 = 120;

/// How a failed send attempt is classified for recovery semantics.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// The message is known NOT to have been accepted and the failure
    /// may clear on its own (connection refused/timed out before DATA,
    /// transient 4xx, pre-send validation/storage errors): retry
    /// automatically with backoff, safe to restore as a draft.
    DefiniteFailure,
    /// The server permanently refused this envelope (5xx) or rejected
    /// the credentials (auth): retrying unchanged cannot succeed, so
    /// the entry dead-letters immediately for the user.
    Permanent,
    /// The outcome is unknown (timeout/disconnect/generic transport
    /// error after the DATA body was sent): the message may have been
    /// delivered. Never auto-retried; only an explicit user retry may
    /// resend (the stable Message-ID keeps that resend identical).
    Ambiguous,
}

/// Structured classification of a sender error. Retryable only for
/// failures that cannot have delivered mail: caller input errors,
/// storage errors before sending, explicit not-accepted signals
/// (SyncError::Rejected — mapped in mail-protocol from lettre kinds
/// plus the pre-DATA connection phase, where DATA was never issued),
/// and transient replies. Auth and explicit permanent rejections are
/// Permanent. Everything else — Connection/Transport errors raised
/// after DATA, shutdowns, unparseable replies — is ambiguous: the
/// message may already have been accepted, so it parks as
/// `uncertain` for explicit user action instead of risking a silent
/// duplicate. No message-text matching anywhere in this path.
pub fn classify_send_error(err: &SyncError) -> SendOutcome {
    match err {
        SyncError::Auth | SyncError::PermanentRejected(_) => SendOutcome::Permanent,
        SyncError::InvalidInput(_) | SyncError::Storage(_) | SyncError::Rejected(_) => {
            SendOutcome::DefiniteFailure
        }
        SyncError::Transport(_) | SyncError::Connection(_) => SendOutcome::Ambiguous,
    }
}

/// Server flag-push operation carried in the outbox alongside sends:
/// `{"kind":"flagStore", accountId, mailbox, uids, add, remove}`.
/// Queued by the IPC layer whenever local read/star/important state
/// changes, so the change reaches the server (and every other client)
/// through the same durable, retrying queue as outgoing mail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FlagOp {
    /// Owning account.
    pub account_id: String,
    /// IMAP mailbox path the UIDs live in (origin mailbox).
    pub mailbox: String,
    /// Missing in older queues. Never replay unverified UIDs.
    #[serde(default)]
    pub uid_validity: u64,
    /// Message UIDs in that mailbox.
    pub uids: Vec<u32>,
    /// Flags/keywords to add (e.g. "\\Seen", "\\Flagged").
    #[serde(default)]
    pub add: Vec<String>,
    /// Flags/keywords to remove.
    #[serde(default)]
    pub remove: Vec<String>,
}

/// Durable Sent-copy filing retry enqueued after SMTP acceptance when the
/// immediate IMAP APPEND to Sent failed or timed out:
/// `{"kind":"appendSent", accountId, mailbox, flags, raw, subject?}`.
/// Processing this op only APPENDs to IMAP — it never touches SMTP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppendSentOp {
    /// Payload kind discriminator, always `appendSent`.
    #[serde(default = "append_sent_kind")]
    pub kind: String,
    /// Owning account.
    pub account_id: String,
    /// Sent mailbox path to APPEND to.
    pub mailbox: String,
    /// Flags for the appended copy (normally `\Seen`).
    #[serde(default)]
    pub flags: Vec<String>,
    /// Raw RFC 5322 message bytes (the MIME builder emits UTF-8).
    pub raw: String,
    /// Subject for UI recovery lists, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

fn append_sent_kind() -> String {
    APPEND_SENT_KIND.to_string()
}

/// Stored kind string for the Sent-copy filing retry op.
pub const APPEND_SENT_KIND: &str = "appendSent";

/// Durable local-draft upload op:
/// `{"kind":"appendDraft", accountId, draftId, messageId, mailbox, raw, subject?}`.
/// Execution replaces any previous server copy (found by the stable
/// Message-ID, since APPENDUID is not surfaced) and APPENDs the new
/// raw message to the Drafts mailbox with the `\Draft` flag.
/// Processing this op only APPENDs/expunges in IMAP — never SMTP.
/// Re-execution is idempotent: a copy appended by a crashed attempt
/// is found by Message-ID and replaced, never duplicated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppendDraftOp {
    /// Payload kind discriminator, always `appendDraft`.
    #[serde(default = "append_draft_kind")]
    pub kind: String,
    /// Owning account.
    pub account_id: String,
    /// Local draft id being uploaded.
    pub draft_id: String,
    /// Stable RFC Message-ID stamped into the raw message.
    pub message_id: String,
    /// Drafts mailbox path resolved at enqueue; empty means resolve
    /// at execution time.
    #[serde(default)]
    pub mailbox: String,
    /// Raw RFC 5322 message bytes (the MIME builder emits UTF-8).
    pub raw: String,
    /// Subject for UI recovery lists, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
}

fn append_draft_kind() -> String {
    APPEND_DRAFT_KIND.to_string()
}

/// Stored kind string for the draft upload op.
pub const APPEND_DRAFT_KIND: &str = "appendDraft";

/// Durable server-copy removal op (draft discarded, or consumed by a
/// confirmed send):
/// `{"kind":"deleteDraft", accountId, draftId?, messageId, mailbox}`.
/// Execution expunges every copy in the Drafts mailbox carrying the
/// stable Message-ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeleteDraftOp {
    /// Payload kind discriminator, always `deleteDraft`.
    #[serde(default = "delete_draft_kind")]
    pub kind: String,
    /// Owning account.
    pub account_id: String,
    /// Local draft id, when the removal came from a local draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_id: Option<String>,
    /// Stable RFC Message-ID of the server copy to remove.
    pub message_id: String,
    /// Drafts mailbox path resolved at enqueue; empty means resolve
    /// at execution time.
    #[serde(default)]
    pub mailbox: String,
}

fn delete_draft_kind() -> String {
    DELETE_DRAFT_KIND.to_string()
}

/// Stored kind string for the draft server-copy removal op.
pub const DELETE_DRAFT_KIND: &str = "deleteDraft";

/// Wrapped outbox payload carrying its account. Bare OutgoingMessage
/// JSON (Storage::enqueue_outgoing) is also accepted; see module docs.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxPayload {
    /// Account that should send this message, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_id: Option<String>,
    /// Draft this send consumes on confirmed delivery. The draft row
    /// is retained while the entry is queued/failed/uncertain so a
    /// failed send stays editable; the worker deletes it after a
    /// confirmed send. Omitted for sends not originating in a draft.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_draft_id: Option<String>,
    /// The outgoing message itself.
    pub message: OutgoingMessage,
}

/// Everything a MessageSender needs for one delivery attempt.
#[derive(Debug)]
pub struct OutboxJob {
    /// Resolved sending account.
    pub account_id: String,
    /// IMAP/SMTP settings for the account.
    pub settings: ImapSettings,
    /// Resolved credential (never logged).
    pub secret: AuthSecret,
    /// SMTP envelope (Bcc lives here only).
    pub envelope: Envelope,
    /// Raw RFC 5322 message (no Bcc header).
    pub raw: Vec<u8>,
    /// Sent mailbox path to APPEND to, when one is mapped.
    pub sent_folder: Option<String>,
    /// Whether the server copies sent mail itself (skip APPEND).
    pub server_saves_sent: bool,
}

/// Successful SMTP completion. `sent_copy_error` is set when SMTP
/// accepted the message but the immediate Sent-copy APPEND failed or
/// timed out: the worker marks the send sent and persists a durable
/// `appendSent` retry op, never re-sending SMTP.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SendCompletion {
    /// Sent-copy filing failure after SMTP acceptance, when any.
    pub sent_copy_error: Option<String>,
}

/// Failure from one submission attempt. `Failed` keeps the existing
/// definite-vs-ambiguous classification; `PermanentRecipientRejection`
/// is a 5xx RCPT rejection of the whole all-or-nothing envelope.
#[derive(Debug)]
pub enum SendFailure {
    /// SMTP submission failed before acceptance (see classify_send_error).
    Failed(SyncError),
    /// Server permanently rejected one or more recipients (5xx RCPT);
    /// DATA was never issued. The entry fails immediately, no retries.
    PermanentRecipientRejection {
        /// Rejected recipient addresses.
        rejected: Vec<String>,
        /// Server reply detail.
        message: String,
    },
}

impl From<SyncError> for SendFailure {
    fn from(err: SyncError) -> SendFailure {
        SendFailure::Failed(err)
    }
}

/// Delivery backend for the outbox worker. Production is
/// ProtocolMessageSender; tests inject scripted senders.
#[async_trait]
pub trait MessageSender: Send + Sync {
    /// Delivers one message (SMTP, plus best-effort Sent APPEND).
    async fn send(&self, job: &OutboxJob) -> std::result::Result<SendCompletion, SendFailure>;
}

fn smtp_security(settings: &ImapSettings, plain_for_tests: bool) -> SmtpSecurity {
    if plain_for_tests {
        #[cfg(feature = "greenmail")]
        {
            SmtpSecurity::PlainAllowedForTests
        }
        #[cfg(not(feature = "greenmail"))]
        {
            let _ = settings;
            SmtpSecurity::Tls
        }
    } else if settings.smtp_security.eq_ignore_ascii_case("starttls") {
        SmtpSecurity::StartTls
    } else if settings.smtp_security.eq_ignore_ascii_case("plain") {
        // Dev/test builds only (client feature dev-greenmail): explicit
        // plaintext against local test servers. Release builds keep TLS and
        // fail the handshake against a plaintext port, by design (T4).
        #[cfg(feature = "greenmail")]
        {
            SmtpSecurity::PlainAllowedForTests
        }
        #[cfg(not(feature = "greenmail"))]
        {
            SmtpSecurity::Tls
        }
    } else {
        SmtpSecurity::Tls
    }
}

fn imap_tls_mode(settings: &ImapSettings, plain_for_tests: bool) -> TlsMode {
    if plain_for_tests {
        #[cfg(feature = "greenmail")]
        {
            TlsMode::PlainAllowedForTests
        }
        #[cfg(not(feature = "greenmail"))]
        {
            let _ = settings;
            TlsMode::Tls
        }
    } else if settings.imap_security.eq_ignore_ascii_case("starttls") {
        TlsMode::StartTls
    } else if settings.imap_security.eq_ignore_ascii_case("plain") {
        // Dev/test builds only (client feature dev-greenmail); see smtp_security.
        #[cfg(feature = "greenmail")]
        {
            TlsMode::PlainAllowedForTests
        }
        #[cfg(not(feature = "greenmail"))]
        {
            TlsMode::Tls
        }
    } else {
        TlsMode::Tls
    }
}

/// Production sender: lettre SMTP submission, then APPEND to Sent when
/// the server does not save sent copies itself.
#[derive(Debug, Clone, Default)]
pub struct ProtocolMessageSender {
    plain_for_tests: bool,
}

impl ProtocolMessageSender {
    /// Creates the production sender (TLS / STARTTLS per settings).
    pub fn new() -> ProtocolMessageSender {
        ProtocolMessageSender {
            plain_for_tests: false,
        }
    }

    /// Creates a sender that uses plaintext sockets (GreenMail tests;
    /// only compiled with the greenmail feature, which enables the
    /// test-only plaintext modes in mail-protocol).
    #[cfg(feature = "greenmail")]
    pub fn plain_for_tests() -> ProtocolMessageSender {
        ProtocolMessageSender {
            plain_for_tests: true,
        }
    }
}

#[async_trait]
impl MessageSender for ProtocolMessageSender {
    async fn send(&self, job: &OutboxJob) -> std::result::Result<SendCompletion, SendFailure> {
        let settings = &job.settings;
        smtp::send(
            &settings.smtp_host,
            settings.smtp_port,
            smtp_security(settings, self.plain_for_tests),
            &settings.smtp_username,
            &job.secret,
            &job.envelope,
            &job.raw,
        )
        .await
        .map_err(|err| match err {
            smtp::SmtpSendError::PermanentRecipientRejection { rejected, message } => {
                SendFailure::PermanentRecipientRejection { rejected, message }
            }
            smtp::SmtpSendError::TransientRecipientRejection { rejected, message } => {
                SendFailure::Failed(SyncError::Rejected(format!(
                    "recipients temporarily rejected: {}; {message}",
                    rejected.join(", ")
                )))
            }
            smtp::SmtpSendError::Protocol(err) => SendFailure::Failed(SyncError::from(err)),
        })?;
        // SMTP has accepted the message. A stalled Sent copy must never
        // hold the queue indefinitely or turn success into a resend; the
        // failure is reported back so the worker persists a durable
        // appendSent retry op instead of silently dropping the copy.
        let mut sent_copy_error = None;
        if !job.server_saves_sent {
            match tokio::time::timeout(Duration::from_secs(90), self.save_sent_copy(job)).await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    tracing::warn!(error = %err, "Sent copy append failed after SMTP success");
                    sent_copy_error = Some(err.to_string());
                }
                Err(_) => {
                    tracing::warn!("Sent copy timed out after SMTP success");
                    sent_copy_error = Some("Sent copy timed out after SMTP success".to_string());
                }
            }
        }
        Ok(SendCompletion { sent_copy_error })
    }
}

impl ProtocolMessageSender {
    async fn save_sent_copy(&self, job: &OutboxJob) -> SyncResult<()> {
        let settings = &job.settings;
        // Prefer the mapped Sent folder; when the server has none (fresh
        // mailbox), create "Sent" so the copy still lands — upstream
        // assumes the folder exists; creating it is the honest fallback.
        let folder = job
            .sent_folder
            .clone()
            .unwrap_or_else(|| "Sent".to_string());
        let mode = imap_tls_mode(settings, self.plain_for_tests);
        let mut conn = ImapConnection::connect(
            &settings.imap_host,
            settings.imap_port,
            mode,
            &settings.imap_username,
            &job.secret,
        )
        .await
        .map_err(SyncError::from)?;
        let result = append_to_folder(&mut conn, &folder, &job.raw).await;
        let _ = conn.logout().await;
        result
    }
}

/// APPENDs a raw message to `folder` (with `\Seen`), auto-creating the
/// folder once when the first APPEND fails (missing folder on a fresh
/// account) and reporting the failure otherwise.
async fn append_to_folder(conn: &mut ImapConnection, folder: &str, raw: &[u8]) -> SyncResult<()> {
    let flags = ["\\Seen".to_string()];
    match conn.append(folder, &flags, None, raw).await {
        Ok(_) => Ok(()),
        Err(first) => {
            // Auto-create once: a missing folder fails APPEND; create and retry.
            if conn.create_mailbox(folder).await.is_ok() {
                if let Err(err2) = conn.append(folder, &flags, None, raw).await {
                    let sync = SyncError::from(err2);
                    tracing::warn!(
                        error = %sync,
                        "append to Sent failed after smtp success"
                    );
                    return Err(sync);
                }
                Ok(())
            } else {
                let sync = SyncError::from(first);
                tracing::warn!(
                    error = %sync,
                    "append to Sent failed after smtp success"
                );
                Err(sync)
            }
        }
    }
}

/// Splits requested flags into server-storable ones and keywords the
/// mailbox's PERMANENTFLAGS rejects. System flags (leading `\\`) are
/// always storable; keywords must be permitted by PERMANENTFLAGS.
fn partition_storable_flags(
    permanent_flags: &[String],
    requested: &[String],
) -> (Vec<String>, Vec<String>) {
    let mut storable = Vec::new();
    let mut unsupported = Vec::new();
    for flag in requested {
        if flag.starts_with('\\')
            || mail_protocol::keywords::can_store_keyword(permanent_flags, flag)
        {
            storable.push(flag.clone());
        } else {
            unsupported.push(flag.clone());
        }
    }
    (storable, unsupported)
}

fn parse_payload(
    payload_json: &str,
) -> SyncResult<(Option<String>, Option<String>, OutgoingMessage)> {
    let value: serde_json::Value =
        serde_json::from_str(payload_json).map_err(|e| SyncError::Transport(e.to_string()))?;
    if value.get("message").is_some() {
        let wrapped: OutboxPayload = serde_json::from_value(value)
            .map_err(|e| SyncError::Transport(format!("bad outbox payload: {e}")))?;
        Ok((wrapped.account_id, wrapped.source_draft_id, wrapped.message))
    } else {
        let message: OutgoingMessage = serde_json::from_value(value)
            .map_err(|e| SyncError::Transport(format!("bad outbox payload: {e}")))?;
        Ok((None, None, message))
    }
}

/// The only account in the database, when there is exactly one.
/// Bare payloads may resolve to it: with a single account there is
/// no other account to cross into.
fn sole_account(storage: &Storage) -> Option<String> {
    let accounts = storage.list_accounts().ok()?;
    if accounts.len() == 1 {
        accounts.first().map(|a| a.id.clone())
    } else {
        None
    }
}

fn default_account(storage: &Storage) -> Option<String> {
    let accounts = storage.list_accounts().ok()?;
    accounts
        .iter()
        .find(|a| a.is_default)
        .or_else(|| accounts.first())
        .map(|a| a.id.clone())
}

/// Resolves the Sent mailbox path for an account (sync state system
/// label SENT first, then a Sent-named mailbox), if any.
fn sent_folder_path(storage: &Storage, account_id: &str) -> Option<String> {
    if let Ok(states) = storage.list_folder_sync_states(account_id) {
        for state in &states {
            if state.system_label.as_deref() == Some("SENT") && !state.skip {
                if let Ok(Some(mailbox)) = storage.get_mailbox(&state.mailbox_id) {
                    return Some(mailbox.name);
                }
            }
        }
    }
    if let Ok(mailboxes) = storage.list_mailboxes(account_id) {
        for mailbox in &mailboxes {
            let lowered = mailbox.name.to_ascii_lowercase();
            if lowered == "sent" || lowered == "sent mail" || lowered == "sent items" {
                return Some(mailbox.name.clone());
            }
        }
    }
    None
}

/// Drains the storage outbox. One worker normally serves all accounts
/// (see account resolution in the module docs); a bound worker
/// (with_account) defaults bare payloads to its account.
#[derive(Clone)]
pub struct OutboxWorker {
    storage: Arc<Storage>,
    secrets: Arc<dyn SecretStore>,
    events: Arc<dyn SyncEvents>,
    sender: Arc<dyn MessageSender>,
    account_id: Option<String>,
    /// Accounts currently reported as OutboxDegraded by this worker.
    degraded_accounts: Arc<Mutex<HashSet<String>>>,
}

impl OutboxWorker {
    /// Creates an unbound worker (payload account / default account
    /// resolution).
    pub fn new(
        storage: Arc<Storage>,
        secrets: Arc<dyn SecretStore>,
        events: Arc<dyn SyncEvents>,
        sender: Arc<dyn MessageSender>,
    ) -> OutboxWorker {
        OutboxWorker {
            storage,
            secrets,
            events,
            sender,
            account_id: None,
            degraded_accounts: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Creates a worker whose bare (account-less) payloads default to
    /// the given account.
    pub fn with_account(
        account_id: impl Into<String>,
        storage: Arc<Storage>,
        secrets: Arc<dyn SecretStore>,
        events: Arc<dyn SyncEvents>,
        sender: Arc<dyn MessageSender>,
    ) -> OutboxWorker {
        OutboxWorker {
            storage,
            secrets,
            events,
            sender,
            account_id: Some(account_id.into()),
            degraded_accounts: Arc::new(Mutex::new(HashSet::new())),
        }
    }

    /// Marks an account degraded after a dead-lettered entry.
    fn mark_degraded(&self, account_id: &str) {
        self.degraded_accounts
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(account_id.to_string());
        self.events
            .on_status(account_id, AccountStatus::OutboxDegraded);
    }

    /// Clears OutboxDegraded back to Active once an account has no dead
    /// outbox entries left (retried/restored entries included).
    async fn clear_degraded_accounts(&self) {
        let accounts: Vec<String> = {
            let guard = self
                .degraded_accounts
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            guard.iter().cloned().collect()
        };
        for account in accounts {
            let account_for_db = account.clone();
            let still_dead = storage_task(&self.storage, move |s| {
                Ok(s.count_outbox_for_account_in_state(&account_for_db, "dead")
                    .map(|count| count > 0)
                    .unwrap_or(true))
            })
            .await
            .unwrap_or(true);
            if !still_dead {
                let mut guard = self
                    .degraded_accounts
                    .lock()
                    .unwrap_or_else(|err| err.into_inner());
                if guard.remove(&account) {
                    self.events.on_status(&account, AccountStatus::Active);
                }
            }
        }
    }

    async fn default_account_async(&self) -> Option<String> {
        storage_task(&self.storage, |s| Ok(default_account(s)))
            .await
            .ok()
            .flatten()
    }

    async fn sole_account_async(&self) -> Option<String> {
        storage_task(&self.storage, |s| Ok(sole_account(s)))
            .await
            .ok()
            .flatten()
    }

    async fn sent_folder_path_async(&self, account_id: &str) -> Option<String> {
        let account_for_db = account_id.to_string();
        storage_task(&self.storage, move |s| {
            Ok(sent_folder_path(s, &account_for_db))
        })
        .await
        .ok()
        .flatten()
    }

    async fn handle_failure(
        &self,
        entry_id: i64,
        now: &str,
        account_id: Option<&str>,
        err: &SyncError,
    ) -> SyncResult<()> {
        if matches!(err, SyncError::Auth) {
            if let Some(account) = account_id {
                self.events.on_status(account, AccountStatus::AuthFailed);
            }
        }
        let error_text = err.to_string();
        let now_owned = now.to_string();
        storage_task(&self.storage, move |s| {
            Ok(s.mark_failed_with_error(entry_id, &now_owned, Some(&error_text))?)
        })
        .await?;
        // Single conditional transition: a user retry landing between
        // mark_failed and here has already reset attempts/state, so
        // the exhausted check (state='failed' AND attempts>=MAX)
        // refuses instead of silently dead-lettering the retry.
        if storage_task(&self.storage, move |s| {
            Ok(s.mark_dead_if_exhausted(entry_id, MAX_OUTBOX_ATTEMPTS)?)
        })
        .await?
        {
            // Dead-lettering one entry is per-entry failure state (persisted
            // as the entry's dead state + error and surfaced in sync status),
            // not account connectivity loss: emit OutboxDegraded, never
            // AccountStatus::Offline, which would mark the whole account
            // offline for one mail.
            if let Some(account) = account_id {
                self.mark_degraded(account);
            }
            tracing::warn!(
                entry = entry_id,
                account = account_id.unwrap_or(""),
                error = %err,
                "outbox entry dead-lettered"
            );
        }
        Ok(())
    }

    /// Processes one due entry at the given ISO 8601 time. Returns
    /// true when an entry was processed (sent, failed, or dead).
    pub async fn tick_at(&self, now: &str) -> SyncResult<bool> {
        let now = if now.trim().is_empty() {
            mail_storage::now_iso8601()
        } else {
            now.to_string()
        };
        // Crash recovery first: attempts claimed by a dead process
        // are swept (sends -> uncertain, idempotent ops -> queued)
        // before any new work is claimed.
        let now_db = now.clone();
        storage_task(&self.storage, move |s| {
            Ok(s.sweep_stale_sending(&now_db, STALE_SENDING_SECS)?)
        })
        .await?;
        // Elapsed undo-send windows become ordinary queued sends, exactly
        // as in `run`.
        let now_db = now.clone();
        if let Err(err) =
            storage_task(&self.storage, move |s| Ok(s.release_due_held(&now_db)?)).await
        {
            tracing::warn!(error = %err, "outbox held release failed");
        }
        let now_db = now.clone();
        let Some(entry) =
            storage_task(&self.storage, move |s| Ok(s.dequeue_next_due(&now_db)?)).await?
        else {
            return Ok(false);
        };
        // Claim before any network I/O: a crash from here on leaves
        // the row in `sending`, where the sweep above converts it to
        // `uncertain` instead of auto-resending (duplicate risk).
        let entry_id = entry.id;
        let now_db = now.clone();
        let Some(entry) = storage_task(&self.storage, move |s| {
            Ok(s.claim_outbox_entry(entry_id, &now_db)?)
        })
        .await?
        else {
            return Ok(true); // another worker claimed it first
        };
        self.process_claimed(entry, &now).await?;
        self.clear_degraded_accounts().await;
        Ok(true)
    }

    /// Executes one already-claimed entry (state `sending`) to a
    /// terminal/retry outcome. Shared by sequential tick_at and the
    /// concurrent per-account run loop.
    async fn process_claimed(
        &self,
        entry: mail_storage::OutboxEntry,
        now: &str,
    ) -> SyncResult<bool> {
        // Flag-push entries ride the same queue: {"kind":"flagStore", ...}
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&entry.payload_json) {
            if value.get("kind").and_then(|k| k.as_str()) == Some("flagStore") {
                let parsed: Result<FlagOp, _> = serde_json::from_value(value);
                return match parsed {
                    Ok(op) => match tokio::time::timeout(
                        Duration::from_secs(90),
                        self.execute_flag_op(&op),
                    )
                    .await
                    .unwrap_or_else(|_| {
                        Err(SyncError::Connection("IMAP operation timed out".into()))
                    }) {
                        Ok(unsupported) => {
                            if unsupported.is_empty() {
                                let id = entry.id;
                                storage_task(&self.storage, move |s| Ok(s.mark_sent(id)?)).await?;
                            } else {
                                // Never claim success while silently dropping
                                // requested keywords: the supported flags were
                                // applied, but the op is reported permanently
                                // failed with the rejected keyword names.
                                let err = format!(
                                    "server PERMANENTFLAGS rejects keyword(s): {}",
                                    unsupported.join(", ")
                                );
                                let err_db = err.clone();
                                let id = entry.id;
                                storage_task(&self.storage, move |s| {
                                    Ok(s.mark_dead_with_error(id, &err_db)?)
                                })
                                .await?;
                                self.mark_degraded(&op.account_id);
                                tracing::warn!(
                                    entry = entry.id,
                                    account = %op.account_id,
                                    error = %err,
                                    "flag push dropped unsupported keyword(s)"
                                );
                            }
                            Ok(true)
                        }
                        Err(err) => {
                            self.handle_failure(entry.id, now, Some(&op.account_id), &err)
                                .await?;
                            Ok(true)
                        }
                    },
                    Err(e) => {
                        let err = SyncError::Transport(format!("bad flagStore payload: {e}"));
                        let account = match self.account_id.clone() {
                            Some(account) => Some(account),
                            None => self.default_account_async().await,
                        };
                        self.handle_failure(entry.id, now, account.as_deref(), &err)
                            .await?;
                        Ok(true)
                    }
                };
            }
        }
        // Durable Sent-copy filing retries: {"kind":"appendSent", ...}.
        // These only APPEND to IMAP and never re-send SMTP.
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&entry.payload_json) {
            if value.get("kind").and_then(|k| k.as_str()) == Some(APPEND_SENT_KIND) {
                let parsed: Result<AppendSentOp, _> = serde_json::from_value(value);
                return match parsed {
                    Ok(op) => match tokio::time::timeout(
                        Duration::from_secs(90),
                        self.execute_append_sent_op(&op),
                    )
                    .await
                    .unwrap_or_else(|_| Err(SyncError::Connection("IMAP append timed out".into())))
                    {
                        Ok(()) => {
                            let id = entry.id;
                            storage_task(&self.storage, move |s| Ok(s.mark_sent(id)?)).await?;
                            Ok(true)
                        }
                        Err(err) => {
                            self.handle_failure(entry.id, now, Some(&op.account_id), &err)
                                .await?;
                            Ok(true)
                        }
                    },
                    Err(e) => {
                        let err = SyncError::Transport(format!("bad appendSent payload: {e}"));
                        let account =
                            match self.account_id.clone().or_else(|| entry.account_id.clone()) {
                                Some(account) => Some(account),
                                None => self.default_account_async().await,
                            };
                        self.handle_failure(entry.id, now, account.as_deref(), &err)
                            .await?;
                        Ok(true)
                    }
                };
            }
        }
        // Durable draft uploads/removals: {"kind":"appendDraft"|"deleteDraft", ...}.
        // These only APPEND/expunge in the IMAP Drafts mailbox — never SMTP.
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&entry.payload_json) {
            let kind = value.get("kind").and_then(|k| k.as_str()).unwrap_or("");
            if kind == APPEND_DRAFT_KIND || kind == DELETE_DRAFT_KIND {
                let is_append = kind == APPEND_DRAFT_KIND;
                let account_id = value
                    .get("accountId")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
                    .or_else(|| entry.account_id.clone());
                let run = async {
                    if is_append {
                        let op: AppendDraftOp = serde_json::from_value(value).map_err(|e| {
                            SyncError::Transport(format!("bad appendDraft payload: {e}"))
                        })?;
                        self.execute_append_draft_op(&op).await
                    } else {
                        let op: DeleteDraftOp = serde_json::from_value(value).map_err(|e| {
                            SyncError::Transport(format!("bad deleteDraft payload: {e}"))
                        })?;
                        self.execute_delete_draft_op(&op).await
                    }
                };
                return match tokio::time::timeout(Duration::from_secs(90), run)
                    .await
                    .unwrap_or_else(|_| {
                        Err(SyncError::Connection("IMAP draft op timed out".into()))
                    }) {
                    Ok(()) => {
                        let id = entry.id;
                        storage_task(&self.storage, move |s| Ok(s.mark_sent(id)?)).await?;
                        Ok(true)
                    }
                    Err(err) => {
                        self.handle_failure(entry.id, now, account_id.as_deref(), &err)
                            .await?;
                        Ok(true)
                    }
                };
            }
        }
        // Expunge entries ride the same queue: {"kind":"expunge", ...}
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&entry.payload_json) {
            if value.get("kind").and_then(|k| k.as_str()) == Some("expunge") {
                let parsed: Result<ExpungeOp, _> = serde_json::from_value(value);
                return match parsed {
                    Ok(op) => match tokio::time::timeout(
                        Duration::from_secs(90),
                        self.execute_expunge_op(&op),
                    )
                    .await
                    .unwrap_or_else(|_| {
                        Err(SyncError::Connection("IMAP operation timed out".into()))
                    }) {
                        Ok(()) => {
                            let id = entry.id;
                            storage_task(&self.storage, move |s| Ok(s.mark_sent(id)?)).await?;
                            Ok(true)
                        }
                        Err(err) => {
                            self.handle_failure(entry.id, now, Some(&op.account_id), &err)
                                .await?;
                            Ok(true)
                        }
                    },
                    Err(e) => {
                        let err = SyncError::Transport(format!("bad expunge payload: {e}"));
                        let account = match self.account_id.clone() {
                            Some(account) => Some(account),
                            None => self.default_account_async().await,
                        };
                        self.handle_failure(entry.id, now, account.as_deref(), &err)
                            .await?;
                        Ok(true)
                    }
                };
            }
        }
        // Move entries ride the same queue: {"kind":"move", ...}
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&entry.payload_json) {
            if value.get("kind").and_then(|k| k.as_str()) == Some("move") {
                let parsed: Result<MoveOp, _> = serde_json::from_value(value);
                return match parsed {
                    Ok(op) => match tokio::time::timeout(
                        Duration::from_secs(90),
                        self.execute_move_op(&op),
                    )
                    .await
                    .unwrap_or_else(|_| {
                        Err(SyncError::Connection("IMAP operation timed out".into()))
                    }) {
                        Ok(()) => {
                            let id = entry.id;
                            storage_task(&self.storage, move |s| Ok(s.mark_sent(id)?)).await?;
                            Ok(true)
                        }
                        Err(err) => {
                            self.handle_failure(entry.id, now, Some(&op.account_id), &err)
                                .await?;
                            Ok(true)
                        }
                    },
                    Err(e) => {
                        let err = SyncError::Transport(format!("bad move payload: {e}"));
                        let account = match self.account_id.clone() {
                            Some(account) => Some(account),
                            None => self.default_account_async().await,
                        };
                        self.handle_failure(entry.id, now, account.as_deref(), &err)
                            .await?;
                        Ok(true)
                    }
                };
            }
        }
        let (payload_account, source_draft_id, mut message) =
            match parse_payload(&entry.payload_json) {
                Ok(parsed) => parsed,
                Err(err) => {
                    let account = match self.account_id.clone() {
                        Some(account) => Some(account),
                        None => self.default_account_async().await,
                    };
                    self.handle_failure(entry.id, now, account.as_deref(), &err)
                        .await?;
                    return Ok(true);
                }
            };
        // Account resolution never guesses across accounts: payload
        // account wins, then the persisted column, then an explicitly
        // bound worker, then a sole-account database (no other account
        // exists to cross into). A bare payload in a multi-account
        // database with no bound worker is refused (definite failure,
        // visible in the recovery list) rather than sent from the
        // default account.
        let resolved = match payload_account
            .filter(|a| !a.trim().is_empty())
            .or_else(|| entry.account_id.clone())
            .or_else(|| self.account_id.clone())
        {
            Some(account) => Some(account),
            None => self.sole_account_async().await,
        };
        let Some(account_id) = resolved else {
            let err = SyncError::Transport(
                "no account resolvable for outbox entry; refusing to guess an account".to_string(),
            );
            self.handle_failure(entry.id, now, None, &err).await?;
            return Ok(true);
        };
        // Persist the resolved account + stable identity before the
        // send attempt so every attempt (and any crash recovery)
        // reuses the same Message-ID/Date and stays account-scoped.
        if let Err(err) = self
            .ensure_stable_identity(&entry, &account_id, &mut message)
            .await
        {
            self.handle_failure(entry.id, now, Some(&account_id), &err)
                .await?;
            return Ok(true);
        }
        let job = match self.build_job(&account_id, &message).await {
            Ok(job) => job,
            Err(err) => {
                self.handle_failure(entry.id, now, Some(&account_id), &err)
                    .await?;
                return Ok(true);
            }
        };
        match self.sender.send(&job).await {
            Ok(completion) => {
                if let Some(sent_copy_error) = completion.sent_copy_error {
                    // SMTP accepted the message but filing the Sent copy
                    // failed/timed out. Persist a durable appendSent retry
                    // op BEFORE marking the send sent, so the failure can
                    // never be silently lost — and never re-send SMTP.
                    let op = AppendSentOp {
                        kind: APPEND_SENT_KIND.to_string(),
                        account_id: account_id.clone(),
                        mailbox: job
                            .sent_folder
                            .clone()
                            .unwrap_or_else(|| "Sent".to_string()),
                        flags: vec!["\\Seen".to_string()],
                        raw: String::from_utf8_lossy(&job.raw).into_owned(),
                        subject: Some(message.subject.clone()),
                    };
                    let payload_json = serde_json::to_string(&op).map_err(|e| {
                        SyncError::Transport(format!("bad appendSent payload: {e}"))
                    })?;
                    let now_db = now.to_string();
                    let meta = mail_storage::EnqueueMeta {
                        account_id: Some(account_id.clone()),
                        kind: Some(APPEND_SENT_KIND.to_string()),
                        message_id: entry.message_id.clone(),
                        ..mail_storage::EnqueueMeta::default()
                    };
                    let retry_id = storage_task(&self.storage, move |s| {
                        Ok(s.enqueue_with_meta(&payload_json, &now_db, &meta)?)
                    })
                    .await?;
                    tracing::warn!(
                        entry = entry.id,
                        account = %account_id,
                        retry_entry = retry_id,
                        error = %sent_copy_error,
                        "Sent copy append failed after SMTP success; durable retry queued"
                    );
                }
                // Confirmed delivery and source-draft cleanup commit
                // atomically; the draft is deleted only if unedited
                // since enqueue (post-enqueue edits are preserved).
                // Until this point the draft stays retained so a
                // failed send remains editable in the composer.
                let id = entry.id;
                let account_db = account_id.clone();
                let draft_db = source_draft_id.clone();
                let snapshot_db = entry.draft_snapshot_json.clone();
                // Capture the source draft's server-copy identity
                // before consumption: if the consume deletes the row,
                // its uploaded Drafts copy must be removed too
                // (durable deleteDraft op below). A preserved draft
                // (edited after enqueue) keeps its server copy.
                let server_draft_id = match &source_draft_id {
                    Some(draft_id) => {
                        let account_for_db = account_id.clone();
                        let draft_for_db = draft_id.clone();
                        // Family resolution also covers sends queued
                        // by synced server message id (no local row
                        // under that id) and unlinked pre-migration
                        // rows (subject-matched server copy).
                        storage_task(&self.storage, move |s| {
                            Ok(s.draft_family(&account_for_db, &draft_for_db)?
                                .server_rfc_id)
                        })
                        .await
                        .ok()
                        .flatten()
                    }
                    None => None,
                };
                storage_task(&self.storage, move |s| {
                    Ok(s.mark_sent_and_consume_draft(
                        id,
                        &account_db,
                        draft_db.as_deref(),
                        snapshot_db.as_deref(),
                    )?)
                })
                .await?;
                if let (Some(draft_id), Some(server_rfc_id)) = (&source_draft_id, &server_draft_id)
                {
                    let account_for_db = account_id.clone();
                    let draft_for_db = draft_id.clone();
                    let still_there = storage_task(&self.storage, move |s| {
                        Ok(s.get_draft(&account_for_db, &draft_for_db)?.is_some())
                    })
                    .await
                    .unwrap_or(true);
                    if !still_there {
                        let op = DeleteDraftOp {
                            kind: DELETE_DRAFT_KIND.to_string(),
                            account_id: account_id.clone(),
                            draft_id: Some(draft_id.clone()),
                            message_id: server_rfc_id.clone(),
                            mailbox: String::new(),
                        };
                        if let Ok(payload_json) = serde_json::to_string(&op) {
                            let now_db = now.to_string();
                            let meta = mail_storage::EnqueueMeta {
                                account_id: Some(account_id.clone()),
                                kind: Some(DELETE_DRAFT_KIND.to_string()),
                                source_draft_id: Some(draft_id.clone()),
                                message_id: Some(server_rfc_id.clone()),
                                ..mail_storage::EnqueueMeta::default()
                            };
                            let _ = storage_task(&self.storage, move |s| {
                                Ok(s.enqueue_with_meta(&payload_json, &now_db, &meta)?)
                            })
                            .await;
                        }
                    }
                }
                Ok(true)
            }
            Err(SendFailure::PermanentRecipientRejection { rejected, message }) => {
                // Permanent 5xx recipient rejection: the all-or-nothing
                // envelope was aborted before DATA. Dead-letter immediately
                // (no blind 8x retry) with the rejected addresses named.
                let err = format!(
                    "recipient(s) rejected permanently by server: {} ({message})",
                    rejected.join(", ")
                );
                let err_db = err.clone();
                let id = entry.id;
                storage_task(&self.storage, move |s| {
                    Ok(s.mark_dead_with_error(id, &err_db)?)
                })
                .await?;
                self.mark_degraded(&account_id);
                tracing::warn!(
                    entry = entry.id,
                    account = %account_id,
                    rejected = %rejected.join(", "),
                    "outbox send permanently rejected"
                );
                Ok(true)
            }
            Err(SendFailure::Failed(err)) => match classify_send_error(&err) {
                SendOutcome::DefiniteFailure => {
                    self.handle_failure(entry.id, now, Some(&account_id), &err)
                        .await?;
                    Ok(true)
                }
                SendOutcome::Permanent => {
                    // 5xx/auth: retrying the same envelope unchanged
                    // cannot succeed. Dead-letter immediately (no
                    // backoff ladder) and wait for the user, exactly
                    // like a permanent recipient rejection. Auth also
                    // surfaces AuthFailed so the account prompts a
                    // re-login instead of looking merely degraded.
                    let err_text = err.to_string();
                    let id = entry.id;
                    storage_task(&self.storage, move |s| {
                        Ok(s.mark_dead_with_error(id, &err_text)?)
                    })
                    .await?;
                    self.mark_degraded(&account_id);
                    if matches!(err, SyncError::Auth) {
                        self.events
                            .on_status(&account_id, AccountStatus::AuthFailed);
                    }
                    tracing::warn!(
                        entry = entry.id,
                        account = %account_id,
                        error = %err,
                        "outbox send permanently failed; waits for user"
                    );
                    Ok(true)
                }
                SendOutcome::Ambiguous => {
                    // Possibly accepted by the server: park as
                    // uncertain for explicit user action. Never
                    // auto-retry, never assume delivered or failed.
                    let err_text = err.to_string();
                    let id = entry.id;
                    storage_task(&self.storage, move |s| {
                        Ok(s.mark_uncertain(id, Some(&err_text))?)
                    })
                    .await?;
                    tracing::warn!(
                        entry = entry.id,
                        account = %account_id,
                        error = %err,
                        "outbox send outcome ambiguous; parked as uncertain for manual recovery"
                    );
                    Ok(true)
                }
            },
        }
    }

    /// Assigns (once) and persists the stable Message-ID/Date and the
    /// resolved account on the queued entry, rewriting the payload as
    /// a wrapped {accountId, sourceDraftId, message} document when the
    /// identity changed. Later attempts find the identity already
    /// present and leave the payload untouched.
    async fn ensure_stable_identity(
        &self,
        entry: &mail_storage::OutboxEntry,
        account_id: &str,
        message: &mut OutgoingMessage,
    ) -> SyncResult<()> {
        let mut changed = false;
        if message
            .message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        {
            let account_for_db = account_id.to_string();
            let from_email = storage_task(&self.storage, move |s| {
                Ok(s.get_account(&account_for_db)?
                    .map(|a| a.email)
                    .filter(|e| !e.trim().is_empty())
                    .or_else(|| {
                        s.get_imap_settings(&account_for_db)
                            .ok()
                            .flatten()
                            .map(|s| s.smtp_username)
                    })
                    .unwrap_or_default())
            })
            .await?;
            message.message_id = Some(mime::generate_message_id(&from_email));
            changed = true;
        }
        if message
            .date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .is_none()
        {
            message.date = Some(mime::now_rfc5322_date());
            changed = true;
        }
        // Always persist the resolved account column (bare payloads
        // become account-scoped from their first attempt on).
        let id = entry.id;
        let account_db = account_id.to_string();
        storage_task(&self.storage, move |s| {
            Ok(s.set_outbox_account(id, &account_db)?)
        })
        .await?;
        if changed {
            let wrapped = OutboxPayload {
                account_id: Some(account_id.to_string()),
                source_draft_id: entry.source_draft_id.clone(),
                message: message.clone(),
            };
            let json = serde_json::to_string(&wrapped)
                .map_err(|e| SyncError::Transport(format!("bad outbox payload: {e}")))?;
            storage_task(&self.storage, move |s| {
                Ok(s.update_outbox_payload(id, &json)?)
            })
            .await?;
        }
        Ok(())
    }

    /// Connects to the account's IMAP server for a queued server op
    /// (flag STORE / MOVE). Credentials resolve exactly like sends.
    async fn connect_for_op(&self, account_id: &str) -> SyncResult<ImapConnection> {
        let account_for_db = account_id.to_string();
        let settings = storage_task(&self.storage, move |s| {
            Ok(s.get_imap_settings(&account_for_db)?)
        })
        .await?
        .ok_or_else(|| {
            SyncError::InvalidInput(format!("no imap settings for account {account_id}"))
        })?;
        let secret: Secret = match self.secrets.get(account_id) {
            Ok(Some(secret)) => secret,
            Ok(None) => return Err(SyncError::Auth),
            Err(_) => return Err(SyncError::Auth),
        };
        let auth = secret_to_auth(&secret, &settings).await?;
        let mode = imap_tls_mode(&settings, false);
        ImapConnection::connect(
            &settings.imap_host,
            settings.imap_port,
            mode,
            &settings.imap_username,
            &auth,
        )
        .await
        .map_err(SyncError::from)
    }

    /// Executes one queued IMAP STORE operation (flag/keyword push).
    /// Returns the requested keywords the server's PERMANENTFLAGS
    /// rejects (after applying the storable subset) so the caller can
    /// report them instead of claiming success while dropping them.
    async fn execute_flag_op(&self, op: &FlagOp) -> SyncResult<Vec<String>> {
        if op.uids.is_empty() || (op.add.is_empty() && op.remove.is_empty()) {
            return Ok(Vec::new());
        }
        let mut conn = self.connect_for_op(&op.account_id).await?;
        let info = conn.select(&op.mailbox, false, None).await?;
        verify_uid_validity(op.uid_validity, info.uidvalidity)?;
        let (add, mut unsupported) = partition_storable_flags(&info.permanent_flags, &op.add);
        let (remove, remove_unsupported) =
            partition_storable_flags(&info.permanent_flags, &op.remove);
        unsupported.extend(remove_unsupported);
        unsupported.sort();
        unsupported.dedup();
        if !unsupported.is_empty() {
            tracing::warn!(
                mailbox = %op.mailbox,
                keywords = %unsupported.join(", "),
                "PERMANENTFLAGS rejects requested keywords for flag push"
            );
        }
        if !add.is_empty() {
            conn.uid_store(&op.uids, mail_protocol::imap::StoreMode::Add, &add)
                .await?;
        }
        if !remove.is_empty() {
            conn.uid_store(&op.uids, mail_protocol::imap::StoreMode::Remove, &remove)
                .await?;
        }
        let _ = conn.logout().await;
        Ok(unsupported)
    }

    /// Executes one durable Sent-copy filing retry: IMAP APPEND only,
    /// never SMTP.
    async fn execute_append_sent_op(&self, op: &AppendSentOp) -> SyncResult<()> {
        let mut conn = self.connect_for_op(&op.account_id).await?;
        let flags = if op.flags.is_empty() {
            vec!["\\Seen".to_string()]
        } else {
            op.flags.clone()
        };
        let result = match conn
            .append(&op.mailbox, &flags, None, op.raw.as_bytes())
            .await
        {
            Ok(_) => Ok(()),
            Err(first) => {
                if conn.create_mailbox(&op.mailbox).await.is_ok() {
                    conn.append(&op.mailbox, &flags, None, op.raw.as_bytes())
                        .await
                        .map(|_| ())
                        .map_err(SyncError::from)
                } else {
                    Err(SyncError::from(first))
                }
            }
        };
        let _ = conn.logout().await;
        result
    }

    /// Resolves the Drafts mailbox for a draft op: the enqueued path
    /// when present, else the account's mapped Drafts folder, else
    /// the conventional name (created on APPEND when missing).
    async fn drafts_mailbox_async(&self, account_id: &str, hint: &str) -> String {
        if !hint.trim().is_empty() {
            return hint.to_string();
        }
        let account_db = account_id.to_string();
        let mapped = storage_task(&self.storage, move |s| {
            Ok(s.system_mailbox_for_label(&account_db, "DRAFT"))
        })
        .await
        .ok()
        .flatten();
        mapped.unwrap_or_else(|| "Drafts".to_string())
    }

    /// Executes one durable draft upload: replace-then-APPEND.
    ///
    /// Any previous server copy of this draft (same stable
    /// Message-ID) is expunged first, then the new raw message is
    /// APPENDed to the Drafts mailbox with `\Draft`. A retry after a
    /// crash between APPEND and mark-sent finds the appended copy by
    /// Message-ID and replaces it, so uploads never duplicate.
    async fn execute_append_draft_op(&self, op: &AppendDraftOp) -> SyncResult<()> {
        let mailbox = self.drafts_mailbox_async(&op.account_id, &op.mailbox).await;
        let mut conn = self.connect_for_op(&op.account_id).await?;
        let result = async {
            expunge_by_message_id(&mut conn, &mailbox, &op.message_id).await?;
            let flags = ["\\Draft".to_string()];
            match conn.append(&mailbox, &flags, None, op.raw.as_bytes()).await {
                Ok(_) => Ok(()),
                Err(first) => {
                    if conn.create_mailbox(&mailbox).await.is_ok() {
                        conn.append(&mailbox, &flags, None, op.raw.as_bytes())
                            .await
                            .map(|_| ())
                            .map_err(SyncError::from)
                    } else {
                        Err(SyncError::from(first))
                    }
                }
            }
        }
        .await;
        let _ = conn.logout().await;
        if result.is_ok() {
            // The replaced copy is gone from the server: drop its local mirror
            // row(s) now (same Message-ID) so the old copy cannot show next to
            // the re-uploaded one. The next Drafts sync mirrors the new copy.
            self.drop_draft_mirror(&op.account_id, &op.message_id).await;
        }
        result
    }

    /// Executes one durable server-copy removal (draft discarded or
    /// consumed by a confirmed send).
    async fn execute_delete_draft_op(&self, op: &DeleteDraftOp) -> SyncResult<()> {
        let mailbox = self.drafts_mailbox_async(&op.account_id, &op.mailbox).await;
        let mut conn = self.connect_for_op(&op.account_id).await?;
        let result = expunge_by_message_id(&mut conn, &mailbox, &op.message_id).await;
        let _ = conn.logout().await;
        if result.is_ok() {
            // Do not wait for the next Drafts reconcile to forget the copy.
            self.drop_draft_mirror(&op.account_id, &op.message_id).await;
        }
        result
    }

    /// Removes the locally mirrored rows of a draft whose server copy was just
    /// expunged. Best-effort: a storage hiccup must not fail an op that already
    /// succeeded on the server (the periodic reconcile removes the rows anyway).
    async fn drop_draft_mirror(&self, account_id: &str, message_id: &str) {
        let account = account_id.to_string();
        let rfc = message_id.to_string();
        if let Err(err) = storage_task(&self.storage, move |s| {
            Ok(s.delete_draft_mirror_rows(&account, &rfc)?)
        })
        .await
        {
            tracing::warn!(error = %err, "could not drop mirrored draft rows");
        }
    }

    /// Executes one queued permanent delete. Marks the stored UIDs
    /// `\Deleted` and UID EXPUNGEs them, then does the same for any
    /// Trash copy found by Message-ID. Plain EXPUNGE is never used:
    /// a server without UIDPLUS fails the op instead of removing
    /// unrelated deleted mail.
    async fn execute_expunge_op(&self, op: &ExpungeOp) -> SyncResult<()> {
        if op.uids.is_empty() && op.message_ids.is_empty() {
            return Ok(());
        }
        let mut conn = self.connect_for_op(&op.account_id).await?;
        if !op.uids.is_empty() {
            verify_uid_validity(
                op.uid_validity,
                conn.select(&op.mailbox, false, None).await?.uidvalidity,
            )?;
            conn.require_uid_expunge()?;
            conn.uid_store(
                &op.uids,
                mail_protocol::imap::StoreMode::Add,
                &["\\Deleted".to_string()],
            )
            .await?;
            conn.uid_expunge(&op.uids).await?;
        }
        let trash = op.trash_mailbox.trim();
        if !trash.is_empty()
            && !trash.eq_ignore_ascii_case(op.mailbox.trim())
            && !op.message_ids.is_empty()
        {
            conn.select(trash, false, None).await?;
            conn.require_uid_expunge()?;
            let mut found: Vec<u32> = Vec::new();
            for raw_id in &op.message_ids {
                let Some(id) = mail_protocol::mime::normalize_message_id(Some(raw_id.as_str()))
                else {
                    continue;
                };
                if !id.contains('@') {
                    continue;
                }
                let Some(quoted) = mail_protocol::search::imap_quoted(&format!("<{id}>")) else {
                    continue;
                };
                found.extend(
                    conn.uid_search(&format!("HEADER Message-ID {quoted}"))
                        .await?,
                );
            }
            found.sort_unstable();
            found.dedup();
            if !found.is_empty() {
                conn.uid_store(
                    &found,
                    mail_protocol::imap::StoreMode::Add,
                    &["\\Deleted".to_string()],
                )
                .await?;
                conn.uid_expunge(&found).await?;
            }
        }
        let _ = conn.logout().await;
        Ok(())
    }

    /// Executes one queued IMAP move (UID MOVE, or COPY+expunge
    /// fallback in the protocol layer). Retry-idempotent (audit R3
    /// P1-4): before moving, destination copies are detected by
    /// Message-ID so a retry after a partial COPY+expunge failure
    /// does not duplicate messages; already-copied UIDs are only
    /// expunged from the source.
    async fn execute_move_op(&self, op: &MoveOp) -> SyncResult<()> {
        if op.uids.is_empty() {
            return Ok(());
        }
        // Destination path may have been unresolvable at enqueue time
        // (folder not synced yet); resolve from the target label now
        // and fail visibly (retryable) if it still cannot be resolved,
        // instead of silently leaving the local overlay diverged.
        let to_mailbox = if op.to_mailbox.trim().is_empty() {
            let account_db = op.account_id.clone();
            let target_db = op.target.clone();
            storage_task(&self.storage, move |s| {
                Ok(s.system_mailbox_for_label(&account_db, &target_db))
            })
            .await?
            .ok_or_else(|| {
                SyncError::InvalidInput(format!(
                    "destination mailbox for label {} cannot be resolved yet",
                    op.target
                ))
            })?
        } else {
            op.to_mailbox.clone()
        };
        let mut conn = self.connect_for_op(&op.account_id).await?;
        verify_uid_validity(
            op.uid_validity,
            conn.select(&op.mailbox, false, None).await?.uidvalidity,
        )?;
        if to_mailbox == op.mailbox
            || (op.mailbox.eq_ignore_ascii_case("INBOX")
                && to_mailbox.eq_ignore_ascii_case("INBOX"))
        {
            return Ok(());
        }
        // Atomic MOVE is retry-safe. A matching Message-ID alone does not
        // establish that the destination contains this exact message.
        if conn.has_capability("MOVE") {
            conn.uid_move(&op.uids, &to_mailbox).await?;
            let _ = conn.logout().await;
            return Ok(());
        }
        conn.require_uid_expunge()?;
        // Resolve Message-IDs from the source (missing UIDs = already moved).
        let header_items = mail_protocol::imap::FetchItems {
            header_fields: vec!["MESSAGE-ID".to_string()],
            include_modseq: false,
        };
        let fetched = conn.uid_fetch_headers(&op.uids, &header_items).await?;
        let mut by_msgid: Vec<(u32, String)> = Vec::new();
        // UIDs that fetched but carry no usable Message-ID: they
        // cannot take part in the destination dedup probe, but they
        // DO still exist at the source and must be moved (previously
        // they were silently dropped and the op reported success
        // while the local overlay diverged). UID MOVE is their only
        // path; a retry after a partial move finds them gone from the
        // source fetch and skips them.
        let mut no_msgid: Vec<u32> = Vec::new();
        for item in &fetched {
            if item.uid == 0 || !op.uids.contains(&item.uid) {
                continue;
            }
            let parsed = mail_protocol::mime::parse(&item.header_block, &op.account_id);
            // The Message-ID is sender-controlled and goes into a raw
            // UID SEARCH command, so it is normalized to its bare id and
            // sent as a quoted string ("<id>", brackets kept so the
            // HEADER substring match stays tight). An id that cannot be
            // quoted safely (non-ASCII, no '@') skips the dedup probe.
            let probe =
                mail_protocol::mime::normalize_message_id(parsed.message.message_id.as_deref())
                    .filter(|id| id.contains('@'))
                    .and_then(|id| mail_protocol::search::imap_quoted(&format!("<{id}>")));
            match probe {
                Some(quoted) => by_msgid.push((item.uid, quoted)),
                None => no_msgid.push(item.uid),
            }
        }
        if by_msgid.is_empty() && no_msgid.is_empty() {
            let _ = conn.logout().await;
            return Ok(()); // fetch returned nothing: already moved
        }
        // Which of these already exist in the destination?
        conn.select(&to_mailbox, false, None).await?;
        let mut already_copied: Vec<u32> = Vec::new();
        let mut to_move: Vec<u32> = Vec::new();
        for (uid, quoted_mid) in &by_msgid {
            let found = conn
                .uid_search(&format!("HEADER Message-ID {quoted_mid}"))
                .await?;
            let Some(candidate) = found.first() else {
                to_move.push(*uid);
                continue;
            };
            // HEADER search is a substring match. Compare a single candidate
            // at a time, preferring a duplicate copy over losing distinct mail.
            let dest = fetch_move_body(&mut conn, *candidate).await?;
            verify_uid_validity(
                op.uid_validity,
                conn.select(&op.mailbox, false, None).await?.uidvalidity,
            )?;
            let source = fetch_move_body(&mut conn, *uid).await?;
            if source.is_some() && source == dest {
                already_copied.push(*uid);
            } else {
                to_move.push(*uid);
            }
            conn.select(&to_mailbox, false, None).await?;
        }
        // No-Message-ID UIDs move directly (no dedup probe possible).
        to_move.extend(no_msgid);
        if !to_move.is_empty() {
            verify_uid_validity(
                op.uid_validity,
                conn.select(&op.mailbox, false, None).await?.uidvalidity,
            )?;
            conn.uid_move(&to_move, &to_mailbox).await?;
        }
        if !already_copied.is_empty() {
            // Copies exist; only the source cleanup remains.
            verify_uid_validity(
                op.uid_validity,
                conn.select(&op.mailbox, false, None).await?.uidvalidity,
            )?;
            conn.uid_store(
                &already_copied,
                mail_protocol::imap::StoreMode::Add,
                &["\\Deleted".to_string()],
            )
            .await?;
            conn.uid_expunge(&already_copied).await?;
        }
        let _ = conn.logout().await;
        Ok(())
    }

    async fn build_job(
        &self,
        account_id: &str,
        message: &OutgoingMessage,
    ) -> SyncResult<OutboxJob> {
        let account_for_db = account_id.to_string();
        let settings = storage_task(&self.storage, move |s| {
            Ok(s.get_imap_settings(&account_for_db)?)
        })
        .await?
        .ok_or_else(|| {
            SyncError::InvalidInput(format!("no imap settings for account {account_id}"))
        })?;
        let secret: Secret = match self.secrets.get(account_id) {
            Ok(Some(secret)) => secret,
            Ok(None) => return Err(SyncError::Auth),
            Err(_) => return Err(SyncError::Auth),
        };
        let account_for_db = account_id.to_string();
        let account =
            storage_task(&self.storage, move |s| Ok(s.get_account(&account_for_db)?)).await?;
        let from_email = account
            .as_ref()
            .map(|a| a.email.clone())
            .filter(|e| !e.is_empty())
            .unwrap_or_else(|| settings.smtp_username.clone());
        let account_for_db = account_id.to_string();
        let primary_db = from_email.clone();
        let requested_db = message.from_email.clone();
        let selected = storage_task(&self.storage, move |s| {
            crate::aliases::resolve(s, &account_for_db, &primary_db, requested_db.as_deref())
        })
        .await?;
        let name = if selected.eq_ignore_ascii_case(&from_email) {
            account
                .and_then(|a| a.name)
                .filter(|n| !n.trim().is_empty())
        } else {
            None
        };
        let from_email = selected;
        let from = Participant {
            name,
            email: from_email.clone(),
        };
        // Stable identity: ensure_stable_identity has persisted the
        // Message-ID/Date before this attempt, so retries rebuild
        // byte-identical mail. Fall back to generating here only for
        // defense in depth (unpersisted single attempt).
        let message_id = message
            .message_id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| mime::generate_message_id(&from_email));
        let date = message
            .date
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(mime::now_rfc5322_date);
        let raw = mime::build_outgoing_with_identity(message, &from, &message_id, &date);
        let envelope = Envelope {
            from: from_email,
            to: message.to.iter().map(|p| p.email.clone()).collect(),
            cc: message
                .cc
                .as_ref()
                .map(|v| v.iter().map(|p| p.email.clone()).collect())
                .unwrap_or_default(),
            bcc: message
                .bcc
                .as_ref()
                .map(|v| v.iter().map(|p| p.email.clone()).collect())
                .unwrap_or_default(),
        };
        Ok(OutboxJob {
            account_id: account_id.to_string(),
            sent_folder: self.sent_folder_path_async(account_id).await,
            server_saves_sent: settings.server_saves_sent,
            secret: secret_to_auth(&secret, &settings).await?,
            settings,
            envelope,
            raw,
        })
    }

    /// Processes one due entry at the current time.
    pub async fn tick(&self) -> SyncResult<bool> {
        self.tick_at(&mail_storage::now_iso8601()).await
    }

    /// Worker loop until shutdown is signalled. Due entries are
    /// dispatched per account concurrently (at most one in flight per
    /// account), preserving per-account ordering while a slow send for
    /// one account never blocks other accounts. Claims are taken before
    /// spawning so a slow entry stays isolated to its account.
    pub async fn run(&self, mut shutdown: watch::Receiver<bool>) {
        let mut in_flight: HashMap<String, tokio::task::JoinHandle<()>> = HashMap::new();
        loop {
            if *shutdown.borrow() {
                break;
            }
            self.clear_degraded_accounts().await;
            in_flight.retain(|_, handle| !handle.is_finished());
            let now = mail_storage::now_iso8601();
            // Sweep crashed claims only when nothing is in flight here;
            // sweeping while our own long-but-live attempt runs could
            // mark it stale prematurely.
            if in_flight.is_empty() {
                let now_db = now.clone();
                match storage_task(&self.storage, move |s| {
                    Ok(s.sweep_stale_sending(&now_db, STALE_SENDING_SECS)?)
                })
                .await
                {
                    Ok(_) => {}
                    Err(err) => tracing::warn!(error = %err, "outbox stale sweep failed"),
                }
            }
            let mut claimed_any = false;
            // Undo-send windows that elapsed become ordinary queued sends;
            // this loop is the only dispatcher (composers never send).
            {
                let now_db = now.clone();
                if let Err(err) =
                    storage_task(&self.storage, move |s| Ok(s.release_due_held(&now_db)?)).await
                {
                    tracing::warn!(error = %err, "outbox held release failed");
                }
            }
            let now_db = now.clone();
            match storage_task(
                &self.storage,
                move |s| Ok(s.list_due_outbox_heads(&now_db)?),
            )
            .await
            {
                Ok(heads) => {
                    for (id, account_id) in heads {
                        let key = match &account_id {
                            Some(id) => format!("account:{id}"),
                            None => "unknown".to_string(),
                        };
                        if in_flight.contains_key(&key) {
                            // Per-account ordering: wait for this account's
                            // in-flight entry before claiming its next one.
                            continue;
                        }
                        let now_claim = now.clone();
                        match storage_task(&self.storage, move |s| {
                            Ok(s.claim_outbox_entry(id, &now_claim)?)
                        })
                        .await
                        {
                            Ok(Some(entry)) => {
                                let worker = self.clone();
                                let tick_now = now.clone();
                                let handle = tokio::spawn(async move {
                                    let result = worker.process_claimed(entry, &tick_now).await;
                                    worker.clear_degraded_accounts().await;
                                    if let Err(err) = result {
                                        tracing::warn!(
                                            error = %err,
                                            "outbox entry processing failed"
                                        );
                                    }
                                });
                                in_flight.insert(key, handle);
                                claimed_any = true;
                            }
                            Ok(None) => {}
                            Err(err) => {
                                tracing::warn!(entry = id, error = %err, "outbox claim failed")
                            }
                        }
                    }
                }
                Err(err) => tracing::warn!(error = %err, "outbox due scan failed"),
            }
            if claimed_any {
                continue;
            }
            let wait = if in_flight.is_empty() {
                Duration::from_millis(250)
            } else {
                Duration::from_millis(25)
            };
            tokio::select! {
                biased;
                _ = shutdown.wait_for(|v| *v) => break,
                _ = tokio::time::sleep(wait) => {}
            }
        }
        // Let already-claimed attempts finish before the worker exits.
        for (_, handle) in in_flight {
            let _ = handle.await;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn queued_uids_require_the_original_mailbox_generation() {
        assert!(super::verify_uid_validity(12, 12).is_ok());
        for (queued, selected) in [(0, 0), (0, 12), (12, 0), (12, 13)] {
            assert!(super::verify_uid_validity(queued, selected).is_err());
        }
        let op: super::FlagOp = serde_json::from_str(
            r#"{"accountId":"a","mailbox":"INBOX","uids":[1],"uidValidity":12}"#,
        )
        .unwrap();
        assert_eq!(op.uid_validity, 12);
    }

    use super::*;
    use crate::engine::SyncError;
    use crate::watcher::test_support::{seeded_secrets, seeded_storage, RecordingEvents};
    use mail_core::Participant;
    use std::sync::Mutex;

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum FailKind {
        /// Explicit not-accepted (structured definite): backoff path.
        Rejected,
        /// Transport loss with unknown acceptance: uncertain path.
        Ambiguous,
        /// Permanent 5xx recipient rejection: immediate failure path.
        PermanentRecipient,
        /// Explicit permanent 5xx (non-recipient): dead-letter path.
        PermanentRejected,
        /// Auth rejection: dead-letter + AuthFailed path.
        Auth,
    }

    #[derive(Debug)]
    struct MockSender {
        fail_times: usize,
        fail_kind: FailKind,
        fail_message: String,
        attempts: Mutex<usize>,
        subjects: Mutex<Vec<String>>,
        recipients: Mutex<Vec<Vec<String>>>,
        identities: Mutex<Vec<(String, String)>>,
        sent_copy_error: bool,
    }

    impl MockSender {
        fn new(fail_times: usize) -> MockSender {
            MockSender::with_kind(
                fail_times,
                FailKind::Rejected,
                "mock 550 rejected: mailbox unavailable",
            )
        }
        fn with_kind(fail_times: usize, fail_kind: FailKind, fail_message: &str) -> MockSender {
            MockSender {
                fail_times,
                fail_kind,
                fail_message: fail_message.to_string(),
                attempts: Mutex::new(0),
                subjects: Mutex::new(Vec::new()),
                recipients: Mutex::new(Vec::new()),
                identities: Mutex::new(Vec::new()),
                sent_copy_error: false,
            }
        }
        fn with_sent_copy_error() -> Arc<MockSender> {
            let mut sender = MockSender::new(0);
            sender.sent_copy_error = true;
            Arc::new(sender)
        }
        fn ambiguous(fail_times: usize) -> Arc<MockSender> {
            Arc::new(MockSender::with_kind(
                fail_times,
                FailKind::Ambiguous,
                "connection reset by peer",
            ))
        }
        fn identity_of(raw: &[u8]) -> (String, String) {
            let text = String::from_utf8_lossy(raw);
            let mut mid = String::new();
            let mut date = String::new();
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("Message-ID:") {
                    mid = rest.trim().to_string();
                }
                if let Some(rest) = line.strip_prefix("Date:") {
                    date = rest.trim().to_string();
                }
            }
            (mid, date)
        }
        fn ok_sender() -> Arc<MockSender> {
            Arc::new(MockSender::new(0))
        }
        fn subject_of(raw: &[u8]) -> String {
            let text = String::from_utf8_lossy(raw);
            for line in text.lines() {
                if let Some(rest) = line.strip_prefix("Subject:") {
                    return rest.trim().to_string();
                }
            }
            String::new()
        }
    }

    #[async_trait]
    impl MessageSender for MockSender {
        async fn send(&self, job: &OutboxJob) -> std::result::Result<SendCompletion, SendFailure> {
            let attempt = {
                let mut guard = self.attempts.lock().expect("lock");
                *guard += 1;
                *guard
            };
            self.subjects
                .lock()
                .expect("lock")
                .push(Self::subject_of(&job.raw));
            self.recipients
                .lock()
                .expect("lock")
                .push(job.envelope.recipients());
            self.identities
                .lock()
                .expect("lock")
                .push(Self::identity_of(&job.raw));
            if attempt <= self.fail_times {
                if self.fail_kind == FailKind::PermanentRecipient {
                    return Err(SendFailure::PermanentRecipientRejection {
                        rejected: vec!["bad@test.emayl".to_string()],
                        message: self.fail_message.clone(),
                    });
                }
                return Err(SendFailure::Failed(match self.fail_kind {
                    FailKind::Rejected => SyncError::Rejected(self.fail_message.clone()),
                    FailKind::Ambiguous => SyncError::Connection(self.fail_message.clone()),
                    FailKind::PermanentRejected => {
                        SyncError::PermanentRejected(self.fail_message.clone())
                    }
                    FailKind::Auth => SyncError::Auth,
                    FailKind::PermanentRecipient => unreachable!(),
                }));
            }
            if self.sent_copy_error {
                return Ok(SendCompletion {
                    sent_copy_error: Some("mock append failed".to_string()),
                });
            }
            Ok(SendCompletion::default())
        }
    }

    fn outgoing(subject: &str, to: &str) -> OutgoingMessage {
        OutgoingMessage {
            to: vec![Participant::from_email(to)],
            subject: subject.to_string(),
            body_text: "hello body".to_string(),
            ..OutgoingMessage::default()
        }
    }

    fn worker(
        storage: Arc<Storage>,
        sender: Arc<MockSender>,
        events: Arc<RecordingEvents>,
    ) -> OutboxWorker {
        OutboxWorker::new(storage, seeded_secrets(), events, sender)
    }

    #[tokio::test]
    async fn alias_pins_header_and_envelope_and_never_falls_back() {
        use crate::aliases::{remember, Alias};
        let storage = seeded_storage();
        let w = worker(
            storage.clone(),
            MockSender::ok_sender(),
            Arc::new(RecordingEvents::new()),
        );
        let mut msg = outgoing("private", "bob@test.emayl");
        msg.from_email = Some("private@test.emayl".into());
        let mut settings = storage.get_imap_settings("acc-1").unwrap().unwrap();
        settings.imap_host = "imap.emayler.com".into();
        settings.smtp_host = "smtp.emayler.com".into();
        storage.upsert_imap_settings(&settings).unwrap();
        assert!(w.build_job("acc-1", &msg).await.is_err());
        let alias = |email: &str, expires_at| Alias {
            email: email.into(),
            expires_at,
        };
        for bad in [
            "a@other.test",
            "alice@test.emayl",
            "a\\r\\nBcc:x@test.emayl",
        ] {
            assert!(remember(&storage, "acc-1", "alice@test.emayl", alias(bad, None)).is_err());
        }
        assert!(remember(
            &storage,
            "acc-1",
            "alice@test.emayl",
            alias("private@test.emayl", Some(1))
        )
        .is_err());
        remember(
            &storage,
            "acc-1",
            "alice@test.emayl",
            alias("private@test.emayl", None),
        )
        .unwrap();
        let saved = serde_json::to_string(&msg).unwrap();
        let job = w
            .build_job("acc-1", &serde_json::from_str(&saved).unwrap())
            .await
            .unwrap();
        assert_eq!(job.envelope.from, "private@test.emayl");
        let raw = String::from_utf8_lossy(&job.raw);
        assert!(raw
            .lines()
            .any(|s| s.starts_with("From:") && s.contains("private@test.emayl")));
        assert!(!raw.contains("alice@test.emayl"));
        settings.smtp_host = "smtp.emayler.com.example.org".into();
        storage.upsert_imap_settings(&settings).unwrap();
        assert!(w.build_job("acc-1", &msg).await.is_err());
    }

    #[tokio::test]
    async fn success_marks_sent_and_delivers_in_order() {
        let storage = seeded_storage();
        let sender = MockSender::ok_sender();
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender.clone(), events);
        for i in 1..=3u32 {
            storage
                .enqueue_outgoing(
                    &outgoing(&format!("order-{i}"), "bob@test.emayl"),
                    "2026-01-01T00:00:00Z",
                )
                .expect("enqueue");
        }
        assert!(w.tick().await.expect("tick1"));
        assert!(w.tick().await.expect("tick2"));
        assert!(w.tick().await.expect("tick3"));
        assert!(!w.tick().await.expect("tick4 empty"));
        assert_eq!(
            *sender.subjects.lock().expect("lock"),
            vec![
                "order-1".to_string(),
                "order-2".to_string(),
                "order-3".to_string()
            ],
            "FIFO order"
        );
        assert_eq!(
            sender.recipients.lock().expect("lock")[0],
            vec!["bob@test.emayl".to_string()]
        );
        let sent = storage.list_outbox(Some("sent")).expect("list");
        assert_eq!(sent.len(), 3);
    }

    #[tokio::test]
    async fn wrapped_payload_resolves_its_account() {
        let storage = seeded_storage();
        let sender = MockSender::ok_sender();
        let events = Arc::new(RecordingEvents::new());
        let w = OutboxWorker::with_account(
            "acc-other",
            storage.clone(),
            seeded_secrets(),
            events,
            sender.clone(),
        );
        let payload = OutboxPayload {
            account_id: Some("acc-1".to_string()),
            source_draft_id: None,
            message: outgoing("wrapped-1", "bob@test.emayl"),
        };
        storage
            .enqueue(&serde_json::to_string(&payload).expect("json"), "")
            .expect("enqueue");
        assert!(w.tick().await.expect("tick"));
        assert_eq!(
            *sender.subjects.lock().expect("lock"),
            vec!["wrapped-1".to_string()],
            "payload account wins over the bound account"
        );
        assert_eq!(storage.list_outbox(Some("sent")).expect("sent").len(), 1);
    }

    #[tokio::test]
    async fn failure_schedules_backoff_and_blocks_until_due() {
        let storage = seeded_storage();
        let sender = Arc::new(MockSender::new(1));
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender, events);
        let id = storage
            .enqueue_outgoing(
                &outgoing("retry-1", "bob@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        assert!(w.tick_at("2026-01-01T00:00:00Z").await.expect("tick"));
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "failed");
        assert_eq!(entry.attempts, 1);
        assert_eq!(
            entry.next_attempt_at.as_deref(),
            Some("2026-01-01T00:01:00Z"),
            "30 * 2^1 = 60s backoff"
        );
        assert!(
            !w.tick_at("2026-01-01T00:00:30Z").await.expect("early tick"),
            "not due yet"
        );
        assert!(w.tick_at("2026-01-01T00:02:00Z").await.expect("due tick"));
        assert_eq!(
            storage
                .get_outbox_entry(id)
                .expect("get")
                .expect("row")
                .state,
            "sent"
        );
    }

    #[tokio::test]
    async fn eighth_failure_dead_letters_without_marking_account_offline() {
        let storage = seeded_storage();
        let sender = Arc::new(MockSender::new(usize::MAX));
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender.clone(), events.clone());
        let id = storage
            .enqueue_outgoing(
                &outgoing("doomed-1", "bob@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        // Backoff ladder (attempts -> delay): 60s, 120s, 240s, 480s,
        // 960s, 1920s, 3600s(cap). Tick just past each due time.
        let times = [
            "2026-01-01T00:00:00Z",
            "2026-01-01T00:02:00Z",
            "2026-01-01T00:05:00Z",
            "2026-01-01T00:10:00Z",
            "2026-01-01T00:20:00Z",
            "2026-01-01T00:40:00Z",
            "2026-01-01T01:20:00Z",
            "2026-01-01T02:30:00Z",
        ];
        for (index, now) in times.iter().enumerate() {
            assert!(
                w.tick_at(now).await.expect("tick"),
                "tick {index} processes"
            );
            let entry = storage.get_outbox_entry(id).expect("get").expect("row");
            assert_eq!(
                entry.attempts,
                (index + 1) as u32,
                "attempts after tick {index}"
            );
            if index < 7 {
                assert_eq!(entry.state, "failed", "not dead before attempt 8");
            }
        }
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "dead", "eighth failure dead-letters");
        assert_eq!(*sender.attempts.lock().expect("lock"), 8);
        {
            let statuses = events.statuses.lock().expect("lock");
            assert!(
                !statuses.iter().any(|(_, s)| *s == AccountStatus::Offline),
                "dead-letter must not mark the whole account Offline: {statuses:?}"
            );
            assert!(
                statuses
                    .iter()
                    .any(|(_, s)| *s == AccountStatus::OutboxDegraded),
                "dead-letter must mark the account OutboxDegraded: {statuses:?}"
            );
        }
        assert!(
            !w.tick_at("2026-01-02T00:00:00Z")
                .await
                .expect("after death"),
            "dead entries never become due"
        );
    }

    #[tokio::test]
    async fn outbox_degraded_clears_to_active_only_when_no_dead_remain() {
        let storage = seeded_storage();
        let sender = Arc::new(MockSender::with_kind(
            2,
            FailKind::PermanentRecipient,
            "550 5.1.1 user unknown",
        ));
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender, events.clone());
        let first = storage
            .enqueue_outgoing(
                &outgoing("dead-1", "bad1@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        let second = storage
            .enqueue_outgoing(
                &outgoing("dead-2", "bad2@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        assert!(w.tick_at("2026-01-01T00:00:00Z").await.expect("tick"));
        assert!(w.tick_at("2026-01-01T00:00:01Z").await.expect("tick"));
        assert_eq!(
            storage
                .count_outbox_for_account_in_state("acc-1", "dead")
                .expect("count"),
            2
        );
        {
            let statuses = events.statuses.lock().expect("lock");
            assert_eq!(
                statuses
                    .iter()
                    .filter(|(_, s)| *s == AccountStatus::OutboxDegraded)
                    .count(),
                2,
                "each dead letter emits degraded: {statuses:?}"
            );
            assert!(!statuses.iter().any(|(_, s)| *s == AccountStatus::Active));
        }
        // Retry one entry while the other stays dead: must not clear.
        storage
            .retry_outbox_entry("acc-1", first, false)
            .expect("retry first");
        assert!(w.tick_at("2026-01-01T00:00:02Z").await.expect("tick"));
        {
            let statuses = events.statuses.lock().expect("lock");
            assert!(
                !statuses.iter().any(|(_, s)| *s == AccountStatus::Active),
                "one dead entry still remains: {statuses:?}"
            );
        }
        // Retry the last dead entry: once sent, no dead remain -> Active.
        storage
            .retry_outbox_entry("acc-1", second, false)
            .expect("retry second");
        assert!(w.tick_at("2026-01-01T00:00:03Z").await.expect("tick"));
        assert_eq!(
            storage
                .count_outbox_for_account_in_state("acc-1", "dead")
                .expect("count"),
            0
        );
        let statuses = events.statuses.lock().expect("lock");
        assert_eq!(
            statuses.last().map(|(_, s)| *s),
            Some(AccountStatus::Active),
            "degraded clears to Active once no dead entries remain: {statuses:?}"
        );
    }

    #[test]
    fn draft_op_payloads_round_trip_with_stable_identity() {
        let append = AppendDraftOp {
            kind: APPEND_DRAFT_KIND.to_string(),
            account_id: "acc-1".to_string(),
            draft_id: "draft-1".to_string(),
            message_id: "<up@x>".to_string(),
            mailbox: String::new(),
            raw: "Subject: hi\r\n\r\nbody".to_string(),
            subject: Some("hi".to_string()),
        };
        let json = serde_json::to_string(&append).expect("serialize");
        assert!(json.contains("\"kind\":\"appendDraft\""), "{json}");
        let back: AppendDraftOp = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, append);

        let delete = DeleteDraftOp {
            kind: DELETE_DRAFT_KIND.to_string(),
            account_id: "acc-1".to_string(),
            draft_id: Some("draft-1".to_string()),
            message_id: "<up@x>".to_string(),
            mailbox: String::new(),
        };
        let json = serde_json::to_string(&delete).expect("serialize");
        assert!(json.contains("\"kind\":\"deleteDraft\""), "{json}");
        let back: DeleteDraftOp = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, delete);
    }

    #[test]
    fn send_error_classification_is_structured_not_textual() {
        use crate::engine::SyncError;
        // Explicit not-accepted (lettre Transient/Permanent/Tls/Client
        // mapped upstream) is definite even with scary wording.
        assert_eq!(
            classify_send_error(&SyncError::Rejected("tls handshake auth timeout".into())),
            SendOutcome::DefiniteFailure
        );
        // Pre-DATA connection failures arrive structured as Rejected
        // (mail-protocol phase mapping): retryable even though the
        // text says "connection refused".
        assert_eq!(
            classify_send_error(&SyncError::Rejected(
                "Connection refused (os error 61)".into()
            )),
            SendOutcome::DefiniteFailure
        );
        // Auth and explicit 5xx are permanent: they wait for the user
        // instead of riding (and eventually exhausting) the backoff.
        assert_eq!(
            classify_send_error(&SyncError::Auth),
            SendOutcome::Permanent
        );
        assert_eq!(
            classify_send_error(&SyncError::PermanentRejected("554 refused".into())),
            SendOutcome::Permanent
        );
        assert_eq!(
            classify_send_error(&SyncError::InvalidInput("bad address".into())),
            SendOutcome::DefiniteFailure
        );
        // Transport loss is ambiguous even if the text mentions
        // connect/auth words — acceptance state is unknown.
        assert_eq!(
            classify_send_error(&SyncError::Connection(
                "auth socket reset connecting".into()
            )),
            SendOutcome::Ambiguous
        );
        assert_eq!(
            classify_send_error(&SyncError::Transport("554 rejected".into())),
            SendOutcome::Ambiguous,
            "bare Transport carries no structured acceptance evidence"
        );
    }

    #[tokio::test]
    async fn ambiguous_failure_parks_uncertain_and_never_auto_resends() {
        let storage = seeded_storage();
        let sender = MockSender::ambiguous(usize::MAX);
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender.clone(), events);
        let id = storage
            .enqueue_outgoing(
                &outgoing("maybe-1", "bob@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        assert!(w.tick_at("2026-01-01T00:00:00Z").await.expect("tick"));
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "uncertain");
        assert!(
            entry
                .error
                .as_deref()
                .unwrap_or("")
                .contains("connection reset"),
            "ambiguity detail kept: {entry:?}"
        );
        // No automatic re-send, however far in the future.
        assert!(!w.tick_at("2026-01-03T00:00:00Z").await.expect("later tick"));
        assert_eq!(*sender.attempts.lock().expect("lock"), 1);
        // Explicit user retry is the only way back, with identity kept.
        let retried = storage
            .retry_outbox_entry("acc-1", id, true)
            .expect("retry");
        assert_eq!(retried.state, "queued");
        assert_eq!(retried.message_id, entry.message_id);
        assert!(retried.message_id.is_some());
    }

    #[tokio::test]
    async fn stable_identity_across_definite_retries() {
        let storage = seeded_storage();
        let sender = Arc::new(MockSender::new(1));
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender.clone(), events);
        let id = storage
            .enqueue_outgoing(
                &outgoing("stable-1", "bob@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        assert!(w.tick_at("2026-01-01T00:00:00Z").await.expect("attempt 1"));
        assert!(w.tick_at("2026-01-01T00:02:00Z").await.expect("attempt 2"));
        let identities = sender.identities.lock().expect("lock");
        assert_eq!(identities.len(), 2);
        assert_eq!(identities[0], identities[1], "Message-ID+Date stable");
        assert!(
            !identities[0].0.is_empty(),
            "Message-ID assigned: {identities:?}"
        );
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.message_id.as_deref(), Some(identities[0].0.as_str()));
        assert_eq!(entry.account_id.as_deref(), Some("acc-1"));
    }

    #[tokio::test]
    async fn crash_while_sending_sweeps_to_uncertain_without_resend() {
        let storage = seeded_storage();
        let sender = MockSender::ok_sender();
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender.clone(), events);
        let id = storage
            .enqueue_outgoing(
                &outgoing("crash-1", "bob@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        // Simulate a crashed attempt: claimed, never finished.
        let claimed = storage
            .claim_outbox_entry(id, "2026-01-01T00:00:00Z")
            .expect("claim")
            .expect("row");
        assert_eq!(claimed.state, "sending");
        // Next tick well past the stale window sweeps instead of sending.
        assert!(!w.tick_at("2026-01-01T01:00:00Z").await.expect("tick"));
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "uncertain");
        assert_eq!(*sender.attempts.lock().expect("lock"), 0, "never sent");
    }

    #[tokio::test]
    async fn bare_payload_in_multi_account_db_is_refused_not_guessed() {
        // Seeded storage has acc-1; add a second account with settings
        // + secret so a default-account guess would be observable.
        let storage = seeded_storage();
        storage
            .upsert_account(&mail_storage::records::AccountRecord::new(
                "acc-2",
                "carol@test.emayl",
                "imap",
            ))
            .expect("acc-2");
        storage
            .upsert_imap_settings(&ImapSettings {
                account_id: "acc-2".to_string(),
                imap_host: "127.0.0.1".to_string(),
                imap_port: 993,
                imap_security: "tls".to_string(),
                imap_username: "carol@test.emayl".to_string(),
                smtp_host: "127.0.0.1".to_string(),
                smtp_port: 465,
                smtp_security: "tls".to_string(),
                smtp_username: "carol@test.emayl".to_string(),
                auth_method: "password".to_string(),
                server_saves_sent: false,
            })
            .expect("settings-2");
        let sender = MockSender::ok_sender();
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender.clone(), events);
        let id = storage
            .enqueue_outgoing(
                &outgoing("naked-1", "bob@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        assert!(w.tick_at("2026-01-01T00:00:00Z").await.expect("tick"));
        assert_eq!(
            *sender.attempts.lock().expect("lock"),
            0,
            "naked payload must not send from a guessed account"
        );
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "failed");
        assert!(
            entry
                .error
                .as_deref()
                .unwrap_or("")
                .contains("refusing to guess"),
            "{entry:?}"
        );
        assert_eq!(entry.account_id, None);
    }

    #[tokio::test]
    async fn permanent_recipient_rejection_fails_immediately_with_address() {
        let storage = seeded_storage();
        let sender = Arc::new(MockSender::with_kind(
            usize::MAX,
            FailKind::PermanentRecipient,
            "550 5.1.1 user unknown",
        ));
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender.clone(), events);
        let id = storage
            .enqueue_outgoing(
                &outgoing("bad-rcpt", "bad@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        assert!(w.tick_at("2026-01-01T00:00:00Z").await.expect("tick"));
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "dead", "permanent 5xx fails immediately");
        assert_eq!(entry.attempts, 1, "never blindly retried 8 times");
        let error = entry.error.as_deref().unwrap_or("");
        assert!(error.contains("bad@test.emayl"), "names address: {error}");
        assert!(error.contains("permanently"), "classified: {error}");
        assert_eq!(*sender.attempts.lock().expect("lock"), 1);
        // No automatic retry becomes due, even far in the future.
        assert!(!w.tick_at("2026-01-03T00:00:00Z").await.expect("later tick"));
        assert_eq!(*sender.attempts.lock().expect("lock"), 1);
    }

    #[tokio::test]
    async fn transient_4xx_recipient_rejection_stays_retryable() {
        let storage = seeded_storage();
        let sender = Arc::new(MockSender::with_kind(
            1,
            FailKind::Rejected,
            "450 4.2.0 try again later",
        ));
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender.clone(), events);
        let id = storage
            .enqueue_outgoing(
                &outgoing("temp-rcpt", "bob@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        assert!(w.tick_at("2026-01-01T00:00:00Z").await.expect("tick"));
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "failed");
        assert_eq!(entry.attempts, 1);
        assert!(entry.next_attempt_at.is_some(), "scheduled backoff retry");
        // Due after backoff, the retry succeeds.
        assert!(w.tick_at("2026-01-01T00:02:00Z").await.expect("retry"));
        assert_eq!(
            storage
                .get_outbox_entry(id)
                .expect("get")
                .expect("row")
                .state,
            "sent"
        );
        assert_eq!(*sender.attempts.lock().expect("lock"), 2);
    }

    #[tokio::test]
    async fn permanent_5xx_and_auth_dead_letter_without_auto_retry() {
        for (kind, message) in [
            (FailKind::PermanentRejected, "554 message refused"),
            (FailKind::Auth, "535 authentication failed"),
        ] {
            let storage = seeded_storage();
            let sender = Arc::new(MockSender::with_kind(usize::MAX, kind, message));
            let events = Arc::new(RecordingEvents::new());
            let w = worker(storage.clone(), sender.clone(), events.clone());
            let id = storage
                .enqueue_outgoing(
                    &outgoing("perm-1", "bob@test.emayl"),
                    "2026-01-01T00:00:00Z",
                )
                .expect("enqueue");
            assert!(w.tick_at("2026-01-01T00:00:00Z").await.expect("tick"));
            let entry = storage.get_outbox_entry(id).expect("get").expect("row");
            assert_eq!(entry.state, "dead", "{kind:?} dead-letters immediately");
            assert_eq!(entry.attempts, 1, "{kind:?} attempted once");
            // Waiting for the user: no automatic retry, ever.
            assert!(!w.tick_at("2026-01-03T00:00:00Z").await.expect("later tick"));
            assert_eq!(*sender.attempts.lock().expect("lock"), 1);
            if kind == FailKind::Auth {
                let statuses = events.statuses.lock().expect("lock");
                assert!(
                    statuses
                        .iter()
                        .any(|(_, s)| *s == AccountStatus::AuthFailed),
                    "auth surfaces AuthFailed: {statuses:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn connection_refused_retries_automatically_after_backoff() {
        // Pre-DATA connection failure arrives as Rejected (structured
        // phase evidence from mail-protocol): the entry must ride the
        // backoff ladder and resend on its own once due — the manual
        // Resend button must not be required.
        let storage = seeded_storage();
        let sender = Arc::new(MockSender::with_kind(
            1,
            FailKind::Rejected,
            "connection error: Connection refused (os error 61)",
        ));
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender.clone(), events);
        let id = storage
            .enqueue_outgoing(
                &outgoing("refused-1", "bob@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        assert!(w.tick_at("2026-01-01T00:00:00Z").await.expect("attempt 1"));
        let entry = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(entry.state, "failed", "backoff retry, not uncertain");
        assert!(entry.next_attempt_at.is_some(), "retry scheduled");
        // Not due immediately (backoff), due after it: auto-resend.
        assert!(!w.tick_at("2026-01-01T00:00:10Z").await.expect("early tick"));
        assert!(w.tick_at("2026-01-01T00:05:00Z").await.expect("retry tick"));
        assert_eq!(
            storage
                .get_outbox_entry(id)
                .expect("get")
                .expect("row")
                .state,
            "sent"
        );
        assert_eq!(*sender.attempts.lock().expect("lock"), 2);
    }

    #[tokio::test]
    async fn sent_copy_failure_persists_durable_append_retry_without_smtp_resend() {
        let storage = seeded_storage();
        let sender = MockSender::with_sent_copy_error();
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), sender.clone(), events);
        let id = storage
            .enqueue_outgoing(
                &outgoing("sent-copy-lost", "bob@test.emayl"),
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        assert!(w.tick_at("2026-01-01T00:00:00Z").await.expect("tick"));
        let sent = storage.get_outbox_entry(id).expect("get").expect("row");
        assert_eq!(sent.state, "sent", "SMTP acceptance stands");
        let rows = storage.list_outbox(None).expect("list");
        let retry = rows
            .iter()
            .find(|row| row.kind.as_deref() == Some(APPEND_SENT_KIND))
            .expect("durable appendSent retry row");
        assert_eq!(retry.state, "queued");
        assert_eq!(retry.account_id.as_deref(), Some("acc-1"));
        let op: AppendSentOp = serde_json::from_str(&retry.payload_json).expect("op");
        assert_eq!(op.kind, APPEND_SENT_KIND);
        assert_eq!(op.account_id, "acc-1");
        assert_eq!(op.mailbox, "Sent");
        assert!(op.raw.contains("Subject: sent-copy-lost"), "{}", op.raw);
        assert_eq!(op.subject.as_deref(), Some("sent-copy-lost"));
        let retry_id = retry.id;

        // Processing the filing retry must never touch SMTP. The seeded
        // IMAP endpoint is unreachable, so the append fails into backoff.
        assert!(w.tick_at("2026-01-01T00:00:01Z").await.expect("tick retry"));
        let retry = storage
            .get_outbox_entry(retry_id)
            .expect("get")
            .expect("row");
        assert_eq!(retry.state, "failed");
        assert_eq!(retry.attempts, 1);
        assert!(retry.error.is_some(), "append failure surfaced: {retry:?}");
        assert_eq!(
            *sender.attempts.lock().expect("lock"),
            1,
            "SMTP was not re-sent for the filing failure"
        );
        assert_eq!(
            storage
                .get_outbox_entry(id)
                .expect("get")
                .expect("row")
                .state,
            "sent"
        );
    }

    #[test]
    fn flag_partition_reports_keywords_rejected_by_permanentflags() {
        let permanent = vec!["\\Seen".to_string(), "Emayl_Work".to_string()];
        let requested = vec![
            "\\Seen".to_string(),
            "Emayl_Work".to_string(),
            "Emayl_NotAllowed".to_string(),
            "\\Flagged".to_string(),
        ];
        let (storable, unsupported) = partition_storable_flags(&permanent, &requested);
        assert_eq!(
            storable,
            vec![
                "\\Seen".to_string(),
                "Emayl_Work".to_string(),
                "\\Flagged".to_string()
            ]
        );
        assert_eq!(unsupported, vec!["Emayl_NotAllowed".to_string()]);
    }

    struct SlowSender {
        events: Mutex<Vec<String>>,
        in_flight: Mutex<HashMap<String, usize>>,
        max_per_account: Mutex<HashMap<String, usize>>,
    }

    impl SlowSender {
        fn new() -> Arc<SlowSender> {
            Arc::new(SlowSender {
                events: Mutex::new(Vec::new()),
                in_flight: Mutex::new(HashMap::new()),
                max_per_account: Mutex::new(HashMap::new()),
            })
        }
        fn events(&self) -> Vec<String> {
            self.events.lock().expect("lock").clone()
        }
    }

    #[async_trait]
    impl MessageSender for SlowSender {
        async fn send(&self, job: &OutboxJob) -> std::result::Result<SendCompletion, SendFailure> {
            let subject = MockSender::subject_of(&job.raw);
            let account = job.account_id.clone();
            {
                let mut in_flight = self.in_flight.lock().expect("lock");
                let count = in_flight.entry(account.clone()).or_insert(0);
                *count += 1;
                let mut max = self.max_per_account.lock().expect("lock");
                let peak = max.entry(account).or_insert(0);
                *peak = (*peak).max(*count);
                self.events
                    .lock()
                    .expect("lock")
                    .push(format!("start:{subject}"));
            }
            let delay = if subject.contains("slow") {
                Duration::from_millis(250)
            } else {
                Duration::from_millis(10)
            };
            tokio::time::sleep(delay).await;
            {
                let mut in_flight = self.in_flight.lock().expect("lock");
                if let Some(count) = in_flight.get_mut(&job.account_id) {
                    *count = count.saturating_sub(1);
                }
                self.events
                    .lock()
                    .expect("lock")
                    .push(format!("finish:{subject}"));
            }
            Ok(SendCompletion::default())
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn slow_account_does_not_block_other_account_and_order_is_preserved() {
        let storage = seeded_storage();
        storage
            .upsert_account(&mail_storage::records::AccountRecord::new(
                "acc-2",
                "carol@test.emayl",
                "imap",
            ))
            .expect("acc-2");
        let mut settings = storage
            .get_imap_settings("acc-1")
            .expect("settings")
            .expect("row");
        settings.account_id = "acc-2".to_string();
        settings.imap_username = "carol@test.emayl".to_string();
        settings.smtp_username = "carol@test.emayl".to_string();
        storage.upsert_imap_settings(&settings).expect("settings-2");
        let secrets = seeded_secrets();
        SecretStore::put(
            secrets.as_ref(),
            "acc-2",
            &Secret::Password("pw".to_string()),
        )
        .expect("secret-2");

        let sender = SlowSender::new();
        let events = Arc::new(RecordingEvents::new());
        let w = OutboxWorker::new(storage.clone(), secrets, events, sender.clone());
        let payload = |account: &str, subject: &str| {
            serde_json::to_string(&OutboxPayload {
                account_id: Some(account.to_string()),
                source_draft_id: None,
                message: outgoing(subject, "bob@test.emayl"),
            })
            .expect("payload json")
        };
        storage
            .enqueue(&payload("acc-2", "slow-a"), "2026-01-01T00:00:00Z")
            .expect("slow-a");
        storage
            .enqueue(&payload("acc-1", "fast"), "2026-01-01T00:00:01Z")
            .expect("fast");
        storage
            .enqueue(&payload("acc-2", "slow-b"), "2026-01-01T00:00:02Z")
            .expect("slow-b");

        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let runner = {
            let w = w.clone();
            tokio::spawn(async move { w.run(shutdown_rx).await })
        };
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        loop {
            if sender.events().iter().any(|e| e == "finish:fast") {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "fast entry did not complete: {:?}",
                sender.events()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let snapshot = sender.events();
        assert!(
            !snapshot.iter().any(|e| e == "finish:slow-a"),
            "fast account completed while slow account was still in flight: {snapshot:?}"
        );
        loop {
            if sender.events().iter().any(|e| e == "finish:slow-b") {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline + Duration::from_secs(3),
                "slow entries did not complete: {:?}",
                sender.events()
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let _ = shutdown_tx.send(true);
        runner.await.expect("runner");
        let events = sender.events();
        // Per-account ordering: slow-a fully finishes before slow-b starts.
        let finish_a = events
            .iter()
            .position(|e| e == "finish:slow-a")
            .expect("finish a");
        let start_b = events
            .iter()
            .position(|e| e == "start:slow-b")
            .expect("start b");
        assert!(
            finish_a < start_b,
            "per-account order preserved: {events:?}"
        );
        let max = sender.max_per_account.lock().expect("lock");
        assert_eq!(max.get("acc-1"), Some(&1));
        assert_eq!(max.get("acc-2"), Some(&1), "one in flight per account");
        assert_eq!(storage.list_outbox(Some("sent")).expect("sent").len(), 3);
    }

    #[tokio::test]
    async fn held_send_is_delivered_once_by_the_worker_after_its_window() {
        let storage = seeded_storage();
        let sender = MockSender::ok_sender();
        let events = Arc::new(RecordingEvents::new());
        let w = OutboxWorker::new(storage.clone(), seeded_secrets(), events, sender.clone());
        let hold_until = mail_storage::format_iso8601_utc(
            mail_storage::parse_iso8601_seconds(&mail_storage::now_iso8601()).expect("now") + 2,
        );
        let payload = serde_json::to_string(&OutboxPayload {
            account_id: Some("acc-1".to_string()),
            source_draft_id: None,
            message: outgoing("held-subject", "bob@test.emayl"),
        })
        .expect("payload json");
        let id = storage
            .enqueue_with_meta(
                &payload,
                "",
                &mail_storage::EnqueueMeta {
                    account_id: Some("acc-1".to_string()),
                    kind: Some("send".to_string()),
                    hold_until: Some(hold_until),
                    ..Default::default()
                },
            )
            .expect("enqueue held");
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let runner = {
            let w = w.clone();
            tokio::spawn(async move { w.run(shutdown_rx).await })
        };
        // Inside the undo window the worker must not send it.
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert!(sender.subjects.lock().expect("lock").is_empty());
        assert_eq!(storage.get_outbox_entry(id).unwrap().unwrap().state, "held");
        // After the window it is delivered exactly once.
        let deadline = tokio::time::Instant::now() + Duration::from_secs(6);
        while storage.get_outbox_entry(id).unwrap().unwrap().state != "sent" {
            assert!(tokio::time::Instant::now() < deadline, "never sent");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
        let _ = shutdown_tx.send(true);
        runner.await.expect("runner");
        assert_eq!(sender.subjects.lock().expect("lock").len(), 1);
    }

    #[tokio::test]
    async fn tick_at_releases_a_due_held_send() {
        let storage = seeded_storage();
        let sender = MockSender::ok_sender();
        let events = Arc::new(RecordingEvents::new());
        let w = OutboxWorker::new(storage.clone(), seeded_secrets(), events, sender.clone());
        let payload = serde_json::to_string(&OutboxPayload {
            account_id: Some("acc-1".to_string()),
            source_draft_id: None,
            message: outgoing("held-tick", "bob@test.emayl"),
        })
        .expect("payload json");
        let id = storage
            .enqueue_with_meta(
                &payload,
                "",
                &mail_storage::EnqueueMeta {
                    account_id: Some("acc-1".to_string()),
                    kind: Some("send".to_string()),
                    hold_until: Some("2026-01-01T00:00:05Z".to_string()),
                    ..Default::default()
                },
            )
            .expect("enqueue held");
        assert!(!w.tick_at("2026-01-01T00:00:04Z").await.expect("early"));
        assert_eq!(storage.get_outbox_entry(id).unwrap().unwrap().state, "held");
        assert!(w.tick_at("2026-01-01T00:00:05Z").await.expect("due"));
        assert_eq!(storage.get_outbox_entry(id).unwrap().unwrap().state, "sent");
        assert_eq!(sender.subjects.lock().expect("lock").len(), 1);
    }

    #[tokio::test]
    async fn source_draft_deleted_only_on_confirmed_send() {
        let storage = seeded_storage();
        let draft_payload = mail_core::CreateDraftData {
            to: "bob@test.emayl".to_string(),
            cc: None,
            bcc: None,
            subject: "draft-kept".to_string(),
            message: "<p>hi</p>".to_string(),
            attachments: None,
            id: Some("draft-1".to_string()),
            thread_id: None,
            from_email: None,
            in_reply_to: None,
            references: None,
            reply_to_message_id: None,
            is_forward: None,
            is_emayl_suggestion: None,
        };
        storage
            .upsert_draft(&mail_storage::records::DraftRecord {
                id: "draft-1".to_string(),
                account_id: "acc-1".to_string(),
                thread_id: None,
                payload: draft_payload.clone(),
                updated_at: String::new(),
                server_message_id: None,
            })
            .expect("draft");
        let payload = OutboxPayload {
            account_id: Some("acc-1".to_string()),
            source_draft_id: Some("draft-1".to_string()),
            message: outgoing("draft-kept", "bob@test.emayl"),
        };
        storage
            .enqueue_with_meta(
                &serde_json::to_string(&payload).expect("json"),
                "",
                &mail_storage::EnqueueMeta {
                    account_id: Some("acc-1".to_string()),
                    kind: Some("send".to_string()),
                    source_draft_id: Some("draft-1".to_string()),
                    draft_snapshot_json: Some(
                        serde_json::to_string(&draft_payload).expect("snapshot"),
                    ),
                    ..mail_storage::EnqueueMeta::default()
                },
            )
            .expect("enqueue");
        // Definite failure: draft retained for editing.
        let failing = Arc::new(MockSender::new(1));
        let events = Arc::new(RecordingEvents::new());
        let w = worker(storage.clone(), failing, events);
        assert!(w.tick_at("2027-01-01T00:00:00Z").await.expect("tick fail"));
        assert!(
            storage
                .get_draft("acc-1", "draft-1")
                .expect("get")
                .is_some(),
            "draft retained after definite failure"
        );
        // Retry succeeds (backoff due): draft consumed on sent.
        let sender = MockSender::ok_sender();
        let events = Arc::new(RecordingEvents::new());
        let w2 = worker(storage.clone(), sender, events);
        assert!(w2.tick_at("2027-01-01T00:02:00Z").await.expect("tick ok"));
        assert!(
            storage
                .get_draft("acc-1", "draft-1")
                .expect("get")
                .is_none(),
            "draft consumed after confirmed send"
        );
    }
}
