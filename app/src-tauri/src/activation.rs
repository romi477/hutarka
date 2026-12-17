//! While one of Hutarka's ordinary windows (Settings, History, the meeting
//! window) is open, Hutarka is a regular app: it has a Dock icon and owns
//! the menu bar when one of them is in front. Otherwise it is a menu bar app
//! (Accessory policy) again.
//!
//! A menu bar app never takes the menu bar: when its window is in front, the
//! menu bar still belongs to the app before it, and macOS's window shortcuts
//! (Fn-Ctrl-arrows, Window › Move & Resize) are items of that menu bar, so
//! they moved that app's window instead of Hutarka's. The popup and the
//! dictation panel never call this: they must not take the focus from the
//! app the text came from.

use std::sync::atomic::{AtomicBool, Ordering};

use objc2::MainThreadMarker;
use objc2_app_kit::NSApplication;
use tauri::{ActivationPolicy, AppHandle, Manager, Window, WindowEvent};

use crate::windows::{HISTORY, LIVE, SETTINGS};

/// True while Hutarka is a regular app.
static REGULAR: AtomicBool = AtomicBool::new(false);

/// Windows that make Hutarka a regular app.
pub(crate) fn ordinary(label: &str) -> bool {
    [SETTINGS, HISTORY, LIVE].contains(&label)
}

/// Makes Hutarka a regular, active app. Main thread only.
fn bring_forward(app: &AppHandle, why: &str) {
    if !REGULAR.swap(true, Ordering::SeqCst) {
        log::info!("{why}: Hutarka becomes a regular app while its window is open");
        if let Err(e) = app.set_activation_policy(ActivationPolicy::Regular) {
            log::error!("cannot make Hutarka a regular app: {e}");
        }
        // The Window menu handed to macOS at startup, while Hutarka was a
        // menu bar app, may lack the Move & Resize items macOS adds to a
        // regular app's Window menu; hand it a fresh one now.
        if let Err(e) = crate::install_menu(app) {
            log::error!("cannot set the menu: {e}");
        }
    }
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let ns_app = NSApplication::sharedApplication(mtm);
    if !ns_app.isActive() {
        ns_app.activate();
    }
}

/// Back to a menu bar app once no ordinary window is left. Main thread only.
fn step_back(app: &AppHandle, closed: &str) {
    let others = app
        .webview_windows()
        .into_keys()
        .any(|label| label != closed && ordinary(&label));
    if !others && REGULAR.swap(false, Ordering::SeqCst) {
        log::info!("last window closed: Hutarka is a menu bar app again");
        if let Err(e) = app.set_activation_policy(ActivationPolicy::Accessory) {
            log::error!("cannot make Hutarka a menu bar app: {e}");
        }
    }
}

/// `on_window_event`: an ordinary window in front makes Hutarka regular; the
/// last one closed makes it a menu bar app again.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if !ordinary(window.label()) {
        return;
    }
    match event {
        WindowEvent::Focused(true) => bring_forward(window.app_handle(), "window focused"),
        WindowEvent::Destroyed => {
            let app = window.app_handle();
            if window.label() == LIVE {
                // A closed page runs no cleanup: let go of what it held.
                if let Err(e) = app.state::<crate::keep_awake::KeepAwake>().set(false) {
                    log::warn!("{e}");
                }
                app.state::<crate::translations::Translations>().drop_auto();
            }
            step_back(app, window.label());
        }
        _ => {}
    }
}

/// Called by the ordinary windows on every mouse press: a click on a window
/// that is already key fires no focus event.
#[tauri::command]
pub fn window_clicked(app: AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || bring_forward(&handle, "window clicked"));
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
