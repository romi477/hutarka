//! Meeting recording, audio only: runs the `yogurt-audio` helper into a
//! folder under `~/Hutarka/meetings`.

pub mod folders;
pub mod protocol;
pub mod session;

use std::path::PathBuf;

use tauri::{AppHandle, Manager};

pub use session::{Meetings, State, Status, elapsed_label};

/// The recorder: next to the app's binary (Tauri puts the sidecar in
/// `Contents/MacOS`), or where `build.rs` compiled it (`cargo run`).
pub fn helper_path() -> PathBuf {
    if let Some(beside) = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("yogurt-audio"))
        && beside.is_file()
    {
        return beside;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries/yogurt-audio-aarch64-apple-darwin")
}

/// `~/Hutarka/meetings`.
pub fn meetings_root() -> PathBuf {
    crate::journal::journal_root().join("meetings")
}

pub fn is_recording(app: &AppHandle) -> bool {
    state(app) != State::Idle
}

pub fn state(app: &AppHandle) -> State {
    app.try_state::<Meetings>()
        .map_or(State::Idle, |m| m.status().state)
}

/// An input device meetings can record from.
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
pub fn microphones() -> Vec<Microphone> {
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

/// The microphone setting: saved, and a recording switches at once.
pub fn choose_mic(app: &AppHandle, uid: Option<String>) -> Result<(), String> {
    crate::lookup::save_settings(app, |s| {
        s.meeting_mic = uid.clone();
        Ok(())
    })?;
    app.state::<Meetings>().set_mic(uid);
    crate::tray::refresh(app);
    Ok(())
}

/// What the menu and Settings show as the meeting microphone: the one
/// recording now, else the chosen one, else the default input.
pub fn mic_label(app: &AppHandle, mics: &[Microphone]) -> String {
    if let Some(name) = app.state::<Meetings>().status().mic_name {
        return name;
    }
    let chosen = app
        .state::<crate::lookup::AppState>()
        .settings()
        .meeting_mic;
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
pub mod mute;

/// Shown when the meeting microphone is muted in macOS.
pub const MUTED_LABEL: &str = "Microphone is muted in macOS: Audio MIDI Setup › Input › Mute";

/// Whether the meeting microphone (the chosen one, else the default input)
/// is muted in macOS, so it would record silence.
pub fn chosen_mic_muted(app: &AppHandle) -> bool {
    let chosen = app
        .state::<crate::lookup::AppState>()
        .settings()
        .meeting_mic;
    mute::muted(chosen.as_deref()) == Some(true)
}
