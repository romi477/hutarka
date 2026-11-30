//! Makes Hutarka the active app when one of its ordinary windows (Settings,
//! History, the meeting window) is clicked or focused.
//!
//! A menu bar app (Accessory policy) that also shows non-activating panels
//! (the translator popup, the dictation panel) can end up with its window key
//! while another app stays active: the window looks focused, but macOS sends
//! the menu shortcuts, Fn-Ctrl-arrows among them, to the app behind it, and
//! that app's window is the one moved. The popup and the panel never call
//! this: they must not take the focus from the app the text came from.

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use tauri::{AppHandle, Window, WindowEvent};

use crate::windows::{HISTORY, LIVE, SETTINGS};

/// Windows that make Hutarka active.
fn ordinary(label: &str) -> bool {
    [SETTINGS, HISTORY, LIVE].contains(&label)
}

/// Activates Hutarka if it is not the active app. Main thread only.
fn activate(why: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    if !app.isActive() {
        log::info!("{why}: Hutarka was not the active app, activating it");
        app.activate();
    }
}

/// `on_window_event`: a window that becomes key makes Hutarka active.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if let WindowEvent::Focused(true) = event
        && ordinary(window.label())
    {
        activate("window focused");
    }
}

/// Called by the ordinary windows on every mouse press: a click on a window
/// that is already key fires no focus event.
#[tauri::command]
pub fn window_clicked(app: AppHandle) {
    let _ = app.run_on_main_thread(|| activate("window clicked"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_popup_and_the_panel_never_activate_hutarka() {
        assert!(!ordinary(crate::popup::LABEL));
        assert!(!ordinary(crate::panel::LABEL));
        assert!(ordinary(LIVE) && ordinary(SETTINGS) && ordinary(HISTORY));
    }
}
