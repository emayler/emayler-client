//! SyncManager: the orchestration surface the Tauri layer uses.
//!
//! Owns one IdleWatcher per account, one global OutboxWorker loop, and
//! the latest SyncStatusReport per account. The production transport
//! factory connects mail-protocol ImapConnection from stored settings
//! plus a keychain secret; tests inject a MockTransport factory.
//! ImapTransport is the adapter that lets the engine depend on the
//! Transport trait instead of async-imap types directly.
//!
//! Adapter adaptations forced by async-imap 0.10 (see
//! mail-protocol/src/imap.rs module docs):
//! - uid_fetch_changed_since is emulated: UID SEARCH the range, fetch
//!   headers with MODSEQ in chunks, keep rows with modseq > since.
//! - uid_fetch_flags uses a header fetch (flags ride along); the
//!   protocol API has no flags-only fetch.
//! - select(read_only=true) is EXAMINE in async-imap; the CONDSTORE
//!   select variant is read-write only there, so highest_modseq comes
//!   from STATUS when EXAMINE does not report it.
//! - append returns AppendInfo with no UID (APPENDUID is discarded);
//!   callers re-search.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use mail_protocol::imap::{
    AppendInfo, AuthSecret, FetchItems, FetchedMessage, IdleOutcome, ImapConnection, QresyncParams,
    SelectInfo, StatusInfo, StoreMode, TlsMode,
};
use mail_security::secrets::{Secret, SecretStore};
use mail_storage::{ImapSettings, Storage};
use serde::Serialize;
use tokio::sync::watch;

use crate::engine::{
    FetchRequest, SyncEngine, SyncError, SyncOptions, SyncResult, SyncRunResult, Transport,
};
use crate::outbox::{MessageSender, OutboxWorker, ProtocolMessageSender};
use crate::watcher::{
    emit_after_pass, online_status, AccountStatus, IdleWatcher, SyncEvents, WatcherOptions,
};

/// Converts a stored account secret into a transport credential.
pub async fn secret_to_auth(
    secret: &Secret,
    settings: &mail_storage::ImapSettings,
) -> SyncResult<AuthSecret> {
    match secret {
        Secret::Password(password) if settings.auth_method == "password" => {
            Ok(AuthSecret::Password(password.clone()))
        }
        Secret::OAuthRefresh { provider, token } => Ok(AuthSecret::OAuth2(
            crate::oauth::access(provider, token, settings).await?,
        )),
        _ => Err(SyncError::Auth),
    }
}

/// Creates connected transports from account settings + credential.
#[async_trait]
pub trait TransportFactory: Send + Sync {
    /// Connects and authenticates one IMAP session.
    async fn connect(
        &self,
        settings: &ImapSettings,
        secret: &AuthSecret,
    ) -> SyncResult<Box<dyn Transport>>;
}

fn imap_tls_mode(settings: &ImapSettings) -> TlsMode {
    if settings.imap_security.eq_ignore_ascii_case("starttls") {
        return TlsMode::StartTls;
    }
    // Dev/test builds only (cargo feature greenmail): allow explicit plaintext
    // against local test servers such as GreenMail. Release builds never enable
    // the feature, so "plain" falls through to TLS and fails the handshake —
    // by design (docs/SECURITY_MODEL.md T4).
    #[cfg(feature = "greenmail")]
    if settings.imap_security.eq_ignore_ascii_case("plain")
        || settings.imap_security.eq_ignore_ascii_case("none")
    {
        tracing::warn!(
            "plaintext IMAP allowed via dev feature for {}",
            settings.imap_host
        );
        return TlsMode::PlainAllowedForTests;
    }
    TlsMode::Tls
}

/// Production factory over mail-protocol ImapConnection.
#[derive(Debug, Default)]
pub struct ImapTransportFactory;

#[async_trait]
impl TransportFactory for ImapTransportFactory {
    async fn connect(
        &self,
        settings: &ImapSettings,
        secret: &AuthSecret,
    ) -> SyncResult<Box<dyn Transport>> {
        let conn = ImapConnection::connect(
            &settings.imap_host,
            settings.imap_port,
            imap_tls_mode(settings),
            &settings.imap_username,
            secret,
        )
        .await?;
        Ok(Box::new(ImapTransport(conn)))
    }
}

/// Resolves settings + secret for an account and connects through the
/// factory. Missing settings are InvalidInput; a missing/unreadable
/// secret is Auth.
pub async fn connect_for_account(
    storage: &Storage,
    secrets: &dyn SecretStore,
    factory: &dyn TransportFactory,
    account_id: &str,
) -> SyncResult<Box<dyn Transport>> {
    let settings = storage.get_imap_settings(account_id)?.ok_or_else(|| {
        SyncError::InvalidInput(format!("no imap settings for account {account_id}"))
    })?;
    let secret = match secrets.get(account_id) {
        Ok(Some(secret)) => secret,
        _ => return Err(SyncError::Auth),
    };
    factory
        .connect(&settings, &secret_to_auth(&secret, &settings).await?)
        .await
}

/// Engine-facing adapter over a real ImapConnection.
pub struct ImapTransport(pub ImapConnection);

#[async_trait]
impl Transport for ImapTransport {
    fn has_capability(&self, name: &str) -> bool {
        self.0.has_capability(name)
    }

    fn is_closed(&self) -> bool {
        !self.0.is_connected()
    }

    async fn list_folders(&mut self) -> SyncResult<Vec<mail_protocol::folders::ListEntry>> {
        Ok(self.0.list_folders().await?)
    }

    async fn status(&mut self, path: &str, items: &[&str]) -> SyncResult<StatusInfo> {
        Ok(self.0.status(path, items).await?)
    }

    async fn select(
        &mut self,
        path: &str,
        read_only: bool,
        qresync: Option<QresyncParams>,
    ) -> SyncResult<SelectInfo> {
        Ok(self.0.select(path, read_only, qresync).await?)
    }

    async fn uid_search(&mut self, criteria: &str) -> SyncResult<Vec<u32>> {
        Ok(self.0.uid_search(criteria).await?)
    }

    async fn uid_fetch(
        &mut self,
        uids: &[u32],
        items: &FetchRequest,
    ) -> SyncResult<Vec<FetchedMessage>> {
        if items.full {
            Ok(self.0.uid_fetch_raw(uids).await?)
        } else {
            let fetch_items = FetchItems {
                header_fields: items.header_fields.clone(),
                include_modseq: items.include_modseq,
            };
            Ok(self.0.uid_fetch_headers(uids, &fetch_items).await?)
        }
    }

    async fn uid_fetch_flags(&mut self, uids: &[u32]) -> SyncResult<Vec<FetchedMessage>> {
        Ok(self
            .0
            .uid_fetch_headers(uids, &FetchItems::default())
            .await?)
    }

    async fn uid_fetch_changed_since(
        &mut self,
        min_uid: u32,
        since_modseq: u64,
    ) -> SyncResult<Vec<FetchedMessage>> {
        // Emulation (see module docs): search the range, fetch with
        // MODSEQ in chunks, keep rows newer than the high-water mark.
        let uids = self.0.uid_search(&format!("UID {min_uid}:*")).await?;
        let mut out = Vec::new();
        for chunk in uids.chunks(200) {
            let items = FetchItems {
                header_fields: FetchRequest::default().header_fields,
                include_modseq: true,
            };
            for fetched in self.0.uid_fetch_headers(chunk, &items).await? {
                if fetched.modseq.is_some_and(|modseq| modseq > since_modseq) {
                    out.push(fetched);
                }
            }
        }
        Ok(out)
    }

    async fn uid_store(
        &mut self,
        uids: &[u32],
        mode: StoreMode,
        flags: &[String],
    ) -> SyncResult<Vec<FetchedMessage>> {
        Ok(self.0.uid_store(uids, mode, flags).await?)
    }

    async fn append(
        &mut self,
        mailbox: &str,
        flags: &[String],
        internal_date: Option<DateTime<Utc>>,
        raw: &[u8],
    ) -> SyncResult<AppendInfo> {
        Ok(self.0.append(mailbox, flags, internal_date, raw).await?)
    }

    async fn create_mailbox(&mut self, name: &str) -> SyncResult<()> {
        Ok(self.0.create_mailbox(name).await?)
    }

    async fn idle(&mut self, duration: Duration) -> IdleOutcome {
        self.0.idle(duration).await
    }
}

/// Nested initial-sync shape of the IPC mail.syncStatus response
/// (apps/client/src-tauri/src/ipc.rs): { stage, complete }.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitialSyncStatus {
    /// "idle" when caught up, "syncing" while a pass is incomplete.
    pub stage: String,
    /// Whether the initial sync has completed.
    pub complete: bool,
}

/// Status report returned by SyncManager::sync_status, shaped like the
/// IPC mail.syncStatus payload:
/// { complete, fetched, foldersChanged, initialSync } plus the
/// manager extras stage / queuedOutbox.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusReport {
    /// "idle" when caught up, "syncing" otherwise.
    pub stage: String,
    /// Whether the last pass left the account fully caught up.
    pub complete: bool,
    /// Messages fetched by the last pass.
    pub fetched: u32,
    /// Outbox entries queued or failed (not yet sent/dead).
    pub queued_outbox: u64,
    /// Permanently dead-lettered outbox entries for this account
    /// (permanent recipient rejections, failed Sent-copy filing, ...).
    pub failed_outbox: u64,
    /// Most recent permanent outbox error text for this account, when any.
    pub last_outbox_error: Option<String>,
    /// Folder paths changed by the last pass.
    pub folders_changed: Vec<String>,
    /// Initial-sync summary (same completeness as the parent report).
    pub initial_sync: InitialSyncStatus,
}

impl SyncStatusReport {
    /// The idle report (matches the pre-engine IPC placeholder shape).
    pub fn idle(queued_outbox: u64) -> SyncStatusReport {
        SyncStatusReport {
            stage: "idle".to_string(),
            complete: true,
            fetched: 0,
            queued_outbox,
            failed_outbox: 0,
            last_outbox_error: None,
            folders_changed: Vec::new(),
            initial_sync: InitialSyncStatus {
                stage: "idle".to_string(),
                complete: true,
            },
        }
    }

    fn from_result(result: &SyncRunResult, queued_outbox: u64) -> SyncStatusReport {
        let stage = if result.complete { "idle" } else { "syncing" };
        SyncStatusReport {
            stage: stage.to_string(),
            complete: result.complete,
            fetched: result.fetched,
            queued_outbox,
            failed_outbox: 0,
            last_outbox_error: None,
            folders_changed: result.folders_changed.clone(),
            initial_sync: InitialSyncStatus {
                stage: stage.to_string(),
                complete: result.complete,
            },
        }
    }
}

struct AccountHandle {
    shutdown: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

/// Orchestration surface for the Tauri layer: per-account watchers, a
/// global outbox loop, one-shot sync_now, and status reporting.
pub struct SyncManager {
    storage: Arc<Storage>,
    engine: Arc<SyncEngine>,
    events: Arc<dyn SyncEvents>,
    secrets: Arc<dyn SecretStore>,
    factory: Arc<dyn TransportFactory>,
    watcher_options: WatcherOptions,
    outbox: Arc<OutboxWorker>,
    accounts: Mutex<HashMap<String, AccountHandle>>,
    outbox_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    outbox_shutdown: watch::Sender<bool>,
    statuses: Mutex<HashMap<String, SyncStatusReport>>,
}

impl SyncManager {
    /// Creates a manager with production transport/sender and default
    /// sync + watcher options.
    pub fn new(
        storage: Arc<Storage>,
        events: Arc<dyn SyncEvents>,
        secrets: Arc<dyn SecretStore>,
    ) -> SyncManager {
        SyncManager::with_components(
            storage,
            events,
            secrets,
            Arc::new(ImapTransportFactory),
            Arc::new(ProtocolMessageSender::new()),
            SyncOptions::default(),
            WatcherOptions::default(),
        )
    }

    /// Creates a manager with an injected transport factory (tests).
    pub fn with_factory(
        storage: Arc<Storage>,
        events: Arc<dyn SyncEvents>,
        secrets: Arc<dyn SecretStore>,
        factory: Arc<dyn TransportFactory>,
    ) -> SyncManager {
        SyncManager::with_components(
            storage,
            events,
            secrets,
            factory,
            Arc::new(ProtocolMessageSender::new()),
            SyncOptions::default(),
            WatcherOptions::default(),
        )
    }

    /// Fully explicit constructor (tests inject mail sender and options).
    pub fn with_components(
        storage: Arc<Storage>,
        events: Arc<dyn SyncEvents>,
        secrets: Arc<dyn SecretStore>,
        factory: Arc<dyn TransportFactory>,
        sender: Arc<dyn MessageSender>,
        sync_options: SyncOptions,
        watcher_options: WatcherOptions,
    ) -> SyncManager {
        let engine = Arc::new(
            SyncEngine::with_options(storage.clone(), sync_options).reporting_to(events.clone()),
        );
        let outbox = Arc::new(OutboxWorker::new(
            storage.clone(),
            secrets.clone(),
            events.clone(),
            sender,
        ));
        let (outbox_shutdown, _) = watch::channel(false);
        SyncManager {
            storage,
            engine,
            events,
            secrets,
            factory,
            watcher_options,
            outbox,
            accounts: Mutex::new(HashMap::new()),
            outbox_task: Mutex::new(None),
            outbox_shutdown,
            statuses: Mutex::new(HashMap::new()),
        }
    }

    /// Starts the watcher (and the global outbox loop) for an account.
    /// Idempotent: adding an already-watched account is a no-op.
    pub fn add_account(&self, account_id: &str) {
        let (shutdown_tx, shutdown_rx) = watch::channel(false);
        let watcher = IdleWatcher::with_options(
            self.storage.clone(),
            self.secrets.clone(),
            self.events.clone(),
            self.factory.clone(),
            self.engine.clone(),
            self.watcher_options,
        );
        let owned = account_id.to_string();
        let mut accounts = self.accounts.lock().unwrap_or_else(|err| err.into_inner());
        if accounts.contains_key(account_id) {
            return;
        }
        let task = tokio::spawn(async move { watcher.run(&owned, shutdown_rx).await });
        accounts.insert(
            account_id.to_string(),
            AccountHandle {
                shutdown: shutdown_tx,
                task,
            },
        );
        drop(accounts);
        self.spawn_outbox_once();
    }

    fn spawn_outbox_once(&self) {
        let mut guard = self
            .outbox_task
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if guard.is_none() {
            let worker = self.outbox.clone();
            let rx = self.outbox_shutdown.subscribe();
            *guard = Some(tokio::spawn(async move { worker.run(rx).await }));
        }
    }

    /// Stops the watcher for an account (does not stop the shared
    /// outbox loop). Unknown accounts are a no-op.
    pub async fn remove_account(&self, account_id: &str) {
        let handle = {
            let mut guard = self.accounts.lock().unwrap_or_else(|err| err.into_inner());
            guard.remove(account_id)
        };
        if let Some(handle) = handle {
            let _ = handle.shutdown.send(true);
            let _ = handle.task.await;
        }
    }

    /// Stops the watcher for an account, waiting at most `timeout` for
    /// a clean exit. Protocol operations are bounded by per-operation
    /// deadlines (see mail-protocol imap.rs), so a watcher normally
    /// exits promptly; if it still exceeds `timeout` the task has
    /// already received shutdown, no longer owns the account slot, and
    /// exits on its own once its current operation finishes. Callers
    /// that must guarantee quiescence before destroying rows keep using
    /// `remove_account`.
    pub async fn remove_account_bounded(&self, account_id: &str, timeout: Duration) {
        let handle = {
            let mut guard = self.accounts.lock().unwrap_or_else(|err| err.into_inner());
            guard.remove(account_id)
        };
        if let Some(handle) = handle {
            let _ = handle.shutdown.send(true);
            if tokio::time::timeout(timeout, handle.task).await.is_err() {
                tracing::warn!(
                    account_id,
                    "watcher did not stop within the timeout; detaching it"
                );
            }
        }
    }

    /// Runs bounded local backfills (summary snapshots, plain-text
    /// repair) for an account; no network or credentials involved.
    pub fn run_local_backfills(&self, account_id: &str) {
        self.engine.run_local_backfills(account_id);
    }

    /// Runs one sync pass for an account on a fresh connection.
    /// Emits new-mail/progress/status events like the watcher does.
    /// When the result is incomplete the caller reschedules (the
    /// watcher loops automatically; sync_now is one pass by design).
    pub async fn sync_now(&self, account_id: &str) -> SyncResult<SyncRunResult> {
        self.events.on_status(account_id, AccountStatus::Syncing);
        let mut report = SyncStatusReport::idle(self.queued_outbox_count());
        report.stage = "syncing".to_string();
        report.complete = false;
        self.set_status(account_id, report);
        let mut transport = match connect_for_account(
            self.storage.as_ref(),
            self.secrets.as_ref(),
            self.factory.as_ref(),
            account_id,
        )
        .await
        {
            Ok(transport) => transport,
            Err(err) => {
                self.events.on_status(
                    account_id,
                    if matches!(err, SyncError::Auth) {
                        AccountStatus::AuthFailed
                    } else {
                        AccountStatus::Offline
                    },
                );
                return Err(err);
            }
        };
        // Manual sync gets the same reconnect semantics as the watcher:
        // refresh folders and force a full reconciliation.
        self.engine.request_reconciliation(account_id);
        let result = self
            .engine
            .run_pass(account_id, transport.as_mut(), true)
            .await;
        match &result {
            Ok(pass) => {
                emit_after_pass(self.events.as_ref(), &self.engine, account_id, pass);
                self.events
                    .on_status(account_id, online_status(&self.storage, account_id));
                let report = SyncStatusReport::from_result(pass, self.queued_outbox_count());
                self.set_status(account_id, report);
            }
            Err(SyncError::Auth) => {
                self.events.on_status(account_id, AccountStatus::AuthFailed);
            }
            Err(_) => {
                self.events.on_status(account_id, AccountStatus::Offline);
            }
        }
        result
    }

    fn set_status(&self, account_id: &str, report: SyncStatusReport) {
        // Short blocking lock: status writes are tiny and must never be
        // dropped on contention (previously try_lock silently discarded).
        let mut guard = self.statuses.lock().unwrap_or_else(|err| err.into_inner());
        guard.insert(account_id.to_string(), report);
    }

    fn queued_outbox_count(&self) -> u64 {
        // Indexed COUNT(*) — never loads outbox payloads.
        self.storage.count_outbox_queued_and_failed().unwrap_or(0)
    }

    /// Latest status report for an account (idle shape before the
    /// first pass), with the live outbox depth filled in. Uses a short
    /// blocking lock so contention never reports a fabricated idle/0
    /// state, and indexed counts so it never scans outbox payloads.
    pub fn sync_status(&self, account_id: &str) -> SyncStatusReport {
        let mut report = {
            let guard = self.statuses.lock().unwrap_or_else(|err| err.into_inner());
            guard.get(account_id).cloned()
        }
        .unwrap_or_else(|| SyncStatusReport::idle(0));
        report.queued_outbox = self.queued_outbox_count();
        report.failed_outbox = self
            .storage
            .count_outbox_for_account_in_state(account_id, "dead")
            .unwrap_or(0);
        report.last_outbox_error = self
            .storage
            .latest_dead_outbox_error(account_id)
            .ok()
            .flatten();
        report
    }

    /// Stops every watcher and the outbox loop.
    pub async fn shutdown(&self) {
        let _ = self.outbox_shutdown.send(true);
        let handles: Vec<AccountHandle> = {
            let mut guard = self.accounts.lock().unwrap_or_else(|err| err.into_inner());
            guard.drain().map(|(_, handle)| handle).collect()
        };
        for handle in handles {
            let _ = handle.shutdown.send(true);
            let _ = handle.task.await;
        }
        let task = {
            let mut guard = self
                .outbox_task
                .lock()
                .unwrap_or_else(|err| err.into_inner());
            guard.take()
        };
        if let Some(task) = task {
            let _ = task.await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{MockTransport, SyncOptions as EngineOptions};
    use crate::watcher::test_support::{
        sample_raw, seeded_secrets, seeded_storage, MockFactory, RecordingEvents,
    };
    use mail_core::{OutgoingMessage, Participant};
    use std::sync::atomic::AtomicUsize;

    fn test_manager(
        storage: Arc<Storage>,
        server: MockTransport,
        options: EngineOptions,
    ) -> (SyncManager, Arc<RecordingEvents>) {
        let events = Arc::new(RecordingEvents::new());
        let factory = Arc::new(MockFactory {
            template: server,
            fail_first: Arc::new(AtomicUsize::new(0)),
            connect_calls: Arc::new(AtomicUsize::new(0)),
        });
        let manager = SyncManager::with_components(
            storage,
            events.clone(),
            seeded_secrets(),
            factory,
            Arc::new(ProtocolMessageSender::new()),
            options,
            crate::watcher::WatcherOptions {
                idle_cycle: Duration::from_millis(10),
                poll_interval: Duration::from_millis(10),
                backoff_base: Duration::from_millis(5),
                backoff_max: Duration::from_millis(20),
                expunge_debounce: Duration::from_millis(5),
            },
        );
        (manager, events)
    }

    /// Factory that reconnects using a shared mutable MockTransport so
    /// tests can change server state between sync_now calls.
    struct SharedMockFactory {
        template: Arc<std::sync::Mutex<MockTransport>>,
    }

    #[async_trait]
    impl TransportFactory for SharedMockFactory {
        async fn connect(
            &self,
            _settings: &ImapSettings,
            _secret: &AuthSecret,
        ) -> SyncResult<Box<dyn Transport>> {
            let template = self
                .template
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .clone();
            Ok(Box::new(template))
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sync_now_runs_a_pass_and_reports_status() {
        let storage = seeded_storage();
        let mut server = MockTransport::new();
        server.add_folder("INBOX", &[]);
        for i in 1..=2u32 {
            let raw = sample_raw(&format!("s{i}@x"), "Manager sync");
            server.deliver("INBOX", &raw, &[]);
        }
        let (manager, events) = test_manager(storage.clone(), server, EngineOptions::default());
        let result = manager.sync_now("acc-1").await.expect("sync_now");
        assert_eq!(result.fetched, 2);
        assert!(result.complete, "result: {result:?}");
        assert_eq!(storage.count_messages("acc-1").expect("count"), 2);
        assert!(events.progress_count() >= 1);
        let status = manager.sync_status("acc-1");
        assert!(status.complete);
        assert_eq!(status.fetched, 2);
        assert_eq!(status.queued_outbox, 0);
        let json = serde_json::to_value(&status).expect("json");
        assert_eq!(json["initialSync"]["stage"], "idle");
        assert_eq!(json["foldersChanged"].as_array().expect("array").len(), 1);
        // Outbox depth is reported live.
        storage
            .enqueue_outgoing(
                &OutgoingMessage {
                    to: vec![Participant::from_email("bob@test.emayl")],
                    subject: "queued".to_string(),
                    body_text: "hi".to_string(),
                    ..OutgoingMessage::default()
                },
                "",
            )
            .expect("enqueue");
        assert_eq!(manager.sync_status("acc-1").queued_outbox, 1);
        manager.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sync_now_requests_reconciliation_like_reconnect() {
        let storage = seeded_storage();
        let mut template = MockTransport::new();
        template.add_folder("INBOX", &[]);
        for i in 1..=2u32 {
            let raw = sample_raw(&format!("m{i}@x"), "Manual reconcile");
            template.deliver("INBOX", &raw, &[]);
        }
        let shared = Arc::new(std::sync::Mutex::new(template));
        let events = Arc::new(RecordingEvents::new());
        let factory = Arc::new(SharedMockFactory {
            template: shared.clone(),
        });
        let manager = SyncManager::with_components(
            storage.clone(),
            events,
            seeded_secrets(),
            factory,
            Arc::new(ProtocolMessageSender::new()),
            EngineOptions {
                flag_rescan_window: 1,
                ..EngineOptions::default()
            },
            crate::watcher::WatcherOptions {
                idle_cycle: Duration::from_millis(10),
                poll_interval: Duration::from_millis(10),
                backoff_base: Duration::from_millis(5),
                backoff_max: Duration::from_millis(20),
                expunge_debounce: Duration::from_millis(5),
            },
        );
        manager.sync_now("acc-1").await.expect("first sync");
        let row = storage
            .message_at("acc-1/INBOX", 1)
            .expect("at")
            .expect("row");
        assert!(row.unread);
        shared
            .lock()
            .expect("lock")
            .set_flags("INBOX", 1, &["\\Seen"]);
        manager.sync_now("acc-1").await.expect("second sync");
        let row = storage
            .message_at("acc-1/INBOX", 1)
            .expect("at")
            .expect("row");
        assert!(
            !row.unread,
            "sync_now reconciled flags beyond the recent window"
        );
        manager.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sync_now_incomplete_passes_resume_on_next_call() {
        let storage = seeded_storage();
        let mut server = MockTransport::new();
        server.add_folder("INBOX", &[]);
        for i in 1..=3u32 {
            let raw = sample_raw(&format!("b{i}@x"), "Budgeted");
            server.deliver("INBOX", &raw, &[]);
        }
        let options = EngineOptions {
            budget: 1,
            batch_size: 1,
            ..EngineOptions::default()
        };
        let (manager, _events) = test_manager(storage.clone(), server, options);
        let mut total = 0u32;
        let mut complete = false;
        for _ in 0..8 {
            let result = manager.sync_now("acc-1").await.expect("pass");
            total += result.fetched;
            complete = result.complete;
            if complete {
                break;
            }
            assert!(!manager.sync_status("acc-1").complete);
        }
        assert!(complete, "eventually complete");
        assert_eq!(total, 3);
        assert_eq!(storage.count_messages("acc-1").expect("count"), 3);
        manager.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sync_status_reports_live_indexed_counts_and_dead_failures() {
        let storage = seeded_storage();
        let mut server = MockTransport::new();
        server.add_folder("INBOX", &[]);
        let (manager, _events) = test_manager(storage.clone(), server, EngineOptions::default());
        let queued = storage
            .enqueue_outgoing(
                &OutgoingMessage {
                    to: vec![Participant::from_email("bob@test.emayl")],
                    subject: "queued".to_string(),
                    body_text: "hi".to_string(),
                    ..OutgoingMessage::default()
                },
                "2026-01-01T00:00:00Z",
            )
            .expect("queued");
        let failed = storage
            .enqueue_outgoing(
                &OutgoingMessage {
                    to: vec![Participant::from_email("bob@test.emayl")],
                    subject: "failed".to_string(),
                    body_text: "hi".to_string(),
                    ..OutgoingMessage::default()
                },
                "2026-01-01T00:00:01Z",
            )
            .expect("failed");
        storage
            .mark_failed_with_error(failed, "2026-01-01T00:00:02Z", Some("temporary"))
            .expect("mark failed");
        let dead = storage
            .enqueue(
                &serde_json::json!({
                    "accountId": "acc-1",
                    "message": OutgoingMessage {
                        to: vec![Participant::from_email("bad@test.emayl")],
                        subject: "dead".to_string(),
                        body_text: "hi".to_string(),
                        ..OutgoingMessage::default()
                    },
                })
                .to_string(),
                "2026-01-01T00:00:03Z",
            )
            .expect("dead");
        storage
            .claim_outbox_entry(dead, "2026-01-01T00:00:04Z")
            .expect("claim")
            .expect("row");
        storage
            .mark_dead_with_error(
                dead,
                "recipient(s) rejected permanently by server: bad@test.emayl (550)",
            )
            .expect("dead");
        let status = manager.sync_status("acc-1");
        assert_eq!(status.queued_outbox, 2, "queued + failed via indexed count");
        assert_eq!(status.failed_outbox, 1);
        assert!(status
            .last_outbox_error
            .as_deref()
            .unwrap_or("")
            .contains("bad@test.emayl"));
        assert_ne!(queued, failed);
        manager.shutdown().await;
    }

    #[test]
    fn status_writes_are_not_dropped_under_concurrent_reads() {
        let storage = seeded_storage();
        let mut server = MockTransport::new();
        server.add_folder("INBOX", &[]);
        let (manager, _events) = test_manager(storage, server, EngineOptions::default());
        let manager = Arc::new(manager);
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut readers = Vec::new();
        for _ in 0..4 {
            let manager = manager.clone();
            let stop = stop.clone();
            readers.push(std::thread::spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let _ = manager.sync_status("acc-1");
                }
            }));
        }
        let mut report = SyncStatusReport::idle(0);
        for fetched in 1..=500u32 {
            report.fetched = fetched;
            manager.set_status("acc-1", report.clone());
        }
        stop.store(true, std::sync::atomic::Ordering::SeqCst);
        for reader in readers {
            reader.join().expect("reader");
        }
        assert_eq!(
            manager.sync_status("acc-1").fetched,
            500,
            "no status write dropped under contention"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn add_and_remove_account_spawns_and_stops_watcher() {
        let storage = seeded_storage();
        let mut server = MockTransport::new();
        server.add_folder("INBOX", &[]);
        let (manager, _events) = test_manager(storage, server, EngineOptions::default());
        manager.add_account("acc-1");
        manager.add_account("acc-1");
        manager.remove_account("acc-1").await;
        manager.remove_account("acc-1").await;
        manager.shutdown().await;
        manager.shutdown().await;
    }
}
