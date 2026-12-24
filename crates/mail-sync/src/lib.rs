//! Synchronization engine: incremental sync, UIDVALIDITY tracking, IDLE, backoff, offline mutation queue.
//!
//! - engine: SyncEngine (upstream ImapSyncEngine port) over a Transport
//!   trait, plus the in-memory MockTransport for tests.
//! - watcher: per-account IDLE loop with reconnect backoff and polling
//!   fallback, emitting SyncEvents.
//! - outbox: offline outgoing queue drainer (SMTP + Sent APPEND,
//!   retry backoff, dead-lettering).
//! - manager: SyncManager orchestration (watchers, outbox loop,
//!   sync_now, sync_status) and the production ImapConnection adapter.

pub mod aliases;
/// Sync engine, Transport trait, and MockTransport.
pub mod engine;
/// SyncManager orchestration and the ImapConnection adapter.
pub mod manager;
pub mod oauth;
/// Offline outbox worker.
pub mod outbox;
/// IDLE watcher and SyncEvents.
pub mod watcher;

pub use engine::{
    FetchRequest, MockFolder, MockMessage, MockTransport, SyncEngine, SyncError, SyncOptions,
    SyncResult, SyncRunResult, Transport, MAX_CACHED_MESSAGE_BYTES,
};
pub use manager::{
    ImapTransport, ImapTransportFactory, InitialSyncStatus, SyncManager, SyncStatusReport,
    TransportFactory,
};
pub use outbox::{
    classify_send_error, AppendDraftOp, DeleteDraftOp, MessageSender, OutboxJob, OutboxPayload,
    OutboxWorker, ProtocolMessageSender, SendOutcome, APPEND_DRAFT_KIND, DELETE_DRAFT_KIND,
    MAX_OUTBOX_ATTEMPTS, STALE_SENDING_SECS,
};
pub use watcher::{
    backoff_with, reconnect_backoff, AccountStatus, IdleWatcher, NoopEvents, SyncEvents,
    WatcherOptions,
};
