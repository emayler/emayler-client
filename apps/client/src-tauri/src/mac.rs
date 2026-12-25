use tauri::Manager;

#[cfg(apple_intelligence)]
extern "C" {
    fn emayl_mac_action(action: i32, sound: i32, start: i32, end: i32) -> i32;
    fn emayl_mac_notify(sound: i32, title: *const std::os::raw::c_char, body: *const std::os::raw::c_char) -> i32;
}

// Swift actions: 0 authenticate, 1 request, 2 status, 3 test, 5 screen locked,
// 6 local hour + 1 (0 = unknown).
fn perform_code(action: i32, sound: bool, start: i32, end: i32) -> i32 {
    #[cfg(apple_intelligence)]
    // Only integer values cross the Swift boundary. No borrowed pointers.
    unsafe {
        emayl_mac_action(action, sound as i32, start, end)
    }
    #[cfg(not(apple_intelligence))]
    {
        let _ = (action, sound, start, end);
        0
    }
}

fn perform(action: i32, sound: bool, start: i32, end: i32) -> bool {
    perform_code(action, sound, start, end) == 1
}

/// Delivers a notification with explicit text. The C strings outlive the
/// synchronous call; Swift copies them before returning.
fn notify(sound: bool, title: &str, body: &str) -> bool {
    #[cfg(apple_intelligence)]
    {
        let clean = |text: &str| std::ffi::CString::new(text.replace('\0', "")).unwrap_or_default();
        let (title, body) = (clean(title), clean(body));
        unsafe { emayl_mac_notify(sound as i32, title.as_ptr(), body.as_ptr()) == 1 }
    }
    #[cfg(not(apple_intelligence))]
    {
        let _ = (sound, title, body);
        false
    }
}

/// True when `hour` (0-23, Mac local time) falls inside the quiet window.
/// The window may wrap midnight (22 -> 8); start == end means no quiet hours.
pub fn quiet_hours_active(hour: i32, start: i32, end: i32) -> bool {
    if start == end {
        false
    } else if start < end {
        hour >= start && hour < end
    } else {
        hour >= start || hour < end
    }
}

const QUIET_START: i32 = 22;
const QUIET_END: i32 = 8;
const GENERIC_TITLE: &str = "OpenMayl";
const GENERIC_BODY: &str = "You have new mail.";

/// Notification text for the chosen preview mode. Details are never shown
/// while the app lock is on, when several threads arrived together, or when
/// the sender is unknown.
pub fn notification_text(
    mode: &str,
    locked: bool,
    candidates: &[mail_storage::NewMailCandidate],
) -> (String, String) {
    let generic = (GENERIC_TITLE.to_string(), GENERIC_BODY.to_string());
    let [only] = candidates else { return generic };
    if locked || !matches!(mode, "sender" | "details") {
        return generic;
    }
    let single_line = |text: &str| {
        let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
        line.chars().take(120).collect::<String>()
    };
    let sender = [only.sender_name.as_deref(), only.sender_email.as_deref()]
        .into_iter()
        .flatten()
        .map(single_line)
        .find(|name| !name.is_empty());
    let Some(sender) = sender else { return generic };
    match (mode, only.subject.as_deref().map(single_line)) {
        ("details", Some(subject)) if !subject.is_empty() => (sender, subject),
        _ => (sender, "New mail".to_string()),
    }
}

/// Posts the new-mail alert unless alerts are off or it is quiet time.
pub fn new_mail(
    settings: &serde_json::Value,
    locked: bool,
    candidates: Vec<mail_storage::NewMailCandidate>,
) {
    if settings["desktopAlerts"] != true {
        return;
    }
    let sound = settings["alertSound"] == true;
    let quiet = settings["nightQuiet"] == true;
    let mode = settings["notificationPreview"].as_str().unwrap_or("hidden").to_string();
    tauri::async_runtime::spawn_blocking(move || {
        if quiet {
            let hour = perform_code(6, false, 0, 0) - 1;
            if hour >= 0 && quiet_hours_active(hour, QUIET_START, QUIET_END) {
                return;
            }
        }
        let (title, body) = notification_text(&mode, locked, &candidates);
        notify(sound, &title, &body);
    });
}

/// True when the native Swift bridge (authentication, screen-lock state,
/// notifications) is compiled into this build. Older SDKs and Intel builds
/// compile it out; the webview then hides or disables the controls that
/// depend on it, so nobody can enable a lock they cannot open again.
pub const fn bridge_available() -> bool {
    cfg!(apple_intelligence)
}

/// Event payload for "lock the other windows" (`except` is the caller) or
/// "lock every window" (null), the same `menu:lock-emayl` event the menu sends.
fn lock_payload(caller: &str, include_self: bool) -> serde_json::Value {
    if include_self {
        serde_json::Value::Null
    } else {
        serde_json::json!({ "except": caller })
    }
}

/// Locks every open OpenMayl window (Lock now) or all but the caller (after
/// enabling the lock in Settings). Each window checks the shared lock
/// setting itself, so this can only lock, never unlock.
#[tauri::command]
pub fn lock_all_windows(
    window: tauri::WebviewWindow,
    include_self: bool,
) -> Result<(), String> {
    use tauri::Emitter;
    if window.label() != "main" && !window.label().starts_with("mail-") {
        return Err("Unavailable".into());
    }
    window
        .app_handle()
        .emit("menu:lock-emayl", lock_payload(window.label(), include_self))
        .map_err(|_| "Unavailable".to_owned())
}

#[tauri::command]
pub async fn mac_control(
    window: tauri::WebviewWindow,
    action: String,
    sound: Option<bool>,
) -> Result<bool, String> {
    // Extra mail windows carry their own lock screen and must be able to
    // unlock; every other window label is refused.
    if window.label() != "main" && !window.label().starts_with("mail-") {
        return Err("Unavailable".into());
    }
    if action == "available" {
        return Ok(bridge_available());
    }
    let code = match action.as_str() {
        "authenticate" => 0,
        "request" => 1,
        "status" => 2,
        "test" => 3,
        "screenLocked" => 5,
        _ => return Err("Unknown action".into()),
    };
    tauri::async_runtime::spawn_blocking(move || perform(code, sound.unwrap_or(false), 0, 0))
        .await
        .map_err(|_| "Unavailable".to_owned())
}

/// A calendar reminder, under the same switches as new mail: alerts on, quiet
/// hours, and nothing about the event while details are hidden or the app is locked.
#[tauri::command]
pub fn event_alert(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::ipc::AppState>,
    title: String,
    body: String,
    hidden: String,
) -> Result<(), String> {
    if window.label() != "main" {
        return Err("Unavailable".into());
    }
    let read = |key| state.storage.get_setting(key).ok().flatten();
    let settings = read("userSettings").unwrap_or_default();
    if settings["desktopAlerts"] != true {
        return Ok(());
    }
    let locked = read("screenLockEnabled") == Some(serde_json::json!(true));
    let detail = !locked && settings["notificationPreview"] == "details";
    let sound = settings["alertSound"] == true;
    let quiet = settings["nightQuiet"] == true;
    tauri::async_runtime::spawn_blocking(move || {
        let hour = perform_code(6, false, 0, 0) - 1;
        if quiet && hour >= 0 && quiet_hours_active(hour, QUIET_START, QUIET_END) {
            return;
        }
        let short = |text: String| text.chars().take(120).collect::<String>();
        if detail {
            notify(sound, &short(title), &short(body));
        } else {
            notify(sound, GENERIC_TITLE, &short(hidden));
        }
    });
    Ok(())
}

/// Mirrors the webview's lock switch so notifications can hide details
/// while the app lock is on (the lock itself lives in the webview).
#[tauri::command]
pub fn set_screen_lock(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::ipc::AppState>,
    enabled: bool,
) -> Result<(), String> {
    if window.label() != "main" && !window.label().starts_with("mail-") {
        return Err("Unavailable".into());
    }
    state
        .storage
        .set_setting("screenLockEnabled", &serde_json::json!(enabled))
        .map_err(|_| "Storage unavailable".to_owned())
}

#[tauri::command]
pub fn export_diagnostics(
    window: tauri::WebviewWindow,
    state: tauri::State<'_, crate::ipc::AppState>,
) -> Result<String, String> {
    use std::io::Write;
    if window.label() != "main" {
        return Err("Unavailable".into());
    }
    let (accounts, drafts, pending) = state
        .storage
        .removal_summary(None)
        .map_err(|_| "Storage unavailable")?;
    let report = serde_json::json!({"version":env!("CARGO_PKG_VERSION"),"platform":std::env::consts::OS,"arch":std::env::consts::ARCH,"accounts":accounts,"drafts":drafts,"outgoing":pending});
    let file = format!("OpenMayl-diagnostics-{}.json", uuid::Uuid::new_v4());
    let path = window
        .path()
        .download_dir()
        .map_err(|_| "Downloads unavailable")?
        .join(&file);
    std::fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)
        .and_then(|mut f| f.write_all(report.to_string().as_bytes()))
        .map_err(|_| "Could not save diagnostics")?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mail_storage::NewMailCandidate;

    fn one(name: Option<&str>, email: Option<&str>, subject: Option<&str>) -> Vec<NewMailCandidate> {
        vec![NewMailCandidate {
            thread_id: "t".into(),
            sender_name: name.map(Into::into),
            sender_email: email.map(Into::into),
            subject: subject.map(Into::into),
        }]
    }

    #[test]
    fn lock_broadcast_targets_everyone_or_everyone_but_the_caller() {
        assert!(lock_payload("main", true).is_null());
        assert_eq!(lock_payload("main", false)["except"], "main");
        assert_eq!(bridge_available(), cfg!(apple_intelligence));
    }

    #[test]
    fn quiet_hours_cross_midnight_and_edges() {
        // 22:00 -> 08:00 wraps midnight.
        for hour in [22, 23, 0, 3, 7] {
            assert!(quiet_hours_active(hour, 22, 8), "{hour} is quiet");
        }
        for hour in [8, 12, 21] {
            assert!(!quiet_hours_active(hour, 22, 8), "{hour} is not quiet");
        }
        // Same-day window and the disabled (start == end) case.
        assert!(quiet_hours_active(13, 12, 14) && !quiet_hours_active(14, 12, 14));
        assert!(!(0..24).any(|hour| quiet_hours_active(hour, 0, 0)));
        assert!(!(0..24).any(|hour| quiet_hours_active(hour, 9, 9)));
    }

    #[test]
    fn preview_modes_never_leak_more_than_chosen() {
        let mail = one(Some("Ann"), Some("ann@x.com"), Some("Salary\nreview"));
        let generic = ("OpenMayl".to_string(), "You have new mail.".to_string());
        assert_eq!(notification_text("hidden", false, &mail), generic);
        assert_eq!(notification_text("", false, &mail), generic);
        assert_eq!(notification_text("bogus", false, &mail), generic);
        assert_eq!(notification_text("sender", false, &mail), ("Ann".into(), "New mail".into()));
        assert_eq!(notification_text("details", false, &mail), ("Ann".into(), "Salary review".into()));
        // App lock on: details are always hidden.
        assert_eq!(notification_text("details", true, &mail), generic);
        // Several threads, no candidates or no usable sender stay generic.
        let two = [mail.clone(), mail.clone()].concat();
        assert_eq!(notification_text("details", false, &two), generic);
        assert_eq!(notification_text("details", false, &[]), generic);
        assert_eq!(notification_text("details", false, &one(Some(" "), None, Some("x"))), generic);
        // Falls back to the address, and caps very long subjects.
        let long = "s".repeat(500);
        let (title, body) = notification_text("details", false, &one(None, Some("a@b.c"), Some(&long)));
        assert_eq!(title, "a@b.c");
        assert_eq!(body.chars().count(), 120);
    }
}
