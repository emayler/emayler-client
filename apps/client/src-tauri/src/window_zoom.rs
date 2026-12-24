use objc2_app_kit::{NSWindow, NSWindowStyleMask};
use objc2::rc::Retained;
use objc2::runtime::AnyObject;
use objc2::{class, msg_send, sel, MainThreadMarker};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSSize, NSString};
use objc2_web_kit::WKWebViewConfiguration;
use std::cell::Cell;

thread_local! {
    static RESTORE: Cell<Option<NSRect>> = const { Cell::new(None) };
    static MOTION: Cell<Option<(NSRect, NSRect)>> = const { Cell::new(None) };
}

fn step(window: &NSWindow, progress: f64) {
    if window.styleMask().contains(NSWindowStyleMask::FullScreen) || window.inLiveResize() {
        MOTION.set(None);
        return;
    }
    if progress == 0.0 {
        let Some(screen) = window.screen() else {
            return;
        };
        let start = window.frame();
        let full = screen.visibleFrame();
        let target = if start == full {
            let Some(previous) = RESTORE.take() else {
                window.zoom(None);
                return;
            };
            window.constrainFrameRect_toScreen(previous, Some(&screen))
        } else {
            RESTORE.set(Some(start));
            full
        };
        MOTION.set(Some((start, target)));
        return;
    }
    let Some((mut frame, target)) = MOTION.get() else {
        return;
    };
    if progress >= 1.0 {
        MOTION.set(None);
        window.setFrame_display(target, true);
        return;
    }
    let blend = |a: f64, b: f64| (a + (b - a) * progress).round();
    frame.origin.x = blend(frame.origin.x, target.origin.x);
    frame.origin.y = blend(frame.origin.y, target.origin.y);
    frame.size.width = blend(frame.size.width, target.size.width);
    frame.size.height = blend(frame.size.height, target.size.height);
    window.setFrame_display(frame, true);
}

/// The main window always opens filling the screen it was last on. AppKit calls a
/// screen-sized window "zoomed" even when it sits off to one side, so asking for a
/// maximised window leaves it there; the frame is set outright instead. Zooming
/// back out returns to the size the window had.
pub fn fill_screen(window: &NSWindow) {
    let Some(screen) = window.screen().or_else(|| {
        MainThreadMarker::new().and_then(objc2_app_kit::NSScreen::mainScreen)
    }) else {
        return;
    };
    let full = screen.visibleFrame();
    RESTORE.set(Some(smaller_than(window.frame(), full)));
    window.setFrame_display(full, true);
}

/// `frame`, or a centred window when it is about as large as the screen already.
fn smaller_than(frame: NSRect, full: NSRect) -> NSRect {
    if frame.size.width < full.size.width - 40.0 || frame.size.height < full.size.height - 40.0 {
        return frame;
    }
    let size = NSSize::new(
        (full.size.width * 0.8).round(),
        (full.size.height * 0.85).round(),
    );
    let origin = NSPoint::new(
        (full.origin.x + (full.size.width - size.width) / 2.0).round(),
        (full.origin.y + (full.size.height - size.height) / 2.0).round(),
    );
    NSRect::new(origin, size)
}

/// Web view settings with the full frame rate. WebKit holds page updates near 60
/// frames a second, even on a 120 Hz screen, and only reads this switch while the
/// web view is made. It is private, so on a macOS without it nothing changes.
pub fn full_frame_rate() -> Option<Retained<WKWebViewConfiguration>> {
    let config = unsafe { WKWebViewConfiguration::new(MainThreadMarker::new()?) };
    let class = class!(WKPreferences);
    // SAFETY: on the main thread, and each private selector is checked first.
    unsafe {
        let prefs = config.preferences();
        let lists: bool = msg_send![class, respondsToSelector: sel!(_features)];
        let sets: bool = msg_send![&*prefs, respondsToSelector: sel!(_setEnabled:forFeature:)];
        if !lists || !sets {
            return None;
        }
        let features: Option<Retained<NSArray<AnyObject>>> = msg_send![class, _features];
        let near_60 = features?.iter().find(|feature| {
            let key: Option<Retained<NSString>> = msg_send![&**feature, key];
            key.is_some_and(|key| key.to_string() == "PreferPageRenderingUpdatesNear60FPSEnabled")
        })?;
        let _: () = msg_send![&*prefs, _setEnabled: false, forFeature: &*near_60];
    }
    Some(config)
}

#[tauri::command]
pub async fn zoom_step(window: tauri::WebviewWindow, progress: f64) -> Result<(), String> {
    if window.label() != "main" || !(0.0..=1.0).contains(&progress) {
        return Err("Invalid zoom request".into());
    }
    let (done, ready) = tokio::sync::oneshot::channel();
    window
        .with_webview(move |view| {
            // The platform callback runs on AppKit's main thread and owns the window for this call.
            let native = unsafe { &*view.ns_window().cast::<NSWindow>() };
            step(native, progress);
            let _ = done.send(());
        })
        .map_err(|e| e.to_string())?;
    ready.await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f64, y: f64, w: f64, h: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }

    #[test]
    fn zooming_out_goes_back_to_a_window_that_fits() {
        let full = rect(0.0, 0.0, 1512.0, 949.0);
        let own = rect(200.0, 100.0, 1100.0, 700.0);
        assert_eq!(smaller_than(own, full), own);
        // Screen-sized and pushed to one side: centred and smaller instead.
        let back = smaller_than(rect(11.0, -2.0, 1512.0, 949.0), full);
        assert_eq!(back, rect(151.0, 71.0, 1210.0, 807.0));
    }
}
