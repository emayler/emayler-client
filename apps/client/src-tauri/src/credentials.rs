use crate::ipc::AppState;
use mail_security::vault;
#[tauri::command]
pub async fn vault_status() -> Result<(bool, bool), ()> {
    tauri::async_runtime::spawn_blocking(vault::status)
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}
/// Starts every account's local backfills and watcher. Idempotent: safe to run
/// for accounts that are already being watched.
fn start_accounts(sync: &mail_sync::SyncManager, ids: &[String]) {
    for id in ids {
        sync.run_local_backfills(id);
        sync.add_account(id);
    }
}
#[tauri::command]
pub async fn vault_unlock(state: tauri::State<'_, AppState>, password: String) -> Result<(), ()> {
    let _guard = state.create_lock.lock().await;
    // Locked: unlock now. When already unlocked (e.g. a timed-out attempt finished in
    // the background) skip the unlock itself but still start the watchers startup left off.
    if vault::status().map_err(|_| ())?.1 {
        // Bounded: this holds the create lock, which sign-in saves queue behind.
        let mut unlock = tauri::async_runtime::spawn_blocking(move || vault::unlock(&password));
        match tokio::time::timeout(std::time::Duration::from_secs(60), &mut unlock).await {
            Ok(done) => done.map_err(|_| ())?.map_err(|_| ())?,
            Err(_) => {
                // The blocking unlock cannot be cancelled and may still succeed.
                // When it does, start the watchers so the retry isn't needed.
                let sync = state.sync.clone();
                let storage = state.storage.clone();
                tauri::async_runtime::spawn(async move {
                    if matches!(unlock.await, Ok(Ok(_))) {
                        // Re-list now: accounts may have changed while unlock was stuck.
                        if let Ok(accounts) = storage.list_accounts() {
                            let ids: Vec<String> = accounts.into_iter().map(|a| a.id).collect();
                            start_accounts(&sync, &ids);
                        }
                    }
                });
                return Err(());
            }
        }
    }
    let ids: Vec<String> = state.storage.list_accounts().map_err(|_| ())?.into_iter().map(|a| a.id).collect();
    start_accounts(&state.sync, &ids);
    Ok(())
}
#[tauri::command]
pub async fn vault_change(
    window: tauri::WebviewWindow,
    current: String,
    next: String,
) -> Result<(), ()> {
    if window.label() != "main" {
        return Err(());
    }
    tauri::async_runtime::spawn_blocking(move || vault::change(&current, &next))
        .await
        .map_err(|_| ())?
        .map_err(|_| ())
}
