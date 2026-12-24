//! Bridges engine sync events to webview events.
//!
//! The frontend's sync bridge (components/sync-bridge.tsx) listens for
//! "sync:changed", "sync:new-mail" and "account:status" and performs the
//! same TanStack Query invalidations upstream's partysocket handler did.
//! Account health transitions are also persisted so a revoked password
//! stays visible after restart (mail.syncStatus paused/reason).

use std::sync::Arc;

use mail_storage::Storage;
use mail_sync::{AccountStatus, SyncEvents, SyncRunResult};
use tauri::Emitter;

pub struct TauriEvents {
    handle: tauri::AppHandle,
    storage: Arc<Storage>,
}

impl TauriEvents {
    pub fn new(handle: tauri::AppHandle, storage: Arc<Storage>) -> Self {
        TauriEvents { handle, storage }
    }
}

impl SyncEvents for TauriEvents {
    fn on_progress(&self, account_id: &str, result: &SyncRunResult) {
        if result.complete {
            if let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
                let _ = self.storage.set_setting(&format!("lastSync:{account_id}"), &serde_json::json!(now.as_millis() as u64));
            }
        }
        let _ = self.handle.emit(
            "sync:changed",
            serde_json::json!({
                "accountId": account_id,
                "complete": result.complete,
                "fetched": result.fetched,
                "foldersChanged": result.folders_changed,
            }),
        );
    }

    fn on_new_mail(&self, account_id: &str, thread_ids: &[String]) {
        let prefs = self.storage.get_setting(&format!("mailPrefs:{account_id}")).ok().flatten();
        let level = prefs.and_then(|p| p.get("newMailNotifications").cloned())
            .or_else(|| self.storage.get_setting("userSettings").ok().flatten()
                .and_then(|s| s.get("newMailNotifications").cloned()))
            .unwrap_or_else(|| serde_json::json!("all"));
        // Only unread mail outside Trash/Spam notifies; mail read on another
        // device before this point is dropped.
        let candidates = self.storage.new_mail_candidates(account_id, thread_ids).unwrap_or_default();
        let fresh: Vec<String> = candidates.iter().map(|c| c.thread_id.clone()).collect();
        let notify = !fresh.is_empty() && match level.as_str() {
            Some("all") => true,
            Some("important") => self.storage.batch_has_important(account_id, &fresh).unwrap_or(false),
            _ => false,
        };
        if notify {
            if let Ok(Some(settings)) = self.storage.get_setting("userSettings") {
                let locked = self.storage.get_setting("screenLockEnabled").ok().flatten() == Some(serde_json::json!(true));
                crate::mac::new_mail(&settings, locked, candidates);
            }
        }
        let _ = self.handle.emit(
            "sync:new-mail",
            serde_json::json!({ "accountId": account_id, "threadIds": thread_ids, "notify": notify, "level": level }),
        );
    }

    fn on_status(&self, account_id: &str, status: AccountStatus) {
        // Persist durable health transitions; transient states (Syncing,
        // Offline) are session-only and must not flap the stored status.
        // Per-entry outbox failures use a distinct degraded status
        // ("outboxDegraded" -> persisted "outbox_degraded") so one dead
        // lettered message never marks the whole account offline.
        let persisted = match status.as_str() {
            "authFailed" => Some("auth_failed"),
            "active" => Some("active"),
            "outboxDegraded" => Some("outbox_degraded"),
            _ => None,
        };
        if let Some(value) = persisted {
            if let Err(err) = self.storage.set_account_status(account_id, value) {
                tracing::warn!(error = %err, account = %account_id, "persist account status failed");
            }
        }
        let _ = self.handle.emit(
            "account:status",
            serde_json::json!({ "accountId": account_id, "status": status.as_str() }),
        );
    }
}
