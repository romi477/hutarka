//! The dictation status panel: a small non-activating NSPanel at the bottom
//! center of the screen with the mouse. It never becomes key, so the field
//! the text will be pasted into keeps the keyboard; its buttons take clicks
//! without focusing it. Setup follows `popup.rs` (Handy's `overlay.rs`, MIT).

// The panel macros require an explicit `-> ()`.
#![allow(clippy::unused_unit)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Position, Size, WebviewUrl,
};
use tauri_nspanel::{
    CollectionBehavior, ManagerExt, PanelBuilder, PanelLevel, StyleMask, tauri_panel,
};

use crate::dictation::coordinator::PanelState;

pub const LABEL: &str = "panel";
/// Window size: the card plus room for its shadow.
const WIDTH: f64 = 380.0;
const HEIGHT: f64 = 76.0;
const ERROR_HEIGHT: f64 = 132.0;
/// Distance from the bottom of the work area (above the Dock), in points.
const GAP: f64 = 80.0;
const PASTED_FOR: Duration = Duration::from_millis(1200);
const COPIED_FOR: Duration = Duration::from_millis(2500);

static STATE: Mutex<PanelState> = Mutex::new(PanelState::Hidden);
/// Bumped on every change; a pending auto-hide checks it is still current.
static GENERATION: AtomicU64 = AtomicU64::new(0);

tauri_panel! {
    panel!(DictationPanel {
        config: {
            can_become_key_window: false,
            is_floating_panel: true
        }
    })
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let panel = PanelBuilder::<_, DictationPanel>::new(app, LABEL)
        .url(WebviewUrl::App("src/panel/index.html".into()))
        .title("Hutarka dictation")
        .level(PanelLevel::Floating)
        .size(Size::Logical(LogicalSize {
            width: WIDTH,
            height: HEIGHT,
        }))
        .has_shadow(false)
        .transparent(true)
        .corner_radius(0.0)
        .no_activate(true)
        .style_mask(StyleMask::empty().borderless().nonactivating_panel())
        .with_window(|w| {
            w.decorations(false)
                .transparent(true)
                .accept_first_mouse(true)
        })
        .collection_behavior(
            CollectionBehavior::new()
                .can_join_all_spaces()
                .full_screen_auxiliary(),
        )
        .build()?;
    panel.hide();
    Ok(())
}

/// Top-left corner (physical pixels) of a window of `size` centered at the
/// bottom of the work area, `gap` above its bottom edge.
fn bottom_center(area: (f64, f64, f64, f64), size: (f64, f64), gap: f64) -> (f64, f64) {
    let (left, top, right, bottom) = area;
    let x = left + ((right - left) - size.0) / 2.0;
    let y = (bottom - gap - size.1).max(top);
    (x, y)
}

pub fn snapshot() -> PanelState {
    STATE
        .lock()
        .map(|s| s.clone())
        .unwrap_or(PanelState::Hidden)
}

/// Shows `state` (Hidden hides the panel). Pasted and Copied hide by
/// themselves after a moment.
pub fn show(app: &AppHandle, state: PanelState) {
    if let Ok(mut s) = STATE.lock() {
        *s = state.clone();
    }
    let generation = GENERATION.fetch_add(1, Ordering::SeqCst) + 1;
    let _ = app.emit_to(LABEL, "panel:state", &state);
    let hide_after = match &state {
        PanelState::Pasted { .. } => Some(PASTED_FOR),
        PanelState::Copied { .. } => Some(COPIED_FOR),
        _ => None,
    };
    if matches!(state, PanelState::Hidden) {
        hide(app);
        return;
    }
    let height = if matches!(state, PanelState::Error { .. }) {
        ERROR_HEIGHT
    } else {
        HEIGHT
    };
    place(app, height);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = handle.get_webview_panel(LABEL) {
            panel.show();
        }
    });
    if let Some(after) = hide_after {
        let handle = app.clone();
        std::thread::spawn(move || {
            std::thread::sleep(after);
            if GENERATION.load(Ordering::SeqCst) == generation {
                show(&handle, PanelState::Hidden);
            }
        });
    }
}

fn hide(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = handle.get_webview_panel(LABEL)
            && panel.is_visible()
        {
            panel.hide();
        }
    });
}

fn place(app: &AppHandle, height: f64) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|c| app.monitor_from_point(c.x, c.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let scale = monitor.scale_factor();
    let work = monitor.work_area();
    let area = (
        work.position.x as f64,
        work.position.y as f64,
        work.position.x as f64 + work.size.width as f64,
        work.position.y as f64 + work.size.height as f64,
    );
    let (x, y) = bottom_center(area, (WIDTH * scale, height * scale), GAP * scale);
    let _ = window.set_size(Size::Logical(LogicalSize {
        width: WIDTH,
        height,
    }));
    let _ = window.set_position(Position::Physical(PhysicalPosition {
        x: x.round() as i32,
        y: y.round() as i32,
    }));
}

#[tauri::command]
pub fn panel_snapshot() -> PanelState {
    snapshot()
}

/// The error panel's settings button.
#[tauri::command]
pub fn panel_settings(app: AppHandle, section: String) {
    show(&app, PanelState::Hidden);
    crate::dictation::coordinator::send(
        &app,
        crate::dictation::coordinator::Command::Key(crate::dictation::trigger::Action::Cancel),
    );
    match section.as_str() {
        "microphone" => {
            let _ = std::process::Command::new("open")
                .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
                .status();
        }
        "accessibility" => crate::selection::open_accessibility_settings(),
        _ => crate::windows::open_settings(&app, Some("speech")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_sits_centered_above_the_bottom_of_the_work_area() {
        let area = (0.0, 25.0, 1000.0, 800.0);
        assert_eq!(bottom_center(area, (400.0, 60.0), 80.0), (300.0, 660.0));
        // A second monitor to the right.
        let right = (1000.0, 0.0, 3000.0, 1000.0);
        assert_eq!(bottom_center(right, (400.0, 60.0), 80.0), (1800.0, 860.0));
        // Too short a screen: never above the top.
        assert_eq!(
            bottom_center((0.0, 25.0, 1000.0, 100.0), (400.0, 60.0), 80.0).1,
            25.0
        );
    }
}
