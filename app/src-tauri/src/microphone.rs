//! The microphone dictation and meetings record from: the Mac's input
//! devices, the global choice (Settings › General, menu bar › Microphone),
//! and whether macOS has it muted.

pub mod mute;
mod watch;

pub use watch::watch;

use tauri::{AppHandle, Manager};

use crate::meeting::Meetings;

/// `RecorderConfig::device` for a CoreAudio UID.
pub fn recorder_id(uid: &str) -> String {
    format!("coreaudio:{uid}")
}

/// An input device dictation and meetings can record from.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Microphone {
    /// CoreAudio device UID, what the recorder's `--mic` takes.
    pub uid: String,
    pub name: String,
    /// The Mac's default input now.
    pub is_default: bool,
}

/// The Mac's input devices.
pub fn list() -> Vec<Microphone> {
    match handy_recorder::list_input_devices() {
        Ok(devices) => devices
            .into_iter()
            .filter_map(|d| {
                Some(Microphone {
                    uid: d.id.strip_prefix("coreaudio:")?.to_string(),
                    name: d.name,
                    is_default: d.is_default,
                })
            })
            .collect(),
        Err(e) => {
            log::warn!("cannot list microphones: {e}");
            Vec::new()
        }
    }
}

/// The microphone setting: saved; the next dictation uses it, and a meeting
/// recording switches at once.
pub fn choose(app: &AppHandle, uid: Option<String>) -> Result<(), String> {
    crate::lookup::save_settings(app, |s| {
        s.microphone = uid.clone();
        Ok(())
    })?;
    app.state::<Meetings>().set_mic(uid);
    crate::tray::refresh(app);
    Ok(())
}

/// What the menu shows as the microphone: the one a meeting records from
/// now, else the chosen one, else the default input.
pub fn label(app: &AppHandle, mics: &[Microphone]) -> String {
    if let Some(name) = app.state::<Meetings>().status().mic_name {
        return name;
    }
    let chosen = app.state::<crate::lookup::AppState>().settings().microphone;
    match chosen {
        Some(uid) => mics
            .iter()
            .find(|m| m.uid == uid)
            .map_or_else(|| format!("{uid} (not connected)"), |m| m.name.clone()),
        None => mics
            .iter()
            .find(|m| m.is_default)
            .map_or_else(|| "Mac default".into(), |m| m.name.clone()),
    }
}

/// Shown when the microphone is muted in macOS.
pub const MUTED_LABEL: &str = "Microphone is muted in macOS: Audio MIDI Setup › Input › Mute";

/// Whether the microphone (the chosen one, else the default input) is muted
/// in macOS, so it would record silence.
pub fn chosen_muted(app: &AppHandle) -> bool {
    let chosen = app.state::<crate::lookup::AppState>().settings().microphone;
    mute::muted(chosen.as_deref()) == Some(true)
}
