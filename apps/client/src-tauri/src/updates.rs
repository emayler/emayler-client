use std::time::Duration;
use tauri_plugin_updater::UpdaterExt;

static LOCK: tokio::sync::Mutex<Option<String>> = tokio::sync::Mutex::const_new(None);

#[tauri::command]
pub async fn release_update(
    app: tauri::AppHandle,
    install: Option<String>,
) -> Result<Option<String>, String> {
    if cfg!(debug_assertions)
        || !std::env::current_exe()
            .is_ok_and(|path| path.ends_with("Emayler.app/Contents/MacOS/emayl-client"))
    {
        return Err("Updates require a packaged release of Emayler.".into());
    }
    let mut installed = LOCK.lock().await;
    if installed.is_some() {
        return Err("Update installed. Quit and reopen Emayler to finish.".into());
    }
    let updater = app
        .updater_builder()
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|_| "Couldn’t load update settings.")?;
    let Some(update) = updater.check().await.map_err(|_| {
        "Can’t reach a published GitHub release. Check your connection or try again later."
    })?
    else {
        return Ok(None);
    };
    if let Some(version) = install {
        if update.version != version {
            return Err("The release changed. Check again before installing.".into());
        }
        update.download_and_install(|_, _| {}, || {}).await
            .map_err(|_| "Couldn’t download, verify or install the update. Check that Emayler is in Applications and try again.")?;
        *installed = Some(version);
    }
    Ok(Some(update.version))
}
