//! Core domain types for the OpenMayl Rust engine.
//!
//! Pure domain types with no I/O, protocol, or storage dependencies. The JSON
//! shapes produced by these types match upstream tRPC responses
//! exactly (see docs/DATA_CONTRACTS.md): fields are camelCase, upstream
//! optional fields are omitted when `None`, and upstream nullable fields
//! serialize as JSON `null` when `None`.

/// Account-related types.
pub mod account;
/// Attachment types shared by parsed messages, drafts, and outgoing mail.
pub mod attachment;
/// Mail category types.
pub mod category;
/// Draft creation payloads and outgoing message types.
pub mod draft;
/// Core error type.
pub mod error;
/// Folder and mailbox types.
pub mod folder;
/// Label and tag types.
pub mod label;
/// Parsed message and participant types.
pub mod message;
/// Thread response, thread-list summary, and list-threads types.
pub mod thread;

pub use account::AccountSummary;
pub use attachment::{Attachment, DraftAttachment, HeaderPair};
pub use category::Category;
pub use draft::{CreateDraftData, OutgoingMessage};
pub use error::CoreError;
pub use folder::{Folder, Mailbox};
pub use label::{Label, LabelColor, LabelRef, Tag, ThreadLabel};
pub use message::{ParsedMessage, Participant};
pub use thread::{
    ListThreadsRequest, ListThreadsResponse, ListedThread, ThreadListSummary, ThreadResponse,
};
