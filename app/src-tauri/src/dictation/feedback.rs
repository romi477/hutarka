//! What tells the user a dictation is running without looking at a window:
//! a system sound when recording starts, stops or fails, and the menu bar
//! icon itself in the brand cyan: pulsing with the recording time next to it
//! while recording, pulsing twice as fast while the text is recognized and
//! corrected, "⌘V" for a moment when the text was only copied. A steady cyan
//! icon is left for long meeting recordings.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use objc2_foundation::NSString;
use tauri::AppHandle;
use tauri::image::Image;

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

/// How the menu bar icon looks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// The normal template icon.
    Idle,
    /// Cyan, pulsing.
    Recording,
    /// Cyan, pulsing twice as fast.
    Processing,
}

pub fn look(state: &PanelState) -> Look {
    match state {
        PanelState::Recording { .. } => Look::Recording,
        PanelState::Transcribing { .. } | PanelState::Correcting { .. } => Look::Processing,
        _ => Look::Idle,
    }
}

/// `rgba` recolored to `rgb`, its alpha scaled by `alpha`: the template
/// icon's shape in a color.
fn tint(rgba: &[u8], rgb: [u8; 3], alpha: f32) -> Vec<u8> {
    rgba.as_chunks::<4>()
        .0
        .iter()
        .flat_map(|px| {
            let a = (px[3] as f32 * alpha).round().clamp(0.0, 255.0) as u8;
            [rgb[0], rgb[1], rgb[2], a]
        })
        .collect()
}

/// The text next to the menu bar icon; None shows the icon alone.
pub fn tray_title(state: &PanelState, elapsed_secs: u64) -> Option<String> {
    match state {
        PanelState::Recording { .. } => {
            Some(format!("{}:{:02}", elapsed_secs / 60, elapsed_secs % 60))
        }
        // Not pasted: the text waits on the clipboard.
        PanelState::Copied { .. } => Some("⌘V".into()),
        _ => None,
    }
}

const CYAN: [u8; 3] = [50, 173, 230];
/// Alpha of the dim half of a pulse.
const DIM: f32 = 0.35;
const TICK: Duration = Duration::from_millis(250);
/// Ticks per half of a pulse.
fn pulse_ticks(look: Look) -> u32 {
    match look {
        Look::Processing => 1,
        _ => 2,
    }
}
const COPIED_FOR: Duration = Duration::from_millis(2500);

/// The template icon's pixels, decoded once.
fn icon_pixels() -> Option<&'static (Vec<u8>, u32, u32)> {
    static PIXELS: std::sync::OnceLock<Option<(Vec<u8>, u32, u32)>> = std::sync::OnceLock::new();
    PIXELS
        .get_or_init(|| {
            Image::from_bytes(crate::tray::TRAY_ICON)
                .ok()
                .map(|i| (i.rgba().to_vec(), i.width(), i.height()))
        })
        .as_ref()
}

fn set_look(app: &AppHandle, look: Look, bright: bool) {
    let Some(tray) = app.tray_by_id("main") else {
        return;
    };
    let color = match look {
        Look::Idle => {
            if let Ok(icon) = Image::from_bytes(crate::tray::TRAY_ICON) {
                let _ = tray.set_icon(Some(icon));
            }
            let _ = tray.set_icon_as_template(true);
            return;
        }
        Look::Recording | Look::Processing => CYAN,
    };
    let Some((rgba, width, height)) = icon_pixels() else {
        return;
    };
    let pixels = tint(rgba, color, if bright { 1.0 } else { DIM });
    let _ = tray.set_icon_as_template(false);
    let _ = tray.set_icon(Some(Image::new_owned(pixels, *width, *height)));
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
    let shape = look(state);
    set_look(app, shape, true);
    if shape != Look::Idle {
        // Pulse the icon; while recording, count the seconds.
        let handle = app.clone();
        let state = state.clone();
        let started = Instant::now();
        std::thread::spawn(move || {
            let mut ticks: u32 = 0;
            loop {
                std::thread::sleep(TICK);
                if GENERATION.load(Ordering::SeqCst) != generation {
                    break;
                }
                ticks += 1;
                let half = pulse_ticks(shape);
                if ticks.is_multiple_of(half) {
                    set_look(&handle, shape, (ticks / half).is_multiple_of(2));
                }
                if shape == Look::Recording {
                    set_title(&handle, tray_title(&state, started.elapsed().as_secs()));
                }
            }
        });
    }
    if matches!(state, PanelState::Copied { .. }) {
        let handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(COPIED_FOR);
            if GENERATION.load(Ordering::SeqCst) == generation {
                set_title(&handle, None);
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
    fn tray_shows_flat_seconds_while_recording() {
        assert_eq!(tray_title(&recording(), 5).as_deref(), Some("0:05"));
        assert_eq!(tray_title(&recording(), 75).as_deref(), Some("1:15"));
        assert_eq!(tray_title(&transcribing(), 0), None);
        assert_eq!(tray_title(&PanelState::Hidden, 0), None);
        assert_eq!(tray_title(&error(), 0), None);
        let copied = PanelState::Copied {
            mode: "Russian".into(),
        };
        assert_eq!(tray_title(&copied, 0).as_deref(), Some("⌘V"));
    }

    #[test]
    fn icon_pulses_while_recording_and_faster_while_processing() {
        assert_eq!(look(&recording()), Look::Recording);
        assert_eq!(look(&transcribing()), Look::Processing);
        let correcting = PanelState::Correcting {
            mode: "Russian".into(),
        };
        assert_eq!(look(&correcting), Look::Processing);
        assert_eq!(look(&PanelState::Hidden), Look::Idle);
        assert_eq!(look(&error()), Look::Idle);
        assert!(pulse_ticks(Look::Processing) < pulse_ticks(Look::Recording));
    }

    #[test]
    fn tint_keeps_the_shape_and_scales_its_alpha() {
        // Two pixels: opaque black and fully transparent.
        let rgba = [0, 0, 0, 255, 0, 0, 0, 0];
        assert_eq!(
            tint(&rgba, [255, 59, 48], 1.0),
            vec![255, 59, 48, 255, 255, 59, 48, 0]
        );
        assert_eq!(tint(&rgba, [255, 59, 48], 0.4)[3], 102);
    }
}
