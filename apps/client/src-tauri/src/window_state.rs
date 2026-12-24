//! Remembers the main window's size, position, maximised and full-screen state
//! across restarts.
//!
//! Why not `tauri-plugin-window-state`: the main window is created in code with a
//! macOS overlay title bar, and the plugin restores *after* the window exists
//! (visible jump from the default size), records the full-screen size as the
//! window's normal size (leaving full screen then keeps a screen-sized window),
//! and only reads the full-screen flag when a close event reaches it, which a
//! macOS Cmd+Q does not always deliver. Here the saved state is applied to the
//! window *builder* (the window is created at its final size, position and
//! full-screen state, so nothing jumps), the windowed geometry is tracked
//! separately from the full-screen / maximised flags, and the file is kept
//! current while the user resizes (throttled), plus written on close and exit.
//!
//! The geometry decision is pure (`plan`, `merge`) and unit tested; the Tauri
//! glue below only reads and writes the window.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, RunEvent, Window, WindowEvent};

const FILE_NAME: &str = "window-state.json";
const MAIN_LABEL: &str = "main";
/// Default and minimum size (logical pixels); the minimum matches the builder.
pub const DEFAULT_SIZE: (f64, f64) = (1280.0, 800.0);
pub const MIN_SIZE: (f64, f64) = (380.0, 600.0);
/// A saved window counts as reachable only when at least this much of it (logical
/// pixels) is on one connected monitor, so the title bar can always be grabbed.
const MIN_VISIBLE: (f64, f64) = (120.0, 80.0);
/// Writes while the user resizes or drags are coalesced into one per interval.
const SAVE_INTERVAL: Duration = Duration::from_millis(300);

/// What is persisted. `width`/`height` are the *windowed* inner size in logical
/// pixels and `position` the windowed outer position in physical pixels; both are
/// only updated while the window is neither maximised, full screen nor minimised,
/// so leaving full screen returns to the window the user had.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub width: f64,
    pub height: f64,
    #[serde(default)]
    pub position: Option<(i32, i32)>,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default)]
    pub fullscreen: bool,
}

impl SavedWindow {
    fn is_sane(&self) -> bool {
        self.width.is_finite()
            && self.height.is_finite()
            && self.width >= 1.0
            && self.height >= 1.0
            && self.width <= 100_000.0
            && self.height <= 100_000.0
    }
}

/// A monitor in physical pixels with its scale factor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MonitorRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale: f64,
}

/// How to create the window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    /// Inner size, logical pixels.
    pub size: (f64, f64),
    /// Outer position, logical pixels; `None` lets the OS place the window.
    pub position: Option<(f64, f64)>,
    pub maximized: bool,
    pub fullscreen: bool,
}

/// The live window as read from the OS.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Live {
    pub maximized: bool,
    pub fullscreen: bool,
    pub minimized: bool,
    /// Outer position (physical) and inner size (logical) of the window right now.
    pub geometry: Option<((i32, i32), (f64, f64))>,
}

/// Folds the live window into the saved state: the windowed geometry only moves
/// while the window is in its normal state, the flags always follow the window.
pub fn merge(prev: Option<SavedWindow>, live: Live) -> SavedWindow {
    let mut next = prev.unwrap_or(SavedWindow {
        width: DEFAULT_SIZE.0,
        height: DEFAULT_SIZE.1,
        position: None,
        maximized: false,
        fullscreen: false,
    });
    next.maximized = live.maximized;
    next.fullscreen = live.fullscreen;
    if !live.maximized && !live.fullscreen && !live.minimized {
        if let Some((position, size)) = live.geometry {
            if size.0 >= 1.0 && size.1 >= 1.0 {
                next.position = Some(position);
                next.width = size.0;
                next.height = size.1;
            }
        }
    }
    next
}

/// Decides how to create the window from the saved state and the monitors that
/// are connected right now. A saved position that is no longer on any monitor
/// (a disconnected display, a changed layout) is dropped so the OS places the
/// window on screen, and the size never exceeds the monitor it lands on.
pub fn plan(saved: Option<&SavedWindow>, monitors: &[MonitorRect]) -> Placement {
    let Some(saved) = saved.filter(|s| s.is_sane()) else {
        return Placement {
            size: fit_size(DEFAULT_SIZE, monitors.first()),
            position: None,
            maximized: false,
            fullscreen: false,
        };
    };
    let target = saved
        .position
        .and_then(|position| reachable_monitor(position, (saved.width, saved.height), monitors));
    let position = match (saved.position, target) {
        (Some((x, y)), Some(monitor)) => Some((
            f64::from(x) / monitor.scale.max(0.1),
            f64::from(y) / monitor.scale.max(0.1),
        )),
        _ => None,
    };
    // Without a reachable saved monitor the window opens on the first (primary)
    // one, so clamp to that.
    let size = fit_size((saved.width, saved.height), target.or(monitors.first()));
    Placement {
        size,
        position,
        maximized: saved.maximized,
        fullscreen: saved.fullscreen,
    }
}

fn fit_size(size: (f64, f64), monitor: Option<&MonitorRect>) -> (f64, f64) {
    let (mut width, mut height) = size;
    if let Some(monitor) = monitor {
        let scale = monitor.scale.max(0.1);
        width = width.min(f64::from(monitor.width) / scale);
        height = height.min(f64::from(monitor.height) / scale);
    }
    (width.max(MIN_SIZE.0), height.max(MIN_SIZE.1))
}

/// The monitor holding the most of the window, if enough of it is visible.
fn reachable_monitor(
    position: (i32, i32),
    size: (f64, f64),
    monitors: &[MonitorRect],
) -> Option<&MonitorRect> {
    monitors
        .iter()
        .filter_map(|monitor| {
            let scale = monitor.scale.max(0.1);
            let left = i64::from(position.0).max(i64::from(monitor.x));
            let top = i64::from(position.1).max(i64::from(monitor.y));
            let right = (i64::from(position.0) + (size.0 * scale) as i64)
                .min(i64::from(monitor.x) + i64::from(monitor.width));
            let bottom = (i64::from(position.1) + (size.1 * scale) as i64)
                .min(i64::from(monitor.y) + i64::from(monitor.height));
            let (visible_w, visible_h) = ((right - left), (bottom - top));
            let enough = visible_w as f64 >= MIN_VISIBLE.0 * scale
                && visible_h as f64 >= MIN_VISIBLE.1 * scale;
            enough.then_some((monitor, visible_w * visible_h))
        })
        .max_by_key(|(_, area)| *area)
        .map(|(monitor, _)| monitor)
}

fn parse(text: &str) -> Option<SavedWindow> {
    serde_json::from_str::<SavedWindow>(text)
        .ok()
        .filter(SavedWindow::is_sane)
}

fn load(path: &Path) -> Option<SavedWindow> {
    parse(&std::fs::read_to_string(path).ok()?)
}

/// Atomic write: a crash mid-save never leaves a truncated file.
fn write(path: &Path, state: &SavedWindow) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(state)?)?;
    std::fs::rename(&tmp, path)
}

struct Store {
    path: PathBuf,
    state: Mutex<Option<SavedWindow>>,
    /// Set once the window is closing or the app is exiting: the OS then tears
    /// the window down (leaving full screen, shrinking), which must not be saved.
    frozen: AtomicBool,
    save_pending: AtomicBool,
}

fn config_path(app: &AppHandle) -> Option<PathBuf> {
    app.path().app_config_dir().ok().map(|d| d.join(FILE_NAME))
}

/// Loads the saved state, registers the store and returns how to create the
/// main window. Call once, before the window is built.
pub fn prepare(app: &AppHandle) -> Placement {
    let monitors = monitors_of(app);
    let Some(path) = config_path(app) else {
        return plan(None, &monitors);
    };
    let saved = load(&path);
    let placement = plan(saved.as_ref(), &monitors);
    app.manage(Store {
        path,
        state: Mutex::new(saved),
        frozen: AtomicBool::new(false),
        save_pending: AtomicBool::new(false),
    });
    placement
}

fn monitors_of(app: &AppHandle) -> Vec<MonitorRect> {
    app.available_monitors()
        .unwrap_or_default()
        .iter()
        .map(|m| MonitorRect {
            x: m.position().x,
            y: m.position().y,
            width: m.size().width,
            height: m.size().height,
            scale: m.scale_factor(),
        })
        .collect()
}

/// Size the window needs so that restoring it with `inner_size` recreates it.
/// On macOS with the overlay title bar the webview bounds include the title bar
/// strip, which `inner_size` at creation does not, so restoring the raw inner
/// size would grow the window by the title bar height on every launch.
fn windowed_size(window: &Window) -> Option<(f64, f64)> {
    let scale = window.scale_factor().ok()?.max(0.1);
    #[cfg(target_os = "macos")]
    let (width, height) = {
        let outer = window.outer_size().ok()?;
        let title_bar = window.inner_position().ok()?.y - window.outer_position().ok()?.y;
        (
            outer.width,
            outer.height.saturating_sub(title_bar.max(0) as u32),
        )
    };
    #[cfg(not(target_os = "macos"))]
    let (width, height) = {
        let inner = window.inner_size().ok()?;
        (inner.width, inner.height)
    };
    Some((f64::from(width) / scale, f64::from(height) / scale))
}

fn read_live(window: &Window) -> Option<Live> {
    let minimized = window.is_minimized().ok()?;
    let maximized = window.is_maximized().ok()?;
    let fullscreen = window.is_fullscreen().ok()?;
    let geometry = if minimized || maximized || fullscreen {
        None
    } else {
        let position = window.outer_position().ok()?;
        Some(((position.x, position.y), windowed_size(window)?))
    };
    Some(Live {
        maximized,
        fullscreen,
        minimized,
        geometry,
    })
}

fn is_main(window: &Window) -> bool {
    window.label() == MAIN_LABEL
}

/// Captures the window into the store; writes the file when `write_now`.
fn capture(window: &Window, write_now: bool) {
    let app = window.app_handle();
    let Some(store) = app.try_state::<Store>() else {
        return;
    };
    if store.frozen.load(Ordering::SeqCst) {
        return;
    }
    let Some(live) = read_live(window) else {
        return;
    };
    let snapshot = {
        let mut state = store.state.lock().unwrap_or_else(|e| e.into_inner());
        let next = merge(*state, live);
        *state = Some(next);
        next
    };
    if write_now {
        if let Err(error) = write(&store.path, &snapshot) {
            tracing::warn!(%error, "could not save the window state");
        }
    }
}

/// Window events: keep the saved state current (throttled) while the user moves
/// or resizes, and write it for good when the window closes.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if !is_main(window) {
        return;
    }
    match event {
        WindowEvent::CloseRequested { .. } => {
            capture(window, true);
            freeze(window.app_handle());
        }
        WindowEvent::Moved(_)
        | WindowEvent::Resized(_)
        | WindowEvent::ScaleFactorChanged { .. } => {
            capture(window, false);
            schedule_save(window);
        }
        _ => {}
    }
}

fn freeze(app: &AppHandle) {
    if let Some(store) = app.try_state::<Store>() {
        store.frozen.store(true, Ordering::SeqCst);
    }
}

/// Coalesces the writes of a drag or resize into one trailing write.
fn schedule_save(window: &Window) {
    let app = window.app_handle().clone();
    let Some(store) = app.try_state::<Store>() else {
        return;
    };
    if store.save_pending.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        std::thread::sleep(SAVE_INTERVAL);
        let Some(store) = app.try_state::<Store>() else {
            return;
        };
        store.save_pending.store(false, Ordering::SeqCst);
        if store.frozen.load(Ordering::SeqCst) {
            return;
        }
        let snapshot = *store.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(snapshot) = snapshot {
            if let Err(error) = write(&store.path, &snapshot) {
                tracing::warn!(%error, "could not save the window state");
            }
        }
    });
}

/// App lifecycle: quitting (Cmd+Q, Dock quit, last window closed) writes the state
/// once more, from the window while it is still there.
pub fn on_run_event(app: &AppHandle, event: &RunEvent) {
    if let RunEvent::ExitRequested { .. } = event {
        if let Some(webview) = app.get_webview_window(MAIN_LABEL) {
            capture(&webview.as_ref().window(), true);
        }
        freeze(app);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LAPTOP: MonitorRect = MonitorRect {
        x: 0,
        y: 0,
        width: 3024,
        height: 1964,
        scale: 2.0,
    };
    const EXTERNAL: MonitorRect = MonitorRect {
        x: 3024,
        y: 0,
        width: 2560,
        height: 1440,
        scale: 1.0,
    };

    fn saved(position: Option<(i32, i32)>, fullscreen: bool, maximized: bool) -> SavedWindow {
        SavedWindow {
            width: 1100.0,
            height: 700.0,
            position,
            maximized,
            fullscreen,
        }
    }

    #[test]
    fn first_launch_uses_the_default_size_and_lets_the_os_place_it() {
        let placement = plan(None, &[LAPTOP]);
        assert_eq!(placement.size, DEFAULT_SIZE);
        assert_eq!(placement.position, None);
        assert!(!placement.fullscreen && !placement.maximized);
    }

    #[test]
    fn restores_size_position_and_flags_on_a_connected_monitor() {
        let placement = plan(Some(&saved(Some((200, 100)), true, false)), &[LAPTOP]);
        assert_eq!(placement.size, (1100.0, 700.0));
        assert_eq!(placement.position, Some((100.0, 50.0)));
        assert!(placement.fullscreen);
        let placement = plan(Some(&saved(Some((200, 100)), false, true)), &[LAPTOP]);
        assert!(placement.maximized && !placement.fullscreen);
    }

    #[test]
    fn position_on_a_disconnected_monitor_falls_back_to_on_screen() {
        // Saved on the external display, which is not plugged in any more.
        let state = saved(Some((3500, 200)), false, false);
        let placement = plan(Some(&state), &[LAPTOP]);
        assert_eq!(
            placement.position, None,
            "the OS places it on a live monitor"
        );
        assert_eq!(placement.size, (1100.0, 700.0), "size is kept");
        // With the external display back, the position is honoured on it.
        let placement = plan(Some(&state), &[LAPTOP, EXTERNAL]);
        assert_eq!(placement.position, Some((3500.0, 200.0)));
    }

    #[test]
    fn a_window_that_is_barely_on_screen_is_moved_back() {
        // Only a 20px sliver is left on the laptop: the title bar is unreachable.
        let state = saved(Some((3024 - 40, 200)), false, false);
        assert_eq!(plan(Some(&state), &[LAPTOP]).position, None);
        // Far above the top edge too.
        let state = saved(Some((100, -5000)), false, false);
        assert_eq!(plan(Some(&state), &[LAPTOP]).position, None);
    }

    #[test]
    fn size_is_clamped_to_the_monitor_and_the_minimum() {
        let huge = SavedWindow {
            width: 6000.0,
            height: 4000.0,
            position: None,
            maximized: false,
            fullscreen: false,
        };
        // 3024x1964 physical at scale 2 is 1512x982 logical.
        assert_eq!(plan(Some(&huge), &[LAPTOP]).size, (1512.0, 982.0));
        let tiny = SavedWindow {
            width: 100.0,
            height: 100.0,
            ..huge
        };
        assert_eq!(plan(Some(&tiny), &[LAPTOP]).size, MIN_SIZE);
    }

    #[test]
    fn corrupt_or_nonsense_state_is_ignored() {
        assert_eq!(parse("not json"), None);
        assert_eq!(parse(r#"{"width":0,"height":700}"#), None);
        assert_eq!(parse(r#"{"width":1e999,"height":700}"#), None);
        assert_eq!(plan(None, &[]).size, DEFAULT_SIZE);
        let parsed = parse(r#"{"width":900,"height":650}"#).expect("flags default");
        assert!(!parsed.fullscreen && parsed.position.is_none());
    }

    #[test]
    fn windowed_geometry_survives_full_screen_and_maximise() {
        let normal = Live {
            maximized: false,
            fullscreen: false,
            minimized: false,
            geometry: Some(((300, 120), (1000.0, 640.0))),
        };
        let state = merge(None, normal);
        assert_eq!(state.position, Some((300, 120)));
        assert_eq!((state.width, state.height), (1000.0, 640.0));
        // Full screen: flags follow, geometry untouched even if one is reported.
        let fullscreen = Live {
            fullscreen: true,
            geometry: Some(((0, 0), (1512.0, 982.0))),
            ..normal
        };
        let state = merge(Some(state), fullscreen);
        assert!(state.fullscreen);
        assert_eq!(state.position, Some((300, 120)));
        assert_eq!((state.width, state.height), (1000.0, 640.0));
        // Back to normal, resized: the new geometry is saved and the flag cleared.
        let resized = Live {
            geometry: Some(((50, 60), (900.0, 600.0))),
            ..normal
        };
        let state = merge(Some(state), resized);
        assert!(!state.fullscreen);
        assert_eq!(state.position, Some((50, 60)));
        // Minimised keeps everything.
        let minimized = Live {
            minimized: true,
            geometry: Some(((-32000, -32000), (160.0, 28.0))),
            ..normal
        };
        let kept = merge(Some(state), minimized);
        assert_eq!(kept.position, Some((50, 60)));
    }

    #[test]
    fn state_round_trips_through_the_file() {
        let dir = std::env::temp_dir().join(format!("emayl-window-state-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        let state = saved(Some((10, 20)), true, false);
        write(&path, &state).expect("write");
        assert_eq!(load(&path), Some(state));
        std::fs::write(&path, "{").expect("corrupt");
        assert_eq!(load(&path), None);
        assert_eq!(load(&dir.join("missing.json")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
