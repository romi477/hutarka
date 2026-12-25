//! What tells the user a dictation is running without looking at a window:
//! a system sound when recording starts, stops or fails, and the menu bar
//! icon itself in the brand cyan: pulsing with the recording time next to it
//! while recording, filling up from the bottom like a jar while the text is
//! recognized and corrected, "⌘V" for a moment when the text was only
//! copied. A steady cyan icon is left for long meeting recordings.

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
    /// Dim cyan filling up with bright cyan from the bottom, over and over.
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

/// `rgba` (`width` pixels wide) in `rgb`: the shape's rows from its bottom
/// up to `level` (0.0 empty, 1.0 full) opaque, the rest dim, like a jar
/// filling with water.
fn fill(rgba: &[u8], width: u32, rgb: [u8; 3], level: f32) -> Vec<u8> {
    let row = width as usize * 4;
    let painted = |y: usize| {
        rgba[y * row..(y + 1) * row]
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[3] > 0)
    };
    let rows = rgba.len() / row.max(1);
    let (Some(top), Some(bottom)) = (
        (0..rows).find(|&y| painted(y)),
        (0..rows).rfind(|&y| painted(y)),
    ) else {
        return rgba.to_vec();
    };
    let height = (bottom - top + 1) as f32;
    // Rows at or below `cut` are filled.
    let cut = bottom as f32 + 1.0 - level.clamp(0.0, 1.0) * height;
    rgba.as_chunks::<4>()
        .0
        .iter()
        .enumerate()
        .flat_map(|(i, px)| {
            let y = (i * 4 / row) as f32;
            let alpha = if y >= cut { 1.0 } else { DIM };
            let a = (px[3] as f32 * alpha).round().clamp(0.0, 255.0) as u8;
            [rgb[0], rgb[1], rgb[2], a]
        })
        .collect()
}

/// The fill level of frame `frame` of the filling icon.
fn fill_level(frame: u32) -> f32 {
    let frame = frame % (FILL_FRAMES + FILL_HOLD);
    (frame as f32 / FILL_FRAMES as f32).min(1.0)
}

/// The text next to the menu bar icon; None shows the icon alone.
pub fn tray_title(state: &PanelState, elapsed_secs: u64) -> Option<String> {
    match state {
        PanelState::Recording { .. } => {
            Some(format!("{}:{:02}", elapsed_secs / 60, elapsed_secs % 60))
        }
        // The panel offers the text.
        PanelState::NotPasted { .. } => Some("Not pasted".into()),
        _ => None,
    }
}

const CYAN: [u8; 3] = [50, 173, 230];
/// The icon when no dictation is showing: steady cyan (the brand color;
/// a dictation pulses it) while a meeting records, dim cyan while it is
/// paused, otherwise the template icon.
pub fn show_rest_icon(app: &AppHandle) {
    let Some(tray) = app.tray_by_id("main") else {
        return;
    };
    let meeting = crate::meeting::state(app);
    if meeting != crate::meeting::State::Idle
        && let Some((rgba, width, height)) = icon_pixels()
    {
        let alpha = if meeting == crate::meeting::State::Paused {
            DIM
        } else {
            1.0
        };
        let _ = tray.set_icon_as_template(false);
        let _ = tray.set_icon(Some(Image::new_owned(
            tint(rgba, CYAN, alpha),
            *width,
            *height,
        )));
        return;
    }
    if let Ok(icon) = Image::from_bytes(crate::tray::TRAY_ICON) {
        let _ = tray.set_icon(Some(icon));
    }
    let _ = tray.set_icon_as_template(true);
}
/// Alpha of the dim half of a pulse.
const DIM: f32 = 0.35;
const TICK: Duration = Duration::from_millis(250);
/// The pulse changes every this many ticks.
const PULSE_TICKS: u32 = 2;
/// One frame of the filling icon.
const FILL_FRAME: Duration = Duration::from_millis(80);
/// Frames from empty to full, then frames it stays full before refilling.
const FILL_FRAMES: u32 = 12;
const FILL_HOLD: u32 = 4;
const NOT_PASTED_FOR: Duration = Duration::from_millis(2500);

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

/// Shows `look` on the tray icon; `frame` picks the pulse half (even is
/// bright) or the fill level.
fn set_look(app: &AppHandle, look: Look, frame: u32) {
    let Some(tray) = app.tray_by_id("main") else {
        return;
    };
    if look == Look::Idle {
        show_rest_icon(app);
        return;
    }
    let Some((rgba, width, height)) = icon_pixels() else {
        return;
    };
    let pixels = match look {
        Look::Processing => fill(rgba, *width, CYAN, fill_level(frame)),
        _ => tint(rgba, CYAN, if frame.is_multiple_of(2) { 1.0 } else { DIM }),
    };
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

/// Is the change from `previous` to `state` one the running animation goes
/// on through (recognizing to correcting: the fill keeps rising)?
fn continues(previous: &PanelState, state: &PanelState) -> bool {
    look(previous) == Look::Processing && look(state) == Look::Processing
}

/// Runs `f` on the main thread if `generation` is still the newest state
/// when it gets there. Every tray change goes through here: the main thread
/// runs them in order, so a frame of an older state never lands after a
/// newer state's change.
fn draw(app: &AppHandle, generation: u64, f: impl FnOnce(&AppHandle) + Send + 'static) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if GENERATION.load(Ordering::SeqCst) == generation {
            f(&handle);
        }
    });
}

/// Plays the sound for the change to `state` and updates the menu bar
/// title; while recording, the title counts the seconds.
pub fn apply(app: &AppHandle, state: &PanelState) {
    let previous = SHOWN
        .lock()
        .map(|mut shown| std::mem::replace(&mut *shown, state.clone()))
        .unwrap_or(PanelState::Hidden);
    crate::tray::dictating(
        app,
        match state {
            PanelState::Recording { mode, .. } => Some(mode.clone()),
            _ => None,
        },
    );
    if let Some(sound) = cue(&previous, state) {
        let _ = app.run_on_main_thread(move || play(sound));
    }
    if continues(&previous, state) {
        return;
    }
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let shape = look(state);
    let title = tray_title(state, 0);
    draw(app, generation, move |app| {
        set_title(app, title);
        set_look(app, shape, 0);
    });
    if shape != Look::Idle {
        // Animate the icon; while recording, count the seconds.
        let handle = app.clone();
        let state = state.clone();
        let started = Instant::now();
        let (step, per_frame) = match shape {
            Look::Processing => (FILL_FRAME, 1),
            _ => (TICK, PULSE_TICKS),
        };
        std::thread::spawn(move || {
            let mut ticks: u32 = 0;
            loop {
                std::thread::sleep(step);
                if GENERATION.load(Ordering::SeqCst) != generation {
                    break;
                }
                ticks = ticks.wrapping_add(1);
                let frame = ticks.is_multiple_of(per_frame).then_some(ticks / per_frame);
                let title = (shape == Look::Recording)
                    .then(|| tray_title(&state, started.elapsed().as_secs()));
                draw(&handle, generation, move |app| {
                    if let Some(frame) = frame {
                        set_look(app, shape, frame);
                    }
                    if let Some(title) = title {
                        set_title(app, title);
                    }
                });
            }
        });
    }
    if matches!(state, PanelState::NotPasted { .. }) {
        let handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(NOT_PASTED_FOR);
            draw(&handle, generation, |app| set_title(app, None));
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
        let not_pasted = PanelState::NotPasted {
            mode: "Russian".into(),
            text: "x".into(),
        };
        assert_eq!(tray_title(&not_pasted, 0).as_deref(), Some("Not pasted"));
    }

    #[test]
    fn icon_pulses_while_recording_and_fills_while_processing() {
        assert_eq!(look(&recording()), Look::Recording);
        assert_eq!(look(&transcribing()), Look::Processing);
        let correcting = PanelState::Correcting {
            mode: "Russian".into(),
        };
        assert_eq!(look(&correcting), Look::Processing);
        assert_eq!(look(&PanelState::Hidden), Look::Idle);
        assert_eq!(look(&error()), Look::Idle);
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

    #[test]
    fn fill_rises_from_the_bottom_of_the_shape() {
        // 1 pixel wide, 4 rows: transparent padding, then three opaque rows.
        let rgba = [0, 0, 0, 0, 0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255];
        let alphas = |level| -> Vec<u8> {
            fill(&rgba, 1, CYAN, level)
                .as_chunks::<4>()
                .0
                .iter()
                .map(|p| p[3])
                .collect()
        };
        let dim = (255.0 * DIM).round() as u8;
        assert_eq!(alphas(0.0), vec![0, dim, dim, dim]);
        assert_eq!(alphas(1.0 / 3.0), vec![0, dim, dim, 255]);
        assert_eq!(alphas(1.0), vec![0, 255, 255, 255]);
    }

    #[test]
    fn fill_level_rises_holds_and_restarts() {
        assert_eq!(fill_level(0), 0.0);
        assert_eq!(fill_level(FILL_FRAMES / 2), 0.5);
        assert_eq!(fill_level(FILL_FRAMES), 1.0);
        assert_eq!(fill_level(FILL_FRAMES + FILL_HOLD - 1), 1.0);
        assert_eq!(fill_level(FILL_FRAMES + FILL_HOLD), 0.0);
    }

    #[test]
    fn processing_animation_runs_on_from_recognizing_to_correcting() {
        let correcting = PanelState::Correcting {
            mode: "Russian".into(),
        };
        assert!(continues(&transcribing(), &correcting));
        assert!(!continues(&recording(), &transcribing()));
        assert!(!continues(&correcting, &PanelState::Hidden));
        assert!(!continues(&PanelState::Hidden, &PanelState::Hidden));
    }
}
