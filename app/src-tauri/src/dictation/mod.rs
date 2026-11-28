//! Dictation: a double-tapped key records speech, a local model recognizes
//! it, the mode's prompt corrects or translates it, and the text is pasted.

pub mod keys_tap;
pub mod mode;
pub mod trigger;

use tauri::AppHandle;

/// The key codes of the modes, for the key listener.
pub fn watched_keys(modes: &[mode::Mode]) -> Vec<u16> {
    modes.iter().map(|m| m.key.key_code()).collect()
}

/// Starts the key listener for the stored modes. Without permission it logs
/// and the rest of the app runs on.
pub fn start(app: &AppHandle, modes: &[mode::Mode]) {
    let _ = app;
    if !keys_tap::input_monitoring_granted() {
        keys_tap::request_input_monitoring();
    }
    // Until the coordinator lands: log, and track recording so a tap stops.
    match keys_tap::start(watched_keys(modes), |action| {
        log::info!("dictation: {action:?}");
        match action {
            trigger::Action::Start(key) => {
                keys_tap::set_recording(Some(key));
                keys_tap::set_busy(true);
            }
            trigger::Action::Stop | trigger::Action::Cancel => {
                keys_tap::set_recording(None);
                keys_tap::set_busy(false);
            }
        }
    }) {
        Ok(()) => {}
        Err(e) => log::error!("{e}"),
    }
}
