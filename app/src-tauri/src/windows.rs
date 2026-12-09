//! Ordinary app windows (Settings, History). The popup and the dictation
//! panel live in `popup.rs` and `panel.rs`.

use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

pub const SETTINGS: &str = "settings";
pub const HISTORY: &str = "history";
/// The live transcript window.
pub const LIVE: &str = "live";
pub const IMPORT: &str = "import";

/// Save and Close: the page has saved everything, the window goes.
#[tauri::command]
pub fn close_settings(app: AppHandle) {
    if let Some(window) = app.get_webview_window(SETTINGS) {
        let _ = window.close();
    }
}

/// Shows the Settings window, creating it on first use. `section` selects a
/// pane ("general", "translator", "audio", "speech").
pub fn open_settings(app: &AppHandle, section: Option<&str>) {
    if let Some(window) = app.get_webview_window(SETTINGS) {
        if let Some(section) = section {
            let _ = window.emit("settings:section", section);
        }
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let url = match section {
        Some(section) => format!("src/settings/index.html#{section}"),
        None => "src/settings/index.html".to_string(),
    };
    let built = WebviewWindowBuilder::new(app, SETTINGS, WebviewUrl::App(url.into()))
        .title("Hutarka Settings")
        .inner_size(900.0, 600.0)
        .min_inner_size(760.0, 480.0)
        .accept_first_mouse(true)
        .build();
    match built {
        Ok(window) => {
            let _ = window.set_focus();
        }
        Err(e) => log::error!("cannot open Settings: {e}"),
    }
}

/// Shows the History window, creating it on first use; an open one reloads
/// its list.
pub fn open_history(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(HISTORY) {
        let _ = window.emit("history:reload", ());
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let built = WebviewWindowBuilder::new(
        app,
        HISTORY,
        WebviewUrl::App("src/history/index.html".into()),
    )
    .title("Hutarka History")
    .inner_size(720.0, 640.0)
    .min_inner_size(480.0, 360.0)
    .accept_first_mouse(true)
    .build();
    match built {
        Ok(window) => {
            let _ = window.set_focus();
        }
        Err(e) => log::error!("cannot open History: {e}"),
    }
}

/// Shows the Import window (From YouTube link…), creating it on first use.
pub fn open_import(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(IMPORT) {
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let built =
        WebviewWindowBuilder::new(app, IMPORT, WebviewUrl::App("src/import/index.html".into()))
            .title("Import from YouTube")
            .inner_size(480.0, 200.0)
            .resizable(false)
            .accept_first_mouse(true)
            .build();
    match built {
        Ok(window) => {
            let _ = window.set_focus();
        }
        Err(e) => log::error!("cannot open Import: {e}"),
    }
}
