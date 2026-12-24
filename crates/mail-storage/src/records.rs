use mail_core::{
    AccountSummary, CreateDraftData, LabelColor, ParsedMessage, ThreadListSummary, ThreadResponse,
};
use serde::{Deserialize, Serialize};

use crate::error::StorageResult;

/// A row of the accounts table. name/status have storage defaults; the wire
/// projection is AccountSummary (see summary()).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountRecord {
    /// Stable account identifier.
    pub id: String,
    /// Primary email address.
    pub email: String,
    /// Optional display name.
    #[serde(default)]
    pub name: Option<String>,
    /// Provider id: imap, gmail, or microsoft. Emayler and every other
    /// hosted provider connect as plain IMAP/SMTP accounts.
    pub provider_id: String,
    /// Account status, for example "active".
    #[serde(default = "default_account_status")]
    pub status: String,
    /// Whether this is the default account.
    #[serde(default)]
    pub is_default: bool,
    /// ISO 8601 creation timestamp. Empty means "fill in on upsert".
    #[serde(default)]
    pub created_at: String,
    /// ISO 8601 last-update timestamp. Empty means "fill in on upsert".
    #[serde(default)]
    pub updated_at: String,
}

fn default_account_status() -> String {
    "active".to_string()
}

impl Default for AccountRecord {
    fn default() -> Self {
        AccountRecord {
            id: String::new(),
            email: String::new(),
            name: None,
            provider_id: "imap".to_string(),
            status: default_account_status(),
            is_default: false,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

impl AccountRecord {
    /// Creates an active, non-default record with empty timestamps (filled
    /// by the storage layer on upsert).
    pub fn new(
        id: impl Into<String>,
        email: impl Into<String>,
        provider_id: impl Into<String>,
    ) -> Self {
        AccountRecord {
            id: id.into(),
            email: email.into(),
            provider_id: provider_id.into(),
            ..AccountRecord::default()
        }
    }

    /// Builds a record from a wire AccountSummary plus timestamps.
    pub fn from_summary(
        summary: &AccountSummary,
        created_at: impl Into<String>,
        updated_at: impl Into<String>,
    ) -> Self {
        AccountRecord {
            id: summary.id.clone(),
            email: summary.email.clone(),
            name: summary.name.clone(),
            provider_id: summary.provider_id.clone(),
            status: summary.status.clone(),
            is_default: summary.is_default,
            created_at: created_at.into(),
            updated_at: updated_at.into(),
        }
    }

    /// Projects this record to the wire AccountSummary shape.
    pub fn summary(&self) -> AccountSummary {
        AccountSummary {
            id: self.id.clone(),
            email: self.email.clone(),
            name: self.name.clone(),
            provider_id: self.provider_id.clone(),
            status: self.status.clone(),
            is_default: self.is_default,
        }
    }
}

/// IMAP/SMTP connection settings for one account (secrets live in the OS
/// keychain via mail-security, never here). Security and auth values are
/// validated against the schema CHECK constraints before insert.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImapSettings {
    /// Owning account identifier (primary key, cascades with the account).
    pub account_id: String,
    /// IMAP server hostname.
    pub imap_host: String,
    /// IMAP server port.
    pub imap_port: u16,
    /// IMAP security: "tls" or "starttls".
    pub imap_security: String,
    /// IMAP username.
    pub imap_username: String,
    /// SMTP server hostname.
    pub smtp_host: String,
    /// SMTP server port.
    pub smtp_port: u16,
    /// SMTP security: "tls" or "starttls".
    pub smtp_security: String,
    /// SMTP username.
    pub smtp_username: String,
    /// Auth method: "password" or "xoauth2".
    pub auth_method: String,
    /// Whether the server copies sent mail into a Sent mailbox itself.
    #[serde(default)]
    pub server_saves_sent: bool,
}

impl Default for ImapSettings {
    fn default() -> Self {
        ImapSettings {
            account_id: String::new(),
            imap_host: String::new(),
            imap_port: 993,
            imap_security: "tls".to_string(),
            imap_username: String::new(),
            smtp_host: String::new(),
            smtp_port: 465,
            smtp_security: "tls".to_string(),
            smtp_username: String::new(),
            auth_method: "password".to_string(),
            server_saves_sent: false,
        }
    }
}

/// The stored body parts of one message (message_blobs table). Any part may
/// be absent when only some representations have been fetched yet.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MessageBlobRecord {
    /// Owning message id (primary key).
    pub message_id: String,
    /// Raw MIME source, when stored.
    pub raw_mime: Option<Vec<u8>>,
    /// Sanitized HTML ready to render.
    pub processed_html: Option<String>,
    /// Plain-text body; also mirrored onto messages.body_text for FTS.
    pub body_text: Option<String>,
}

/// One message row as written by sync (the messages table plus the
/// body_text mirror and the serialized ParsedMessage envelope).
///
/// Prefer from_parsed() to build records from a ParsedMessage; the plain
/// fields exist for callers that already hold decomposed envelope data.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageRecord {
    /// Stable message id, for example a folder-uidvalidity/uid key.
    pub id: String,
    /// Owning account identifier.
    pub account_id: String,
    /// Owning mailbox identifier.
    pub mailbox_id: String,
    /// IMAP UID within the mailbox.
    pub uid: u64,
    /// RFC 5322 Message-ID header, when known.
    #[serde(default)]
    pub message_id: Option<String>,
    /// Thread this message belongs to.
    pub thread_id: String,
    /// Subject line (empty string becomes None-equivalent display).
    #[serde(default)]
    pub subject: Option<String>,
    /// Sender display name, when known.
    #[serde(default)]
    pub sender_name: Option<String>,
    /// Sender email address, when known.
    #[serde(default)]
    pub sender_email: Option<String>,
    /// ISO 8601 reception timestamp; also the canonical sort key.
    pub received_at: String,
    /// Whether the message is unread. Preserved across upserts.
    #[serde(default = "default_true")]
    pub unread: bool,
    /// Whether the message is flagged (starred). Preserved across upserts.
    #[serde(default)]
    pub flagged: bool,
    /// Message size in bytes as reported by the provider.
    #[serde(default)]
    pub size: u64,
    /// Local category override (Personal/Promotions/Updates/...), when set.
    #[serde(default)]
    pub category: Option<String>,
    /// Whether this message is a draft.
    #[serde(default)]
    pub draft: bool,
    /// Plain-text body mirrored for FTS5 external-content sync.
    #[serde(default)]
    pub body_text: Option<String>,
    /// Serialized ParsedMessage envelope used to reconstruct full messages
    /// in get_thread. Produced by from_parsed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parsed_json: Option<String>,
    /// Canonical system label (INBOX/SENT/DRAFT/TRASH/ARCHIVE/SPAM) when
    /// this message's thread was locally moved (migration 0004). The
    /// origin mailbox_id/uid are preserved; folder filters treat this
    /// as the effective folder when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moved_to: Option<String>,
    /// Whether this message is marked IMPORTANT locally (migration
    /// 0004). Preserved across upserts, like unread/flagged.
    #[serde(default)]
    pub important: bool,
}

fn default_true() -> bool {
    true
}

impl MessageRecord {
    /// Builds a record from a ParsedMessage. Subject, sender, timestamps,
    /// unread/draft flags, and message id/thread are taken from the parsed
    /// envelope; size is the sum of attachment sizes; body_text falls back
    /// from decodedBody to the raw body. The column values win over the
    /// envelope on read-back, so later flag flips stay authoritative.
    pub fn from_parsed(
        account_id: impl Into<String>,
        mailbox_id: impl Into<String>,
        thread_id: impl Into<String>,
        uid: u64,
        parsed: &ParsedMessage,
    ) -> StorageResult<MessageRecord> {
        let size: u64 = parsed
            .attachments
            .as_ref()
            .map_or(0, |atts| atts.iter().map(|a| a.size).sum());
        let body_text = parsed.decoded_body.clone().or_else(|| {
            if parsed.body.is_empty() {
                None
            } else {
                Some(parsed.body.clone())
            }
        });
        Ok(MessageRecord {
            id: parsed.id.clone(),
            account_id: account_id.into(),
            mailbox_id: mailbox_id.into(),
            uid,
            message_id: parsed.message_id.clone(),
            thread_id: thread_id.into(),
            subject: Some(parsed.subject.clone()),
            sender_name: parsed.sender.name.clone(),
            sender_email: Some(parsed.sender.email.clone()),
            received_at: parsed.received_on.clone(),
            unread: parsed.unread,
            flagged: parsed.tags.iter().any(|tag| {
                tag.id.eq_ignore_ascii_case("STARRED") || tag.id.eq_ignore_ascii_case("\\Flagged")
            }),
            size,
            category: parsed
                .tags
                .iter()
                .find(|tag| tag.r#type == "category")
                .map(|tag| tag.id.clone()),
            draft: parsed.is_draft == Some(true),
            body_text,
            parsed_json: Some(serde_json::to_string(parsed)?),
            moved_to: None,
            important: parsed.tags.iter().any(|tag| {
                tag.id.eq_ignore_ascii_case("IMPORTANT")
                    || tag.id.eq_ignore_ascii_case("$Important")
            }),
        })
    }

    /// Reconstructs the full ParsedMessage for this row. Column values
    /// (unread, thread, message id, timestamps) overlay the stored envelope
    /// parsed_json when present; the blob overlays body representations.
    /// Without an envelope, a minimal valid ParsedMessage is synthesized
    /// from the columns.
    pub fn to_parsed_message(
        &self,
        blob: Option<&MessageBlobRecord>,
    ) -> StorageResult<ParsedMessage> {
        let mut parsed = match &self.parsed_json {
            Some(json) if !json.trim().is_empty() => serde_json::from_str::<ParsedMessage>(json)?,
            _ => ParsedMessage {
                id: self.id.clone(),
                title: self
                    .sender_name
                    .clone()
                    .or_else(|| self.sender_email.clone())
                    .unwrap_or_default(),
                subject: self.subject.clone().unwrap_or_default(),
                sender: mail_core::Participant {
                    name: self.sender_name.clone(),
                    email: self.sender_email.clone().unwrap_or_default(),
                },
                received_on: self.received_at.clone(),
                unread: self.unread,
                body: self.body_text.clone().unwrap_or_default(),
                decoded_body: self.body_text.clone(),
                thread_id: if self.thread_id.is_empty() {
                    None
                } else {
                    Some(self.thread_id.clone())
                },
                message_id: self.message_id.clone(),
                is_draft: if self.draft { Some(true) } else { None },
                ..ParsedMessage::default()
            },
        };
        // Columns are authoritative for mutable state.
        parsed.id = self.id.clone();
        parsed.unread = self.unread;
        if !self.thread_id.is_empty() {
            parsed.thread_id = Some(self.thread_id.clone());
        }
        if self.message_id.is_some() {
            parsed.message_id = self.message_id.clone();
        }
        if !self.received_at.is_empty() {
            parsed.received_on = self.received_at.clone();
        }
        if self.subject.is_some() {
            parsed.subject = self.subject.clone().unwrap_or_default();
        }
        // The messages.draft column is authoritative for isDraft. An
        // envelope-only resync (parsed_json = None on the incoming record)
        // COALESCEs the stored parsed_json, so the old envelope can still
        // say isDraft=true after the draft was sent (draft = 0); deriving
        // from the envelope would resurrect the stale draft. A non-draft
        // row therefore always reports isDraft absent, never true.
        parsed.is_draft = if self.draft { Some(true) } else { None };
        // Local move (migration 0004): the moved_to column is the
        // effective folder, so folder tags from the origin mailbox are
        // replaced with the single target system tag on read-back. This
        // covers envelope-less rows; move_thread also rewrites stored
        // envelopes so search/label filters see the same state.
        if let Some(target) = &self.moved_to {
            let is_folder_tag = |id: &str| {
                matches!(
                    id.to_ascii_uppercase().as_str(),
                    "INBOX" | "SENT" | "DRAFT" | "DRAFTS" | "SPAM" | "TRASH" | "BIN" | "ARCHIVE"
                )
            };
            parsed.tags.retain(|tag| !is_folder_tag(&tag.id));
            let target_upper = target.to_ascii_uppercase();
            let display = match target_upper.as_str() {
                "INBOX" => "Inbox",
                "SENT" => "Sent",
                "DRAFT" => "Draft",
                "SPAM" => "Spam",
                "TRASH" => "Trash",
                "ARCHIVE" => "Archive",
                other => other,
            };
            parsed
                .tags
                .push(mail_core::Tag::system(target.clone(), display));
        }
        // Flag columns are authoritative on read-back (audit R2 P1-8):
        // other-client flag flips update only columns (update_flags_at),
        // so STARRED/IMPORTANT tags are derived from flagged/important
        // here in both directions — this also fixes toggleStar's
        // tag-based flip direction after an other-client star/unstar.
        if self.flagged {
            if !parsed
                .tags
                .iter()
                .any(|tag| tag.id.eq_ignore_ascii_case("STARRED"))
            {
                parsed
                    .tags
                    .push(mail_core::Tag::system("STARRED", "STARRED"));
            }
        } else {
            parsed
                .tags
                .retain(|tag| !tag.id.eq_ignore_ascii_case("STARRED") && tag.id != "\\Flagged");
        }
        if self.important {
            if !parsed
                .tags
                .iter()
                .any(|tag| tag.id.eq_ignore_ascii_case("IMPORTANT"))
            {
                parsed
                    .tags
                    .push(mail_core::Tag::system("IMPORTANT", "IMPORTANT"));
            }
        } else {
            parsed
                .tags
                .retain(|tag| !tag.id.eq_ignore_ascii_case("IMPORTANT") && tag.id != "$Important");
        }
        if let Some(blob) = blob {
            if let Some(html) = &blob.processed_html {
                parsed.processed_html = html.clone();
            }
            if let Some(text) = &blob.body_text {
                if parsed.decoded_body.is_none() {
                    parsed.decoded_body = Some(text.clone());
                }
                if parsed.body.is_empty() {
                    parsed.body = text.clone();
                }
            }
        } else if let Some(text) = &self.body_text {
            if parsed.body.is_empty() {
                parsed.body = text.clone();
            }
        }
        Ok(parsed)
    }
}

/// One message reference inside a StoredThreadSummary v1 snapshot
/// (threads.summary_json): the message id plus its draft state at snapshot
/// time, mirroring docs/DATA_CONTRACTS.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredThreadMessageRef {
    /// Stable message id.
    pub id: String,
    /// Whether the message was a draft when the snapshot was taken.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub is_draft: Option<bool>,
}

/// StoredThreadSummary v1: the body-free snapshot stored in
/// threads.summary_json and documented in docs/DATA_CONTRACTS.md as
/// { v, latest, messages: [{ id, isDraft }] }. This shape coexists with a
/// serialized ThreadListSummary in the same column: writers may store
/// either shape, and readers accept both (see Storage::upsert_thread_summary_json
/// and the list path in messages.rs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredThreadSummary {
    /// Snapshot format version; v1 is the only version defined so far.
    pub v: u32,
    /// Latest non-draft message (bodies stripped by from_thread).
    pub latest: ParsedMessage,
    /// Every message in the thread at snapshot time, oldest first.
    pub messages: Vec<StoredThreadMessageRef>,
}

impl StoredThreadSummary {
    /// The only StoredThreadSummary version defined by the contract.
    pub const VERSION_V1: u32 = 1;

    /// Builds a v1 snapshot from a full thread: latest is the last
    /// non-draft message with bodies stripped, and messages lists every
    /// message id with its draft state. Returns None when the thread has
    /// no usable latest message (empty or draft-only).
    pub fn from_thread(thread: &ThreadResponse) -> Option<StoredThreadSummary> {
        let latest_source = match &thread.latest {
            Some(latest) => latest.clone(),
            None => thread
                .messages
                .iter()
                .rev()
                .find(|message| !message.is_draft_message())
                .cloned()?,
        };
        if latest_source.id.is_empty() {
            return None;
        }
        let mut latest = latest_source;
        latest.body = String::new();
        latest.processed_html = String::new();
        latest.blob_url = String::new();
        latest.decoded_body = None;
        latest.attachments = None;
        Some(StoredThreadSummary {
            v: StoredThreadSummary::VERSION_V1,
            latest,
            messages: thread
                .messages
                .iter()
                .map(|message| StoredThreadMessageRef {
                    id: message.id.clone(),
                    is_draft: message.is_draft,
                })
                .collect(),
        })
    }

    /// Projects this snapshot to a body-free ThreadListSummary for
    /// mail.list, taking labels and mutable counters (unread, total
    /// replies, draft presence) from the live thread so a snapshot never
    /// wins over current message rows for that state.
    pub fn to_list_summary(&self, live: &ThreadResponse) -> ThreadListSummary {
        let mut latest = self.latest.clone();
        latest.body = String::new();
        latest.processed_html = String::new();
        latest.blob_url = String::new();
        latest.decoded_body = None;
        latest.attachments = None;
        let is_group_thread = latest.recipient_count() > 1;
        ThreadListSummary {
            latest,
            labels: live.labels.clone(),
            has_unread: live.has_unread,
            total_replies: live.total_replies,
            has_draft: live
                .messages
                .iter()
                .any(|message| message.is_draft_message()),
            is_group_thread,
        }
    }
}
/// A stored draft. payload is the full CreateDraftData; the column copy of
/// thread_id/account_id supports per-account and per-thread listing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DraftRecord {
    /// Stable draft identifier.
    pub id: String,
    /// Owning account identifier.
    pub account_id: String,
    /// Thread the draft belongs to, when it is a reply draft.
    #[serde(default)]
    pub thread_id: Option<String>,
    /// Full draft payload.
    pub payload: CreateDraftData,
    /// ISO 8601 last-update timestamp. Empty means "fill in on upsert".
    #[serde(default)]
    pub updated_at: String,
    /// Stable RFC Message-ID of this draft's IMAP Drafts server copy
    /// (migration 0011). None until the draft is first uploaded or
    /// adopted from a server draft message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_message_id: Option<String>,
}

/// One row of the labels table (migration 0004): a persistent user (or
/// reserved system) label for one account. color is the optional
/// {backgroundColor, textColor} pair the UI renders label chips with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelRecord {
    /// Stable label identifier.
    pub id: String,
    /// Owning account identifier.
    pub account_id: String,
    /// Display name.
    pub name: String,
    /// Optional chip colors.
    #[serde(default)]
    pub color: Option<LabelColor>,
    /// Label kind: "user" or "system".
    #[serde(rename = "type", default = "default_label_type")]
    pub r#type: String,
    /// ISO 8601 creation timestamp. Empty means "fill in on upsert".
    #[serde(default)]
    pub created_at: String,
    /// ISO 8601 last-update timestamp. Empty means "fill in on upsert".
    #[serde(default)]
    pub updated_at: String,
}

fn default_label_type() -> String {
    "user".to_string()
}

impl LabelRecord {
    /// Creates a user label record with empty timestamps (filled by the
    /// storage layer on upsert).
    pub fn new(
        id: impl Into<String>,
        account_id: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        LabelRecord {
            id: id.into(),
            account_id: account_id.into(),
            name: name.into(),
            color: None,
            r#type: "user".to_string(),
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

/// One row of the notes table (migration 0005): a free-text note pinned
/// to a thread for one account. sort_order is the column behind the wire
/// field upstream calls "order" (ORDER is a SQL keyword); color is a
/// palette name such as "default" or "amber", not a hex value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteRecord {
    /// Stable note identifier.
    pub id: String,
    /// Owning account identifier.
    pub account_id: String,
    /// Thread the note belongs to (no FK: messages are authoritative).
    pub thread_id: String,
    /// Note body text.
    pub content: String,
    /// Palette color name; empty means "default" on upsert.
    #[serde(default = "default_note_color")]
    pub color: String,
    /// Whether the note is pinned above the unpinned notes.
    #[serde(default)]
    pub is_pinned: bool,
    /// Sort position within the thread (wire field "order").
    #[serde(rename = "order", default)]
    pub sort_order: i64,
    /// ISO 8601 creation timestamp. Empty means "fill in on upsert".
    #[serde(default)]
    pub created_at: String,
    /// ISO 8601 last-update timestamp. Empty means "fill in on upsert".
    #[serde(default)]
    pub updated_at: String,
}

fn default_note_color() -> String {
    "default".to_string()
}

impl NoteRecord {
    /// Creates an unpinned note in the default color with sort_order 0
    /// and empty timestamps (filled by the storage layer on upsert).
    pub fn new(
        id: impl Into<String>,
        account_id: impl Into<String>,
        thread_id: impl Into<String>,
        content: impl Into<String>,
    ) -> Self {
        NoteRecord {
            id: id.into(),
            account_id: account_id.into(),
            thread_id: thread_id.into(),
            content: content.into(),
            color: default_note_color(),
            is_pinned: false,
            sort_order: 0,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

/// One entry of a notes reorder batch: the new sort position for a note
/// and, when present, its new pinned flag. Mirrors the upstream
/// updateManyNotes payload ({id, order, isPinned?}).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteReorderUpdate {
    /// Note identifier.
    pub id: String,
    /// New sort position (wire field "order").
    #[serde(rename = "order")]
    pub order: i64,
    /// New pinned flag, or None to leave the stored flag untouched.
    #[serde(default)]
    pub is_pinned: Option<bool>,
}

/// One row of the email_templates table (migration 0005): a named,
/// reusable draft skeleton for one account. Recipient lists are stored
/// as JSON string arrays; None serializes to SQL NULL and back to null
/// on the wire, matching upstream.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TemplateRecord {
    /// Stable template identifier.
    pub id: String,
    /// Owning account identifier.
    pub account_id: String,
    /// Display name, unique per account (case-insensitive on upsert).
    pub name: String,
    /// Subject line skeleton, when set.
    #[serde(default)]
    pub subject: Option<String>,
    /// Body skeleton (HTML), when set.
    #[serde(default)]
    pub body: Option<String>,
    /// Default To recipients, when set.
    #[serde(default)]
    pub to: Option<Vec<String>>,
    /// Default Cc recipients, when set.
    #[serde(default)]
    pub cc: Option<Vec<String>>,
    /// Default Bcc recipients, when set.
    #[serde(default)]
    pub bcc: Option<Vec<String>>,
    /// ISO 8601 creation timestamp. Empty means "fill in on upsert".
    #[serde(default)]
    pub created_at: String,
    /// ISO 8601 last-update timestamp. Empty means "fill in on upsert".
    #[serde(default)]
    pub updated_at: String,
}

impl TemplateRecord {
    /// Creates an empty template skeleton with empty timestamps (filled
    /// by the storage layer on upsert).
    pub fn new(
        id: impl Into<String>,
        account_id: impl Into<String>,
        name: impl Into<String>,
    ) -> Self {
        TemplateRecord {
            id: id.into(),
            account_id: account_id.into(),
            name: name.into(),
            subject: None,
            body: None,
            to: None,
            cc: None,
            bcc: None,
            created_at: String::new(),
            updated_at: String::new(),
        }
    }
}

/// One row of the offline outbox queue. payload_json is the serialized
/// outgoing message (or any caller-defined JSON document).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OutboxEntry {
    /// Autoincrement row id; insertion order tie-breaker.
    pub id: i64,
    /// JSON payload to send.
    pub payload_json: String,
    /// Queue state: held (undo-send window), queued, sending, failed,
    /// uncertain, sent, dead, or restored. `sending` is claimed before any SMTP attempt;
    /// `uncertain` means the outcome is unknown (ambiguous SMTP
    /// failure or crash while sending) and must never auto-retry.
    pub state: String,
    /// Owning account for account-scoped listing/recovery. None for
    /// legacy bare payloads whose account cannot be proven.
    #[serde(default)]
    pub account_id: Option<String>,
    /// Payload kind: "send", "move", or "flagStore" (derived from the
    /// payload when NULL on legacy rows).
    #[serde(default)]
    pub kind: Option<String>,
    /// Draft consumed by this send, when it originated from one. The
    /// draft row is kept until the send is confirmed so a failed send
    /// stays editable.
    #[serde(default)]
    pub source_draft_id: Option<String>,
    /// Stable RFC 5322 Message-ID assigned at enqueue/first attempt.
    #[serde(default)]
    pub message_id: Option<String>,
    /// Last failure/ambiguity detail (bounded, secret-free), when set.
    #[serde(default)]
    pub error: Option<String>,
    /// ISO 8601 time the current `sending` claim started, when claimed.
    #[serde(default)]
    pub sending_started_at: Option<String>,
    /// CreateDraftData snapshot captured at enqueue so a failed send
    /// can be restored to an editable draft (with attachments) even
    /// if the source draft row is gone.
    #[serde(default)]
    pub draft_snapshot_json: Option<String>,
    /// Number of failed delivery attempts so far.
    pub attempts: u32,
    /// ISO 8601 earliest time the entry may be retried, when scheduled.
    #[serde(default)]
    pub next_attempt_at: Option<String>,
    /// ISO 8601 enqueue timestamp.
    pub created_at: String,
}

impl OutboxEntry {
    /// Parses payload_json as a generic JSON value.
    pub fn payload_value(&self) -> StorageResult<serde_json::Value> {
        Ok(serde_json::from_str(&self.payload_json)?)
    }

    /// Parses payload_json as a typed value.
    pub fn payload<T: serde::de::DeserializeOwned>(&self) -> StorageResult<T> {
        Ok(serde_json::from_str(&self.payload_json)?)
    }
}

/// One prepared message in a transactional sync-ingest batch (E-06).
#[derive(Debug, Clone, Default)]
pub struct IngestMessage {
    /// Envelope row to upsert.
    pub record: MessageRecord,
    /// Raw MIME bytes, when cacheable (<= MAX_CACHED_MESSAGE_BYTES).
    pub raw_mime: Option<Vec<u8>>,
    /// Sanitized HTML body part.
    pub processed_html: Option<String>,
    /// Plain-text body part.
    pub body_text: Option<String>,
    /// Queue the thread as new mail when the message is newly created.
    pub queue_new_mail: bool,
}

/// One page of merged cross-account inbox rows (E-18): each row carries
/// its owning connection id plus the normal listed thread, and the opaque
/// keyset cursor for the next page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedInboxPage {
    /// (connection_id, listed thread) rows in merged newest-first order.
    pub rows: Vec<(String, mail_core::ListedThread)>,
    /// Opaque keyset cursor for the next page, when more rows exist.
    pub next_page_token: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_core::{Participant, Tag};

    #[test]
    fn record_from_parsed_and_back_round_trip() {
        let parsed = ParsedMessage {
            id: "inbox1-101".to_string(),
            title: "Alice".to_string(),
            subject: "Hello".to_string(),
            tags: vec![Tag::system("INBOX", "Inbox")],
            sender: Participant::new("Alice", "alice@example.com"),
            to: vec![Participant::from_email("me@example.com")],
            received_on: "2026-01-01T10:00:00Z".to_string(),
            unread: true,
            body: "plain".to_string(),
            processed_html: "<p>plain</p>".to_string(),
            message_id: Some("<m1@x>".to_string()),
            ..ParsedMessage::default()
        };
        let record = MessageRecord::from_parsed("acc-1", "mb-1", "thread-a", 101, &parsed)
            .expect("from_parsed");
        assert_eq!(record.sender_email.as_deref(), Some("alice@example.com"));
        assert_eq!(record.body_text.as_deref(), Some("plain"));

        let back = record.to_parsed_message(None).expect("to_parsed");
        assert_eq!(back.to, parsed.to);
        assert_eq!(back.sender, parsed.sender);
        assert_eq!(back.processed_html, "<p>plain</p>");
        assert!(back.unread);

        // Mutating the column flips read-back state without touching JSON.
        let mut record2 = record;
        record2.unread = false;
        assert!(!record2.to_parsed_message(None).expect("read").unread);
    }

    #[test]
    fn minimal_message_synthesizes_parsed() {
        let record = MessageRecord {
            id: "m9".to_string(),
            sender_email: Some("bob@example.com".to_string()),
            received_at: "2026-01-02T00:00:00Z".to_string(),
            thread_id: "t9".to_string(),
            body_text: Some("hi".to_string()),
            draft: true,
            ..MessageRecord::default()
        };
        let parsed = record.to_parsed_message(None).expect("synthesize");
        assert_eq!(parsed.sender.email, "bob@example.com");
        assert_eq!(parsed.body, "hi");
        assert_eq!(parsed.is_draft, Some(true));
        assert_eq!(parsed.thread_id.as_deref(), Some("t9"));
    }
    #[test]
    fn draft_column_wins_over_stale_envelope() {
        // Envelope says draft, column says sent: the wire message must not
        // resurrect isDraft (envelope-only resync keeps the old JSON).
        let mut draft = ParsedMessage {
            id: "m1".to_string(),
            received_on: "2026-01-01T00:00:00Z".to_string(),
            is_draft: Some(true),
            ..ParsedMessage::default()
        };
        draft.subject = "hi".to_string();
        let mut record =
            MessageRecord::from_parsed("acc-1", "mb-1", "t-1", 1, &draft).expect("record");
        assert!(record.draft);
        record.draft = false;
        let wire = record.to_parsed_message(None).expect("wire");
        assert_eq!(wire.is_draft, None);
    }

    #[test]
    fn stored_thread_summary_v1_round_trip() {
        let message = ParsedMessage {
            id: "m1".to_string(),
            body: "full body".to_string(),
            is_draft: Some(false),
            ..ParsedMessage::default()
        };
        let thread = ThreadResponse {
            messages: vec![message.clone()],
            latest: Some(message.clone()),
            has_unread: true,
            total_replies: 1,
            labels: vec![],
            is_latest_draft: Some(false),
        };
        let stored = StoredThreadSummary::from_thread(&thread).expect("snapshot");
        assert_eq!(stored.v, 1);
        assert_eq!(stored.latest.body, "", "snapshot latest is body-free");
        let json = serde_json::to_string(&stored).expect("json");
        assert!(json.contains("\"v\":1"), "{json}");
        assert!(json.contains("\"isDraft\":false"), "{json}");
        let back: StoredThreadSummary = serde_json::from_str(&json).expect("parse");
        assert_eq!(back, stored);
        let summary = back.to_list_summary(&thread);
        assert_eq!(summary.latest.id, "m1");
        assert_eq!(summary.latest.body, "");
        assert!(summary.has_unread);
    }
}
