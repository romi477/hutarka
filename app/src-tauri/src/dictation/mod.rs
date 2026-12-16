//! Dictation: a double-tapped key records speech, a local model recognizes
//! it, the mode's prompt corrects or translates it, and the text is pasted.

pub mod coordinator;
pub mod feedback;
pub mod keys_tap;
pub mod mode;
pub mod trigger;

use tauri::{AppHandle, Manager};

/// The key codes of the modes, for the key listener.
pub fn watched_keys(modes: &[mode::Mode]) -> Vec<u16> {
    modes
        .iter()
        .filter_map(|m| m.key.map(|k| k.key_code()))
        .collect()
}

/// Starts the key listener for the stored modes, feeding the coordinator,
/// and the timer that unloads an idle speech model. Without Input Monitoring
/// it asks for it, logs, and the rest of the app runs on.
pub fn start(app: &AppHandle, modes: &[mode::Mode]) {
    if !keys_tap::input_monitoring_granted() {
        keys_tap::request_input_monitoring();
    }
    if let Err(e) = keys_tap::start(watched_keys(modes), coordinator::spawn(app)) {
        log::error!("{e}");
    }
    let handle = app.clone();
    std::thread::Builder::new()
        .name("model-idle".into())
        .spawn(move || {
            loop {
                std::thread::sleep(std::time::Duration::from_secs(60));
                handle.state::<coordinator::Dictation>().unload_if_idle();
            }
        })
        .ok();
}
