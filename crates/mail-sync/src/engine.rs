//! Sync engine: a direct port of upstream ImapSyncEngine
//! (upstream/apps/server/src/lib/imap/sync.ts) onto mail-storage
//! SQLite plus a Transport trait.
//!
//! The engine depends only on Transport. One deliberate adaptation:
//! async-imap 0.10 cannot send QRESYNC select parameters or a
//! CHANGEDSINCE fetch modifier, so the engine always uses the
//! no-QRESYNC fallback ladders -- CONDSTORE flag fetch when the server
//! supports CONDSTORE, otherwise the 300-UID recent rescan, plus a full
//! flag + expunge reconciliation (UID SEARCH ALL vs local UIDs, chunked
//! flag fetch) on a time-based cadence and whenever state is uncertain
//! (reconnect, count mismatch, UIDNEXT jump, UIDVALIDITY reset). The real
//! ImapConnection adapter lives in manager.rs; MockTransport below is the
//! in-memory transport for tests.
//!
//! Storage mapping versus upstream ImapIndexStore:
//! - Folder state: mailboxes table (uidvalidity, last_uid) plus the
//!   folder_sync_state table (migration 0002).
//! - Messages: one row per (mailbox, uid) location (UNIQUE in schema).
//!   Upstream dedupes one Message-ID across folders into a single key
//!   with multiple locations; OpenMayl stores per-location rows with a
//!   location-derived id, so duplicates are prevented by the UNIQUE
//!   constraint plus storage preserving unread/flagged on re-upsert.
//! - Thread id is mime::thread_key_for: the root (oldest References /
//!   In-Reply-To) Message-ID, else the message own id, else a
//!   normalized-subject key. Replies sharing a References chain root
//!   therefore land in one thread even when the root is outside the
//!   synced window.
//! - Bodies: upstream indexes headers only and fetches raw bodies on
//!   read. OpenMayl stores processed_html + body_text at sync time
//!   (get_thread reads message_blobs), so the engine requests the full
//!   message (BODY.PEEK[]) and stores the sanitized body. Raw MIME
//!   above 25 MiB is not cached, mirroring MAX_CACHED_MESSAGE_BYTES.

use std::collections::{BTreeMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, TimeZone, Utc};
use mail_core::{Mailbox, Tag};
use mail_protocol::categorize::{classify, MailCategory};
use mail_protocol::folders::{
    folder_label_id, folder_sync_order, map_folders, ListEntry, MappedFolder, SystemFolderLabel,
};
use mail_protocol::imap::{
    AppendInfo, FetchedMessage, IdleOutcome, QresyncParams, SelectInfo, StatusInfo, StoreMode,
};
use mail_protocol::mime;
use mail_security::sanitize::{preprocess_email_html, wrap_plain_text};
use mail_storage::{FolderSyncStateRecord, MessageRecord, Storage};

/// Errors from the sync engine. Messages never contain secrets or
/// message bodies.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// Transport/protocol failure that is not connection-fatal.
    #[error("transport error: {0}")]
    Transport(String),
    /// Connection-level failure (the pass must abort / reconnect).
    #[error("connection error: {0}")]
    Connection(String),
    /// The server definitely did not accept the message (explicit
    /// negative SMTP reply / pre-DATA client or TLS failure, from
    /// lettre's structured error Kind). Safe to auto-retry sends.
    #[error("message not accepted: {0}")]
    Rejected(String),
    /// The server permanently refused the message (explicit 5xx):
    /// retrying unchanged cannot succeed, so outbox sends dead-letter
    /// for the user instead of riding the backoff ladder.
    #[error("message permanently rejected: {0}")]
    PermanentRejected(String),
    /// Authentication was rejected; the user must re-authenticate.
    #[error("authentication failed")]
    Auth,
    /// Storage failure.
    #[error("storage error: {0}")]
    Storage(#[from] mail_storage::StorageError),
    /// Caller supplied invalid input.
    #[error("invalid input: {0}")]
    InvalidInput(String),
}

impl From<mail_protocol::ProtocolError> for SyncError {
    fn from(err: mail_protocol::ProtocolError) -> Self {
        match err {
            mail_protocol::ProtocolError::Auth(_) => SyncError::Auth,
            mail_protocol::ProtocolError::Rejected(msg) => SyncError::Rejected(msg),
            mail_protocol::ProtocolError::PermanentRejected(msg) => {
                SyncError::PermanentRejected(msg)
            }
            mail_protocol::ProtocolError::Connection(msg)
            | mail_protocol::ProtocolError::Timeout(msg)
            | mail_protocol::ProtocolError::Io(msg) => SyncError::Connection(msg),
            other => SyncError::Transport(other.to_string()),
        }
    }
}

/// Result alias used throughout this crate.
pub type SyncResult<T> = Result<T, SyncError>;

/// Sync tuning, field-for-field the upstream ImapSyncOptions defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncOptions {
    /// Only backfill mail newer than this many days.
    pub backfill_days: u64,
    /// Max messages kept per system folder by the backfill.
    pub backfill_limit_system: u64,
    /// Max messages kept per user folder by the backfill.
    pub backfill_limit_user: u64,
    /// Messages per FETCH.
    pub batch_size: usize,
    /// Max messages fetched per run across all folders.
    pub budget: u64,
    /// Recent UIDs re-checked for flag changes on servers without CONDSTORE.
    pub flag_rescan_window: usize,
    /// Refresh the folder list every N runs.
    pub folder_refresh_every: u64,
}

impl Default for SyncOptions {
    fn default() -> Self {
        SyncOptions {
            backfill_days: 90,
            backfill_limit_system: 2000,
            backfill_limit_user: 500,
            batch_size: 100,
            budget: 400,
            flag_rescan_window: 300,
            folder_refresh_every: 15,
        }
    }
}

/// Outcome of one sync pass (upstream SyncRunResult).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncRunResult {
    /// True when every folder is caught up and the backfill is done.
    pub complete: bool,
    /// Messages fetched against the run budget (upstream accounting:
    /// flag rescans and the categorize backfill do not count here).
    pub fetched: u32,
    /// Folder paths that changed during the pass.
    pub folders_changed: Vec<String>,
}

/// What one uid_fetch should return. Mirrors upstream fetch items:
/// UID FLAGS INTERNALDATE RFC822.SIZE BODY.PEEK[HEADER.FIELDS (...)]
/// (+ MODSEQ under CONDSTORE); full=true requests BODY.PEEK[].
#[derive(Debug, Clone)]
pub struct FetchRequest {
    /// Header field names for BODY.PEEK[HEADER.FIELDS (...)].
    pub header_fields: Vec<String>,
    /// Include MODSEQ in the fetch (only valid with CONDSTORE).
    pub include_modseq: bool,
    /// Fetch full message bytes (BODY.PEEK[]) instead of headers only.
    pub full: bool,
}

impl Default for FetchRequest {
    fn default() -> Self {
        FetchRequest {
            header_fields: mail_protocol::imap::FetchItems::default().header_fields,
            include_modseq: false,
            full: false,
        }
    }
}

/// IMAP transport the engine depends on. The production implementation
/// is an adapter over mail_protocol::imap::ImapConnection (manager.rs);
/// MockTransport is the scriptable in-memory implementation for tests.
/// Methods mirror ImapConnection one-to-one, except:
///
/// - uid_fetch_changed_since(min_uid, since) stands in for upstream
///   UID FETCH minUid:* (CHANGEDSINCE modseq). The ImapConnection API
///   exposes no CHANGEDSINCE fetch modifier, so the production adapter
///   emulates it (SEARCH the range, fetch with MODSEQ, filter locally
///   by modseq > since): same rows returned, more bytes on the wire.
/// - append may return the new UID (the mock does); the production
///   adapter always returns None because async-imap discards APPENDUID,
///   and callers re-search to learn the UID.
#[async_trait]
pub trait Transport: Send {
    /// A stateless HTTPS transport needs a fresh folder index on each pass.
    fn snapshot_transport(&self) -> bool {
        false
    }

    /// Whether the server advertised the named capability.
    fn has_capability(&self, name: &str) -> bool;
    /// Whether the underlying connection is closed (connection-level
    /// errors abort the whole pass; per-folder errors do not).
    fn is_closed(&self) -> bool;
    /// LIST "" "*" mapped to folder entries.
    async fn list_folders(&mut self) -> SyncResult<Vec<ListEntry>>;
    /// STATUS with the given items (UIDNEXT UIDVALIDITY MESSAGES ...).
    async fn status(&mut self, path: &str, items: &[&str]) -> SyncResult<StatusInfo>;
    /// SELECT (read_only = EXAMINE) with optional QRESYNC resume params.
    async fn select(
        &mut self,
        path: &str,
        read_only: bool,
        qresync: Option<QresyncParams>,
    ) -> SyncResult<SelectInfo>;
    /// UID SEARCH with a raw criteria string.
    async fn uid_search(&mut self, criteria: &str) -> SyncResult<Vec<u32>>;
    /// UID FETCH the given UIDs per the request.
    async fn uid_fetch(
        &mut self,
        uids: &[u32],
        items: &FetchRequest,
    ) -> SyncResult<Vec<FetchedMessage>>;
    /// UID FETCH of UID+FLAGS (+MODSEQ) for flag rescans.
    async fn uid_fetch_flags(&mut self, uids: &[u32]) -> SyncResult<Vec<FetchedMessage>>;
    /// UID FETCH min_uid:* CHANGEDSINCE since_modseq (UID+FLAGS+MODSEQ).
    async fn uid_fetch_changed_since(
        &mut self,
        min_uid: u32,
        since_modseq: u64,
    ) -> SyncResult<Vec<FetchedMessage>>;
    /// UID STORE with the given mode and flags.
    async fn uid_store(
        &mut self,
        uids: &[u32],
        mode: StoreMode,
        flags: &[String],
    ) -> SyncResult<Vec<FetchedMessage>>;
    /// APPEND a raw RFC 5322 message.
    async fn append(
        &mut self,
        mailbox: &str,
        flags: &[String],
        internal_date: Option<DateTime<Utc>>,
        raw: &[u8],
    ) -> SyncResult<AppendInfo>;
    /// CREATE a mailbox.
    async fn create_mailbox(&mut self, name: &str) -> SyncResult<()>;
    /// IDLE wait on the selected mailbox (20s cycles in the watcher).
    async fn idle(&mut self, duration: Duration) -> IdleOutcome;
}

/// Raw MIME bytes above this size are not cached in message_blobs
/// (upstream MAX_CACHED_MESSAGE_BYTES); the decoded bodies are still
/// stored.
pub const MAX_CACHED_MESSAGE_BYTES: usize = 25 * 1024 * 1024;

/// Messages re-fetched per run to categorize mail indexed before
/// categorization existed (upstream CATEGORIZE_BACKFILL_BATCH).
const CATEGORIZE_BACKFILL_BATCH: usize = 200;

/// Messages in the first batch of a backfill.
const FIRST_BACKFILL_BATCH: usize = 25;

/// Minimum wall-clock interval between full flag + expunge reconciliations
/// for one folder (E-01). State uncertainty (reconnect, count mismatch,
/// UIDNEXT jump, UIDVALIDITY reset) can trigger an earlier reconciliation.
const FULL_RECONCILE_INTERVAL_SECS: i64 = 300;

/// Local UIDs per UID FETCH during a full flag reconciliation (bounded
/// round-trips against large mailboxes).
const RECONCILE_FLAG_BATCH: usize = 500;

/// Internal per-folder state: mailboxes row joined with folder_sync_state.
#[derive(Debug, Clone)]
struct FolderState {
    mailbox_id: String,
    path: String,
    label_id: String,
    display_name: String,
    delimiter: Option<String>,
    system: Option<SystemFolderLabel>,
    skip: bool,
    uidvalidity: u64,
    uid_next: u64,
    highest_modseq: u64,
    messages: u64,
    backfill_cursor: u64,
    backfill_done: bool,
    polls: u64,
}

impl FolderState {
    fn to_mapped(&self) -> MappedFolder {
        MappedFolder {
            path: self.path.clone(),
            delimiter: self.delimiter.clone(),
            label_id: self.label_id.clone(),
            display_name: self.display_name.clone(),
            system: self.system,
            skip: self.skip,
        }
    }

    fn to_record(&self) -> FolderSyncStateRecord {
        FolderSyncStateRecord {
            mailbox_id: self.mailbox_id.clone(),
            uid_next: self.uid_next,
            backfill_cursor: self.backfill_cursor,
            backfill_done: self.backfill_done,
            polls: self.polls,
            highest_modseq: self.highest_modseq,
            messages: self.messages,
            system_label: self.system.map(|s| s.as_str().to_string()),
            skip: self.skip,
        }
    }
}

fn system_from_label(value: &str) -> Option<SystemFolderLabel> {
    match value
        .trim()
        .trim_start_matches('\\')
        .to_ascii_uppercase()
        .as_str()
    {
        "INBOX" => Some(SystemFolderLabel::Inbox),
        "SENT" => Some(SystemFolderLabel::Sent),
        "DRAFT" | "DRAFTS" => Some(SystemFolderLabel::Draft),
        "SPAM" | "JUNK" => Some(SystemFolderLabel::Spam),
        "TRASH" => Some(SystemFolderLabel::Trash),
        "ARCHIVE" => Some(SystemFolderLabel::Archive),
        _ => None,
    }
}

/// Deterministic mailbox id for an account + folder label.
fn mailbox_id_for(account_id: &str, label_id: &str) -> String {
    format!("{account_id}/{label_id}")
}

fn take_budget(budget: &mut u64, wanted: usize) -> usize {
    let granted = (*budget).min(u64::try_from(wanted).unwrap_or(u64::MAX));
    *budget -= granted;
    usize::try_from(granted).unwrap_or(usize::MAX)
}

fn has_flag(flags: &[String], wanted: &str) -> bool {
    flags.iter().any(|f| f.eq_ignore_ascii_case(wanted))
}

/// IMAP search date (upstream formatSearchDate): day without leading
/// zero, eg "5-Jan-2026".
fn format_search_date(epoch_seconds: i64) -> String {
    match DateTime::from_timestamp(epoch_seconds, 0) {
        Some(dt) => {
            let day = dt.format("%d").to_string();
            let day = day.trim_start_matches('0');
            let day = if day.is_empty() { "0" } else { day };
            format!("{}-{}-{}", day, dt.format("%b"), dt.format("%Y"))
        }
        None => "1-Jan-1970".to_string(),
    }
}

/// Parses an INTERNALDATE RFC 3339 value into our ISO 8601 UTC shape.
fn internal_date_iso(value: &str) -> Option<String> {
    let parsed = DateTime::parse_from_rfc3339(value.trim()).ok()?;
    Some(
        parsed
            .with_timezone(&Utc)
            .format("%Y-%m-%dT%H:%M:%SZ")
            .to_string(),
    )
}

fn render_message_body(parsed: &mime::ParsedRaw) -> String {
    if parsed.body_html.is_empty() {
        // MIME already identified this part. Angle brackets in plain text
        // (addresses, code, etc.) are literal and must survive rendering.
        wrap_plain_text(&parsed.body_text)
    } else {
        sanitize_html(&resolve_cid_images(&parsed.body_html, &parsed.attachments))
    }
}

fn sanitize_html(html: &str) -> String {
    match preprocess_email_html(html) {
        Ok(sanitized) => sanitized.html,
        Err(err) => {
            tracing::warn!(error = %err, "email html sanitization failed; storing empty html");
            String::new()
        }
    }
}
/// Blocking body of ingest (E-06/E-20): runs on a spawn_blocking thread,
/// parses each fetched message, resolves known contacts with one indexed
/// batch lookup, and writes the whole chunk in one storage transaction
/// with one lightweight summary refresh per touched thread.
fn ingest_batch_blocking(
    storage: &Storage,
    account_id: &str,
    state: &FolderState,
    messages: &[FetchedMessage],
    live: bool,
) -> SyncResult<()> {
    let live_folder = live
        && !state.skip
        && (state.system.is_none() || state.system == Some(SystemFolderLabel::Inbox));
    let needs_category = state.system == Some(SystemFolderLabel::Inbox);

    struct Prepared {
        envelope: mail_core::ParsedMessage,
        thread_key: String,
        uid: u32,
        size: Option<u64>,
        raw: Vec<u8>,
        raw_cacheable: bool,
        headers: std::collections::HashMap<String, Vec<String>>,
        processed_html: String,
        plain_text: String,
        draft_flag: bool,
        base_tags: Vec<Tag>,
    }

    let mut prepared: Vec<Prepared> = Vec::with_capacity(messages.len());
    let mut sender_emails: Vec<String> = Vec::new();
    for message in messages {
        if message.uid == 0 {
            continue;
        }
        let raw: Vec<u8> = match &message.body {
            Some(bytes) if !bytes.is_empty() => bytes.clone(),
            _ => message.header_block.clone(),
        };
        let parsed_raw = mime::parse(&raw, account_id);
        let mut envelope = parsed_raw.message.clone();
        let flags = &message.flags;
        let flagged = has_flag(flags, "\\Flagged");
        let draft_flag = has_flag(flags, "\\Draft");
        let is_draft = draft_flag || state.system == Some(SystemFolderLabel::Draft);
        envelope.id = format!("{}-{}-{}", state.mailbox_id, state.uidvalidity, message.uid);
        envelope.connection_id = Some(account_id.to_string());
        envelope.unread = SyncEngine::unread_for(state, flags);
        if is_draft {
            envelope.is_draft = Some(true);
        }
        envelope.thread_id = Some(parsed_raw.thread_key.clone());
        if let Some(iso) = message.internal_date.as_deref().and_then(internal_date_iso) {
            envelope.received_on = iso;
        }
        if needs_category {
            sender_emails.push(envelope.sender.email.clone());
        }
        let mut base_tags = vec![Tag::system(
            state.label_id.clone(),
            state.display_name.clone(),
        )];
        if flagged {
            base_tags.push(Tag::system("STARRED", "STARRED"));
        }
        // Other-client keywords materialize as K_ labels (audit R2
        // P1-8); EmaylImportant/$Important surface as IMPORTANT.
        for flag in flags {
            if flag.starts_with('\\') {
                continue;
            }
            if flag.eq_ignore_ascii_case("EmaylImportant")
                || flag.eq_ignore_ascii_case("$Important")
            {
                if !base_tags.iter().any(|t| t.id == "IMPORTANT") {
                    base_tags.push(Tag::system("IMPORTANT", "IMPORTANT"));
                }
            } else if mail_protocol::keywords::is_keyword_atom(flag)
                && !mail_protocol::keywords::is_reserved_keyword(flag)
            {
                base_tags.push(Tag {
                    id: mail_protocol::keywords::keyword_label_id(flag),
                    name: flag.clone(),
                    r#type: "user".to_string(),
                });
            }
        }
        let processed_html = render_message_body(&parsed_raw);
        let plain_text = if !parsed_raw.body_text.is_empty() {
            parsed_raw.body_text.clone()
        } else if !processed_html.is_empty() {
            mime::html_to_text(&processed_html)
        } else {
            String::new()
        };
        envelope.processed_html = processed_html.clone();
        envelope.body = if !parsed_raw.body_html.is_empty() {
            processed_html.clone()
        } else {
            plain_text.clone()
        };
        if !plain_text.is_empty() {
            envelope.decoded_body = Some(plain_text.clone());
        }
        let raw_cacheable = raw.len() <= MAX_CACHED_MESSAGE_BYTES
            && message.body.as_ref().is_some_and(|b| !b.is_empty());
        prepared.push(Prepared {
            envelope,
            thread_key: parsed_raw.thread_key.clone(),
            uid: message.uid,
            size: message.size,
            raw,
            raw_cacheable,
            headers: parsed_raw.headers,
            processed_html,
            plain_text,
            draft_flag,
            base_tags,
        });
    }

    let known_contacts: HashSet<String> = if sender_emails.is_empty() {
        HashSet::new()
    } else {
        storage
            .known_contacts_among(account_id, &sender_emails)?
            .into_iter()
            .collect()
    };

    let mut items: Vec<mail_storage::IngestMessage> = Vec::with_capacity(prepared.len());
    for mut prep in prepared {
        let category: Option<MailCategory> = if needs_category {
            let known_contact =
                known_contacts.contains(&prep.envelope.sender.email.trim().to_lowercase());
            Some(classify(&prep.headers, known_contact))
        } else {
            None
        };
        let mut tags = prep.base_tags;
        if let Some(cat) = category {
            tags.push(Tag {
                id: cat.label_id().to_string(),
                name: cat.label_id().to_string(),
                r#type: "category".to_string(),
            });
        }
        prep.envelope.tags = tags;
        let mut record = MessageRecord::from_parsed(
            account_id,
            &state.mailbox_id,
            prep.thread_key.clone(),
            u64::from(prep.uid),
            &prep.envelope,
        )?;
        record.size = prep.size.unwrap_or(prep.raw.len() as u64);
        record.category = category.map(|c| c.as_str().to_string());
        // Mail already read elsewhere (\Seen on arrival) never notifies.
        let queue_new_mail = live_folder
            && category.map(|c| c.as_str()) != Some("promotions")
            && !prep.draft_flag
            && prep.envelope.unread;
        items.push(mail_storage::IngestMessage {
            record,
            raw_mime: prep.raw_cacheable.then_some(prep.raw),
            processed_html: (!prep.processed_html.is_empty()).then_some(prep.processed_html),
            body_text: (!prep.plain_text.is_empty()).then_some(prep.plain_text),
            queue_new_mail,
        });
    }
    storage.ingest_batch(&items)?;
    Ok(())
}

/// The sync engine. Holds no connection and no per-run budget field
/// (upstream keeps budget on the engine because its driver is
/// single-flight; here run_pass takes a local budget so one engine can
/// serve concurrent passes for different accounts).
pub struct SyncEngine {
    storage: Arc<Storage>,
    options: SyncOptions,
    /// Per-account pass counters for the folder-list refresh cadence (the
    /// upstream INBOX-polls heuristic degenerates when INBOX is
    /// absent/skipped). Scoped per account so busy accounts do not delay
    /// folder refreshes for quiet ones.
    run_counters: std::sync::Mutex<std::collections::HashMap<String, u64>>,
    /// Accounts flagged for a full flag + expunge reconciliation on their
    /// next pass (set by the watcher after a reconnect).
    pending_reconcile: std::sync::Mutex<HashSet<String>>,
    /// Mailbox paths per account where the server reported an EXPUNGE
    /// (IDLE wake or unsolicited notice). Those folders reconcile on the
    /// next pass regardless of the periodic gate. Repeated requests for
    /// the same path coalesce, so a bulk delete costs one reconcile.
    pending_expunge: std::sync::Mutex<std::collections::HashMap<String, HashSet<String>>>,
    /// Accounts whose startup local backfills already ran in this process.
    backfilled: std::sync::Mutex<HashSet<String>>,
    /// Told after every backfill batch, so a first download shows up as it
    /// arrives instead of after a whole pass.
    events: Option<Arc<dyn crate::watcher::SyncEvents>>,
}

fn resolve_cid_images(html: &str, attachments: &[mail_core::Attachment]) -> String {
    let mut out = html.to_string();
    for att in attachments {
        if att.size > 2_000_000 {
            continue;
        }
        let cid = att
            .headers
            .iter()
            .find(|h| {
                h.name
                    .as_deref()
                    .map(|n| n.eq_ignore_ascii_case("Content-ID"))
                    .unwrap_or(false)
            })
            .and_then(|h| h.value.as_deref())
            .map(|v| v.trim().trim_start_matches('<').trim_end_matches('>'));
        let Some(cid) = cid.filter(|c| !c.is_empty()) else {
            continue;
        };
        let data_uri = format!("data:{};base64,{}", att.mime_type, att.body);
        out = out.replace(&format!("cid:{cid}"), &data_uri);
        out = out.replace(&format!("cid:<{cid}>"), &data_uri);
    }
    out
}

impl SyncEngine {
    /// Creates an engine with the upstream default options.
    pub fn new(storage: Arc<Storage>) -> SyncEngine {
        SyncEngine {
            storage,
            options: SyncOptions::default(),
            run_counters: std::sync::Mutex::new(std::collections::HashMap::new()),
            pending_reconcile: std::sync::Mutex::new(HashSet::new()),
            pending_expunge: std::sync::Mutex::new(std::collections::HashMap::new()),
            backfilled: std::sync::Mutex::new(HashSet::new()),
            events: None,
        }
    }

    /// Creates an engine with explicit options.
    pub fn with_options(storage: Arc<Storage>, options: SyncOptions) -> SyncEngine {
        SyncEngine {
            storage,
            options,
            run_counters: std::sync::Mutex::new(std::collections::HashMap::new()),
            pending_reconcile: std::sync::Mutex::new(HashSet::new()),
            pending_expunge: std::sync::Mutex::new(std::collections::HashMap::new()),
            backfilled: std::sync::Mutex::new(HashSet::new()),
            events: None,
        }
    }

    /// Reports each backfill batch to `events`.
    pub fn reporting_to(mut self, events: Arc<dyn crate::watcher::SyncEvents>) -> SyncEngine {
        self.events = Some(events);
        self
    }

    /// Marks an account for a full flag + expunge reconciliation on its next
    /// pass. Called by the watcher after every (re)connect so state from a
    /// previous connection is re-verified against the server.
    pub fn request_reconciliation(&self, account_id: &str) {
        let mut pending = self
            .pending_reconcile
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        pending.insert(account_id.to_string());
    }

    /// Flags one mailbox for an immediate expunge reconciliation on the
    /// account's next pass (server sent EXPUNGE/VANISHED). Skips the
    /// periodic gate for that folder only; other folders keep their cadence.
    pub fn request_expunge_reconcile(&self, account_id: &str, path: &str) {
        let mut pending = self
            .pending_expunge
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        pending
            .entry(account_id.to_string())
            .or_default()
            .insert(path.to_string());
    }

    fn take_pending_expunge(&self, account_id: &str) -> HashSet<String> {
        self.pending_expunge
            .lock()
            .map(|mut pending| pending.remove(account_id).unwrap_or_default())
            .unwrap_or_default()
    }

    fn take_pending_reconcile(&self, account_id: &str) -> bool {
        self.pending_reconcile
            .lock()
            .map(|mut pending| pending.remove(account_id))
            .unwrap_or(true)
    }

    fn next_run_index(&self, account_id: &str) -> u64 {
        let mut counters = self
            .run_counters
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let counter = counters.entry(account_id.to_string()).or_insert(0);
        let index = *counter;
        *counter = index.saturating_add(1);
        index
    }

    fn reconcile_due(&self, mailbox_id: &str, now: i64) -> bool {
        let key = format!("fullReconcileAt:{mailbox_id}");
        match self.storage.get_setting(&key) {
            Ok(Some(value)) => match value.as_i64() {
                Some(last) => now.saturating_sub(last) >= FULL_RECONCILE_INTERVAL_SECS,
                None => true,
            },
            _ => true,
        }
    }

    fn mark_reconciled(&self, mailbox_id: &str, now: i64) {
        let key = format!("fullReconcileAt:{mailbox_id}");
        if let Err(err) = self.storage.set_setting(&key, &serde_json::json!(now)) {
            tracing::warn!(error = %err, "recording reconciliation timestamp failed");
        }
    }

    /// The options this engine runs with.
    pub fn options(&self) -> SyncOptions {
        self.options
    }

    /// Drains the storage-backed new-mail queue for an account
    /// (upstream takeNewMail / takeNewMailThreads). Oldest first; the
    /// queue survives restarts until drained.
    pub fn take_new_mail_threads(&self, account_id: &str) -> SyncResult<Vec<String>> {
        Ok(self.storage.take_new_mail_threads(account_id)?)
    }

    /// Number of threads currently queued as new mail for an account.
    pub fn pending_new_mail(&self, account_id: &str) -> SyncResult<u64> {
        Ok(self.storage.new_mail_queue_len(account_id)?)
    }

    fn persist(&self, state: &FolderState) -> SyncResult<()> {
        self.storage.upsert_folder_sync_state(&state.to_record())?;
        self.storage.update_sync_state(
            &state.mailbox_id,
            state.uidvalidity,
            state.uid_next.saturating_sub(1),
            Some(&mail_storage::now_iso8601()),
        )?;
        Ok(())
    }

    fn folder_from_mailbox(
        &self,
        mailbox: &Mailbox,
        state: Option<&FolderSyncStateRecord>,
    ) -> FolderState {
        let system = state
            .and_then(|s| s.system_label.as_deref())
            .and_then(system_from_label)
            .or_else(|| mailbox.special_use.as_deref().and_then(system_from_label));
        let label_id = system
            .map(|s| s.as_str().to_string())
            .unwrap_or_else(|| folder_label_id(&mailbox.name));
        FolderState {
            mailbox_id: mailbox.id.clone(),
            path: mailbox.name.clone(),
            label_id,
            display_name: mailbox.name.clone(),
            delimiter: mailbox.delimiter.clone(),
            system,
            skip: state.is_some_and(|s| s.skip),
            uidvalidity: mailbox.uidvalidity,
            uid_next: state.map_or_else(
                || {
                    if mailbox.last_uid > 0 {
                        mailbox.last_uid + 1
                    } else {
                        0
                    }
                },
                |r| r.uid_next,
            ),
            highest_modseq: state.map_or(0, |r| r.highest_modseq),
            messages: state.map_or(0, |r| r.messages),
            backfill_cursor: state.map_or_else(|| mailbox.last_uid + 1, |r| r.backfill_cursor),
            backfill_done: state.is_some_and(|r| r.backfill_done),
            polls: state.map_or(0, |r| r.polls),
        }
    }

    fn load_folders(&self, account_id: &str) -> SyncResult<Vec<FolderState>> {
        let states = self.storage.list_folder_sync_states(account_id)?;
        let by_mailbox: std::collections::HashMap<&str, &FolderSyncStateRecord> =
            states.iter().map(|s| (s.mailbox_id.as_str(), s)).collect();
        let mailboxes = self.storage.list_mailboxes(account_id)?;
        Ok(mailboxes
            .iter()
            .map(|mb| self.folder_from_mailbox(mb, by_mailbox.get(mb.id.as_str()).copied()))
            .collect())
    }

    fn load_folder_by_id(&self, mailbox_id: &str) -> SyncResult<FolderState> {
        let mailbox = self
            .storage
            .get_mailbox(mailbox_id)?
            .ok_or_else(|| SyncError::InvalidInput(format!("mailbox {mailbox_id} not found")))?;
        let state = self.storage.get_folder_sync_state(mailbox_id)?;
        Ok(self.folder_from_mailbox(&mailbox, state.as_ref()))
    }

    /// Upstream resetFolder (without forget): delete the folder local
    /// messages and zero its sync state, keeping the mailbox row and
    /// its mapped system label (recovered from special_use).
    fn reset_folder_storage(&self, state: &FolderState) -> SyncResult<FolderState> {
        self.storage.delete_messages_in_mailbox(&state.mailbox_id)?;
        self.storage.reset_folder_state(&state.mailbox_id)?;
        self.load_folder_by_id(&state.mailbox_id)
    }

    /// LIST + mapFolders + upsert mailboxes; forget vanished folders.
    async fn refresh_folders<T: Transport + ?Sized>(
        &self,
        account_id: &str,
        transport: &mut T,
    ) -> SyncResult<Vec<MappedFolder>> {
        let entries = transport.list_folders().await?;
        let mapped = map_folders(&entries);
        let existing = self.storage.list_mailboxes(account_id)?;
        let by_name: std::collections::HashMap<String, Mailbox> = existing
            .iter()
            .map(|mb| (mb.name.clone(), mb.clone()))
            .collect();
        let mut seen: HashSet<String> = HashSet::new();
        for folder in &mapped {
            seen.insert(folder.path.clone());
            let prior = by_name.get(&folder.path);
            let mailbox = Mailbox {
                id: prior
                    .map(|mb| mb.id.clone())
                    .unwrap_or_else(|| mailbox_id_for(account_id, &folder.label_id)),
                account_id: account_id.to_string(),
                name: folder.path.clone(),
                delimiter: folder.delimiter.clone(),
                special_use: folder.system.map(|s| s.as_str().to_string()),
                uidvalidity: prior.map_or(0, |mb| mb.uidvalidity),
                last_uid: prior.map_or(0, |mb| mb.last_uid),
                last_sync_at: prior.and_then(|mb| mb.last_sync_at.clone()),
            };
            let stored_id = self.storage.upsert_mailbox(&mailbox)?;
            // Folder is present again: clear any pending missing-folder
            // confirmation so only consecutive misses can forget it.
            let missing_key = format!("folderMissing:{account_id}:{stored_id}");
            let _ = self.storage.delete_setting(&missing_key);
            let mut record =
                self.storage
                    .get_folder_sync_state(&stored_id)?
                    .unwrap_or(FolderSyncStateRecord {
                        mailbox_id: stored_id.clone(),
                        ..FolderSyncStateRecord::default()
                    });
            record.system_label = folder.system.map(|s| s.as_str().to_string());
            record.skip = folder.skip;
            self.storage.upsert_folder_sync_state(&record)?;
        }
        for (name, mailbox) in &by_name {
            if !seen.contains(name) {
                let missing_key = format!("folderMissing:{account_id}:{}", mailbox.id);
                let misses = self
                    .storage
                    .get_setting(&missing_key)
                    .ok()
                    .flatten()
                    .and_then(|value| value.as_u64())
                    .unwrap_or(0);
                if misses >= 1 {
                    // Missing on two consecutive LIST refreshes: a
                    // partial/transient LIST response cannot delete local
                    // mail. forget=true: deleting the mailbox cascades to
                    // its messages, blobs, and folder_sync_state row.
                    self.storage.delete_mailbox(&mailbox.id)?;
                    let _ = self.storage.delete_setting(&missing_key);
                } else {
                    tracing::warn!(
                        account_id,
                        folder = %mailbox.name,
                        "folder missing from LIST; keeping local data until next refresh"
                    );
                    self.storage
                        .set_setting(&missing_key, &serde_json::json!(misses + 1))?;
                }
            }
        }
        Ok(mapped)
    }

    /// One bounded sync pass over every folder of an account.
    /// Connection-level transport errors abort the pass; per-folder
    /// errors are logged and isolated (upstream run()).
    pub async fn run_pass<T: Transport + ?Sized>(
        &self,
        account_id: &str,
        transport: &mut T,
        refresh_folders: bool,
    ) -> SyncResult<SyncRunResult> {
        let mut budget = self.options.budget;
        let mut result = SyncRunResult {
            complete: true,
            fetched: 0,
            folders_changed: Vec::new(),
        };
        // Self-heal: mirror rows of drafts we discarded that slipped in after the
        // local cleanup (or before tombstones existed). Server drafts created by
        // other clients carry no tombstone and are never touched.
        match self.storage.purge_discarded_draft_mirrors(account_id) {
            Ok(0) => {}
            Ok(removed) => tracing::info!(removed, "dropped mirror rows of discarded drafts"),
            Err(err) => tracing::warn!(error = %err, "discarded draft purge failed"),
        }
        let known = self.load_folders(account_id)?;
        let runs = self.next_run_index(account_id);
        let every = self.options.folder_refresh_every.max(1);
        if refresh_folders
            || transport.snapshot_transport()
            || known.is_empty()
            || runs.is_multiple_of(every)
        {
            self.refresh_folders(account_id, transport).await?;
        }
        let force_reconcile = self.take_pending_reconcile(account_id);
        let expunged_paths = self.take_pending_expunge(account_id);
        let stored = self.load_folders(account_id)?;
        let mapped: Vec<MappedFolder> = stored.iter().map(FolderState::to_mapped).collect();
        let ordered = folder_sync_order(&mapped);
        for wanted in &ordered {
            let Some(state) = stored.iter().find(|f| f.path == wanted.path).cloned() else {
                continue;
            };
            let before = budget;
            match self
                .sync_folder(
                    account_id,
                    transport,
                    state.clone(),
                    &mut budget,
                    force_reconcile || expunged_paths.contains(&state.path),
                )
                .await
            {
                Ok(true) => result.folders_changed.push(state.path.clone()),
                Ok(false) => {}
                Err(err) => {
                    if transport.is_closed() || transport.snapshot_transport() {
                        return Err(err);
                    }
                    tracing::warn!(folder = %state.path, error = %err, "folder sync failed");
                }
            }
            result.fetched += u32::try_from(before - budget).unwrap_or(u32::MAX);
            if budget == 0 {
                result.complete = false;
                break;
            }
        }
        if budget > 0 {
            match self
                .categorize_backfill(account_id, transport, &mut budget)
                .await
            {
                Ok(true) => result.complete = false,
                Ok(false) => {}
                Err(err) => {
                    if transport.is_closed() || transport.snapshot_transport() {
                        return Err(err);
                    }
                    tracing::warn!(error = %err, "categorize backfill failed");
                }
            }
        }
        if result.complete {
            let folders = self.load_folders(account_id)?;
            result.complete = folders
                .iter()
                .all(|f| f.skip || (f.backfill_done && f.uidvalidity > 0));
        }
        self.backfill_summaries(account_id);
        if result.fetched > 0 {
            // Refresh planner statistics after bulk ingest so thread
            // assembly keeps its index-seek plan.
            if let Err(err) = self.storage.analyze_messages() {
                tracing::warn!(error = %err, "ANALYZE after ingest failed");
            }
        }
        Ok(result)
    }

    /// Runs the bounded local backfills (summary snapshots + plain-text
    /// repair) without any network access. Called at startup by the
    /// SyncManager so stored-data repairs do not depend on connectivity
    /// or keychain availability.
    ///
    /// Once per account per process: a vault unlock that completes in the
    /// background and a retried unlock both start accounts, and the second
    /// call must not repeat (or race) the first one's work.
    pub fn run_local_backfills(&self, account_id: &str) {
        let first = self
            .backfilled
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .insert(account_id.to_string());
        if first {
            self.backfill_summaries(account_id);
        }
    }

    /// Whether startup backfills already ran for this account (tests).
    #[cfg(test)]
    fn backfilled(&self, account_id: &str) -> bool {
        self.backfilled
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .contains(account_id)
    }

    /// Bounded self-healing pass: threads indexed before retained summaries
    /// (or by older builds) get their snapshots written, oldest first, at
    /// most 50 per pass. Failures are logged, never fatal — readers fall
    /// back to live assembly when a snapshot is missing.
    fn backfill_summaries(&self, account_id: &str) {
        let missing = match self.storage.threads_missing_summary(account_id, 50) {
            Ok(ids) => ids,
            Err(err) => {
                tracing::warn!(error = %err, "summary backfill query failed");
                return;
            }
        };
        for thread_id in &missing {
            let thread = match self.storage.get_thread(account_id, thread_id) {
                Ok(t) => t,
                Err(err) => {
                    tracing::warn!(thread = %thread_id, error = %err, "summary backfill assembly failed");
                    continue;
                }
            };
            if let Some(summary) = mail_core::ThreadListSummary::from_thread(&thread) {
                if let Ok(json) = serde_json::to_string(&summary) {
                    if let Err(err) = self
                        .storage
                        .upsert_thread_summary_json(account_id, thread_id, &json)
                    {
                        tracing::warn!(thread = %thread_id, error = %err, "summary backfill write failed");
                    }
                }
            }
        }
        // Repair plain-text bodies stored before block-aware HTML-to-text
        // (multi-paragraph HTML flattened into one smashed line). Exact
        // recompute-and-compare over a settings cursor: bounded 50/pass,
        // advances monotonically, and marks itself done at end of scan.
        // (Rendering no longer depends on this — the IPC boundary serves
        // processed HTML as decodedBody — but body_text feeds FTS/search.)
        let cursor_key = format!("plainTextRepairCursor:{account_id}");
        let done_key = format!("plainTextRepairDone:{account_id}");
        let already_done = self
            .storage
            .get_setting(&done_key)
            .ok()
            .flatten()
            .is_some_and(|v| v.as_bool().unwrap_or(false));
        if !already_done {
            let cursor = self
                .storage
                .get_setting(&cursor_key)
                .ok()
                .flatten()
                .and_then(|v| v.as_str().map(str::to_string))
                .unwrap_or_default();
            match self
                .storage
                .messages_after_for_plain_text_repair(account_id, &cursor, 50)
            {
                Ok(rows) => {
                    let mut repair_failed = false;
                    let mut last_processed_id: Option<String> = None;
                    for (message_id, processed_html, current_text) in &rows {
                        let text = mime::html_to_text(processed_html);
                        // Only repair legacy smashed rows: stored text that
                        // equals the recomputed text with its block-break
                        // newlines removed. Multipart messages whose real
                        // text/plain part differs from the HTML-derived text
                        // must never be overwritten by the derived text.
                        let is_smashed_legacy = current_text
                            .as_ref()
                            .is_some_and(|c| c.replace('\n', "") == text.replace('\n', ""));
                        if is_smashed_legacy && current_text.as_deref() != Some(text.as_str()) {
                            if let Err(err) =
                                self.storage.repair_message_plain_text(message_id, &text)
                            {
                                tracing::warn!(message = %message_id, error = %err, "plain-text repair failed");
                                // Stop the batch: cursor must not advance
                                // past a failed row (retried next pass).
                                repair_failed = true;
                                break;
                            }
                        }
                        last_processed_id = Some(message_id.clone());
                    }
                    match last_processed_id
                        .as_ref()
                        .or_else(|| rows.last().map(|r| &r.0))
                    {
                        Some(last_id) if !repair_failed || last_processed_id.is_some() => {
                            let _ = self
                                .storage
                                .set_setting(&cursor_key, &serde_json::json!(last_id));
                            if rows.len() < 50 && !repair_failed {
                                let _ = self
                                    .storage
                                    .set_setting(&done_key, &serde_json::json!(true));
                            }
                        }
                        _ => {}
                    }
                    if rows.is_empty() {
                        let _ = self
                            .storage
                            .set_setting(&done_key, &serde_json::json!(true));
                    }
                }
                Err(err) => {
                    tracing::warn!(error = %err, "plain-text repair query failed");
                }
            }
        }
    }

    /// Re-fetches headers for inbox mail indexed before categorization
    /// existed, newest first, within the run budget. Returns true
    /// while more remains (upstream categorizeBackfill).
    async fn categorize_backfill<T: Transport + ?Sized>(
        &self,
        account_id: &str,
        transport: &mut T,
        budget: &mut u64,
    ) -> SyncResult<bool> {
        let folders = self.load_folders(account_id)?;
        let Some(inbox) = folders
            .iter()
            .find(|f| f.system == Some(SystemFolderLabel::Inbox) && !f.skip)
            .cloned()
        else {
            return Ok(false);
        };
        if inbox.uidvalidity == 0 {
            return Ok(false);
        }
        let wanted = self
            .storage
            .uncategorized_uids(&inbox.mailbox_id, (CATEGORIZE_BACKFILL_BATCH + 1) as u64)?;
        if wanted.is_empty() {
            return Ok(false);
        }
        let grant_wanted = wanted.len().min(CATEGORIZE_BACKFILL_BATCH);
        let granted = take_budget(budget, grant_wanted);
        let take: Vec<u32> = wanted[..granted].iter().map(|u| *u as u32).collect();
        if take.is_empty() {
            return Ok(true);
        }
        transport.select(&inbox.path, true, None).await?;
        self.fetch_uids(account_id, transport, &inbox, &take, false)
            .await?;
        let more = wanted.len() > take.len()
            || !self
                .storage
                .uncategorized_uids(&inbox.mailbox_id, 1)?
                .is_empty();
        Ok(more)
    }

    async fn fetch_uids<T: Transport + ?Sized>(
        &self,
        account_id: &str,
        transport: &mut T,
        state: &FolderState,
        uids: &[u32],
        live: bool,
    ) -> SyncResult<()> {
        let batch = self.options.batch_size.max(1);
        let condstore = transport.has_capability("CONDSTORE");
        for chunk in uids.chunks(batch) {
            // Two-phase fetch: headers (+RFC822.SIZE) first, then full bodies
            // only within the cache cap; oversized mail is ingested header-only
            // (SECURITY_MODEL T6 resource bounds).
            let header_request = FetchRequest {
                header_fields: FetchRequest::default().header_fields,
                include_modseq: condstore,
                full: false,
            };
            let headers = transport.uid_fetch(chunk, &header_request).await?;
            let (small, oversized): (Vec<FetchedMessage>, Vec<FetchedMessage>) = headers
                .into_iter()
                .partition(|m| m.size.is_none_or(|s| s <= MAX_CACHED_MESSAGE_BYTES as u64));
            let small_uids: Vec<u32> = small.iter().map(|m| m.uid).filter(|u| *u != 0).collect();
            if !small_uids.is_empty() {
                let full_request = FetchRequest {
                    header_fields: FetchRequest::default().header_fields,
                    include_modseq: condstore,
                    full: true,
                };
                let messages = transport.uid_fetch(&small_uids, &full_request).await?;
                self.ingest(account_id, state, &messages, live).await?;
            }
            if !oversized.is_empty() {
                tracing::warn!(
                    count = oversized.len(),
                    "oversized messages ingested header-only (size cap {})",
                    MAX_CACHED_MESSAGE_BYTES
                );
                self.ingest(account_id, state, &oversized, live).await?;
            }
        }
        Ok(())
    }

    fn unread_for(state: &FolderState, flags: &[String]) -> bool {
        !has_flag(flags, "\\Seen")
            && !has_flag(flags, "\\Draft")
            && state.system != Some(SystemFolderLabel::Sent)
            && state.system != Some(SystemFolderLabel::Draft)
    }

    fn apply_flag_update(&self, state: &FolderState, fetched: &FetchedMessage) -> SyncResult<()> {
        if fetched.uid == 0 {
            return Ok(());
        }
        self.storage.update_flags_at(
            &state.mailbox_id,
            u64::from(fetched.uid),
            Self::unread_for(state, &fetched.flags),
            has_flag(&fetched.flags, "\\Flagged"),
            fetched.flags.iter().any(|f| {
                f.eq_ignore_ascii_case("EmaylImportant") || f.eq_ignore_ascii_case("$Important")
            }),
        )?;
        // Keyword reconciliation (audit R3 P1-7): other-client keyword
        // changes arrive only here — rewrite envelope K_ tags to match.
        let keyword_tags: Vec<(String, String)> = fetched
            .flags
            .iter()
            .filter(|f| {
                !f.starts_with('\\')
                    && !f.eq_ignore_ascii_case("EmaylImportant")
                    && !f.eq_ignore_ascii_case("$Important")
                    && mail_protocol::keywords::is_keyword_atom(f)
                    && !mail_protocol::keywords::is_reserved_keyword(f)
            })
            .map(|f| (mail_protocol::keywords::keyword_label_id(f), f.clone()))
            .collect();
        self.storage.sync_keyword_tags_at(
            &state.mailbox_id,
            u64::from(fetched.uid),
            &keyword_tags,
        )?;
        // Stored summaries would otherwise keep serving stale star/
        // important/unread state until the thread is re-ingested.
        self.storage
            .invalidate_summaries_for_mailbox(&state.mailbox_id)?;
        Ok(())
    }

    /// Ingests fetched messages for one folder (upstream ingest). With
    /// live=true, never-seen messages in INBOX or a user folder
    /// (upstream liveFolder) are queued as new mail unless they are
    /// drafts or promotions.
    async fn ingest(
        &self,
        account_id: &str,
        state: &FolderState,
        messages: &[FetchedMessage],
        live: bool,
    ) -> SyncResult<()> {
        let storage = self.storage.clone();
        let account_id = account_id.to_string();
        let state = state.clone();
        let messages = messages.to_vec();
        tokio::task::spawn_blocking(move || {
            ingest_batch_blocking(&storage, &account_id, &state, &messages, live)
        })
        .await
        .map_err(|err| SyncError::Transport(format!("ingest task failed: {err}")))?
    }

    /// Full flag + expunge reconciliation: UID SEARCH ALL vs local UIDs,
    /// delete local rows the server no longer has, then re-fetch flags for
    /// every remaining local UID in bounded chunks.
    /// Full flag + expunge reconciliation: UID SEARCH ALL vs local UIDs,
    /// delete local rows the server no longer has, then re-fetch flags for
    /// every remaining local UID in bounded chunks.
    async fn reconcile_folder<T: Transport + ?Sized>(
        &self,
        transport: &mut T,
        state: &FolderState,
        known: &[u64],
        server_exists: u32,
    ) -> SyncResult<bool> {
        let server_uids = transport.uid_search("ALL").await?;
        // A SEARCH that returns fewer UIDs than the server says exist is
        // partial (truncated reply, odd server): never delete on it. The
        // next pass retries.
        if u64::try_from(server_uids.len()).unwrap_or(u64::MAX) < u64::from(server_exists) {
            tracing::warn!(
                folder = %state.path,
                returned = server_uids.len(),
                exists = server_exists,
                "UID SEARCH ALL returned fewer UIDs than EXISTS; skipping expunge reconciliation"
            );
            return Ok(false);
        }
        let present: HashSet<u32> = server_uids.into_iter().collect();
        let gone: Vec<u64> = known
            .iter()
            .copied()
            .filter(|uid| u32::try_from(*uid).map_or(true, |value| !present.contains(&value)))
            .collect();
        if !gone.is_empty() {
            self.storage.delete_messages_at(&state.mailbox_id, &gone)?;
        }
        let gone_set: HashSet<u64> = gone.into_iter().collect();
        let remaining: Vec<u32> = known
            .iter()
            .copied()
            .filter(|uid| !gone_set.contains(uid))
            .filter_map(|uid| u32::try_from(uid).ok())
            .collect();
        for chunk in remaining.chunks(RECONCILE_FLAG_BATCH) {
            let fetched = transport.uid_fetch_flags(chunk).await?;
            for message in &fetched {
                self.apply_flag_update(state, message)?;
            }
        }
        Ok(true)
    }

    /// The upstream syncFolder ladder. Returns true when the folder
    /// changed (upstream semantics: every non-skipped path returns true
    /// except the unchanged-skip, which returns false).
    async fn sync_folder<T: Transport + ?Sized>(
        &self,
        account_id: &str,
        transport: &mut T,
        initial: FolderState,
        budget: &mut u64,
        force_reconcile: bool,
    ) -> SyncResult<bool> {
        let mut state = initial;
        let mut force_reconcile = force_reconcile;
        let mut force_tail = false;
        let mut skip_end_backfill = false;
        loop {
            let condstore = transport.has_capability("CONDSTORE");
            let is_new = state.uidvalidity == 0;
            // HIGHESTMODSEQ from STATUS (SELECT/EXAMINE often omits it);
            // persisted so the CONDSTORE changed-since ladder stays live.
            let mut status_highest: Option<u64> = None;
            let mut status_uidnext: Option<u32> = None;
            let mut status_messages: Option<u32> = None;
            let now = Utc::now().timestamp();
            let reconcile_due = self.reconcile_due(&state.mailbox_id, now);
            if !is_new {
                let mut items: Vec<&str> = vec!["UIDNEXT", "UIDVALIDITY", "MESSAGES"];
                if condstore {
                    items.push("HIGHESTMODSEQ");
                }
                let status = transport.status(&state.path, &items).await?;
                status_highest = status.highest_modseq;
                status_uidnext = Some(status.uidnext);
                status_messages = Some(status.messages);
                if status.uidvalidity != 0 && status.uidvalidity != state.uidvalidity {
                    state = self.reset_folder_storage(&state)?;
                    continue;
                }
                let rescan_due = !condstore
                    && (state.system == Some(SystemFolderLabel::Inbox)
                        || state.polls.is_multiple_of(5))
                    && state.messages > 0;
                let unchanged = u64::from(status.uidnext) == state.uid_next
                    && u64::from(status.messages) == state.messages
                    && (!condstore
                        || status.highest_modseq.is_none()
                        || status.highest_modseq == Some(state.highest_modseq));
                if unchanged
                    && state.backfill_done
                    && !rescan_due
                    && !reconcile_due
                    && !force_tail
                    && !force_reconcile
                {
                    state.polls += 1;
                    self.persist(&state)?;
                    return Ok(false);
                }
            }
            let qresync_params =
                if transport.has_capability("QRESYNC") && !is_new && state.highest_modseq > 0 {
                    Some(QresyncParams {
                        uidvalidity: u32::try_from(state.uidvalidity).unwrap_or(0),
                        modseq: state.highest_modseq,
                    })
                } else {
                    None
                };
            let info = transport.select(&state.path, true, qresync_params).await?;
            if is_new || info.uidvalidity != state.uidvalidity {
                if !is_new {
                    // SELECT disagrees with stored state: rebuild like
                    // upstream does after resetFolder, using info.
                    self.storage.delete_messages_in_mailbox(&state.mailbox_id)?;
                    self.storage.reset_folder_state(&state.mailbox_id)?;
                }
                state.uidvalidity = info.uidvalidity;
                state.uid_next = u64::from(info.uidnext);
                state.backfill_cursor = u64::from(info.uidnext);
                state.backfill_done = info.exists == 0;
                state.highest_modseq = info.highest_modseq.unwrap_or(state.highest_modseq);
                state.messages = u64::from(info.exists);
                self.persist(&state)?;
                if state.backfill_done {
                    self.mark_reconciled(&state.mailbox_id, Utc::now().timestamp());
                    return Ok(true);
                }
                self.backfill(account_id, transport, &mut state, budget)
                    .await?;
                self.mark_reconciled(&state.mailbox_id, Utc::now().timestamp());
                // E-08: after a reset/backfill, run the normal fresh-tail
                // pass in the same cycle instead of returning with only
                // backfill done (recent mail waits for another trigger).
                force_tail = true;
                force_reconcile = false;
                skip_end_backfill = true;
                continue;
            }
            // Established folder. async-imap never applies QRESYNC
            // params (qresync_applied is always false), so the fallback
            // ladders below always run with the real transport.
            let qresync_applied = info.qresync_applied;
            let mut fully_caught_up = true;
            if !info.vanished.is_empty() {
                let gone: Vec<u64> = info.vanished.iter().map(|u| u64::from(*u)).collect();
                self.storage.delete_messages_at(&state.mailbox_id, &gone)?;
            }
            for changed in &info.changed {
                self.apply_flag_update(&state, changed)?;
            }
            let mut uid_next = state.uid_next;
            if force_tail
                || u64::from(info.uidnext) > state.uid_next
                || u64::from(info.exists) != state.messages
            {
                let floor = state.uid_next.max(1);
                let mut fresh = transport
                    .uid_search(&format!("UID {floor}:*"))
                    .await?
                    .into_iter()
                    .filter(|uid| u64::from(*uid) >= state.uid_next)
                    .collect::<Vec<u32>>();
                let offered = fresh.len();
                let granted = take_budget(budget, offered);
                fresh.sort_unstable();
                let take: Vec<u32> = fresh.into_iter().take(granted).collect();
                self.fetch_uids(account_id, transport, &state, &take, true)
                    .await?;
                if take.len() < offered {
                    fully_caught_up = false;
                    let last = take.last().copied().unwrap_or_else(|| {
                        u32::try_from(state.uid_next.saturating_sub(1)).unwrap_or(0)
                    });
                    uid_next = u64::from(last).saturating_add(1);
                } else {
                    let last = take.last().copied().unwrap_or(0);
                    uid_next = u64::from(info.uidnext).max(u64::from(last).saturating_add(1));
                }
            }
            // State is uncertain on reconnect, when STATUS/SELECT counts
            // disagree with what we last stored, or when UIDNEXT moved in a
            // way plain fresh-tail ingest cannot explain. In those cases
            // reconcile the full flag + expunge state instead of relying on
            // a 300-UID window / every-5th-poll sample (E-01).
            let count_mismatch = status_messages
                .is_some_and(|messages| u64::from(messages) != state.messages)
                || u64::from(info.exists) != state.messages;
            let uidnext_jump = status_uidnext
                .is_some_and(|next| next != 0 && u64::from(next) != state.uid_next)
                || u64::from(info.uidnext) > state.uid_next;
            let reconcile = reconcile_due || force_reconcile || count_mismatch || uidnext_jump;
            let known = self.storage.known_uids(&state.mailbox_id)?;
            let min_known = known.first().copied();
            if reconcile {
                if self
                    .reconcile_folder(transport, &state, &known, info.exists)
                    .await?
                {
                    self.mark_reconciled(&state.mailbox_id, now);
                }
            } else if !qresync_applied {
                if let Some(min_uid) = min_known {
                    if condstore && state.highest_modseq > 0 && info.highest_modseq.is_some() {
                        let changed = transport
                            .uid_fetch_changed_since(min_uid as u32, state.highest_modseq)
                            .await?;
                        for message in &changed {
                            self.apply_flag_update(&state, message)?;
                        }
                    } else {
                        let recent = self.storage.recent_uids(
                            &state.mailbox_id,
                            self.options.flag_rescan_window as u64,
                        )?;
                        if !recent.is_empty() {
                            let recent_u32: Vec<u32> = recent.iter().map(|u| *u as u32).collect();
                            let current = transport.uid_fetch_flags(&recent_u32).await?;
                            for message in &current {
                                self.apply_flag_update(&state, message)?;
                            }
                        }
                    }
                }
            }
            state.uid_next = uid_next;
            state.messages = u64::from(info.exists);
            state.highest_modseq = if fully_caught_up {
                info.highest_modseq
                    .or(status_highest)
                    .unwrap_or(state.highest_modseq)
            } else {
                state.highest_modseq
            };
            state.polls += 1;
            state.uidvalidity = info.uidvalidity;
            self.persist(&state)?;
            if !state.backfill_done && !skip_end_backfill {
                self.backfill(account_id, transport, &mut state, budget)
                    .await?;
            }
            return Ok(true);
        }
    }

    async fn backfill<T: Transport + ?Sized>(
        &self,
        account_id: &str,
        transport: &mut T,
        state: &mut FolderState,
        budget: &mut u64,
    ) -> SyncResult<()> {
        let limit = if state.system.is_some() {
            self.options.backfill_limit_system
        } else {
            self.options.backfill_limit_user
        };
        let have = self.storage.known_uids(&state.mailbox_id)?.len() as u64;
        if have >= limit || state.backfill_cursor <= 1 {
            state.backfill_done = true;
            self.persist(state)?;
            return Ok(());
        }
        let since_epoch = Utc::now().timestamp() - (self.options.backfill_days as i64) * 86_400;
        let criteria = format!(
            "UID 1:{} SINCE {}",
            state.backfill_cursor - 1,
            format_search_date(since_epoch)
        );
        let mut candidates = transport
            .uid_search(&criteria)
            .await?
            .into_iter()
            .filter(|uid| u64::from(*uid) < state.backfill_cursor)
            .collect::<Vec<u32>>();
        candidates.sort_by(|a, b| b.cmp(a));
        let wanted = (candidates.len() as u64).min(limit - have);
        let granted = take_budget(budget, wanted as usize);
        let take: Vec<u32> = candidates.iter().take(granted).copied().collect();
        // Newest first, a small batch before the big ones: the first mail is on
        // screen in seconds. The cursor is saved with every batch, so an
        // interrupted download carries on where it stopped.
        let (first, rest) = take.split_at(take.len().min(FIRST_BACKFILL_BATCH));
        for chunk in std::iter::once(first).chain(rest.chunks(self.options.batch_size.max(1))) {
            let Some(oldest) = chunk.last() else { continue };
            self.fetch_uids(account_id, transport, state, chunk, false)
                .await?;
            state.backfill_cursor = u64::from(*oldest);
            self.persist(state)?;
            if let Some(events) = &self.events {
                events.on_progress(
                    account_id,
                    &SyncRunResult {
                        complete: false,
                        fetched: u32::try_from(chunk.len()).unwrap_or(u32::MAX),
                        folders_changed: vec![state.path.clone()],
                    },
                );
            }
        }
        let done = take.len() >= candidates.len() || have + (take.len() as u64) >= limit;
        state.backfill_done = done;
        self.persist(state)?;
        Ok(())
    }
}

/// One message in the mock server.
#[derive(Debug, Clone)]
pub struct MockMessage {
    /// Message UID.
    pub uid: u32,
    /// Current flags (backslash form).
    pub flags: Vec<String>,
    /// Raw RFC 5322 bytes.
    pub raw: String,
    /// INTERNALDATE as RFC 3339.
    pub internal_date: String,
    /// INTERNALDATE as epoch seconds (SINCE filtering).
    pub internal_epoch: i64,
    /// RFC822.SIZE.
    pub size: u64,
    /// CONDSTORE modseq.
    pub modseq: u64,
}

/// One folder in the mock server.
#[derive(Debug, Clone)]
pub struct MockFolder {
    /// Mailbox path.
    pub path: String,
    /// Hierarchy delimiter.
    pub delimiter: Option<String>,
    /// LIST attributes (eg "\\Sent").
    pub flags: Vec<String>,
    /// UIDVALIDITY.
    pub uidvalidity: u64,
    /// UIDNEXT.
    pub uidnext: u32,
    /// Messages currently present.
    pub messages: Vec<MockMessage>,
    /// Highest modseq assigned in this folder.
    pub highest_modseq: u64,
}

/// Scriptable in-memory Transport for tests. Folder state can be
/// mutated between passes (deliveries, flag changes, expunges,
/// UIDVALIDITY changes, folder removal, injected per-folder
/// failures) to drive the engine ladder. Call counters let tests
/// prove paths were (or were not) taken. Not for production use.
#[derive(Debug, Clone)]
pub struct MockTransport {
    folders: BTreeMap<String, MockFolder>,
    selected: Option<String>,
    capabilities: Vec<String>,
    closed: bool,
    fail_folders: HashSet<String>,
    idle_outcomes: VecDeque<IdleOutcome>,
    idle_delay_ms: u64,
    next_modseq: u64,
    /// UIDs hidden from UID SEARCH ALL replies (simulates a partial reply).
    search_all_hides: Vec<u32>,
    /// Makes every UID SEARCH fail.
    search_fails: bool,
    /// uid_fetch calls since the last reset_counters().
    pub fetch_calls: u32,
    /// uid_fetch_flags calls since the last reset_counters().
    pub flags_fetch_calls: u32,
    /// uid_fetch_changed_since calls since the last reset_counters().
    pub changed_since_calls: u32,
    /// select calls since the last reset_counters().
    pub select_calls: u32,
    /// uid_search calls since the last reset_counters().
    pub search_calls: u32,
}

impl Default for MockTransport {
    fn default() -> Self {
        MockTransport {
            folders: BTreeMap::new(),
            selected: None,
            capabilities: Vec::new(),
            closed: false,
            fail_folders: HashSet::new(),
            idle_outcomes: VecDeque::new(),
            idle_delay_ms: 2,
            next_modseq: 1,
            search_all_hides: Vec::new(),
            search_fails: false,
            fetch_calls: 0,
            flags_fetch_calls: 0,
            changed_since_calls: 0,
            select_calls: 0,
            search_calls: 0,
        }
    }
}

fn mock_epoch_iso(epoch: i64) -> String {
    DateTime::from_timestamp(epoch, 0)
        .map(|dt| dt.format("%Y-%m-%dT%H:%M:%SZ").to_string())
        .unwrap_or_else(|| "1970-01-01T00:00:00Z".to_string())
}

/// Parses an IMAP search date ("5-Jan-2026" or "05-Jan-2026") to the
/// epoch seconds of that UTC midnight.
fn parse_search_date(token: &str) -> Option<i64> {
    let mut parts = token.splitn(3, '-');
    let day: u32 = parts.next()?.trim().parse().ok()?;
    let month_name = parts.next()?;
    let year: i32 = parts.next()?.trim().parse().ok()?;
    let month = match month_name.to_ascii_lowercase().as_str() {
        "jan" => 1,
        "feb" => 2,
        "mar" => 3,
        "apr" => 4,
        "may" => 5,
        "jun" => 6,
        "jul" => 7,
        "aug" => 8,
        "sep" => 9,
        "oct" => 10,
        "nov" => 11,
        "dec" => 12,
        _ => return None,
    };
    let date = chrono::NaiveDate::from_ymd_opt(year, month, day)?;
    let midnight = date.and_hms_opt(0, 0, 0)?;
    Some(Utc.from_utc_datetime(&midnight).timestamp())
}

impl MockTransport {
    /// Creates an empty mock server (add folders with add_folder).
    pub fn new() -> MockTransport {
        MockTransport::default()
    }

    /// Adds (or replaces) a folder with LIST attribute flags.
    pub fn add_folder(&mut self, path: &str, flags: &[&str]) -> &mut MockFolder {
        let folder = MockFolder {
            path: path.to_string(),
            delimiter: Some("/".to_string()),
            flags: flags.iter().map(|f| f.to_string()).collect(),
            uidvalidity: 1,
            uidnext: 1,
            messages: Vec::new(),
            highest_modseq: 0,
        };
        self.folders.insert(path.to_string(), folder);
        self.folders.get_mut(path).expect("just inserted")
    }

    /// Appends a message at the folder uidnext, dated now. Returns the UID.
    pub fn deliver(&mut self, path: &str, raw: &str, flags: &[&str]) -> u32 {
        self.deliver_at(path, raw, flags, Utc::now().timestamp())
    }

    /// Appends a message with an explicit INTERNALDATE epoch. Returns the UID.
    pub fn deliver_at(&mut self, path: &str, raw: &str, flags: &[&str], epoch: i64) -> u32 {
        let modseq = self.next_modseq;
        self.next_modseq += 1;
        let folder = self.folders.get_mut(path).expect("mock folder exists");
        if modseq > folder.highest_modseq {
            folder.highest_modseq = modseq;
        }
        let uid = folder.uidnext;
        folder.uidnext += 1;
        folder.messages.push(MockMessage {
            uid,
            flags: flags.iter().map(|f| f.to_string()).collect(),
            raw: raw.to_string(),
            internal_date: mock_epoch_iso(epoch),
            internal_epoch: epoch,
            size: raw.len() as u64,
            modseq,
        });
        uid
    }

    /// Replaces a message flag set (bumps its modseq, like a STORE).
    pub fn set_flags(&mut self, path: &str, uid: u32, flags: &[&str]) {
        let modseq = self.next_modseq;
        self.next_modseq += 1;
        let folder = self.folders.get_mut(path).expect("mock folder exists");
        if modseq > folder.highest_modseq {
            folder.highest_modseq = modseq;
        }
        if let Some(message) = folder.messages.iter_mut().find(|m| m.uid == uid) {
            message.flags = flags.iter().map(|f| f.to_string()).collect();
            message.modseq = modseq;
        }
    }

    /// Removes a message (expunge). UIDNEXT is unchanged.
    pub fn expunge(&mut self, path: &str, uid: u32) {
        if let Some(folder) = self.folders.get_mut(path) {
            folder.messages.retain(|m| m.uid != uid);
        }
    }

    /// Removes a folder entirely (LIST forget path).
    pub fn remove_folder(&mut self, path: &str) {
        self.folders.remove(path);
    }

    /// Replaces a folder server-side: new UIDVALIDITY, given messages
    /// renumbered from (uid, raw, flags) tuples, uidnext set explicitly.
    pub fn replace_folder(
        &mut self,
        path: &str,
        uidvalidity: u64,
        messages: &[(u32, &str, &[&str])],
        uidnext: u32,
    ) {
        let folder = self.folders.get_mut(path).expect("mock folder exists");
        folder.uidvalidity = uidvalidity;
        folder.uidnext = uidnext;
        folder.messages.clear();
        let epoch = Utc::now().timestamp();
        for (uid, raw, flags) in messages {
            let modseq = self.next_modseq;
            self.next_modseq += 1;
            if modseq > folder.highest_modseq {
                folder.highest_modseq = modseq;
            }
            folder.messages.push(MockMessage {
                uid: *uid,
                flags: flags.iter().map(|f| f.to_string()).collect(),
                raw: (*raw).to_string(),
                internal_date: mock_epoch_iso(epoch),
                internal_epoch: epoch,
                size: raw.len() as u64,
                modseq,
            });
        }
    }

    /// Makes STATUS/SELECT for this folder fail (per-folder isolation).
    pub fn fail_folder(&mut self, path: &str, fail: bool) {
        if fail {
            self.fail_folders.insert(path.to_string());
        } else {
            self.fail_folders.remove(path);
        }
    }

    /// Sets the connection-closed flag (connection-level abort path).
    pub fn set_closed(&mut self, closed: bool) {
        self.closed = closed;
    }

    /// Replaces the advertised capability list.
    pub fn set_capabilities(&mut self, capabilities: &[&str]) {
        self.capabilities = capabilities.iter().map(|c| c.to_string()).collect();
    }

    /// Queues IDLE outcomes returned by successive idle() calls.
    pub fn queue_idle(&mut self, outcomes: &[IdleOutcome]) {
        self.idle_outcomes.extend(outcomes.iter().copied());
    }

    /// Hides UIDs from `UID SEARCH ALL` replies (partial-result simulation).
    pub fn hide_from_search_all(&mut self, uids: &[u32]) {
        self.search_all_hides = uids.to_vec();
    }

    /// Makes `UID SEARCH` fail with a protocol error.
    pub fn fail_search(&mut self, fail: bool) {
        self.search_fails = fail;
    }

    /// Sets the artificial delay of each idle() call.
    pub fn set_idle_delay_ms(&mut self, ms: u64) {
        self.idle_delay_ms = ms;
    }

    /// Zeroes the call counters (folder scripting is preserved).
    pub fn reset_counters(&mut self) {
        self.fetch_calls = 0;
        self.flags_fetch_calls = 0;
        self.changed_since_calls = 0;
        self.select_calls = 0;
        self.search_calls = 0;
    }

    fn folder_or_err(&self, path: &str) -> SyncResult<&MockFolder> {
        if self.closed {
            return Err(SyncError::Connection("mock connection closed".to_string()));
        }
        if self.fail_folders.contains(path) {
            return Err(SyncError::Transport(format!("mock folder failure: {path}")));
        }
        self.folders
            .get(path)
            .ok_or_else(|| SyncError::Transport(format!("no such mailbox: {path}")))
    }

    fn selected_folder(&self) -> SyncResult<&MockFolder> {
        let path = self
            .selected
            .as_deref()
            .ok_or_else(|| SyncError::Transport("no mailbox selected".to_string()))?;
        self.folders
            .get(path)
            .ok_or_else(|| SyncError::Transport(format!("no such mailbox: {path}")))
    }

    fn search_uids(folder: &MockFolder, criteria: &str) -> Vec<u32> {
        let tokens: Vec<&str> = criteria.split_whitespace().collect();
        let mut range: Option<(u32, u32)> = None;
        let mut since_epoch: Option<i64> = None;
        let max_uid = folder.messages.iter().map(|m| m.uid).max().unwrap_or(0);
        let mut i = 0;
        while i < tokens.len() {
            match tokens[i].to_ascii_uppercase().as_str() {
                "UID" => {
                    if let Some(spec) = tokens.get(i + 1) {
                        let resolve = |v: &str| -> u32 {
                            if v == "*" {
                                max_uid
                            } else {
                                v.parse().unwrap_or(0)
                            }
                        };
                        let mut lo = 0u32;
                        let mut hi = 0u32;
                        for part in spec.split(',') {
                            let (a, b) = match part.split_once(':') {
                                Some((a, b)) => (resolve(a), resolve(b)),
                                None => (resolve(part), resolve(part)),
                            };
                            let (l, h) = if a <= b { (a, b) } else { (b, a) };
                            if lo == 0 && hi == 0 {
                                lo = l;
                                hi = h;
                            } else {
                                lo = lo.min(l);
                                hi = hi.max(h);
                            }
                        }
                        range = Some((lo, hi));
                        i += 1;
                    }
                }
                "SINCE" => {
                    if let Some(spec) = tokens.get(i + 1) {
                        since_epoch = parse_search_date(spec);
                        i += 1;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        folder
            .messages
            .iter()
            .filter(|m| {
                let in_range = range.is_none_or(|(lo, hi)| m.uid >= lo && m.uid <= hi);
                let after = since_epoch.is_none_or(|since| m.internal_epoch >= since);
                in_range && after
            })
            .map(|m| m.uid)
            .collect()
    }

    fn fetched_for(message: &MockMessage, include_modseq: bool, full: bool) -> FetchedMessage {
        let header_end = message
            .raw
            .find("\r\n\r\n")
            .map(|p| p + 4)
            .or_else(|| message.raw.find("\n\n").map(|p| p + 2))
            .unwrap_or(message.raw.len());
        FetchedMessage {
            uid: message.uid,
            flags: message.flags.clone(),
            internal_date: Some(message.internal_date.clone()),
            size: Some(message.size),
            modseq: if include_modseq {
                Some(message.modseq)
            } else {
                None
            },
            header_block: message.raw.as_bytes()[..header_end].to_vec(),
            body: if full {
                Some(message.raw.as_bytes().to_vec())
            } else {
                None
            },
        }
    }
}

#[async_trait]
impl Transport for MockTransport {
    fn has_capability(&self, name: &str) -> bool {
        self.capabilities
            .iter()
            .any(|c| c.eq_ignore_ascii_case(name))
    }

    fn is_closed(&self) -> bool {
        self.closed
    }

    async fn list_folders(&mut self) -> SyncResult<Vec<ListEntry>> {
        if self.closed {
            return Err(SyncError::Connection("mock connection closed".to_string()));
        }
        Ok(self
            .folders
            .values()
            .map(|f| ListEntry {
                path: f.path.clone(),
                delimiter: f.delimiter.clone(),
                flags: f.flags.clone(),
            })
            .collect())
    }

    async fn status(&mut self, path: &str, items: &[&str]) -> SyncResult<StatusInfo> {
        let folder = self.folder_or_err(path)?;
        let wants_modseq = items
            .iter()
            .any(|i| i.eq_ignore_ascii_case("HIGHESTMODSEQ"));
        Ok(StatusInfo {
            uidvalidity: folder.uidvalidity,
            uidnext: folder.uidnext,
            messages: folder.messages.len() as u32,
            highest_modseq: if wants_modseq {
                Some(folder.highest_modseq)
            } else {
                None
            },
        })
    }

    async fn select(
        &mut self,
        path: &str,
        read_only: bool,
        qresync: Option<QresyncParams>,
    ) -> SyncResult<SelectInfo> {
        self.select_calls += 1;
        let (uidvalidity, uidnext, exists, highest) = {
            let folder = self.folder_or_err(path)?;
            (
                folder.uidvalidity,
                folder.uidnext,
                folder.messages.len() as u32,
                folder.highest_modseq,
            )
        };
        self.selected = Some(path.to_string());
        Ok(SelectInfo {
            uidvalidity,
            uidnext,
            exists,
            highest_modseq: if self.has_capability("CONDSTORE") {
                Some(highest)
            } else {
                None
            },
            flags: Vec::new(),
            permanent_flags: Vec::new(),
            read_only,
            qresync_applied: false,
            needs_rescan: qresync.is_some(),
            changed: Vec::new(),
            vanished: Vec::new(),
        })
    }

    async fn uid_search(&mut self, criteria: &str) -> SyncResult<Vec<u32>> {
        self.search_calls += 1;
        if self.search_fails {
            return Err(SyncError::Connection("mock search failure".to_string()));
        }
        let hides = if criteria.trim().eq_ignore_ascii_case("ALL") {
            self.search_all_hides.clone()
        } else {
            Vec::new()
        };
        let folder = self.selected_folder()?;
        let mut uids = Self::search_uids(folder, criteria);
        uids.retain(|uid| !hides.contains(uid));
        uids.sort_unstable();
        Ok(uids)
    }

    async fn uid_fetch(
        &mut self,
        uids: &[u32],
        items: &FetchRequest,
    ) -> SyncResult<Vec<FetchedMessage>> {
        self.fetch_calls += 1;
        let folder = self.selected_folder()?;
        Ok(uids
            .iter()
            .filter_map(|uid| folder.messages.iter().find(|m| m.uid == *uid))
            .map(|m| Self::fetched_for(m, items.include_modseq, items.full))
            .collect())
    }

    async fn uid_fetch_flags(&mut self, uids: &[u32]) -> SyncResult<Vec<FetchedMessage>> {
        self.flags_fetch_calls += 1;
        let folder = self.selected_folder()?;
        Ok(uids
            .iter()
            .filter_map(|uid| folder.messages.iter().find(|m| m.uid == *uid))
            .map(|m| FetchedMessage {
                uid: m.uid,
                flags: m.flags.clone(),
                internal_date: None,
                size: None,
                modseq: Some(m.modseq),
                header_block: Vec::new(),
                body: None,
            })
            .collect())
    }

    async fn uid_fetch_changed_since(
        &mut self,
        min_uid: u32,
        since_modseq: u64,
    ) -> SyncResult<Vec<FetchedMessage>> {
        self.changed_since_calls += 1;
        let folder = self.selected_folder()?;
        Ok(folder
            .messages
            .iter()
            .filter(|m| m.uid >= min_uid && m.modseq > since_modseq)
            .map(|m| FetchedMessage {
                uid: m.uid,
                flags: m.flags.clone(),
                internal_date: None,
                size: None,
                modseq: Some(m.modseq),
                header_block: Vec::new(),
                body: None,
            })
            .collect())
    }

    async fn uid_store(
        &mut self,
        uids: &[u32],
        mode: StoreMode,
        flags: &[String],
    ) -> SyncResult<Vec<FetchedMessage>> {
        let modseq = self.next_modseq;
        self.next_modseq += 1;
        let selected = self.selected.clone().unwrap_or_default();
        let folder = self
            .folders
            .get_mut(&selected)
            .ok_or_else(|| SyncError::Transport("no mailbox selected".to_string()))?;
        if modseq > folder.highest_modseq {
            folder.highest_modseq = modseq;
        }
        let mut out = Vec::new();
        for message in folder.messages.iter_mut().filter(|m| uids.contains(&m.uid)) {
            match mode {
                StoreMode::Add => {
                    for flag in flags {
                        if !message.flags.iter().any(|f| f.eq_ignore_ascii_case(flag)) {
                            message.flags.push(flag.clone());
                        }
                    }
                }
                StoreMode::Remove => {
                    message
                        .flags
                        .retain(|f| !flags.iter().any(|x| x.eq_ignore_ascii_case(f)));
                }
                StoreMode::Set => {
                    message.flags = flags.to_vec();
                }
            }
            message.modseq = modseq;
            out.push(FetchedMessage {
                uid: message.uid,
                flags: message.flags.clone(),
                internal_date: None,
                size: None,
                modseq: Some(modseq),
                header_block: Vec::new(),
                body: None,
            });
        }
        Ok(out)
    }

    async fn append(
        &mut self,
        mailbox: &str,
        flags: &[String],
        internal_date: Option<DateTime<Utc>>,
        raw: &[u8],
    ) -> SyncResult<AppendInfo> {
        let epoch = internal_date.map_or_else(|| Utc::now().timestamp(), |dt| dt.timestamp());
        let flag_refs: Vec<&str> = flags.iter().map(|s| s.as_str()).collect();
        let text = String::from_utf8_lossy(raw).into_owned();
        let uid = self.deliver_at(mailbox, &text, &flag_refs, epoch);
        let uidvalidity = self
            .folders
            .get(mailbox)
            .map(|f| u32::try_from(f.uidvalidity).unwrap_or(0));
        Ok(AppendInfo {
            uid_validity: uidvalidity,
            uid: Some(uid),
        })
    }

    async fn create_mailbox(&mut self, name: &str) -> SyncResult<()> {
        if !self.folders.contains_key(name) {
            self.add_folder(name, &[]);
        }
        Ok(())
    }

    async fn idle(&mut self, _duration: Duration) -> IdleOutcome {
        if self.closed {
            return IdleOutcome::Disconnected;
        }
        let outcome = self
            .idle_outcomes
            .pop_front()
            .unwrap_or(IdleOutcome::Timeout);
        if self.idle_delay_ms > 0 {
            tokio::time::sleep(Duration::from_millis(self.idle_delay_ms)).await;
        }
        outcome
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_storage::records::AccountRecord;

    #[test]
    fn local_backfills_run_once_per_account() {
        let storage = Arc::new(Storage::open_in_memory().expect("open"));
        let engine = SyncEngine::new(storage);
        assert!(!engine.backfilled("a"));
        engine.run_local_backfills("a");
        assert!(engine.backfilled("a"));
        assert!(!engine.backfilled("b"));
        // A second call is a no-op (the guard is already set).
        engine.run_local_backfills("a");
        assert!(engine.backfilled("a"));
    }

    const ACC: &str = "acc-1";

    fn raw_msg(id: &str, subject: &str, from: &str, extra: &str, body: &str) -> String {
        format!(
            "From: {from}\r\nTo: alice@test.emayl\r\nSubject: {subject}\r\nDate: Thu, 10 Dec 2026 12:00:00 +0000\r\nMessage-ID: <{id}>\r\n{extra}MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n"
        )
    }

    #[test]
    fn protocol_timeout_maps_to_connection_error() {
        let err = SyncError::from(mail_protocol::ProtocolError::Timeout(
            "imap deadline".into(),
        ));
        assert!(
            matches!(err, SyncError::Connection(ref msg) if msg == "imap deadline"),
            "{err:?}"
        );
    }

    #[test]
    fn plain_message_preserves_addresses_markup_and_line_breaks() {
        let raw = raw_msg(
            "id@test.emayl",
            "subject",
            "a@test.emayl",
            "",
            "Hi <a@test.emayl>\r\n<b>literal</b>",
        );
        let html = render_message_body(&mime::parse(raw.as_bytes(), ACC));
        assert_eq!(
            html,
            "<p>Hi &lt;a@test.emayl&gt;<br>&lt;b&gt;literal&lt;/b&gt;</p>"
        );
    }

    fn setup(options: SyncOptions) -> (Arc<Storage>, MockTransport, SyncEngine) {
        let storage = Arc::new(Storage::open_in_memory().expect("open"));
        storage
            .upsert_account(&AccountRecord::new(ACC, "alice@test.emayl", "imap"))
            .expect("account");
        let engine = SyncEngine::with_options(storage.clone(), options);
        let mut server = MockTransport::new();
        server.add_folder("INBOX", &[]);
        (storage, server, engine)
    }

    fn known(storage: &Storage, mailbox_id: &str) -> Vec<u64> {
        storage.known_uids(mailbox_id).expect("known")
    }

    #[tokio::test]
    async fn unchanged_user_folder_skips_without_fetch_or_select() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        server.add_folder("Projects", &[]);
        let raw = raw_msg("p1@x", "Proj", "Bob <bob@x>", "", "hello projects");
        server.deliver("Projects", &raw, &[]);
        let first = engine.run_pass(ACC, &mut server, true).await.expect("run1");
        assert!(first.complete, "first: {first:?}");
        assert_eq!(
            known(&storage, &format!("{ACC}/{}", folder_label_id("Projects"))),
            vec![1]
        );
        server.reset_counters();
        let second = engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert!(second.complete, "second: {second:?}");
        assert_eq!(second.fetched, 0);
        assert_eq!(server.fetch_calls, 0, "unchanged folder must not fetch");
        assert_eq!(server.select_calls, 0, "unchanged folder must not select");
        // INBOX is empty and skipped via... INBOX: exists 0, backfill done.
        // No fetches at all in the run.
        assert_eq!(server.flags_fetch_calls, 0);
    }

    #[tokio::test]
    async fn inbox_without_condstore_rescans_flags_every_run() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        let raw = raw_msg("a1@x", "Hi", "Bob <bob@x>", "", "body one");
        let uid = server.deliver("INBOX", &raw, &[]);
        let first = engine.run_pass(ACC, &mut server, true).await.expect("run1");
        assert_eq!(first.fetched, 1);
        let row = storage
            .message_at("acc-1/INBOX", u64::from(uid))
            .expect("at")
            .expect("row");
        assert!(row.unread, "starts unread");
        server.set_flags("INBOX", uid, &["\\Seen"]);
        server.reset_counters();
        let second = engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(server.fetch_calls, 0, "no full fetch on a flag-only rescan");
        assert!(
            server.flags_fetch_calls >= 1,
            "rescan-due path fetches flags"
        );
        assert_eq!(second.fetched, 0, "flag rescans do not consume budget");
        let row = storage
            .message_at("acc-1/INBOX", u64::from(uid))
            .expect("at")
            .expect("row");
        assert!(!row.unread, "unread follows the server flag");
    }

    #[tokio::test]
    async fn condstore_changedsince_path_updates_flags() {
        let options = SyncOptions::default();
        let (storage, mut server, engine) = setup(options);
        server.set_capabilities(&["CONDSTORE"]);
        let raw = raw_msg("c1@x", "Cond", "Bob <bob@x>", "", "cond body");
        let uid = server.deliver("INBOX", &raw, &[]);
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        server.set_flags("INBOX", uid, &["\\Seen", "\\Flagged"]);
        server.reset_counters();
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(server.changed_since_calls, 1, "CONDSTORE path used");
        assert_eq!(server.flags_fetch_calls, 0, "rescan path not used");
        let row = storage
            .message_at("acc-1/INBOX", u64::from(uid))
            .expect("at")
            .expect("row");
        assert!(!row.unread && row.flagged, "row: {row:?}");
    }

    #[tokio::test]
    async fn budget_splits_backfill_across_passes_newest_first() {
        let options = SyncOptions {
            budget: 2,
            batch_size: 1,
            ..SyncOptions::default()
        };
        let (storage, mut server, engine) = setup(options);
        for i in 1..=5u32 {
            let raw = raw_msg(&format!("m{i}@x"), "Bulk", "Bob <bob@x>", "", "bulk body");
            server.deliver("INBOX", &raw, &[]);
        }
        let first = engine.run_pass(ACC, &mut server, true).await.expect("run1");
        assert!(!first.complete, "budget exhausted: {first:?}");
        assert_eq!(first.fetched, 2);
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![4, 5], "newest first");
        let second = engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(second.fetched, 2);
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![2, 3, 4, 5]);
        let third = engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run3");
        assert_eq!(third.fetched, 1);
        assert!(third.complete, "third: {third:?}");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![1, 2, 3, 4, 5]);
    }

    #[tokio::test]
    async fn first_download_reports_every_batch() {
        #[derive(Default)]
        struct Seen(std::sync::Mutex<Vec<u32>>);
        impl crate::watcher::SyncEvents for Seen {
            fn on_progress(&self, _: &str, result: &SyncRunResult) {
                assert!(!result.complete);
                self.0.lock().unwrap().push(result.fetched);
            }
            fn on_new_mail(&self, _: &str, _: &[String]) {}
            fn on_status(&self, _: &str, _: crate::watcher::AccountStatus) {}
        }
        let (storage, mut server, engine) = setup(SyncOptions {
            batch_size: 10,
            ..SyncOptions::default()
        });
        let seen = Arc::new(Seen::default());
        let engine = engine.reporting_to(seen.clone());
        for i in 1..=40u32 {
            let raw = raw_msg(&format!("m{i}@x"), "Bulk", "Bob <bob@x>", "", "bulk body");
            server.deliver("INBOX", &raw, &[]);
        }
        let pass = engine.run_pass(ACC, &mut server, true).await.expect("run");
        assert!(pass.complete, "{pass:?}");
        assert_eq!(*seen.0.lock().unwrap(), vec![25, 10, 5]);
        assert_eq!(known(&storage, "acc-1/INBOX").len(), 40);
    }

    #[tokio::test]
    async fn uidvalidity_change_resets_folder_without_duplicates() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        let raw = raw_msg("one@x", "One", "Bob <bob@x>", "", "first incarnation");
        server.deliver("INBOX", &raw, &[]);
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![1]);
        let raw2 = raw_msg("one@x", "One", "Bob <bob@x>", "", "second incarnation");
        server.replace_folder("INBOX", 2, &[(100, &raw2, &[])], 101);
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![100]);
        let mailbox = storage
            .get_mailbox("acc-1/INBOX")
            .expect("mb")
            .expect("row");
        assert_eq!(mailbox.uidvalidity, 2);
        assert_eq!(storage.count_messages(ACC).expect("count"), 1);
    }

    #[tokio::test]
    async fn backfill_limits_and_since_window_stop() {
        let options = SyncOptions {
            backfill_limit_user: 2,
            ..SyncOptions::default()
        };
        let (storage, mut server, engine) = setup(options);
        // User folder: limit 2 keeps only the newest two.
        server.add_folder("Projects", &[]);
        for i in 1..=4u32 {
            let raw = raw_msg(&format!("p{i}@x"), "Proj", "Bob <bob@x>", "", "proj body");
            server.deliver("Projects", &raw, &[]);
        }
        // INBOX: one 100-day-old message outside the SINCE window, one fresh.
        let now = Utc::now().timestamp();
        let old_raw = raw_msg("old@x", "Old", "Bob <bob@x>", "", "ancient body");
        server.deliver_at("INBOX", &old_raw, &[], now - 100 * 86_400);
        let new_raw = raw_msg("new@x", "New", "Bob <bob@x>", "", "fresh body");
        server.deliver_at("INBOX", &new_raw, &[], now);
        let result = engine.run_pass(ACC, &mut server, true).await.expect("run");
        assert!(result.complete, "run: {result:?}");
        assert_eq!(
            known(&storage, "acc-1/INBOX"),
            vec![2],
            "SINCE excludes the old mail"
        );
        let projects_id = folder_label_id("Projects");
        assert_eq!(
            known(&storage, &format!("{ACC}/{projects_id}")),
            vec![3, 4],
            "user limit keeps newest two"
        );
    }

    #[tokio::test]
    async fn per_folder_error_isolated_and_closed_aborts() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        server.add_folder("ABad", &[]);
        server.add_folder("ZGood", &[]);
        let raw = raw_msg("g1@x", "Good", "Bob <bob@x>", "", "good body");
        server.deliver("INBOX", &raw, &[]);
        let raw2 = raw_msg("g2@x", "Good2", "Bob <bob@x>", "", "good2 body");
        server.deliver("ZGood", &raw2, &[]);
        server.fail_folder("ABad", true);
        let result = engine
            .run_pass(ACC, &mut server, true)
            .await
            .expect("run isolates");
        assert_eq!(result.fetched, 2, "run: {result:?}");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![1]);
        let good_id = folder_label_id("ZGood");
        assert_eq!(known(&storage, &format!("{ACC}/{good_id}")), vec![1]);
        // Connection closed: the same failure aborts the pass.
        server.set_closed(true);
        let err = engine.run_pass(ACC, &mut server, true).await;
        assert!(err.is_err(), "closed connection must abort, got {err:?}");
    }

    #[tokio::test]
    async fn new_mail_queue_rules_live_only() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        server.add_folder("Sent", &["\\Sent"]);
        server.add_folder("Drafts", &["\\Drafts"]);
        server.add_folder("Projects", &[]);
        let old = raw_msg("old@x", "Old", "Bob <bob@x>", "", "old body");
        server.deliver("INBOX", &old, &[]);
        engine.run_pass(ACC, &mut server, true).await.expect("seed");
        assert_eq!(
            engine.take_new_mail_threads(ACC).expect("drain"),
            Vec::<String>::new(),
            "backfill is never new mail"
        );
        let hi = raw_msg(
            "hi@x",
            "Re: Old",
            "Bob <bob@x>",
            "In-Reply-To: <old@x>\r\nReferences: <old@x>\r\n",
            "hi body",
        );
        server.deliver("INBOX", &hi, &[]);
        let promo = raw_msg(
            "promo@x",
            "Deals",
            "Shop <news@shop.com>",
            "List-Unsubscribe: <https://shop.com/u>\r\n",
            "deal body",
        );
        server.deliver("INBOX", &promo, &[]);
        let mine = raw_msg(
            "mine@x",
            "Mine",
            "Alice <alice@test.emayl>",
            "",
            "sent body",
        );
        server.deliver("Sent", &mine, &["\\Seen"]);
        let draft = raw_msg(
            "draft@x",
            "Draft",
            "Alice <alice@test.emayl>",
            "",
            "draft body",
        );
        server.deliver("Drafts", &draft, &["\\Draft"]);
        let proj = raw_msg("p@x", "Filed", "Bob <bob@x>", "", "proj body");
        server.deliver("Projects", &proj, &[]);
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("live run");
        let queued = engine.take_new_mail_threads(ACC).expect("drain");
        assert_eq!(queued.len(), 2, "queued: {queued:?}");
        assert!(
            queued.contains(&"old@x".to_string()),
            "reply joins the old thread: {queued:?}"
        );
        assert!(
            queued.contains(&"p@x".to_string()),
            "user-folder live mail queued: {queued:?}"
        );
        assert!(
            !queued.contains(&"promo@x".to_string()),
            "promotions excluded"
        );
        assert_eq!(
            engine.take_new_mail_threads(ACC).expect("drain2"),
            Vec::<String>::new(),
            "drained queue stays empty"
        );
        // Promo was still categorized.
        let promo_row = storage
            .search_messages("Deals")
            .expect("search")
            .into_iter()
            .next()
            .expect("promo found");
        assert_eq!(promo_row.subject, "Deals");
        let stored = storage
            .get_message(&promo_row.id)
            .expect("get")
            .expect("row");
        assert_eq!(stored.category.as_deref(), Some("promotions"));
    }

    #[tokio::test]
    async fn new_mail_queue_skips_mail_already_read_elsewhere() {
        let (_storage, mut server, engine) = setup(SyncOptions::default());
        let seed = raw_msg("seed@x", "Seed", "Bob <bob@x>", "", "seed body");
        server.deliver("INBOX", &seed, &[]);
        engine.run_pass(ACC, &mut server, true).await.expect("seed");
        let seen = raw_msg("seen@x", "Seen", "Bob <bob@x>", "", "seen body");
        server.deliver("INBOX", &seen, &["\\Seen"]);
        let fresh = raw_msg("fresh@x", "Fresh", "Bob <bob@x>", "", "fresh body");
        server.deliver("INBOX", &fresh, &[]);
        engine.run_pass(ACC, &mut server, false).await.expect("live");
        assert_eq!(
            engine.take_new_mail_threads(ACC).expect("drain"),
            vec!["fresh@x".to_string()],
            "a message already marked read on arrival is not new mail"
        );
    }

    #[tokio::test]
    async fn expunge_diff_removes_vanished_uids() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        for i in 1..=2u32 {
            let raw = raw_msg(&format!("e{i}@x"), "Exp", "Bob <bob@x>", "", "exp body");
            server.deliver("INBOX", &raw, &[]);
        }
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![1, 2]);
        server.expunge("INBOX", 1);
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![2]);
    }

    #[tokio::test]
    async fn folders_forgotten_when_they_leave_list() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        server.add_folder("Projects", &[]);
        let raw = raw_msg("p1@x", "Proj", "Bob <bob@x>", "", "proj body");
        server.deliver("Projects", &raw, &[]);
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        let projects_id = folder_label_id("Projects");
        assert_eq!(known(&storage, &format!("{ACC}/{projects_id}")), vec![1]);
        server.remove_folder("Projects");
        engine
            .run_pass(ACC, &mut server, true)
            .await
            .expect("refresh1");
        assert!(
            storage
                .list_mailboxes(ACC)
                .expect("mailboxes")
                .iter()
                .any(|mb| mb.name == "Projects"),
            "first LIST miss keeps local folder data"
        );
        assert_eq!(
            known(&storage, &format!("{ACC}/{projects_id}")),
            vec![1],
            "local messages kept after one miss"
        );
        engine
            .run_pass(ACC, &mut server, true)
            .await
            .expect("refresh2");
        assert!(
            storage
                .list_mailboxes(ACC)
                .expect("mailboxes")
                .iter()
                .all(|mb| mb.name != "Projects"),
            "second consecutive miss forgets vanished folder"
        );
        assert_eq!(storage.count_messages(ACC).expect("count"), 0);
    }

    #[tokio::test]
    async fn folder_refresh_cadence_is_per_account() {
        let options = SyncOptions {
            folder_refresh_every: 3,
            ..SyncOptions::default()
        };
        let (storage, mut server, engine) = setup(options);
        storage
            .upsert_account(&AccountRecord::new("acc-2", "bob@test.emayl", "imap"))
            .expect("second account");
        // Seed acc-2 with an existing mailbox row so its first pass takes
        // the cadence branch instead of the empty-account refresh branch.
        storage
            .upsert_mailbox(&Mailbox {
                id: "acc-2/INBOX".to_string(),
                account_id: "acc-2".to_string(),
                name: "INBOX".to_string(),
                delimiter: Some("/".to_string()),
                special_use: None,
                uidvalidity: 0,
                last_uid: 0,
                last_sync_at: None,
            })
            .expect("seed mailbox");
        server.add_folder("Projects", &[]);
        engine.run_pass(ACC, &mut server, false).await.expect("a1");
        engine.run_pass(ACC, &mut server, false).await.expect("a2");
        engine
            .run_pass("acc-2", &mut server, false)
            .await
            .expect("b1");
        assert!(
            storage
                .list_mailboxes("acc-2")
                .expect("mailboxes")
                .iter()
                .any(|mb| mb.name == "Projects"),
            "acc-2's first pass refreshes folders regardless of acc-1 runs"
        );
    }

    #[tokio::test]
    async fn time_cadence_full_reconciliation_refreshes_flags_beyond_recent_window() {
        let options = SyncOptions {
            flag_rescan_window: 1,
            ..SyncOptions::default()
        };
        let (storage, mut server, engine) = setup(options);
        for i in 1..=2u32 {
            let raw = raw_msg(&format!("r{i}@x"), "Rec", "Bob <bob@x>", "", "rec body");
            server.deliver("INBOX", &raw, &[]);
        }
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        storage
            .set_setting("fullReconcileAt:acc-1/INBOX", &serde_json::json!(1))
            .expect("age reconcile timer");
        server.set_flags("INBOX", 1, &["\\Seen"]);
        server.reset_counters();
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        let row = storage
            .message_at("acc-1/INBOX", 1)
            .expect("at")
            .expect("row");
        assert!(
            !row.unread,
            "time-based full reconciliation updated old UID"
        );
        assert!(server.search_calls >= 1, "reconcile ran UID SEARCH ALL");
    }

    #[tokio::test]
    async fn reconciliation_removes_ghost_row_when_count_is_unchanged() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        for i in 1..=2u32 {
            let raw = raw_msg(&format!("e{i}@x"), "Exp", "Bob <bob@x>", "", "exp body");
            server.deliver("INBOX", &raw, &[]);
        }
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        server.expunge("INBOX", 1);
        let raw3 = raw_msg("e3@x", "New", "Bob <bob@x>", "", "new body");
        server.deliver("INBOX", &raw3, &[]);
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![2, 3]);
        assert!(
            storage.message_at("acc-1/INBOX", 1).expect("at").is_none(),
            "ghost row deleted even though the count did not drop"
        );
    }

    /// Syncs two INBOX messages, expunges uid 1 on the server and rewrites
    /// the stored count so STATUS looks unchanged: only the reconcile gate
    /// decides whether the ghost row for uid 1 goes away.
    async fn ghost_row_setup() -> (Arc<Storage>, MockTransport, SyncEngine) {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        for i in 1..=2u32 {
            let raw = raw_msg(&format!("g{i}@x"), "Ghost", "Bob <bob@x>", "", "ghost body");
            server.deliver("INBOX", &raw, &[]);
        }
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        server.expunge("INBOX", 1);
        let mut record = storage
            .list_folder_sync_states(ACC)
            .expect("states")
            .into_iter()
            .find(|s| s.mailbox_id == "acc-1/INBOX")
            .expect("inbox state");
        record.messages = 1;
        storage.upsert_folder_sync_state(&record).expect("upsert");
        (storage, server, engine)
    }

    #[tokio::test]
    async fn expunge_request_reconciles_inside_the_periodic_gate() {
        let (storage, mut server, engine) = ghost_row_setup().await;
        engine.request_expunge_reconcile(ACC, "INBOX");
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![2]);
    }

    #[tokio::test]
    async fn plain_periodic_pass_keeps_the_throttle() {
        let (storage, mut server, engine) = ghost_row_setup().await;
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(
            known(&storage, "acc-1/INBOX"),
            vec![1, 2],
            "no expunge signal and a fresh gate: no reconcile yet"
        );
    }

    #[tokio::test]
    async fn expunge_burst_requests_coalesce_into_one_reconcile() {
        let (_storage, mut server, engine) = ghost_row_setup().await;
        for _ in 0..500 {
            engine.request_expunge_reconcile(ACC, "INBOX");
        }
        server.reset_counters();
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(server.search_calls, 1, "one UID SEARCH ALL for the burst");
        server.reset_counters();
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run3");
        assert_eq!(server.search_calls, 0, "request is consumed");
    }

    #[tokio::test]
    async fn expunge_request_only_reconciles_the_named_folder() {
        let (storage, mut server, engine) = ghost_row_setup().await;
        engine.request_expunge_reconcile(ACC, "Elsewhere");
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![1, 2]);
    }

    #[tokio::test]
    async fn partial_search_result_never_deletes_rows() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        for i in 1..=3u32 {
            let raw = raw_msg(&format!("p{i}@x"), "Part", "Bob <bob@x>", "", "part body");
            server.deliver("INBOX", &raw, &[]);
        }
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        server.expunge("INBOX", 1);
        server.hide_from_search_all(&[3]);
        engine.request_expunge_reconcile(ACC, "INBOX");
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(
            known(&storage, "acc-1/INBOX"),
            vec![1, 2, 3],
            "SEARCH returned 1 UID but EXISTS is 2: nothing may be deleted"
        );
        server.hide_from_search_all(&[]);
        engine.request_expunge_reconcile(ACC, "INBOX");
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run3");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![2, 3]);
    }

    #[tokio::test]
    async fn failed_search_never_deletes_rows() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        for i in 1..=2u32 {
            let raw = raw_msg(&format!("s{i}@x"), "Fail", "Bob <bob@x>", "", "fail body");
            server.deliver("INBOX", &raw, &[]);
        }
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        server.expunge("INBOX", 1);
        server.fail_search(true);
        engine.request_expunge_reconcile(ACC, "INBOX");
        let _ = engine.run_pass(ACC, &mut server, false).await;
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![1, 2]);
    }

    #[tokio::test]
    async fn count_drop_without_idle_reconciles_on_the_next_pass() {
        // Cheap detection without IDLE: STATUS MESSAGES below the stored
        // count triggers the expunge diff inside the periodic gate.
        let (storage, mut server, engine) = setup(SyncOptions::default());
        for i in 1..=3u32 {
            let raw = raw_msg(&format!("c{i}@x"), "Count", "Bob <bob@x>", "", "count body");
            server.deliver("INBOX", &raw, &[]);
        }
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        server.expunge("INBOX", 2);
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert_eq!(known(&storage, "acc-1/INBOX"), vec![1, 3]);
    }

    #[tokio::test]
    async fn forced_reconciliation_on_reconnect_updates_flags() {
        let options = SyncOptions {
            flag_rescan_window: 1,
            ..SyncOptions::default()
        };
        let (storage, mut server, engine) = setup(options);
        for i in 1..=2u32 {
            let raw = raw_msg(&format!("f{i}@x"), "Force", "Bob <bob@x>", "", "force body");
            server.deliver("INBOX", &raw, &[]);
        }
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        engine.request_reconciliation(ACC);
        server.set_flags("INBOX", 1, &["\\Seen"]);
        engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        let row = storage
            .message_at("acc-1/INBOX", 1)
            .expect("at")
            .expect("row");
        assert!(!row.unread, "forced reconciliation updated old UID");
    }

    #[tokio::test]
    async fn uidvalidity_reset_fetches_fresh_tail_in_same_cycle() {
        let (storage, mut server, engine) = setup(SyncOptions::default());
        let raw = raw_msg("one@x", "One", "Bob <bob@x>", "", "first incarnation");
        server.deliver("INBOX", &raw, &[]);
        engine.run_pass(ACC, &mut server, true).await.expect("run1");
        let raw2 = raw_msg("one@x", "One", "Bob <bob@x>", "", "second incarnation");
        let raw_fresh = raw_msg("fresh@x", "Fresh", "Bob <bob@x>", "", "fresh body");
        server.replace_folder(
            "INBOX",
            2,
            &[(100, &raw2, &[]), (200, &raw_fresh, &[])],
            101,
        );
        let result = engine
            .run_pass(ACC, &mut server, false)
            .await
            .expect("run2");
        assert!(result.complete, "result: {result:?}");
        assert_eq!(
            known(&storage, "acc-1/INBOX"),
            vec![100, 200],
            "reset pass fetched both backfill (100) and fresh tail (200)"
        );
    }

    #[tokio::test]
    #[ignore]
    async fn perf_ingest_500_batch() {
        use mail_core::{ParsedMessage, Participant};
        let storage = Arc::new(Storage::open_in_memory().expect("open"));
        storage
            .upsert_account(&AccountRecord::new(ACC, "alice@test.emayl", "imap"))
            .expect("account");
        let mut sent = Mailbox::new("acc-1/SENT", ACC, "Sent", 1000);
        sent.special_use = Some("\\Sent".to_string());
        storage.upsert_mailbox(&sent).expect("sent mailbox");
        let mut inbox_mb = Mailbox::new("acc-1/INBOX", ACC, "INBOX", 1000);
        inbox_mb.special_use = Some("\\Inbox".to_string());
        storage.upsert_mailbox(&inbox_mb).expect("inbox mailbox");
        let body = "x".repeat(20_000);
        let seed_start = std::time::Instant::now();
        for i in 0..1000u64 {
            let parsed = ParsedMessage {
                id: format!("sent-{i}"),
                title: "Alice".into(),
                subject: format!("Sent {i}"),
                tags: vec![Tag::system("SENT", "Sent")],
                sender: Participant::new("Alice", "alice@test.emayl"),
                to: vec![Participant::new(
                    "Contact",
                    format!("contact{}@example.com", i % 500),
                )],
                received_on: mail_storage::format_iso8601_utc(1_767_225_600 + i as i64),
                unread: false,
                body: body.clone(),
                processed_html: format!("<p>{body}</p>"),
                decoded_body: Some(body.clone()),
                ..ParsedMessage::default()
            };
            storage
                .upsert_parsed_message(
                    ACC,
                    "acc-1/SENT",
                    &format!("sent-thread-{i}"),
                    i + 1,
                    &parsed,
                )
                .expect("sent");
        }
        eprintln!(
            "perf ingest seed: 1000 sent messages in {:.2}s",
            seed_start.elapsed().as_secs_f64()
        );
        let engine = SyncEngine::with_options(storage.clone(), SyncOptions::default());
        let state = FolderState {
            mailbox_id: "acc-1/INBOX".into(),
            path: "INBOX".into(),
            label_id: "INBOX".into(),
            display_name: "Inbox".into(),
            delimiter: None,
            system: Some(SystemFolderLabel::Inbox),
            skip: false,
            uidvalidity: 1000,
            uid_next: 501,
            highest_modseq: 0,
            messages: 500,
            backfill_cursor: 0,
            backfill_done: true,
            polls: 0,
        };
        let mut messages = Vec::new();
        for i in 0..500u32 {
            let thread = i % 50;
            let raw = raw_msg(
                &format!("perf{i}@x"),
                &format!("Perf {i}"),
                &format!("Unknown {} <new{i}@unknown.example>", i),
                &format!("References: <perfroot{thread}@x>\r\n"),
                &"hello body ".repeat(200),
            );
            messages.push(FetchedMessage {
                uid: i + 1,
                flags: if i % 2 == 0 {
                    vec!["\\Seen".to_string()]
                } else {
                    Vec::new()
                },
                internal_date: None,
                size: Some(raw.len() as u64),
                modseq: None,
                header_block: Vec::new(),
                body: Some(raw.into_bytes()),
            });
        }
        let start = std::time::Instant::now();
        engine
            .ingest(ACC, &state, &messages, false)
            .await
            .expect("ingest");
        eprintln!(
            "ingest 500-message batch: {:.3} ms",
            start.elapsed().as_secs_f64() * 1000.0
        );
        assert_eq!(storage.count_messages(ACC).expect("count"), 1500);
    }
}
