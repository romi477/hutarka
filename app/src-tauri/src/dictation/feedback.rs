//! What tells the user a dictation is running without looking at a window:
//! a system sound when recording starts, stops or fails, and a title next to
//! the menu bar icon (a red dot with the recording time, an hourglass while
//! the text is being recognized and corrected).

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use objc2_foundation::NSString;
use tauri::AppHandle;

use super::coordinator::PanelState;

/// The state shown last, to tell which sound a change makes.
static SHOWN: Mutex<PanelState> = Mutex::new(PanelState::Hidden);
/// Bumped on every change; a recording timer stops when it moves on.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// macOS system sounds (`/System/Library/Sounds`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Start,
    Stop,
    Error,
}

impl Sound {
    fn name(self) -> &'static str {
        match self {
            Sound::Start => "Tink",
            Sound::Stop => "Pop",
            Sound::Error => "Basso",
        }
    }
}

/// The sound for entering `state` from `previous`.
pub fn cue(previous: &PanelState, state: &PanelState) -> Option<Sound> {
    use PanelState::*;
    match (previous, state) {
        (Recording { .. }, Recording { .. }) => None,
        (_, Recording { .. }) => Some(Sound::Start),
        (Recording { .. }, Transcribing { .. } | Hidden) => Some(Sound::Stop),
        (Error { .. }, Error { .. }) => None,
        (_, Error { .. }) => Some(Sound::Error),
        _ => None,
    }
}

/// The text next to the menu bar icon; None shows the icon alone.
pub fn tray_title(state: &PanelState, elapsed_secs: u64) -> Option<String> {
    match state {
        PanelState::Recording { .. } => {
            Some(format!("🔴 {}:{:02}", elapsed_secs / 60, elapsed_secs % 60))
        }
        PanelState::Transcribing { .. } | PanelState::Correcting { .. } => Some("⏳".into()),
        _ => None,
    }
}

fn play(sound: Sound) {
    let name = NSString::from_str(sound.name());
    if let Some(sound) = objc2_app_kit::NSSound::soundNamed(&name) {
        sound.play();
    }
}

fn set_title(app: &AppHandle, title: Option<String>) {
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_title(title);
    }
}

/// Plays the sound for the change to `state` and updates the menu bar
/// title; while recording, the title counts the seconds.
pub fn apply(app: &AppHandle, state: &PanelState) {
    let previous = SHOWN
        .lock()
        .map(|mut shown| std::mem::replace(&mut *shown, state.clone()))
        .unwrap_or(PanelState::Hidden);
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    if let Some(sound) = cue(&previous, state) {
        let _ = app.run_on_main_thread(move || play(sound));
    }
    set_title(app, tray_title(state, 0));
    if matches!(state, PanelState::Recording { .. }) {
        let handle = app.clone();
        let state = state.clone();
        let started = Instant::now();
        std::thread::spawn(move || {
            loop {
                std::thread::sleep(Duration::from_millis(250));
                if GENERATION.load(Ordering::SeqCst) != generation {
                    break;
                }
                set_title(&handle, tray_title(&state, started.elapsed().as_secs()));
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recording() -> PanelState {
        PanelState::Recording {
            mode: "Russian".into(),
            started_ms: 0,
        }
    }

    fn transcribing() -> PanelState {
        PanelState::Transcribing {
            mode: "Russian".into(),
        }
    }

    fn error() -> PanelState {
        PanelState::Error {
            mode: "Russian".into(),
            message: "x".into(),
            retry: false,
            raw: false,
            settings: None,
        }
    }

    #[test]
    fn sounds_mark_start_stop_and_errors() {
        assert_eq!(cue(&PanelState::Hidden, &recording()), Some(Sound::Start));
        assert_eq!(cue(&recording(), &transcribing()), Some(Sound::Stop));
        assert_eq!(cue(&transcribing(), &error()), Some(Sound::Error));
        // Cancelling a recording sounds like stopping it.
        assert_eq!(cue(&recording(), &PanelState::Hidden), Some(Sound::Stop));
        // Correcting and pasting are quiet.
        let correcting = PanelState::Correcting {
            mode: "Russian".into(),
        };
        assert_eq!(cue(&transcribing(), &correcting), None);
        let pasted = PanelState::Pasted {
            mode: "Russian".into(),
        };
        assert_eq!(cue(&correcting, &pasted), None);
    }

    #[test]
    fn tray_shows_the_recording_time_then_an_hourglass() {
        assert_eq!(tray_title(&recording(), 5).as_deref(), Some("🔴 0:05"));
        assert_eq!(tray_title(&recording(), 75).as_deref(), Some("🔴 1:15"));
        assert_eq!(tray_title(&transcribing(), 0).as_deref(), Some("⏳"));
        let correcting = PanelState::Correcting {
            mode: "Russian".into(),
        };
        assert_eq!(tray_title(&correcting, 0).as_deref(), Some("⏳"));
        assert_eq!(tray_title(&PanelState::Hidden, 0), None);
        assert_eq!(tray_title(&error(), 0), None);
    }
}
