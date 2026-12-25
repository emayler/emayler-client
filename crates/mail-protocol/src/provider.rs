//! Provider abstraction mirroring upstream MailManager (driver/types.ts).
//!
//! The full IMAP implementation of this trait lives in the next crate
//! (mail-sync). Here we define the trait, capability flags, and the
//! registry that selects an implementation per account. Non-IMAP
//! providers (gmail / microsoft) are stubs: they need OAuth
//! client credentials, and OpenMayl ships no first-party OAuth client ids;
//! IMAP app-passwords work for every provider in the meantime.

use crate::categorize::MailCategory;
use async_trait::async_trait;
use mail_core::{
    AccountSummary, Attachment, CreateDraftData, Label, ListThreadsRequest, ListThreadsResponse,
    OutgoingMessage, ThreadResponse,
};
use std::time::Duration;

/// Errors returned by MailProvider implementations.
#[derive(Debug, thiserror::Error)]
pub enum ProviderError {
    /// The provider exists but this operation is not implemented yet
    /// (for example the mail-sync IMAP engine is not wired up).
    #[error("not implemented: {0}")]
    Unimplemented(String),
    /// The provider cannot run until an external blocker clears (OAuth
    /// client registration). The message names the blocker.
    #[error("blocked: {0}")]
    Blocked(String),
    /// Authentication failed; the user must re-authenticate.
    #[error("authentication failed: {0}")]
    AuthFailed(String),
    /// Transport/connection failure.
    #[error("connection error: {0}")]
    Connection(String),
    /// Caller supplied invalid input.
    #[error("invalid input: {0}")]
    InvalidInput(String),
    /// The requested entity does not exist.
    #[error("not found: {0}")]
    NotFound(String),
    /// Server/protocol-level failure.
    #[error("protocol error: {0}")]
    Protocol(String),
}

impl From<crate::error::ProtocolError> for ProviderError {
    fn from(err: crate::error::ProtocolError) -> Self {
        match err {
            crate::error::ProtocolError::Auth(msg) => ProviderError::AuthFailed(msg),
            crate::error::ProtocolError::Connection(msg)
            | crate::error::ProtocolError::Timeout(msg)
            | crate::error::ProtocolError::Io(msg) => ProviderError::Connection(msg),
            crate::error::ProtocolError::PlaintextRefused => {
                ProviderError::Protocol("plaintext transport refused by policy".to_string())
            }
            crate::error::ProtocolError::Unsupported(msg) => ProviderError::Protocol(msg),
            crate::error::ProtocolError::InvalidInput(msg) => ProviderError::InvalidInput(msg),
            other => ProviderError::Protocol(other.to_string()),
        }
    }
}

/// Result alias for provider operations.
pub type ProviderResult<T> = std::result::Result<T, ProviderError>;

/// One label count row (upstream count() entries).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LabelCount {
    /// Message/thread count for the label, when known.
    pub count: Option<u64>,
    /// Display label text, when the provider supplies one.
    pub label: Option<String>,
    /// Label id (for example "INBOX" or an F_ folder id).
    pub label_id: String,
}

/// Result of one sync pass (upstream syncMailbox).
#[derive(Debug, Clone, Copy, Default)]
pub struct SyncReport {
    /// True when the mailbox is fully caught up.
    pub complete: bool,
    /// Messages fetched during this pass.
    pub fetched: u32,
}

/// IDLE wait outcome (upstream waitForInboxChange).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxChange {
    /// New mail arrived.
    Changed,
    /// The wait elapsed with no change.
    Timeout,
    /// The server cannot push (no IDLE support).
    Unsupported,
}

/// Feature flags describing how a provider stores labels and pushes.
#[derive(Debug, Clone, Copy, Default)]
pub struct ProviderCapabilities {
    /// Labels are real folders (moving a message changes its folder).
    pub labels_as_folders: bool,
    /// Tag labels via IMAP keywords without moving messages.
    pub keyword_tags: bool,
    /// CONDSTORE/QRESYNC incremental sync support.
    pub condstore: bool,
    /// IDLE push support.
    pub qresync_idle: bool,
    /// Header-derived Personal/Promotions/Updates categories.
    pub categories: bool,
    /// Any push notification mechanism at all.
    pub push: bool,
}

/// Mail provider trait: the Rust mirror of upstream MailManager
/// (apps/server/src/lib/driver/types.ts, docs/DATA_CONTRACTS.md).
/// Object-safe via async-trait so ProviderRegistry can box providers.
#[async_trait]
pub trait MailProvider: Send + Sync {
    /// Fetches one thread by id.
    async fn get_thread(&self, thread_id: &str) -> ProviderResult<ThreadResponse>;
    /// Lists threads in a folder/search page.
    async fn list_threads(
        &self,
        request: ListThreadsRequest,
    ) -> ProviderResult<ListThreadsResponse>;
    /// Counts per label.
    async fn count(&self) -> ProviderResult<Vec<LabelCount>>;
    /// Marks threads read.
    async fn mark_read(&self, thread_ids: &[String]) -> ProviderResult<()>;
    /// Marks threads unread.
    async fn mark_unread(&self, thread_ids: &[String]) -> ProviderResult<()>;
    /// Adds/removes labels on threads (folders and/or keyword tags,
    /// depending on the provider).
    async fn modify_labels(
        &self,
        ids: &[String],
        add_labels: &[String],
        remove_labels: &[String],
    ) -> ProviderResult<()>;
    /// Lists user labels.
    async fn get_user_labels(&self) -> ProviderResult<Vec<Label>>;
    /// Creates a label. kind is "tag" (keyword) or "folder" where the
    /// provider distinguishes them (IMAP); ignored elsewhere.
    async fn create_label(
        &self,
        name: &str,
        color: Option<mail_core::LabelColor>,
        kind: Option<&str>,
    ) -> ProviderResult<()>;
    /// Renames/recolors a label.
    async fn update_label(
        &self,
        id: &str,
        name: &str,
        color: Option<mail_core::LabelColor>,
    ) -> ProviderResult<()>;
    /// Deletes a label.
    async fn delete_label(&self, id: &str) -> ProviderResult<()>;
    /// Fetches one attachment body (base64), when present.
    async fn get_attachment(
        &self,
        message_id: &str,
        attachment_id: &str,
    ) -> ProviderResult<Option<String>>;
    /// Lists attachments on one message.
    async fn get_message_attachments(&self, message_id: &str) -> ProviderResult<Vec<Attachment>>;
    /// Deletes threads (moves to trash / expunges per provider policy).
    async fn delete_threads(&self, thread_ids: &[String]) -> ProviderResult<()>;
    /// Creates a draft, returning its id.
    async fn create_draft(&self, data: &CreateDraftData) -> ProviderResult<String>;
    /// Fetches a draft as CreateDraftData-shaped payload.
    async fn get_draft(&self, id: &str) -> ProviderResult<CreateDraftData>;
    /// Deletes a draft.
    async fn delete_draft(&self, id: &str) -> ProviderResult<()>;
    /// Sends a draft.
    async fn send_draft(&self, id: &str, data: &OutgoingMessage) -> ProviderResult<()>;
    /// Sends a fresh message, returning the provider message id when known
    /// (upstream MailManager.create).
    async fn send_message(&self, data: &OutgoingMessage) -> ProviderResult<Option<String>>;
    /// Releases open protocol connections.
    async fn dispose(&self) -> ProviderResult<()>;
    /// Runs one bounded sync pass (IMAP pull providers).
    async fn sync_mailbox(&self, refresh_folders: bool) -> ProviderResult<SyncReport>;
    /// Waits for an inbox change up to max_duration (IMAP IDLE).
    async fn wait_for_inbox_change(&self, max_duration: Duration) -> ProviderResult<InboxChange>;
    /// Overrides a thread category (AI/user refinement).
    async fn set_thread_category(
        &self,
        thread_id: &str,
        category: MailCategory,
        source: &str,
    ) -> ProviderResult<bool>;
    /// Drains the pending thread-change queue (up to limit ids).
    async fn pending_thread_changes(&self, limit: usize) -> ProviderResult<Vec<String>>;
    /// Acknowledges thread changes as consumed.
    async fn ack_thread_changes(&self, thread_ids: &[String]) -> ProviderResult<()>;

    /// Provider feature flags.
    fn capabilities(&self) -> ProviderCapabilities;
}

macro_rules! stub_provider {
    ($name:ident, $kind:expr, $variant:ident, $msg:literal) => {
        #[doc = concat!("Stub ", $kind, " provider. See module docs.")]
        pub struct $name;

        #[async_trait]
        impl MailProvider for $name {
            async fn get_thread(&self, _thread_id: &str) -> ProviderResult<ThreadResponse> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn list_threads(
                &self,
                _request: ListThreadsRequest,
            ) -> ProviderResult<ListThreadsResponse> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn count(&self) -> ProviderResult<Vec<LabelCount>> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn mark_read(&self, _thread_ids: &[String]) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn mark_unread(&self, _thread_ids: &[String]) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn modify_labels(
                &self,
                _ids: &[String],
                _add_labels: &[String],
                _remove_labels: &[String],
            ) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn get_user_labels(&self) -> ProviderResult<Vec<Label>> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn create_label(
                &self,
                _name: &str,
                _color: Option<mail_core::LabelColor>,
                _kind: Option<&str>,
            ) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn update_label(
                &self,
                _id: &str,
                _name: &str,
                _color: Option<mail_core::LabelColor>,
            ) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn delete_label(&self, _id: &str) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn get_attachment(
                &self,
                _message_id: &str,
                _attachment_id: &str,
            ) -> ProviderResult<Option<String>> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn get_message_attachments(
                &self,
                _message_id: &str,
            ) -> ProviderResult<Vec<Attachment>> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn delete_threads(&self, _thread_ids: &[String]) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn create_draft(&self, _data: &CreateDraftData) -> ProviderResult<String> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn get_draft(&self, _id: &str) -> ProviderResult<CreateDraftData> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn delete_draft(&self, _id: &str) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn send_draft(&self, _id: &str, _data: &OutgoingMessage) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn send_message(
                &self,
                _data: &OutgoingMessage,
            ) -> ProviderResult<Option<String>> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn dispose(&self) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn sync_mailbox(&self, _refresh_folders: bool) -> ProviderResult<SyncReport> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn wait_for_inbox_change(
                &self,
                _max_duration: Duration,
            ) -> ProviderResult<InboxChange> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn set_thread_category(
                &self,
                _thread_id: &str,
                _category: MailCategory,
                _source: &str,
            ) -> ProviderResult<bool> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn pending_thread_changes(&self, _limit: usize) -> ProviderResult<Vec<String>> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            async fn ack_thread_changes(&self, _thread_ids: &[String]) -> ProviderResult<()> {
                Err(ProviderError::$variant($msg.to_string()))
            }
            fn capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities::default()
            }
        }
    };
}

stub_provider!(
    ImapProviderPlaceholder,
    "IMAP (engine lands in mail-sync)",
    Unimplemented,
    "IMAP provider engine lives in mail-sync (not yet wired)"
);
stub_provider!(
    GmailProviderPlaceholder,
    "Gmail (OAuth-blocked)",
    Blocked, "Gmail provider BLOCKED on OAuth client registration (no first-party client id shipped); use IMAP with an app password"
);
stub_provider!(
    MicrosoftProviderPlaceholder,
    "Microsoft (OAuth-blocked)",
    Blocked, "Microsoft provider BLOCKED on OAuth client registration (no first-party client id shipped); use IMAP with an app password"
);
/// IMAP capability flags (labels as folders + keyword tags, CONDSTORE/
/// QRESYNC incremental sync, IDLE push, header categories). Reported by
/// the mail-sync engine once wired; the placeholder advertises the same.
pub fn imap_capabilities() -> ProviderCapabilities {
    ProviderCapabilities {
        labels_as_folders: true,
        keyword_tags: true,
        condstore: true,
        qresync_idle: true,
        categories: true,
        push: true,
    }
}

/// Selects the MailProvider implementation for an account.
pub struct ProviderRegistry;

impl ProviderRegistry {
    /// Returns the provider for this account summary. IMAP (including
    /// OpenMayl and any other preset) resolves to the mail-sync placeholder
    /// in this crate; the real engine plugs in from mail-sync. Gmail and
    /// Microsoft are blocked.
    pub fn for_account(account: &AccountSummary) -> Box<dyn MailProvider> {
        match account.provider_id.as_str() {
            "gmail" => Box::new(GmailProviderPlaceholder),
            "microsoft" => Box::new(MicrosoftProviderPlaceholder),
            _ => Box::new(ImapProviderPlaceholder),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_selects_stub_kinds() {
        let gmail = AccountSummary {
            provider_id: "gmail".to_string(),
            ..AccountSummary::default()
        };
        let provider = ProviderRegistry::for_account(&gmail);
        assert!(!provider.capabilities().labels_as_folders);

        let imap = AccountSummary {
            provider_id: "imap".to_string(),
            ..AccountSummary::default()
        };
        let provider = ProviderRegistry::for_account(&imap);
        let caps = imap_capabilities();
        assert!(
            caps.labels_as_folders
                && caps.keyword_tags
                && caps.condstore
                && caps.qresync_idle
                && caps.categories
                && caps.push
        );
        assert!(!provider.capabilities().push);
    }

    #[test]
    fn protocol_timeout_maps_to_connection_error() {
        let err = ProviderError::from(crate::error::ProtocolError::Timeout("imap deadline".into()));
        assert!(
            matches!(err, ProviderError::Connection(ref msg) if msg == "imap deadline"),
            "{err:?}"
        );
    }

    #[tokio::test]
    async fn stubs_report_blocked_or_unimplemented() {
        let gmail = AccountSummary {
            provider_id: "gmail".to_string(),
            ..AccountSummary::default()
        };
        let provider = ProviderRegistry::for_account(&gmail);
        let err = provider.get_thread("t1").await.expect_err("blocked");
        assert!(matches!(err, ProviderError::Blocked(_)), "{:?}", err);

        let imap = AccountSummary {
            provider_id: "imap".to_string(),
            ..AccountSummary::default()
        };
        let provider = ProviderRegistry::for_account(&imap);
        let err = provider.count().await.expect_err("unimplemented");
        assert!(matches!(err, ProviderError::Unimplemented(_)), "{:?}", err);
    }
}
