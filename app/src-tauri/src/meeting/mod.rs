//! Meeting recording, audio only: runs the `yogurt-audio` helper into a
//! folder under `~/Hutarka/meetings`.

pub mod folders;
pub mod live;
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
