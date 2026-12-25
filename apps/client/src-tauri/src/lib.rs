//! OpenMayl desktop/mobile shell: wires the React webview to the Rust engine
//! through one typed IPC command (see ipc.rs) and emits engine events.

mod ai;
mod aliases;
mod dav;
mod emayler;
mod events;
mod mac;
mod files;
mod mail_settings;
mod mailto;
/// Typed IPC surface. Public so the integration tests can drive the same
/// dispatch path the webview uses.
pub mod ipc;
#[cfg(target_os = "macos")]
mod updates;
mod window_state;
#[cfg(target_os = "macos")]
mod window_zoom;

use std::sync::Arc;
use tauri::webview::{NewWindowResponse, WebviewWindowBuilder};
use tauri::Emitter;
use tauri::Manager;
use tauri::Url;
use tauri::WebviewUrl;
use tauri_plugin_opener::OpenerExt;

use mail_security::vault;
mod credentials;
use mail_storage::Storage;
use mail_sync::SyncManager;

use events::TauriEvents;
use ipc::{trpc_invoke, AppState};

/// Restricts a directory to the owning user (0700) on Unix. Non-Unix
/// platforms rely on the OS per-user profile ACLs.
#[cfg(unix)]
fn harden_directory(path: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Err(error) = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)) {
        tracing::warn!("failed to set 0700 on {}: {error}", path.display());
    }
}

#[cfg(not(unix))]
fn harden_directory(_path: &std::path::Path) {}

/// Restricts every rolling log file in `dir` to the owning user (0600).
#[cfg(unix)]
fn harden_log_files(dir: &std::path::Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("emayl.log") {
            continue;
        }
        if !entry
            .file_type()
            .map(|kind| kind.is_file())
            .unwrap_or(false)
        {
            continue;
        }
        let _ = std::fs::set_permissions(entry.path(), std::fs::Permissions::from_mode(0o600));
    }
}

#[cfg(not(unix))]
fn harden_log_files(_dir: &std::path::Path) {}

/// Where the engine database lives: <app-data-dir>/emayl/emayl.db.
fn engine_db_path(app: &tauri::AppHandle) -> std::path::PathBuf {
    let Ok(base) = app.path().app_data_dir() else {
        let dir = std::path::PathBuf::from(".").join("emayl");
        let _ = std::fs::create_dir_all(&dir);
        return dir.join("emayl.db");
    };
    let dir = base.join("emayl");
    let _ = std::fs::create_dir_all(&dir);
    harden_directory(&base);
    harden_directory(&dir);
    dir.join("emayl.db")
}

/// Compact UTC timestamp used in database backup filenames.
fn backup_timestamp() -> String {
    mail_storage::now_iso8601()
        .chars()
        .filter(|ch| *ch != '-' && *ch != ':')
        .collect()
}

/// Copies the SQLite database and any WAL/SHM sidecars next to the
/// original with a `.backup-<stamp>` suffix. Never moves or deletes the
/// original files. Returns the backup paths that were written.
fn backup_database_files(
    db_path: &std::path::Path,
    stamp: &str,
) -> Result<Vec<std::path::PathBuf>, String> {
    let mut sources = vec![db_path.to_path_buf()];
    for suffix in ["-wal", "-shm"] {
        let mut sidecar = db_path.as_os_str().to_os_string();
        sidecar.push(suffix);
        sources.push(std::path::PathBuf::from(sidecar));
    }
    let mut created = Vec::new();
    for source in sources {
        match source.try_exists() {
            Ok(true) => {
                let file_name = source
                    .file_name()
                    .map(|name| name.to_os_string())
                    .unwrap_or_else(|| std::ffi::OsString::from("emayl.db"));
                let mut backup_name = file_name;
                backup_name.push(format!(".backup-{stamp}"));
                let target = source.with_file_name(backup_name);
                std::fs::copy(&source, &target).map_err(|error| {
                    format!(
                        "could not copy {} to {}: {error}",
                        source.display(),
                        target.display()
                    )
                })?;
                created.push(target);
            }
            Ok(false) => {}
            Err(error) => {
                return Err(format!("could not inspect {}: {error}", source.display()));
            }
        }
    }
    Ok(created)
}

/// Opens the engine database without panicking. A newer-schema database is
/// refused untouched; other open/migration failures copy the database files
/// to a timestamped backup beside the originals and return a message
/// explaining the failure and backup location. The caller logs the message
/// and exits cleanly.
fn open_engine_storage_or_message(db_path: &std::path::Path) -> Result<Storage, String> {
    match Storage::open(db_path) {
        Ok(storage) => Ok(storage),
        Err(mail_storage::StorageError::SchemaTooNew { found, supported }) => Err(format!(
            "OpenMayl cannot open its local mail database at {} because it was created by a newer version of OpenMayl (database schema version {found}; this build supports up to {supported}). No data was changed, replaced or backed up. Install the latest version of OpenMayl and reopen it.",
            db_path.display()
        )),
        Err(error) => {
            let stamp = backup_timestamp();
            let backup_message = match backup_database_files(db_path, &stamp) {
                Ok(paths) if paths.is_empty() => {
                    "No existing database files were found to back up.".to_string()
                }
                Ok(paths) => {
                    let listed = paths
                        .iter()
                        .map(|path| path.display().to_string())
                        .collect::<Vec<_>>()
                        .join(", ");
                    format!("A backup copy was saved next to the original at: {listed}")
                }
                Err(backup_error) => format!(
                    "A backup copy could not be created ({backup_error}). The original database files were left in place."
                ),
            };
            Err(format!(
                "OpenMayl could not open its local mail database at {}: {error}. Your existing data was not deleted. {backup_message} Check disk space and permissions, restart OpenMayl, and include the log file if you contact support.",
                db_path.display()
            ))
        }
    }
}

/// Schemes a WebView new-window request may hand to the system opener.
///
/// Mail bodies render in an opaque sandboxed iframe (docs/SECURITY_MODEL.md
/// T2); their `_blank` links surface here as new-window requests. Wry's
/// macOS delegate returns nil by default, so without this handler those
/// clicks would be silently dead in native builds. The handler validates
/// the scheme, opens allowlisted targets through the opener plugin (system
/// browser / mail handler), and always denies the WebView-side window, so
/// email content can never create a privileged in-app browsing window or
/// navigate the main window. Everything else (blob:, data:, file:,
/// javascript:, internal app URLs) is denied — the same fail-closed outcome
/// as the previous default, with no privilege change.
fn validated_new_window_url(url: &Url) -> Option<String> {
    match url.scheme() {
        "http" | "https" if url.host_str().is_some_and(|host| !host.is_empty()) => {
            Some(url.to_string())
        }
        "mailto" | "tel" => Some(url.to_string()),
        _ => None,
    }
}

/// Builds the URL for a second OpenMayl window showing one conversation.
/// Only the app's own origin is accepted, and the folder and thread id
/// are checked before they are placed in the path and query.
fn mail_window_url(current: &Url, folder: &str, thread_id: &str) -> Result<Url, String> {
    let app_origin = matches!(current.scheme(), "http" | "https" | "tauri")
        && matches!(
            current.host_str(),
            Some("tauri.localhost") | Some("localhost") | Some("127.0.0.1")
        );
    if !app_origin {
        return Err("The current window is not an OpenMayl page.".into());
    }
    if folder.is_empty()
        || folder.len() > 32
        || !folder
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err("That folder cannot be opened in a new window.".into());
    }
    if thread_id.is_empty()
        || thread_id.len() > 512
        || thread_id
            .chars()
            .any(|c| c.is_control() || matches!(c, '/' | '\\' | '?' | '#'))
    {
        return Err("That conversation cannot be opened in a new window.".into());
    }
    let mut target = current.clone();
    target.set_path(&format!("/mail/{folder}"));
    target.set_query(Some(&format!(
        "threadId={}",
        encode_query_component(thread_id)
    )));
    target.set_fragment(None);
    Ok(target)
}

fn encode_query_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// Whether the sidebar NSVisualEffectView is in place. Guards the
/// retry-on-window-shown path below against stacking duplicate views.
#[cfg(target_os = "macos")]
static SIDEBAR_VIBRANCY_APPLIED: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// Apply the frosted-glass backdrop behind the transparent webview
/// (macOS). Returns true when applied (or already applied).
///
/// Diagnostics: failures are logged at error level AND echoed to stderr.
/// The previous warn-only-to-file path was invisible in practice: the
/// rolling log file stayed at 0 bytes on the affected machine (the
/// subscriber install itself could fail silently via try_init), so a
/// vibrancy failure looked exactly like a washed-out sidebar with no
/// paper trail. Success is logged at info so a healthy launch is provable
/// from the log alone.
#[cfg(target_os = "macos")]
fn apply_sidebar_vibrancy(window: &tauri::WebviewWindow) -> bool {
    use std::sync::atomic::Ordering;
    if SIDEBAR_VIBRANCY_APPLIED.load(Ordering::SeqCst) {
        return true;
    }
    match window_vibrancy::apply_vibrancy(
        window,
        window_vibrancy::NSVisualEffectMaterial::Sidebar,
        Some(window_vibrancy::NSVisualEffectState::FollowsWindowActiveState),
        None,
    ) {
        Ok(()) => {
            SIDEBAR_VIBRANCY_APPLIED.store(true, Ordering::SeqCst);
            tracing::info!("macOS sidebar vibrancy applied");
            true
        }
        Err(error) => {
            tracing::error!("failed to apply macOS sidebar vibrancy: {error}");
            eprintln!("emayl: failed to apply macOS sidebar vibrancy: {error}");
            false
        }
    }
}

/// Builds the main window in code (instead of tauri.conf.json) so the
/// new-window handler above can attach: Tauri window builders only accept
/// `on_new_window` at construction time. Label/geometry match the previous
/// config entry ("main", OpenMayl, 1280x800, min 380x600).
fn deny_untrusted_popups<R, M>(
    builder: WebviewWindowBuilder<'_, R, M>,
    handle: tauri::AppHandle,
) -> WebviewWindowBuilder<'_, R, M>
where
    R: tauri::Runtime,
    M: Manager<R>,
{
    builder.on_new_window(move |url, _features| {
        match validated_new_window_url(&url) {
            Some(target) => {
                if let Err(error) = handle.opener().open_url(target, None::<&str>) {
                    // Never log the target itself: link URLs can carry
                    // tokens (SECURITY_MODEL.md T11).
                    tracing::warn!("failed to open validated external link: {error}");
                }
            }
            None => {
                tracing::warn!("denied new-window request with non-allowlisted scheme");
            }
        }
        NewWindowResponse::Deny
    })
}

fn build_main_window(app: &tauri::App) -> tauri::Result<tauri::WebviewWindow> {
    let handle = app.handle().clone();
    // The last window state (size, position, maximised, full screen) is applied
    // to the builder, so the window is created at its final geometry instead of
    // opening small and jumping. A saved position that is no longer on a
    // connected monitor is dropped (see window_state::plan).
    let placement = window_state::prepare(app.handle());
    let mut builder = deny_untrusted_popups(
        WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
            .title("OpenMayl")
            .inner_size(placement.size.0, placement.size.1)
            .min_inner_size(window_state::MIN_SIZE.0, window_state::MIN_SIZE.1)
            .maximized(placement.maximized)
            .fullscreen(placement.fullscreen),
        handle,
    );
    if let Some((x, y)) = placement.position {
        builder = builder.position(x, y);
    }
    // Invisible chrome (macOS): no title text, no title strip — traffic
    // lights float over the sidebar's empty top drag zone (see
    // app-sidebar.tsx) and content runs full-height under them.
    // ".title(OpenMayl)" above still drives the Dock / app-switcher name.
    //
    // Semantics verified against tauri-runtime-wry 2.13.0 / tauri-utils
    // 2.11.0 sources: TitleBarStyle::Transparent maps to
    // titlebar_transparent=true + fullsize_content_view=FALSE (a reserved
    // titlebar strip with no HTML under it) and still renders the title
    // text; Overlay maps to transparent=true + fullsize_content_view=true
    // (HTML under the titlebar) and likewise keeps the text. The correct
    // mechanism for "no text, no strip, full-height content" is therefore
    // Overlay + hidden_title(true) (NSWindow.titleVisibility = .hidden),
    // not Transparent. The methods are macOS-only in Tauri 2.13, hence
    // the gate; non-macOS builds keep the default visible title bar.
    #[cfg(target_os = "macos")]
    {
        builder = builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .transparent(true)
            // Shown once it fills the screen, so it never jumps into place.
            .maximized(false)
            .visible(false);
        if let Some(config) = window_zoom::full_frame_rate() {
            builder = builder.with_webview_configuration(config);
        }
    }
    let window = builder.build()?;
    // Frosted sidebar (macOS): an NSVisualEffectView behind the transparent
    // webview blurs the desktop; the sidebar's translucent tint layer
    // (--sidebar-glass in globals.css) sits over it while the mail panels
    // stay opaque. Failure is non-fatal (tint over the raw desktop renders)
    // but must be LOUD: it previously went to a warn! nobody ever saw,
    // because init_logging could fail silently (see below).
    #[cfg(target_os = "macos")]
    {
        apply_sidebar_vibrancy(&window);
        if !placement.fullscreen {
            // SAFETY: setup runs on the main thread and the window was just built.
            window_zoom::fill_screen(unsafe {
                &*window.ns_window()?.cast::<objc2_app_kit::NSWindow>()
            });
        }
        window.show()?;
    }
    Ok(window)
}

static MAIL_WINDOW_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Opens one conversation in a second OpenMayl window. This is a menu
/// action, not a link from a message, so it never goes through the
/// new-window handler that mail bodies use.
#[tauri::command]
fn open_mail_window(
    app: tauri::AppHandle,
    folder: String,
    thread_id: String,
) -> Result<(), String> {
    let main = app
        .get_webview_window("main")
        .ok_or_else(|| "OpenMayl has no main window.".to_string())?;
    let current = main.url().map_err(|error| error.to_string())?;
    let target = mail_window_url(&current, &folder, &thread_id)?;
    let label = format!(
        "mail-{}",
        MAIL_WINDOW_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    );
    let mut builder = deny_untrusted_popups(
        WebviewWindowBuilder::new(&app, &label, WebviewUrl::External(target))
            .title("OpenMayl")
            .inner_size(1100.0, 760.0)
            .min_inner_size(380.0, 600.0),
        app.clone(),
    );
    #[cfg(target_os = "macos")]
    {
        builder = builder
            .title_bar_style(tauri::TitleBarStyle::Overlay)
            .hidden_title(true)
            .transparent(true);
        if let Some(config) = window_zoom::full_frame_rate() {
            builder = builder.with_webview_configuration(config);
        }
    }
    let window = builder
        .build()
        .map_err(|error| format!("Could not open a new window: {error}"))?;
    #[cfg(target_os = "macos")]
    {
        let _ = window_vibrancy::apply_vibrancy(
            &window,
            window_vibrancy::NSVisualEffectMaterial::Sidebar,
            Some(window_vibrancy::NSVisualEffectState::FollowsWindowActiveState),
            None,
        );
    }
    Ok(())
}

/// Brings the main window forward (a link or menu action should not land in
/// a hidden window).
fn show_main_window(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Largest number the Dock badge will show before it is capped.
const MAX_DOCK_BADGE: u32 = 99_999;

/// What to put on the Dock tile: nothing for zero, otherwise the (capped) count.
fn dock_badge_value(count: u32) -> Option<i64> {
    (count > 0).then(|| i64::from(count.min(MAX_DOCK_BADGE)))
}

/// Dock badge with the unread count; zero clears it. The webview decides what
/// to count (it knows the notification and folder-count settings).
#[tauri::command]
fn set_dock_badge(app: tauri::AppHandle, count: u32) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.set_badge_count(dock_badge_value(count));
    }
}

/// Demo command retained for shell-boot verification; emits "app:ready".
#[tauri::command]
fn app_ready(app: tauri::AppHandle) -> String {
    let version = env!("CARGO_PKG_VERSION").to_string();
    let _ = app.emit("app:ready", version.clone());
    version
}

/// Bundle identifier (tauri.conf.json `identifier`); the per-user data
/// directory is named after it on every platform.
const APP_IDENTIFIER: &str = "com.emayler.emayl";

/// Engine log directory (diagnostics for field reports; never contains
/// secrets or message bodies -- engine logging is redacted by design).
///
/// Resolved by hand because logging starts before the Tauri app (and its
/// path resolver) exists. Mirrors Tauri's `app_data_dir()` layout:
/// macOS `~/Library/Application Support/<id>`, Linux
/// `$XDG_DATA_HOME/<id>` (default `~/.local/share/<id>`), Windows
/// `%APPDATA%\<id>`; logs go in its `logs` subdirectory.
fn engine_log_dir() -> std::path::PathBuf {
    use std::path::PathBuf;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    #[cfg(target_os = "windows")]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(PathBuf::from)
                .unwrap_or(home)
                .join("AppData")
                .join("Roaming")
        });
    #[cfg(target_os = "macos")]
    let base = home.join("Library").join("Application Support");
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".local").join("share"));
    let app_data = base.join(APP_IDENTIFIER);
    let dir = app_data.join("logs");
    let _ = std::fs::create_dir_all(&dir);
    harden_directory(&app_data);
    harden_directory(&dir);
    dir
}

/// Wraps a rolling log appender so newly created/rotated log files are
/// immediately restricted to 0600 on Unix.
struct OwnerOnlyLogWriter<W> {
    inner: W,
    dir: std::path::PathBuf,
}

impl<W: std::io::Write> std::io::Write for OwnerOnlyLogWriter<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let written = self.inner.write(buf)?;
        harden_log_files(&self.dir);
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

/// Initializes file logging. Returns the non-blocking guard; keep it
/// alive for the process lifetime.
fn init_logging() -> tracing_appender::non_blocking::WorkerGuard {
    use tracing_subscriber::prelude::*;
    let log_dir = engine_log_dir();
    let appender = tracing_appender::rolling::daily(&log_dir, "emayl.log");
    let (writer, guard) = tracing_appender::non_blocking(OwnerOnlyLogWriter {
        inner: appender,
        dir: log_dir,
    });
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    // File layer is the field-report artifact; the stderr layer makes a
    // subscriber-install failure (or any early startup error, e.g. the
    // vibrancy apply in build_main_window) visible when the app is
    // launched from a terminal, instead of vanishing into a 0-byte log.
    let file_layer = tracing_subscriber::fmt::layer()
        .with_writer(writer)
        .with_target(true);
    let stderr_layer = tracing_subscriber::fmt::layer()
        .with_writer(std::io::stderr)
        .with_target(true);
    if let Err(error) = tracing_subscriber::registry()
        .with(filter)
        .with(file_layer)
        .with(stderr_layer)
        .try_init()
    {
        eprintln!("emayl: failed to initialise tracing subscriber: {error}");
    }
    tracing::info!("emayl logging initialised (file + stderr)");
    guard
}

/// Upper bound on the print document accepted from the webview. The
/// frontend builds it from one thread's messages; anything larger is a
/// bug (or a hostile caller), not a print job.
const MAX_PRINT_HTML_BYTES: usize = 10 * 1024 * 1024;

/// Print a sanitized HTML document (built by the frontend's
/// buildPrintDocument in lib/sandboxed-email.ts) through the native
/// macOS print panel.
///
/// Contract: `html` is already-sanitized print markup (escaped metadata
/// + sanitized body; docs/SECURITY_MODEL.md). It is STILL treated as
/// untrusted here: it loads into a throwaway offscreen WKWebView with
/// JavaScript disabled (WKPreferences.javaScriptEnabled=false AND
/// WKWebpagePreferences.allowsContentJavaScript=false), and the
/// document's own CSP pins script-src 'none', so nothing in it can
/// execute even if frontend sanitization regressed. Printing runs as an
/// NSPrintOperation modal on the main window (real Print panel with
/// preview and PDF export). The in-webview equivalent does not exist:
/// window.print() is a silent no-op in WKWebView on macOS, which is why
/// the old sandboxed-iframe print button did nothing.
#[tauri::command]
async fn print_html(
    window: tauri::WebviewWindow,
    app: tauri::AppHandle,
    html: String,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Unavailable outside OpenMayl".into());
    }
    if html.len() > MAX_PRINT_HTML_BYTES {
        return Err("print document too large".into());
    }
    #[cfg(target_os = "macos")]
    {
        print_html_macos(&app, html).await
    }
    #[cfg(not(target_os = "macos"))]
    {
        // FALLBACK (non-macOS only; the native path above is the macOS
        // implementation): write the sanitized document to a temp file
        // and hand it to the system opener.
        print_html_fallback(&app, &html)
    }
}

#[cfg(not(target_os = "macos"))]
fn print_html_fallback(app: &tauri::AppHandle, html: &str) -> Result<(), String> {
    use std::io::Write;
    let mut file = tempfile::Builder::new()
        .prefix("emayl-print-")
        .suffix(".html")
        .tempfile()
        .map_err(|e| format!("failed to create print document: {e}"))?;
    file.write_all(html.as_bytes())
        .map_err(|e| format!("failed to write print document: {e}"))?;
    let path = file.into_temp_path();
    app.opener()
        .open_path(path.to_string_lossy().into_owned(), None::<&str>)
        .map_err(|e| format!("failed to open print document: {e}"))?;
    // The system opener returns before the browser has read the file.
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(120)).await;
        drop(path);
    });
    Ok(())
}

#[cfg(target_os = "macos")]
async fn print_html_macos(app: &tauri::AppHandle, html: String) -> Result<(), String> {
    use tauri::Manager;
    let window = app
        .get_webview_window("main")
        .ok_or_else(|| "main window not found".to_string())?;
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    // Closure runs on the main thread (Tauri with_webview guarantee);
    // it loads the document, blocks in the modal print panel, then
    // reports back. The recv waits on a blocking thread so the async
    // runtime is not parked behind a user-paced modal panel.
    window
        .with_webview(move |platform| {
            let _ = tx.send(print_with_platform_webview(&platform, &html));
        })
        .map_err(|e| format!("failed to reach platform webview: {e}"))?;
    tauri::async_runtime::spawn_blocking(move || {
        rx.recv()
            .unwrap_or_else(|_| Err("print operation did not complete".to_string()))
    })
    .await
    .map_err(|e| format!("print task failed to join: {e}"))?
}

/// Pump the main runloop briefly so an offscreen WKWebView load can make
/// progress (network/process callbacks are delivered on the main loop).
#[cfg(target_os = "macos")]
fn pump_main_runloop(mode: &objc2_foundation::NSString, runloop: &objc2::runtime::AnyObject) {
    use objc2::class;
    use objc2::msg_send;
    unsafe {
        // The limit date must stay fresh per pump: a hoisted NSDate is in
        // the past after the first 10ms, so runMode:beforeDate: would
        // return immediately every iteration (busy spin, and callbacks
        // may never be serviced). The caller hoists the mode/runloop
        // (the per-iteration allocations that matter) outside its loop.
        let date: objc2::rc::Retained<objc2::runtime::AnyObject> =
            msg_send![class!(NSDate), dateWithTimeIntervalSinceNow: 0.01f64];
        let _: bool = msg_send![runloop, runMode: mode, beforeDate: &*date];
    }
}

/// Shared load-completion state for the print navigation delegate.
/// The delegate (weakly referenced by the webview) holds only this Arc
/// state — never the webview — so there is no retain cycle and the
/// drop order stays obvious.
#[cfg(target_os = "macos")]
mod print_nav {
    use std::sync::{Arc, Mutex};

    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, ProtocolObject};
    use objc2::{define_class, msg_send, DeclaredClass, MainThreadMarker, MainThreadOnly};
    use objc2_foundation::{NSError, NSObjectProtocol};
    use objc2_web_kit::{WKNavigation, WKNavigationDelegate, WKWebView};

    #[derive(Clone, Default)]
    pub struct LoadState {
        inner: Arc<Mutex<LoadInner>>,
    }

    #[derive(Default)]
    struct LoadInner {
        finished: bool,
        error: Option<String>,
    }

    impl LoadState {
        pub fn snapshot(&self) -> (bool, Option<String>) {
            let g = self.inner.lock().unwrap();
            (g.finished, g.error.clone())
        }
        fn finish(&self) {
            self.inner.lock().unwrap().finished = true;
        }
        fn fail(&self, msg: String) {
            let mut g = self.inner.lock().unwrap();
            g.error = Some(msg);
            g.finished = true;
        }
    }

    pub struct Ivars {
        state: LoadState,
    }

    // define_class! (NOT declare_class! — a compile-error stub in
    // objc2 0.6.5). Shape copied from wry 0.58.2's
    // WryNavigationDelegate, whose impl takes &WKNavigation (not
    // Option<&WKNavigation> as the generated trait text suggests).
    define_class!(
        #[unsafe(super(NSObject))]
        #[thread_kind = MainThreadOnly]
        #[ivars = Ivars]
        pub struct PrintNavDelegate;

        unsafe impl NSObjectProtocol for PrintNavDelegate {}

        unsafe impl WKNavigationDelegate for PrintNavDelegate {
            #[unsafe(method(webView:didFinishNavigation:))]
            fn did_finish(&self, _webview: &WKWebView, _navigation: &WKNavigation) {
                self.ivars().state.finish();
            }

            #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
            fn did_fail_provisional(&self, _w: &WKWebView, _n: &WKNavigation, error: &NSError) {
                self.ivars()
                    .state
                    .fail(error.localizedDescription().to_string());
            }

            #[unsafe(method(webView:didFailNavigation:withError:))]
            fn did_fail(&self, _w: &WKWebView, _n: &WKNavigation, error: &NSError) {
                self.ivars()
                    .state
                    .fail(error.localizedDescription().to_string());
            }

            #[unsafe(method(webViewWebContentProcessDidTerminate:))]
            fn did_terminate(&self, _webview: &WKWebView) {
                self.ivars()
                    .state
                    .fail("web content process terminated".into());
            }
        }
    );

    impl PrintNavDelegate {
        pub fn new(mtm: MainThreadMarker, state: LoadState) -> Retained<Self> {
            let this = mtm.alloc::<Self>().set_ivars(Ivars { state });
            unsafe { msg_send![super(this), init] }
        }

        pub fn as_protocol_ref(&self) -> &ProtocolObject<dyn WKNavigationDelegate> {
            ProtocolObject::from_ref(self)
        }
    }
}

/// Load the print document into a throwaway offscreen WKWebView (JS
/// disabled) and run it through NSPrintOperation modal on the main
/// window. Main thread only (called from the with_webview closure).
///
/// Uses the webview's OWN printOperationWithPrintInfo: (WKWebView,
/// macOS 11+) — it paginates/scales web content properly, unlike the
/// generic view operation which tiles the bitmap. wry 0.58.2 prints
/// the same way. Guarded by respondsToSelector because tauri.conf.json
/// still declares minimumSystemVersion 10.15; on older systems the
/// generic NSPrintOperation fallback runs instead.
#[cfg(target_os = "macos")]
#[allow(deprecated)] // WKPreferences.setJavaScriptEnabled: intentional belt-and-suspenders alongside WKWebpagePreferences
fn print_with_platform_webview(
    platform: &tauri::webview::PlatformWebview,
    html: &str,
) -> Result<(), String> {
    use objc2::rc::autoreleasepool;
    use objc2::{sel, MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSPrintInfo, NSPrintOperation, NSWindow};
    use objc2_core_foundation::{CGPoint, CGRect, CGSize};
    use objc2_foundation::{NSObjectProtocol, NSString};
    use objc2_web_kit::{WKWebView, WKWebViewConfiguration, WKWebpagePreferences};

    use print_nav::{LoadState, PrintNavDelegate};

    autoreleasepool(|_pool| unsafe {
        let mtm = MainThreadMarker::new()
            .ok_or_else(|| "printing must run on the main thread".to_string())?;
        let ns_window: &NSWindow = &*platform.ns_window().cast::<NSWindow>();

        let config = WKWebViewConfiguration::new(mtm);
        // Two independent switches, both off: the deprecated-but-honoured
        // preferences setter (all supported macOS) and the modern
        // webpage-preferences API (macOS 11+, guarded below).
        let prefs = config.preferences();
        prefs.setJavaScriptEnabled(false);
        if config.respondsToSelector(sel!(setDefaultWebpagePreferences:)) {
            let page_prefs = WKWebpagePreferences::new(mtm);
            page_prefs.setAllowsContentJavaScript(false);
            config.setDefaultWebpagePreferences(Some(&page_prefs));
        }

        // Offscreen frame (outside the window bounds, clipped invisible)
        // at a normal print-readable width.
        let frame = CGRect::new(CGPoint::new(-10000.0, -10000.0), CGSize::new(800.0, 1000.0));
        let webview = WKWebView::initWithFrame_configuration(WKWebView::alloc(mtm), frame, &config);

        // navigationDelegate is WEAK: this Retained local must outlive
        // the load + print below or WebKit silently loses its delegate.
        let state = LoadState::default();
        let delegate = PrintNavDelegate::new(mtm, state.clone());
        webview.setNavigationDelegate(Some(delegate.as_protocol_ref()));

        if let Some(content_view) = ns_window.contentView() {
            content_view.addSubview(&webview);
        }
        let html_ns = NSString::from_str(html);
        let _navigation = webview.loadHTMLString_baseURL(&html_ns, None);

        // Wait for the delegate (not isLoading polling, which is racy
        // and cannot distinguish failure): pump the main runloop (WebKit
        // callbacks arrive there) until finished/failed, bounded.
        // Failure is an Err (never print a blank/error page); a timeout
        // is an Err too — printing anyway could emit a blank document.
        // Hoist the runloop + mode outside the pump loop: creating them
        // per iteration allocated an NSString/runloop handle ~1000x over
        // a 10s bound. Both are Retained (strong) refs held across the
        // loop inside this autoreleasepool — sound; only the per-pump
        // limit date is created fresh (see pump_main_runloop).
        use objc2::runtime::AnyObject;
        use objc2::{class, msg_send};
        let runloop: objc2::rc::Retained<AnyObject> = msg_send![class!(NSRunLoop), mainRunLoop];
        let mode = NSString::from_str("kCFRunLoopDefaultMode");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let (finished, error) = state.snapshot();
            if finished {
                if let Some(e) = error {
                    webview.setNavigationDelegate(None);
                    webview.removeFromSuperview();
                    return Err(format!("print load failed: {e}"));
                }
                break;
            }
            if std::time::Instant::now() >= deadline {
                webview.setNavigationDelegate(None);
                webview.removeFromSuperview();
                return Err("print document did not load in time".to_string());
            }
            pump_main_runloop(&mode, &runloop);
        }

        // sharedPrintInfo left UNMUTATED (process-wide singleton; wry
        // mutates its margins upstream — we deliberately do not).
        let print_info = NSPrintInfo::sharedPrintInfo();
        let operation = if webview.respondsToSelector(sel!(printOperationWithPrintInfo:)) {
            // macOS 11+: the webview's own paginating operation.
            webview.printOperationWithPrintInfo(&print_info)
        } else {
            // Older-system fallback (minimumSystemVersion is still 10.15).
            NSPrintOperation::printOperationWithView_printInfo(&webview, &print_info)
        };
        operation.setShowsPrintPanel(true);
        operation.setShowsProgressPanel(true);
        operation.setCanSpawnSeparateThread(true);
        operation.runOperationModalForWindow_delegate_didRunSelector_contextInfo(
            ns_window,
            None,
            None,
            std::ptr::null_mut(),
        );

        // Detach before drop so the locals are the last references.
        webview.setNavigationDelegate(None);
        webview.removeFromSuperview();
        Ok(())
    })
}

/// Native menu bar (macOS-appropriate): app menu with Settings… (⌘,),
/// File/Edit/Window built from Tauri predefined items so Undo/Redo/Cut/
/// Copy/Paste/Select All, Close Window (⌘W), Minimize and Quit keep
/// standard AppKit behavior through the WKWebView. The Settings item
/// emits "menu:open-settings"; the frontend listens in sync-bridge.tsx
/// and navigates to /settings. No custom accelerators beyond ⌘, — the
/// app's plain-key hotkeys (c, g+j/k, ⌘K) are untouched.
fn build_app_menu<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
) -> tauri::Result<tauri::menu::Menu<R>> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem, Submenu};
    let app_menu = Submenu::with_items(
        app,
        app.package_info().name.clone(),
        true,
        &[
            &PredefinedMenuItem::about(app, None, None)?,
            &PredefinedMenuItem::separator(app)?,
            &MenuItem::with_id(
                app,
                "open-settings",
                "Settings...",
                true,
                Some("CmdOrCtrl+,"),
            )?,
            &MenuItem::with_id(
                app,
                "lock-emayl",
                "Lock OpenMayl",
                true,
                Some("CmdOrCtrl+Shift+L"),
            )?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, None)?,
            &PredefinedMenuItem::hide_others(app, None)?,
            &PredefinedMenuItem::show_all(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::quit(app, None)?,
        ],
    )?;
    let file_menu = Submenu::with_items(
        app,
        "File",
        true,
        &[
            &MenuItem::with_id(
                app,
                "new-message",
                "New Message",
                true,
                Some("CmdOrCtrl+N"),
            )?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, None)?,
        ],
    )?;
    let edit_menu = Submenu::with_items(
        app,
        "Edit",
        true,
        &[
            &PredefinedMenuItem::undo(app, None)?,
            &PredefinedMenuItem::redo(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, None)?,
            &PredefinedMenuItem::copy(app, None)?,
            &PredefinedMenuItem::paste(app, None)?,
            &PredefinedMenuItem::select_all(app, None)?,
        ],
    )?;
    let window_menu = Submenu::with_items(
        app,
        "Window",
        true,
        &[
            &PredefinedMenuItem::minimize(app, None)?,
            &PredefinedMenuItem::maximize(app, None)?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, None)?,
        ],
    )?;
    Menu::with_items(app, &[&app_menu, &file_menu, &edit_menu, &window_menu])
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let log_guard = init_logging();
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.plugin(tauri_plugin_updater::Builder::new().build());
    let result = builder
        .plugin(tauri_plugin_opener::init())
        .on_menu_event(|app, event| {
            if event.id().as_ref() == "open-settings" {
                let _ = app.emit("menu:open-settings", ());
            } else if event.id().as_ref() == "lock-emayl" {
                let _ = app.emit("menu:lock-emayl", ());
            } else if event.id().as_ref() == "new-message" {
                show_main_window(app);
                let _ = app.emit("menu:new-message", ());
            }
        })
        .on_window_event(|window, event| {
            window_state::on_window_event(window, event);
            // Retry the frosted backdrop on first focus (the setup-time
            // apply can race window creation on some macOS versions);
            // Tauri 2.13 has no WindowEvent::Shown variant.
            // apply_sidebar_vibrancy no-ops after the first success, so
            // this never stacks duplicate views.
            #[cfg(target_os = "macos")]
            if matches!(event, tauri::WindowEvent::Focused(true)) && window.label() == "main" {
                if let Some(main) = window.app_handle().get_webview_window("main") {
                    apply_sidebar_vibrancy(&main);
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (window, event);
        })
        .setup(|app| {
            // Vault init failures return a clear error so run() can log it
            // and exit cleanly; never panic or delete user data.
            let vault_dir = app
                .path()
                .app_local_data_dir()
                .map_err(|error| {
                    format!(
                        "OpenMayl could not resolve its local data directory: {error}. No data was changed or deleted."
                    )
                })?
                .join("emayl-vault");
            if let Err(error) = vault::init(vault_dir) {
                return Err(format!(
                    "OpenMayl could not open its credential vault: {error}. Your existing data was not changed or deleted; check permissions on the app data directory and restart OpenMayl."
                )
                .into());
            }

            // Open (or create + migrate) the engine database before the
            // window is built so startup failures exit cleanly instead of
            // leaving a half-started shell. On open/migration failure the
            // helper backs up the files beside the original (except for a
            // newer schema, which is refused untouched) and returns a clear
            // message.
            let db_path = engine_db_path(app.handle());
            let storage = Arc::new(open_engine_storage_or_message(&db_path)?);

            // Main window is built in code (see build_main_window) so the
            // validated new-window handler attaches; tauri.conf.json carries
            // no `app.windows` entries anymore.
            build_main_window(app)?;

            // Migration 0010 creates its search/contact tables empty on
            // existing mailboxes and leaves a marker; finish the backfill in
            // bounded transactions after the window is visible so upgrading
            // a large mailbox never blocks launch. Reads fall back to
            // parsed_json until the marker flips to complete.
            let backfill_storage = storage.clone();
            tauri::async_runtime::spawn_blocking(move || loop {
                match backfill_storage.backfill_message_search_index_chunk(2_000) {
                    Ok(true) => break,
                    Ok(false) => {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "message search index backfill failed");
                        break;
                    }
                }
            });

            // Lazy blob-storage migration (compressed raw MIME,
            // deduped parsed_json bodies): bounded chunks after
            // the window is visible, cursor persisted in settings so it
            // resumes across restarts and never blocks launch.
            let migrate_storage = storage.clone();
            tauri::async_runtime::spawn_blocking(move || loop {
                match migrate_storage.migrate_blob_storage_chunk(500) {
                    Ok(true) => break,
                    Ok(false) => {
                        std::thread::sleep(std::time::Duration::from_millis(20));
                    }
                    Err(error) => {
                        tracing::warn!(%error, "blob storage migration chunk failed");
                        break;
                    }
                }
            });

            // Native menu bar (see build_app_menu): app-wide on macOS.
            app.handle().set_menu(build_app_menu(app.handle())?)?;

            let secrets = Arc::new(vault::VaultStore::default());

            // Sync engine orchestration: watchers, outbox loop, status events.
            let sync = Arc::new(SyncManager::new(
                storage.clone(),
                Arc::new(TauriEvents::new(app.handle().clone(), storage.clone())),
                secrets.clone(),
            ));

            // Resume watchers for accounts that already exist on this machine.
            // CRITICAL: setup() runs OUTSIDE any Tokio context; add_account
            // spawns tasks (tokio::spawn) and would panic ("no reactor running")
            // if called directly — which crashed the app at startup whenever an
            // account existed. Route through Tauri's async runtime instead.
            if !vault::status()?.1 {
                let accounts = storage.list_accounts()?;
                let sync = sync.clone();
                tauri::async_runtime::spawn(async move {
                    for account in &accounts {
                        // Local repairs first (no credentials needed), then sync.
                        sync.run_local_backfills(&account.id);
                        sync.add_account(&account.id);
                    }
                });
            }

            app.manage(AppState {
                storage,
                sync,
                secrets,
                imap_validator: ipc::real_imap_login_validator(),
                create_lock: tokio::sync::Mutex::new(()),
            });

            let version = env!("CARGO_PKG_VERSION").to_string();
            let _ = app.handle().emit("app:ready", version);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            mac::mac_control, mac::lock_all_windows, mac::set_screen_lock, mac::export_diagnostics,
            mailto::take_pending_mailto,
            set_dock_badge,
            credentials::vault_status, credentials::vault_unlock, credentials::vault_change,
            emayler::emayler_login,
            emayler::emayler_sync_names,
            emayler::emayler_background_status,
            app_ready,
            trpc_invoke,
            print_html,
            open_mail_window,
            #[cfg(target_os = "macos")]
            window_zoom::zoom_step,
            ai::local_ai,
            #[cfg(target_os = "macos")]
            updates::release_update,
            aliases::create_alias,
            mac::event_alert,
            dav::dav_servers, dav::dav_request, dav::dav_connect, dav::dav_disconnect,
            emayler::emayler_offers,
            mail_settings::mail_settings,
            files::dryve, files::dryve_part,
            files::webdav_servers, files::webdav_request, files::webdav_connect, files::webdav_disconnect,
            files::webdav_put, files::files_open, files::files_save
        ])
        .build(tauri::generate_context!())
        .map(|app| {
            app.run(|handle, event| {
                window_state::on_run_event(handle, &event);
                // mailto: links the OS hands to OpenMayl (macOS "Opened" event).
                #[cfg(target_os = "macos")]
                if let tauri::RunEvent::Opened { urls } = &event {
                    show_main_window(handle);
                    mailto::handle_opened(handle, urls);
                }
            });
        });
    // No native dialog plugin is a dependency here, so report fatal startup
    // errors through the log file and stderr, flush the log, and exit cleanly
    // (without panicking) instead of aborting with an `expect`.
    if let Err(error) = result {
        tracing::error!("OpenMayl could not start: {error}");
        eprintln!("OpenMayl could not start: {error}");
        drop(log_guard);
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::{dock_badge_value, validated_new_window_url, MAX_DOCK_BADGE};
    use tauri::Url;

    #[test]
    fn dock_badge_clears_at_zero_and_caps_large_counts() {
        assert_eq!(dock_badge_value(0), None);
        assert_eq!(dock_badge_value(7), Some(7));
        assert_eq!(dock_badge_value(u32::MAX), Some(i64::from(MAX_DOCK_BADGE)));
    }

    fn validated(raw: &str) -> Option<String> {
        validated_new_window_url(&Url::parse(raw).expect("test URL parses"))
    }

    #[test]
    fn allows_web_and_protocol_targets() {
        assert_eq!(
            validated("https://example.com/path?q=1").as_deref(),
            Some("https://example.com/path?q=1")
        );
        assert!(validated("http://example.com").is_some());
        assert!(validated("HTTPS://EXAMPLE.COM/").is_some());
        assert!(validated("mailto:team@example.com?subject=Hi").is_some());
        assert!(validated("tel:+15551234567").is_some());
    }

    #[test]
    fn denies_everything_else() {
        // Inert synthetic strings only; asserted as data, never opened.
        for raw in [
            "javascript:alert(1)",
            "data:text/html;base64,AA==",
            "file:///etc/hosts",
            "blob:https://example.com/1234",
            "about:blank",
            "vbscript:msgbox(1)",
            "cid:logo-1",
            "http://",
        ] {
            let parsed = Url::parse(raw);
            let outcome = parsed
                .as_ref()
                .map(validated_new_window_url)
                .unwrap_or(None);
            assert_eq!(outcome, None, "must deny: {raw}");
        }
    }

    #[test]
    fn mail_window_stays_on_the_app_and_encodes_the_thread() {
        use super::mail_window_url;
        let current = Url::parse("http://tauri.localhost/mail/bin?threadId=old").expect("url");
        let target = mail_window_url(&current, "bin", "root@example.com").expect("target");
        assert_eq!(target.path(), "/mail/bin");
        assert_eq!(target.query(), Some("threadId=root%40example.com"));
        assert!(mail_window_url(&current, "../settings", "root@example.com").is_err());
        assert!(mail_window_url(&current, "bin", "a/b").is_err());
        let external = Url::parse("https://example.com/mail/bin").expect("url");
        assert!(mail_window_url(&external, "bin", "root@example.com").is_err());
    }

    #[test]
    fn newer_schema_database_is_refused_without_backup() {
        use super::open_engine_storage_or_message;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("emayl.db");
        {
            let conn = rusqlite::Connection::open(&path).expect("open raw db");
            conn.execute_batch(
                "CREATE TABLE _migrations (version INTEGER PRIMARY KEY, name TEXT NOT NULL, applied_at TEXT NOT NULL);                  INSERT INTO _migrations(version, name, applied_at) VALUES (999, 'future', '2026-01-01T00:00:00Z');",
            )
            .expect("future schema");
        }
        let message = match open_engine_storage_or_message(&path) {
            Ok(_) => panic!("newer schema must be refused"),
            Err(message) => message,
        };
        assert!(message.contains("newer version of OpenMayl"), "{message}");
        assert!(message.contains("999"), "{message}");
        let backups: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read dir")
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains(".backup-"))
            .collect();
        assert!(
            backups.is_empty(),
            "newer schema must not be backed up: {backups:?}"
        );
        let conn = rusqlite::Connection::open(&path).expect("reopen raw");
        let version: i64 = conn
            .query_row("SELECT MAX(version) FROM _migrations", [], |row| row.get(0))
            .expect("version");
        assert_eq!(version, 999);
    }

    #[test]
    fn open_failure_backs_up_database_files_without_deleting() {
        use super::open_engine_storage_or_message;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("emayl.db");
        {
            let conn = rusqlite::Connection::open(&path).expect("open raw db");
            conn.execute_batch(
                "CREATE TABLE _migrations (broken INTEGER);                  INSERT INTO _migrations(broken) VALUES (1);",
            )
            .expect("broken bookkeeping");
        }
        let message = match open_engine_storage_or_message(&path) {
            Ok(_) => panic!("broken migration bookkeeping must fail"),
            Err(message) => message,
        };
        assert!(
            message.contains("backup"),
            "message names backup: {message}"
        );
        assert!(path.exists(), "original database must not be deleted");
        let current = std::fs::read(&path).expect("read current db");
        let backups: Vec<_> = std::fs::read_dir(dir.path())
            .expect("read dir")
            .flatten()
            .filter(|entry| {
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("emayl.db.backup-")
            })
            .map(|entry| entry.path())
            .collect();
        assert_eq!(backups.len(), 1, "expected one db backup: {backups:?}");
        assert_eq!(std::fs::read(&backups[0]).expect("read backup"), current);
    }

    #[test]
    fn database_backup_copies_wal_and_shm_sidecars() {
        use super::backup_database_files;
        let dir = tempfile::tempdir().expect("tempdir");
        let db = dir.path().join("emayl.db");
        let wal = dir.path().join("emayl.db-wal");
        let shm = dir.path().join("emayl.db-shm");
        std::fs::write(&db, b"db").expect("write db");
        std::fs::write(&wal, b"wal").expect("write wal");
        std::fs::write(&shm, b"shm").expect("write shm");
        let created =
            backup_database_files(&db, "20260101T000000Z").expect("backup database files");
        assert_eq!(created.len(), 3);
        assert_eq!(
            std::fs::read(dir.path().join("emayl.db.backup-20260101T000000Z")).expect("db backup"),
            b"db"
        );
        assert_eq!(
            std::fs::read(dir.path().join("emayl.db-wal.backup-20260101T000000Z"))
                .expect("wal backup"),
            b"wal"
        );
        assert_eq!(
            std::fs::read(dir.path().join("emayl.db-shm.backup-20260101T000000Z"))
                .expect("shm backup"),
            b"shm"
        );
        assert_eq!(std::fs::read(&db).expect("db"), b"db");
        assert_eq!(std::fs::read(&wal).expect("wal"), b"wal");
        assert_eq!(std::fs::read(&shm).expect("shm"), b"shm");
    }

    #[cfg(unix)]
    #[test]
    fn log_directory_and_files_are_owner_only() {
        use super::{harden_directory, harden_log_files, OwnerOnlyLogWriter};
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().expect("tempdir");
        let log_dir = dir.path().join("logs");
        std::fs::create_dir(&log_dir).expect("create logs dir");
        std::fs::set_permissions(&log_dir, std::fs::Permissions::from_mode(0o755))
            .expect("widen logs dir");
        harden_directory(&log_dir);
        let mode = |path: &std::path::Path| {
            std::fs::metadata(path)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777
        };
        assert_eq!(mode(&log_dir), 0o700);

        let appender = tracing_appender::rolling::daily(&log_dir, "emayl.log");
        let mut writer = OwnerOnlyLogWriter {
            inner: appender,
            dir: log_dir.clone(),
        };
        writer.write_all(b"first line\n").expect("write log");
        writer.flush().expect("flush log");

        let log_files: Vec<_> = std::fs::read_dir(&log_dir)
            .expect("read logs")
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| {
                path.file_name()
                    .is_some_and(|name| name.to_string_lossy().starts_with("emayl.log"))
            })
            .collect();
        assert_eq!(log_files.len(), 1, "expected one log file: {log_files:?}");
        assert_eq!(mode(&log_files[0]), 0o600);

        let unrelated = log_dir.join("notes.txt");
        std::fs::write(&unrelated, b"x").expect("write unrelated");
        std::fs::set_permissions(&unrelated, std::fs::Permissions::from_mode(0o644))
            .expect("widen unrelated");
        harden_log_files(&log_dir);
        assert_eq!(mode(&unrelated), 0o644, "non-log files are left alone");
    }
}
