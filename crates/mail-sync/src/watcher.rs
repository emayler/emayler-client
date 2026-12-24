//! IDLE watcher: one long-lived connection per account.
//!
//! Loop: connect, SELECT INBOX, IDLE in 20s cycles. On connect/reconnect
//! the folder list is refreshed and a full reconciliation is requested.
//! On Changed or Timeout, and after an incomplete backlog hits the pass
//! cap, run bounded sync bursts until complete (never IDLE half-synced);
//! on Unsupported fall back to a periodic poll (run_pass every
//! poll_interval); on Disconnected reconnect with exponential backoff
//! (1s, 2s, 4s, ..., max 60s, reset on success). Shutdown is a tokio watch
//! flag checked in every wait (idle, poll sleep, backoff sleep) -- no
//! extra dep.
//!
//! Events: after every pass the watcher drains the storage new-mail
//! queue and emits on_new_mail (when non-empty) then on_progress.
//! Status transitions: Syncing after connect, Active after a pass (or
//! when falling back to polling; OutboxDegraded instead while the
//! account still has dead outbox entries), AuthFailed on rejected
//! credentials, Offline when the connection cannot be established.

use std::sync::Arc;
use std::time::Duration;

use mail_protocol::imap::IdleOutcome;
use mail_security::secrets::SecretStore;
use mail_storage::Storage;
use tokio::sync::watch;

use crate::engine::{SyncEngine, SyncError, SyncResult, SyncRunResult, Transport};
use crate::manager::{connect_for_account, TransportFactory};

/// Account status reported to the Tauri layer (mapped to the
/// account:status webview event there).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountStatus {
    /// Account is connected and synced.
    Active,
    /// Credentials were rejected; the user must re-authenticate.
    AuthFailed,
    /// A sync pass is running (or the watcher just (re)connected).
    Syncing,
    /// The account cannot be reached right now.
    Offline,
    /// The account is reachable but one or more outbox entries are
    /// permanently dead-lettered and need user attention.
    OutboxDegraded,
}

impl AccountStatus {
    /// Wire string for the status.
    pub fn as_str(&self) -> &'static str {
        match self {
            AccountStatus::Active => "active",
            AccountStatus::AuthFailed => "authFailed",
            AccountStatus::Syncing => "syncing",
            AccountStatus::Offline => "offline",
            AccountStatus::OutboxDegraded => "outboxDegraded",
        }
    }
}

/// Status for a reachable, caught-up account: `OutboxDegraded` while dead
/// outbox entries remain for it, otherwise `Active`.
pub(crate) fn online_status(storage: &Storage, account_id: &str) -> AccountStatus {
    if storage
        .count_outbox_for_account_in_state(account_id, "dead")
        .unwrap_or(0)
        > 0
    {
        AccountStatus::OutboxDegraded
    } else {
        AccountStatus::Active
    }
}

/// Events emitted by the watcher, outbox worker, and manager. The
/// Tauri layer implements this and maps each call to a webview event
/// (sync:changed for progress, sync:new-mail, account:status).
/// Implementations must be cheap and non-blocking; they are called
/// inline from worker loops.
pub trait SyncEvents: Send + Sync {
    /// A sync pass finished for the account.
    fn on_progress(&self, account_id: &str, result: &SyncRunResult);
    /// Live incoming mail was queued during sync (thread ids, oldest
    /// first). Never called with an empty slice.
    fn on_new_mail(&self, account_id: &str, thread_ids: &[String]);
    /// Account connectivity status changed.
    fn on_status(&self, account_id: &str, status: AccountStatus);
}

/// SyncEvents implementation that drops everything (tests / tooling).
#[derive(Debug, Default)]
pub struct NoopEvents;

impl SyncEvents for NoopEvents {
    fn on_progress(&self, _account_id: &str, _result: &SyncRunResult) {}
    fn on_new_mail(&self, _account_id: &str, _thread_ids: &[String]) {}
    fn on_status(&self, _account_id: &str, _status: AccountStatus) {}
}

/// Watcher timing options.
#[derive(Debug, Clone, Copy)]
pub struct WatcherOptions {
    /// IDLE cycle length (upstream IDLE_CLOSE_MS = 20s).
    pub idle_cycle: Duration,
    /// Poll interval when the server has no IDLE.
    pub poll_interval: Duration,
    /// First reconnect backoff.
    pub backoff_base: Duration,
    /// Reconnect backoff cap.
    pub backoff_max: Duration,
    /// How long to let an EXPUNGE burst settle before reconciling, so a
    /// bulk delete of hundreds of messages costs one reconcile.
    pub expunge_debounce: Duration,
}

impl Default for WatcherOptions {
    fn default() -> Self {
        WatcherOptions {
            idle_cycle: Duration::from_secs(20),
            poll_interval: Duration::from_secs(30),
            backoff_base: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            expunge_debounce: Duration::from_secs(1),
        }
    }
}

/// Exponential reconnect backoff: 1s, 2s, 4s, ... capped at 60s.
/// attempt 0 = 1s, 1 = 2s, 2 = 4s.
pub fn reconnect_backoff(attempt: u32) -> Duration {
    backoff_with(Duration::from_secs(1), Duration::from_secs(60), attempt)
}

/// Exponential backoff with explicit base/cap (watcher tests use tiny
/// durations; production uses reconnect_backoff).
pub fn backoff_with(base: Duration, cap: Duration, attempt: u32) -> Duration {
    let factor = 1u32.checked_shl(attempt.min(20)).unwrap_or(u32::MAX);
    base.saturating_mul(factor).min(cap)
}

/// Drains the new-mail queue after a pass and emits events:
/// on_new_mail first (when non-empty), then on_progress. Shared by
/// the watcher and the manager so both behave identically.
pub(crate) fn emit_after_pass(
    events: &dyn SyncEvents,
    engine: &SyncEngine,
    account_id: &str,
    result: &SyncRunResult,
) {
    match engine.take_new_mail_threads(account_id) {
        Ok(thread_ids) => {
            if !thread_ids.is_empty() {
                events.on_new_mail(account_id, &thread_ids);
            }
        }
        Err(err) => tracing::warn!(error = %err, "taking new-mail threads failed"),
    }
    events.on_progress(account_id, result);
}

/// Resolves the INBOX mailbox path for an account from storage:
/// folder_sync_state system_label INBOX, else a mailbox literally
/// named INBOX, else "INBOX".
fn inbox_path(storage: &Storage, account_id: &str) -> String {
    if let Ok(states) = storage.list_folder_sync_states(account_id) {
        for state in &states {
            if state.system_label.as_deref() == Some("INBOX") && !state.skip {
                if let Ok(Some(mailbox)) = storage.get_mailbox(&state.mailbox_id) {
                    return mailbox.name;
                }
            }
        }
    }
    if let Ok(mailboxes) = storage.list_mailboxes(account_id) {
        for mailbox in &mailboxes {
            if mailbox.name.eq_ignore_ascii_case("INBOX") {
                return mailbox.name.clone();
            }
        }
    }
    "INBOX".to_string()
}

/// Long-lived per-account IDLE watcher. See module docs.
pub struct IdleWatcher {
    storage: Arc<Storage>,
    secrets: Arc<dyn SecretStore>,
    events: Arc<dyn SyncEvents>,
    factory: Arc<dyn TransportFactory>,
    engine: Arc<SyncEngine>,
    options: WatcherOptions,
}

impl IdleWatcher {
    /// Creates a watcher with default timing and a default-options engine.
    pub fn new(
        storage: Arc<Storage>,
        secrets: Arc<dyn SecretStore>,
        events: Arc<dyn SyncEvents>,
        factory: Arc<dyn TransportFactory>,
    ) -> IdleWatcher {
        let engine = Arc::new(SyncEngine::new(storage.clone()));
        IdleWatcher::with_options(
            storage,
            secrets,
            events,
            factory,
            engine,
            WatcherOptions::default(),
        )
    }

    /// Creates a watcher with explicit engine and timing options.
    pub fn with_options(
        storage: Arc<Storage>,
        secrets: Arc<dyn SecretStore>,
        events: Arc<dyn SyncEvents>,
        factory: Arc<dyn TransportFactory>,
        engine: Arc<SyncEngine>,
        options: WatcherOptions,
    ) -> IdleWatcher {
        IdleWatcher {
            storage,
            secrets,
            events,
            factory,
            engine,
            options,
        }
    }

    /// Runs bounded sync passes until the account reports complete,
    /// emitting events after each pass. When a burst hits the pass cap
    /// while still incomplete it schedules another bounded catch-up burst
    /// (instead of returning incomplete and falling into IDLE, E-02).
    /// Returns `Ok(None)` when shutdown was signalled during the catch-up.
    async fn run_until_complete<T: Transport + ?Sized>(
        &self,
        account_id: &str,
        transport: &mut T,
        refresh_first: bool,
        shutdown: &mut watch::Receiver<bool>,
    ) -> SyncResult<Option<SyncRunResult>> {
        const MAX_PASSES_PER_BURST: u32 = 100;
        let mut refresh_first = refresh_first;
        loop {
            if *shutdown.borrow() {
                return Ok(None);
            }
            let mut result = self
                .engine
                .run_pass(account_id, transport, refresh_first)
                .await?;
            emit_after_pass(self.events.as_ref(), &self.engine, account_id, &result);
            refresh_first = false;
            let mut guard = 0u32;
            while !result.complete && guard < MAX_PASSES_PER_BURST {
                if *shutdown.borrow() {
                    return Ok(None);
                }
                guard += 1;
                result = self.engine.run_pass(account_id, transport, false).await?;
                emit_after_pass(self.events.as_ref(), &self.engine, account_id, &result);
            }
            if result.complete {
                return Ok(Some(result));
            }
            // Pass cap hit while still incomplete: re-arm another bounded
            // catch-up burst after a short cooldown, never IDLE on a
            // half-synced backlog.
            if self
                .sleep_or_shutdown(self.options.backoff_base, shutdown)
                .await
            {
                return Ok(None);
            }
        }
    }

    /// Emits Active, or OutboxDegraded if dead outbox entries remain.
    fn emit_online(&self, account_id: &str) {
        self.events
            .on_status(account_id, online_status(&self.storage, account_id));
    }

    async fn sleep_or_shutdown(
        &self,
        duration: Duration,
        shutdown: &mut watch::Receiver<bool>,
    ) -> bool {
        if *shutdown.borrow() || duration.is_zero() {
            return *shutdown.borrow();
        }
        tokio::select! {
            biased;
            _ = shutdown.wait_for(|v| *v) => return true,
            _ = tokio::time::sleep(duration) => {}
        }
        *shutdown.borrow()
    }

    /// Watcher loop for one account until shutdown is signalled.
    pub async fn run(&self, account_id: &str, mut shutdown: watch::Receiver<bool>) {
        let mut attempt: u32 = 0;
        // Separate counter for auth failures DURING sync (connect/select
        // succeed, folder syncs fail auth): not reset by a successful
        // select, so the retry cap actually engages (audit R3 P1-2).
        let mut sync_auth_attempts: u32 = 0;
        let mut unsupported: bool;
        'connect: loop {
            if *shutdown.borrow() {
                return;
            }
            let mut transport = match connect_for_account(
                self.storage.as_ref(),
                self.secrets.as_ref(),
                self.factory.as_ref(),
                account_id,
            )
            .await
            {
                Ok(transport) => transport,
                Err(SyncError::Auth) => {
                    self.events.on_status(account_id, AccountStatus::AuthFailed);
                    // Audit R2 P2-19: stop hammering bad credentials forever
                    // (server lockout risk); status stays AuthFailed until
                    // the user reconnects.
                    if attempt >= 5 {
                        tracing::warn!("watcher giving up after repeated auth failures");
                        return;
                    }
                    let wait =
                        backoff_with(self.options.backoff_base, self.options.backoff_max, attempt);
                    attempt = attempt.saturating_add(1);
                    if self.sleep_or_shutdown(wait, &mut shutdown).await {
                        return;
                    }
                    continue 'connect;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "watcher connect failed");
                    self.events.on_status(account_id, AccountStatus::Offline);
                    let wait =
                        backoff_with(self.options.backoff_base, self.options.backoff_max, attempt);
                    attempt = attempt.saturating_add(1);
                    if self.sleep_or_shutdown(wait, &mut shutdown).await {
                        return;
                    }
                    continue 'connect;
                }
            };
            self.events.on_status(account_id, AccountStatus::Syncing);
            let inbox = inbox_path(&self.storage, account_id);
            if let Err(err) = transport.select(&inbox, true, None).await {
                if matches!(err, SyncError::Auth) {
                    self.events.on_status(account_id, AccountStatus::AuthFailed);
                    if attempt >= 5 {
                        tracing::warn!("watcher giving up after repeated auth failures");
                        return;
                    }
                } else {
                    self.events.on_status(account_id, AccountStatus::Offline);
                }
                let wait =
                    backoff_with(self.options.backoff_base, self.options.backoff_max, attempt);
                attempt = attempt.saturating_add(1);
                if self.sleep_or_shutdown(wait, &mut shutdown).await {
                    return;
                }
                continue 'connect;
            }
            attempt = 0;
            unsupported = false;
            // Deterministic catch-up (audit R2 P1-4): mail that arrived
            // while disconnected must sync now, not only if the server
            // repeats EXISTS at IDLE entry (some servers stay silent).
            // Also refresh folders and force a full reconciliation on every
            // (re)connect (E-01/E-07).
            self.engine.request_reconciliation(account_id);
            match self
                .run_until_complete(account_id, transport.as_mut(), true, &mut shutdown)
                .await
            {
                Ok(Some(_)) => {
                    sync_auth_attempts = 0;
                    self.emit_online(account_id);
                }
                Ok(None) => return,
                Err(SyncError::Auth) => {
                    self.events.on_status(account_id, AccountStatus::AuthFailed);
                    sync_auth_attempts = sync_auth_attempts.saturating_add(1);
                    if sync_auth_attempts >= 5 {
                        tracing::warn!("watcher giving up after repeated sync-auth failures");
                        return;
                    }
                    let wait = backoff_with(
                        self.options.backoff_base,
                        self.options.backoff_max,
                        sync_auth_attempts,
                    );
                    if self.sleep_or_shutdown(wait, &mut shutdown).await {
                        return;
                    }
                    continue 'connect;
                }
                Err(err) => {
                    tracing::warn!(error = %err, "initial catch-up sync failed");
                    if transport.is_closed() {
                        continue 'connect;
                    }
                    self.emit_online(account_id);
                }
            }
            // Catch-up may have left another folder selected; IDLE must
            // watch INBOX (audit R3 P1-1), mirroring the Changed path.
            {
                let inbox = inbox_path(&self.storage, account_id);
                if transport.select(&inbox, true, None).await.is_err() {
                    self.events.on_status(account_id, AccountStatus::Offline);
                    let wait =
                        backoff_with(self.options.backoff_base, self.options.backoff_max, attempt);
                    attempt = attempt.saturating_add(1);
                    if self.sleep_or_shutdown(wait, &mut shutdown).await {
                        return;
                    }
                    continue 'connect;
                }
            }
            let mut idle_auth_failed = false;
            'idle: loop {
                if *shutdown.borrow() {
                    return;
                }
                if unsupported {
                    self.events.on_status(account_id, AccountStatus::Syncing);
                    match self
                        .run_until_complete(account_id, transport.as_mut(), false, &mut shutdown)
                        .await
                    {
                        Ok(Some(_)) => {
                            sync_auth_attempts = 0;
                            self.emit_online(account_id);
                        }
                        Ok(None) => return,
                        Err(SyncError::Auth) => {
                            self.events.on_status(account_id, AccountStatus::AuthFailed);
                            idle_auth_failed = true;
                            break 'idle;
                        }
                        Err(err) => {
                            tracing::warn!(error = %err, "poll sync failed");
                            if transport.is_closed() {
                                break 'idle;
                            }
                            self.emit_online(account_id);
                        }
                    }
                    if self
                        .sleep_or_shutdown(self.options.poll_interval, &mut shutdown)
                        .await
                    {
                        return;
                    }
                    continue 'idle;
                }
                let outcome = tokio::select! {
                    biased;
                    _ = shutdown.wait_for(|v| *v) => return,
                    outcome = transport.idle(self.options.idle_cycle) => outcome,
                };
                match outcome {
                    IdleOutcome::Changed | IdleOutcome::Expunged => {
                        if outcome == IdleOutcome::Expunged {
                            // Messages left the selected mailbox: reconcile
                            // it now (bypassing the 5-minute gate) after a
                            // short settle so a burst becomes one pass.
                            if self
                                .sleep_or_shutdown(self.options.expunge_debounce, &mut shutdown)
                                .await
                            {
                                return;
                            }
                            let inbox = inbox_path(&self.storage, account_id);
                            self.engine.request_expunge_reconcile(account_id, &inbox);
                        }
                        self.events.on_status(account_id, AccountStatus::Syncing);
                        match self
                            .run_until_complete(
                                account_id,
                                transport.as_mut(),
                                false,
                                &mut shutdown,
                            )
                            .await
                        {
                            Ok(Some(_)) => {
                                sync_auth_attempts = 0;
                                self.emit_online(account_id);
                                let inbox = inbox_path(&self.storage, account_id);
                                if transport.select(&inbox, true, None).await.is_err() {
                                    break 'idle;
                                }
                            }
                            Ok(None) => return,
                            Err(SyncError::Auth) => {
                                self.events.on_status(account_id, AccountStatus::AuthFailed);
                                idle_auth_failed = true;
                                break 'idle;
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "idle-triggered sync failed");
                                if transport.is_closed() {
                                    break 'idle;
                                }
                                self.emit_online(account_id);
                                let inbox = inbox_path(&self.storage, account_id);
                                if transport.select(&inbox, true, None).await.is_err() {
                                    break 'idle;
                                }
                            }
                        }
                    }
                    IdleOutcome::Timeout => {
                        // E-02: an IDLE timeout is not a no-op. Check for
                        // pending work / run a bounded reconciliation pass
                        // so missed server notifications or an incomplete
                        // backlog cannot stall the account.
                        match self
                            .run_until_complete(
                                account_id,
                                transport.as_mut(),
                                false,
                                &mut shutdown,
                            )
                            .await
                        {
                            Ok(Some(_)) => {
                                sync_auth_attempts = 0;
                            }
                            Ok(None) => return,
                            Err(SyncError::Auth) => {
                                self.events.on_status(account_id, AccountStatus::AuthFailed);
                                idle_auth_failed = true;
                                break 'idle;
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "idle-timeout sync failed");
                                if transport.is_closed() {
                                    break 'idle;
                                }
                            }
                        }
                        let inbox = inbox_path(&self.storage, account_id);
                        if transport.select(&inbox, true, None).await.is_err() {
                            break 'idle;
                        }
                    }
                    IdleOutcome::Unsupported => {
                        unsupported = true;
                        self.emit_online(account_id);
                    }
                    IdleOutcome::Disconnected => break 'idle,
                }
            }
            if *shutdown.borrow() {
                return;
            }
            if idle_auth_failed {
                // Sync-path auth: counted + capped like connect auth, and
                // never overwritten with Offline (audit R3 P1-2).
                sync_auth_attempts = sync_auth_attempts.saturating_add(1);
                if sync_auth_attempts >= 5 {
                    tracing::warn!("watcher giving up after repeated sync-auth failures");
                    return;
                }
            } else {
                self.events.on_status(account_id, AccountStatus::Offline);
            }
            let wait = backoff_with(self.options.backoff_base, self.options.backoff_max, attempt);
            attempt = attempt.saturating_add(1);
            if self.sleep_or_shutdown(wait, &mut shutdown).await {
                return;
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::engine::MockTransport;
    use mail_protocol::imap::AuthSecret;
    use mail_storage::ImapSettings;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// Records every event for assertions.
    #[derive(Debug, Default)]
    pub(crate) struct RecordingEvents {
        pub(crate) progress: Mutex<Vec<(String, u32, bool)>>,
        pub(crate) new_mail: Mutex<Vec<(String, Vec<String>)>>,
        pub(crate) statuses: Mutex<Vec<(String, AccountStatus)>>,
    }

    impl RecordingEvents {
        /// Creates an empty recorder.
        pub(crate) fn new() -> RecordingEvents {
            RecordingEvents::default()
        }
        /// Snapshot of progress events (account, fetched, complete).
        pub(crate) fn progress_count(&self) -> usize {
            self.progress.lock().expect("lock").len()
        }
    }

    impl SyncEvents for RecordingEvents {
        fn on_progress(&self, account_id: &str, result: &SyncRunResult) {
            self.progress.lock().expect("lock").push((
                account_id.to_string(),
                result.fetched,
                result.complete,
            ));
        }
        fn on_new_mail(&self, account_id: &str, thread_ids: &[String]) {
            self.new_mail
                .lock()
                .expect("lock")
                .push((account_id.to_string(), thread_ids.to_vec()));
        }
        fn on_status(&self, account_id: &str, status: AccountStatus) {
            self.statuses
                .lock()
                .expect("lock")
                .push((account_id.to_string(), status));
        }
    }

    /// Factory returning clones of a MockTransport template; can be
    /// scripted to fail the first N connects.
    pub(crate) struct MockFactory {
        pub(crate) template: MockTransport,
        pub(crate) fail_first: std::sync::Arc<AtomicUsize>,
        pub(crate) connect_calls: std::sync::Arc<AtomicUsize>,
    }

    #[async_trait::async_trait]
    impl TransportFactory for MockFactory {
        async fn connect(
            &self,
            _settings: &ImapSettings,
            _secret: &AuthSecret,
        ) -> SyncResult<Box<dyn Transport>> {
            self.connect_calls.fetch_add(1, Ordering::SeqCst);
            if self.fail_first.load(Ordering::SeqCst) > 0 {
                self.fail_first.fetch_sub(1, Ordering::SeqCst);
                return Err(crate::engine::SyncError::Connection(
                    "mock connect failure".to_string(),
                ));
            }
            Ok(Box::new(self.template.clone()))
        }
    }

    /// Storage with one account (acc-1) plus IMAP settings rows.
    pub(crate) fn seeded_storage() -> Arc<Storage> {
        let storage = Arc::new(Storage::open_in_memory().expect("open"));
        storage
            .upsert_account(&mail_storage::records::AccountRecord::new(
                "acc-1",
                "alice@test.emayl",
                "imap",
            ))
            .expect("account");
        storage
            .upsert_imap_settings(&ImapSettings {
                account_id: "acc-1".to_string(),
                imap_host: "127.0.0.1".to_string(),
                imap_port: 993,
                imap_security: "tls".to_string(),
                imap_username: "alice@test.emayl".to_string(),
                smtp_host: "127.0.0.1".to_string(),
                smtp_port: 465,
                smtp_security: "tls".to_string(),
                smtp_username: "alice@test.emayl".to_string(),
                auth_method: "password".to_string(),
                server_saves_sent: false,
            })
            .expect("settings");
        storage
    }

    /// MemoryStore holding the acc-1 password.
    pub(crate) fn seeded_secrets() -> Arc<mail_security::secrets::MemoryStore> {
        let store = Arc::new(mail_security::secrets::MemoryStore::new());
        mail_security::secrets::SecretStore::put(
            store.as_ref(),
            "acc-1",
            &mail_security::secrets::Secret::Password("pw".to_string()),
        )
        .expect("secret");
        store
    }

    pub(crate) fn tiny_options() -> WatcherOptions {
        WatcherOptions {
            idle_cycle: Duration::from_millis(10),
            poll_interval: Duration::from_millis(10),
            backoff_base: Duration::from_millis(5),
            backoff_max: Duration::from_millis(20),
            expunge_debounce: Duration::from_millis(5),
        }
    }

    pub(crate) fn sample_raw(id: &str, subject: &str) -> String {
        format!(
            "From: Bob <bob@x>\r\nTo: alice@test.emayl\r\nSubject: {subject}\r\nDate: Thu, 10 Dec 2026 12:00:00 +0000\r\nMessage-ID: <{id}>\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nsample body\r\n"
        )
    }

    /// Waits until cond holds or the budget (about 2s) runs out.
    pub(crate) async fn wait_until<F: Fn() -> bool>(cond: F) -> bool {
        for _ in 0..400 {
            if cond() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        cond()
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::engine::MockTransport;
    use mail_protocol::imap::IdleOutcome;

    #[test]
    fn backoff_doubles_and_caps() {
        assert_eq!(reconnect_backoff(0), Duration::from_secs(1));
        assert_eq!(reconnect_backoff(1), Duration::from_secs(2));
        assert_eq!(reconnect_backoff(2), Duration::from_secs(4));
        assert_eq!(reconnect_backoff(5), Duration::from_secs(32));
        assert_eq!(reconnect_backoff(6), Duration::from_secs(60));
        assert_eq!(reconnect_backoff(30), Duration::from_secs(60));
    }

    #[test]
    fn outbox_degraded_status_wire_name_and_online_status() {
        assert_eq!(AccountStatus::OutboxDegraded.as_str(), "outboxDegraded");
        let storage = seeded_storage();
        assert_eq!(online_status(&storage, "acc-1"), AccountStatus::Active);
        let id = storage
            .enqueue(
                r#"{"accountId":"acc-1","message":{}}"#,
                "2026-01-01T00:00:00Z",
            )
            .expect("enqueue");
        storage
            .claim_outbox_entry(id, "2026-01-01T00:00:01Z")
            .expect("claim")
            .expect("row");
        storage
            .mark_dead_with_error(id, "permanent failure")
            .expect("dead");
        assert_eq!(
            online_status(&storage, "acc-1"),
            AccountStatus::OutboxDegraded
        );
        assert_eq!(
            online_status(&storage, "other-account"),
            AccountStatus::Active
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn idle_change_triggers_pass_and_shutdown_is_clean() {
        let storage = seeded_storage();
        let events = Arc::new(RecordingEvents::new());
        let mut template = MockTransport::new();
        template.add_folder("INBOX", &[]);
        let raw = sample_raw("w1@x", "Watched");
        template.deliver("INBOX", &raw, &[]);
        template.queue_idle(&[IdleOutcome::Changed]);
        let factory = Arc::new(MockFactory {
            template,
            fail_first: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            connect_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        let engine = Arc::new(SyncEngine::new(storage.clone()));
        let watcher = IdleWatcher::with_options(
            storage.clone(),
            seeded_secrets(),
            events.clone(),
            factory,
            engine,
            tiny_options(),
        );
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { watcher.run("acc-1", rx).await });
        assert!(
            wait_until(|| storage.count_messages("acc-1").unwrap_or(0) == 1).await,
            "synced"
        );
        assert!(
            wait_until(|| events.progress_count() >= 1).await,
            "progress emitted"
        );
        tx.send(true).expect("shutdown");
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("watcher stops")
            .expect("join");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn idle_expunge_reconciles_inside_the_periodic_gate() {
        // A local row the server no longer has (ghost) survives plain
        // passes inside the 5-minute gate but must go when IDLE reports
        // an EXPUNGE.
        let storage = seeded_storage();
        let events = Arc::new(RecordingEvents::new());
        let mut template = MockTransport::new();
        template.add_folder("INBOX", &[]);
        template.deliver("INBOX", &sample_raw("x1@x", "One"), &[]);
        template.deliver("INBOX", &sample_raw("x2@x", "Two"), &[]);
        template.set_idle_delay_ms(400);
        template.queue_idle(&[IdleOutcome::Expunged]);
        let factory = Arc::new(MockFactory {
            template,
            fail_first: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            connect_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        let engine = Arc::new(SyncEngine::new(storage.clone()));
        let watcher = IdleWatcher::with_options(
            storage.clone(),
            seeded_secrets(),
            events.clone(),
            factory,
            engine,
            tiny_options(),
        );
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { watcher.run("acc-1", rx).await });
        assert!(
            wait_until(|| storage.count_messages("acc-1").unwrap_or(0) == 2).await,
            "initial sync"
        );
        let mut ghost = storage
            .message_at("acc-1/INBOX", 1)
            .expect("at")
            .expect("row");
        ghost.id = "ghost".to_string();
        ghost.uid = 99;
        storage.upsert_message(&ghost).expect("ghost");
        let mut gone = false;
        for _ in 0..200 {
            if storage.message_at("acc-1/INBOX", 99).expect("at").is_none() {
                gone = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(gone, "EXPUNGE wake reconciled the ghost row away");
        tx.send(true).expect("shutdown");
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("watcher stops")
            .expect("join");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn initial_catch_up_syncs_pre_existing_mail_without_idle_change() {
        // Audit R2 P1-4: mail present before connect must sync via the
        // deterministic catch-up pass even when IDLE only ever times out.
        let storage = seeded_storage();
        let events = Arc::new(RecordingEvents::new());
        let mut template = MockTransport::new();
        template.add_folder("INBOX", &[]);
        let raw = sample_raw("w0@x", "WhileAway");
        template.deliver("INBOX", &raw, &[]);
        template.queue_idle(&[IdleOutcome::Timeout]);
        let factory = Arc::new(MockFactory {
            template,
            fail_first: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            connect_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        let engine = Arc::new(SyncEngine::new(storage.clone()));
        let watcher = IdleWatcher::with_options(
            storage.clone(),
            seeded_secrets(),
            events.clone(),
            factory,
            engine,
            tiny_options(),
        );
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { watcher.run("acc-1", rx).await });
        assert!(
            wait_until(|| storage.count_messages("acc-1").unwrap_or(0) == 1).await,
            "catch-up synced pre-existing mail without an idle Changed"
        );
        tx.send(true).expect("shutdown");
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("watcher stops")
            .expect("join");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unsupported_idle_falls_back_to_polling() {
        let storage = seeded_storage();
        let events = Arc::new(RecordingEvents::new());
        let mut template = MockTransport::new();
        template.add_folder("INBOX", &[]);
        let raw = sample_raw("w2@x", "Polled");
        template.deliver("INBOX", &raw, &[]);
        template.queue_idle(&[IdleOutcome::Unsupported]);
        let factory = Arc::new(MockFactory {
            template,
            fail_first: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            connect_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        let engine = Arc::new(SyncEngine::new(storage.clone()));
        let watcher = IdleWatcher::with_options(
            storage.clone(),
            seeded_secrets(),
            events.clone(),
            factory,
            engine,
            tiny_options(),
        );
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { watcher.run("acc-1", rx).await });
        assert!(
            wait_until(|| storage.count_messages("acc-1").unwrap_or(0) == 1).await,
            "polled sync"
        );
        tx.send(true).expect("shutdown");
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("watcher stops")
            .expect("join");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn incomplete_backlog_beyond_pass_cap_keeps_catching_up() {
        let storage = seeded_storage();
        let events = Arc::new(RecordingEvents::new());
        let mut template = MockTransport::new();
        template.add_folder("INBOX", &[]);
        for i in 0..105u32 {
            let raw = sample_raw(&format!("bulk{i}@x"), &format!("Bulk {i}"));
            template.deliver("INBOX", &raw, &[]);
        }
        template.queue_idle(&[IdleOutcome::Timeout]);
        let factory = Arc::new(MockFactory {
            template,
            fail_first: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            connect_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        let engine = Arc::new(SyncEngine::with_options(
            storage.clone(),
            crate::engine::SyncOptions {
                budget: 1,
                batch_size: 1,
                ..Default::default()
            },
        ));
        let watcher = IdleWatcher::with_options(
            storage.clone(),
            seeded_secrets(),
            events.clone(),
            factory,
            engine,
            tiny_options(),
        );
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { watcher.run("acc-1", rx).await });
        let mut synced = false;
        for _ in 0..2000 {
            if storage.count_messages("acc-1").unwrap_or(0) == 105 {
                synced = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert!(
            synced,
            "watcher kept catching up past the 100-pass burst cap (have {})",
            storage.count_messages("acc-1").unwrap_or(0)
        );
        tx.send(true).expect("shutdown");
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("watcher stops")
            .expect("join");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn disconnect_reconnects_with_backoff() {
        let storage = seeded_storage();
        let events = Arc::new(RecordingEvents::new());
        let mut template = MockTransport::new();
        template.add_folder("INBOX", &[]);
        template.queue_idle(&[IdleOutcome::Disconnected]);
        let factory = Arc::new(MockFactory {
            template,
            fail_first: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
            connect_calls: std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)),
        });
        let calls = factory.connect_calls.clone();
        let engine = Arc::new(SyncEngine::new(storage.clone()));
        let watcher = IdleWatcher::with_options(
            storage.clone(),
            seeded_secrets(),
            events.clone(),
            factory,
            engine,
            tiny_options(),
        );
        let (tx, rx) = watch::channel(false);
        let handle = tokio::spawn(async move { watcher.run("acc-1", rx).await });
        assert!(
            wait_until(|| calls.load(std::sync::atomic::Ordering::SeqCst) >= 3).await,
            "reconnected repeatedly"
        );
        tx.send(true).expect("shutdown");
        tokio::time::timeout(Duration::from_secs(5), handle)
            .await
            .expect("watcher stops")
            .expect("join");
    }
}
