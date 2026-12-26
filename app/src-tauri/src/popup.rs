//! The translator popup: a borderless, non-activating NSPanel near the mouse.
//! It becomes key (gets the keyboard) without activating Hutarka, so the app
//! the text came from stays frontmost. Panel setup follows Handy's
//! `overlay.rs` (MIT).

// The panel_event! macro requires an explicit `-> ()`.
#![allow(clippy::unused_unit)]

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::selection::Spot;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Position, Size, WebviewUrl,
};
use tauri_nspanel::{
    CollectionBehavior, ManagerExt, PanelBuilder, PanelLevel, StyleMask, tauri_panel,
};

pub const LABEL: &str = "popup";
/// Window width when it opens: the 520 pt card plus room for its shadow
/// (2 × 20). The page asks for a wider window for long text.
const WIDTH: f64 = 560.0;
const MIN_WIDTH: f64 = 360.0;
const INITIAL_HEIGHT: f64 = 200.0;
const MIN_HEIGHT: f64 = 60.0;
/// Smallest height the user can resize to: the header and footer still fit.
const MIN_FIXED_HEIGHT: f64 = 160.0;
/// Gap between the mouse and the popup's top-left corner, in points.
const OFFSET: f64 = 8.0;

/// The popup is closed: the page's size reports are ignored until it opens
/// again (closing resets the layout, which makes the page report a new size).
static HIDDEN: AtomicBool = AtomicBool::new(true);

/// Pinned: losing the keyboard (a click elsewhere, another Space) does not
/// close the popup, and it shows on every Space. Explicit closing (Esc,
/// Close, Copy, Replace) unpins it.
static PINNED: AtomicBool = AtomicBool::new(false);

/// The popup holds the keyboard. Non-activating, it never makes its app the
/// front one, so a target check cannot see it: ⌘V or ⌘C would go to it.
static KEY: AtomicBool = AtomicBool::new(false);

fn behavior(pinned: bool) -> CollectionBehavior {
    let b = CollectionBehavior::new();
    // Unpinned it opens on the current Space and stays there; switching
    // Spaces makes it lose the keyboard, which closes it.
    let b = if pinned {
        b.can_join_all_spaces()
    } else {
        b.move_to_active_space()
    };
    b.full_screen_auxiliary()
}

tauri_panel! {
    panel!(TranslatorPanel {
        config: {
            can_become_key_window: true,
            is_floating_panel: true
        }
    })

    panel_event!(TranslatorPanelEvents {
        window_did_become_key(notification: &NSNotification) -> (),
        window_did_resign_key(notification: &NSNotification) -> ()
    })
}

/// Where the popup was opened (physical screen coordinates of the mouse), and
/// whether the user dragged it since.
#[derive(Default)]
pub struct Anchor(Mutex<Placed>);

#[derive(Default)]
pub struct Placed {
    mouse: Option<PhysicalPosition<f64>>,
    /// y to hang the popup from when it opens above `mouse`.
    above: f64,
    dragged: bool,
    side: Side,
    /// A drag in progress: the mouse and the window's top-left when it began
    /// (physical).
    grab: Option<(PhysicalPosition<f64>, PhysicalPosition<i32>)>,
    /// The size the user gave the window (logical, width and height): while
    /// set, the page's own idea of the size is ignored. Reset when the popup
    /// closes.
    fixed: Option<(f64, f64)>,
    /// A resize in progress.
    grow: Option<Grow>,
}

/// A resize in progress: the mouse and the window's logical size when it
/// began, and for the left grip the window's right edge (physical), which
/// stays put while the left edge follows the mouse.
#[derive(Clone, Copy)]
struct Grow {
    from: PhysicalPosition<f64>,
    size: (f64, f64),
    right: Option<f64>,
}

/// A monitor's work area, physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Area {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

/// Which side of the mouse the popup keeps while it is open.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Side {
    /// Just shown: pick below, or above when there is no room below.
    #[default]
    Fresh,
    /// Top edge just under the mouse; grows down, shifts up at the screen bottom.
    Below,
    /// Bottom edge just above the mouse; grows up.
    Above,
    /// Dragged by the user: top-left where it was dropped.
    Dropped(f64, f64),
}

/// Top-left corner for a window of `size`, and the side to keep from now on.
/// `mouse` is the point to open below (the mouse, or the bottom left of the
/// selection); `above` the y to open above it (the mouse's, or the selection's top).
/// The side is chosen once, when the popup is shown, so later height changes
/// (streaming, the direction menu) never make it jump across the mouse.
/// Always inside the area as far as the size allows.
fn origin(
    mouse: (f64, f64),
    above: f64,
    side: Side,
    size: (f64, f64),
    gap: f64,
    area: Area,
) -> ((f64, f64), Side) {
    let (w, h) = size;
    let below = mouse.1 + gap;
    let side = match side {
        Side::Fresh if below + h > area.bottom => Side::Above,
        Side::Fresh => Side::Below,
        kept => kept,
    };
    let (x, y) = match side {
        Side::Dropped(x, y) => (x, y.min(area.bottom - h)),
        Side::Above => (mouse.0 + gap, above - gap - h),
        _ => (mouse.0 + gap, below.min(area.bottom - h)),
    };
    let x = x.min(area.right - w);
    ((x.max(area.left), y.max(area.top)), side)
}

pub fn create(app: &AppHandle) -> tauri::Result<()> {
    let panel = PanelBuilder::<_, TranslatorPanel>::new(app, LABEL)
        .url(WebviewUrl::App("src/popup/index.html".into()))
        .title("Hutarka")
        .level(PanelLevel::Floating)
        .size(Size::Logical(LogicalSize {
            width: WIDTH,
            height: INITIAL_HEIGHT,
        }))
        .has_shadow(false)
        .transparent(true)
        .corner_radius(0.0)
        .style_mask(StyleMask::empty().borderless().nonactivating_panel())
        .with_window(|w| {
            w.decorations(false)
                .transparent(true)
                .accept_first_mouse(true)
        })
        .collection_behavior(behavior(false))
        .build()?;
    let events = TranslatorPanelEvents::new();
    let handle = app.clone();
    events.window_did_become_key(|_| KEY.store(true, Ordering::SeqCst));
    // Click outside (another window becomes key): close, unless pinned.
    events.window_did_resign_key(move |_| {
        KEY.store(false, Ordering::SeqCst);
        if !PINNED.load(Ordering::SeqCst) {
            hide(&handle);
        }
    });
    panel.set_event_handler(Some(events.as_ref()));
    panel.hide();
    Ok(())
}

/// The monitor holding the point (x, y), in points of the global screen space.
fn monitor_at(app: &AppHandle, x: f64, y: f64) -> Option<tauri::Monitor> {
    app.available_monitors().ok()?.into_iter().find(|m| {
        let scale = m.scale_factor();
        let (left, top) = (m.position().x as f64 / scale, m.position().y as f64 / scale);
        let (w, h) = (
            m.size().width as f64 / scale,
            m.size().height as f64 / scale,
        );
        x >= left && x < left + w && y >= top && y < top + h
    })
}

/// Where to open: the point to hang below and the y to hang above, physical.
/// Under the selected text when the app tells where it is. Otherwise the
/// mouse, unless the app's window is on another screen than the mouse: then
/// that window, so the popup opens where the text is.
fn anchor_for(
    app: &AppHandle,
    mouse: Option<PhysicalPosition<f64>>,
    spot: Option<&Spot>,
) -> Option<(PhysicalPosition<f64>, f64)> {
    if let Some(spot) = spot {
        if let Some(sel) = spot.selection
            && let Some(m) = monitor_at(app, sel.x, sel.y)
        {
            let scale = m.scale_factor();
            let below = PhysicalPosition {
                x: sel.x * scale,
                y: (sel.y + sel.h) * scale,
            };
            return Some((below, sel.y * scale));
        }
        if let Some(win) = spot.window {
            let (cx, top) = (win.x + win.w / 2.0, win.y + win.h / 3.0);
            if let Some(m) = monitor_at(app, cx, top) {
                let mouse_screen = mouse
                    .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
                    .map(|m| *m.position());
                if mouse_screen != Some(*m.position()) {
                    let scale = m.scale_factor();
                    let at = PhysicalPosition {
                        x: cx * scale,
                        y: top * scale,
                    };
                    return Some((at, at.y));
                }
            }
        }
    }
    mouse.map(|p| (p, p.y))
}

/// Shows the popup and gives it the keyboard: under `spot`'s selection, else at
/// the mouse. A pinned popup stays where it is.
pub fn show_near_cursor(app: &AppHandle, spot: Option<&Spot>) {
    HIDDEN.store(false, Ordering::SeqCst);
    if PINNED.load(Ordering::SeqCst) {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Ok(panel) = handle.get_webview_panel(LABEL) {
                panel.show_and_make_key();
            }
        });
        return;
    }
    if let Some((mouse, above)) = anchor_for(app, app.cursor_position().ok(), spot)
        && let Ok(mut placed) = app.state::<Anchor>().0.lock()
    {
        *placed = Placed {
            mouse: Some(mouse),
            above,
            dragged: false,
            side: Side::Fresh,
            grab: None,
            fixed: None,
            grow: None,
        };
    }
    place(app, INITIAL_HEIGHT, WIDTH, false);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = handle.get_webview_panel(LABEL) {
            panel.show_and_make_key();
        }
    });
}

/// Pins or unpins the popup and tells the page.
pub fn set_pinned(app: &AppHandle, pinned: bool) {
    if !mark_pinned(app, pinned) {
        return;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = handle.get_webview_panel(LABEL) {
            panel.set_collection_behavior(behavior(pinned).value());
        }
    });
}

/// Records the pin and tells the page; false when nothing changed.
fn mark_pinned(app: &AppHandle, pinned: bool) -> bool {
    if PINNED.swap(pinned, Ordering::SeqCst) == pinned {
        return false;
    }
    let _ = app.emit_to(LABEL, "popup:pinned", pinned);
    if pinned && let Ok(mut placed) = app.state::<Anchor>().0.lock() {
        // From now on the popup stays exactly where it is: a new lookup into
        // it (a longer or shorter answer) must not move it back to the
        // mouse it first opened at.
        placed.dragged = true;
    }
    true
}

pub fn is_pinned() -> bool {
    PINNED.load(Ordering::SeqCst)
}

/// Before a synthetic ⌘V or ⌘C meant for the app behind: when the popup
/// holds the keyboard, close it and let that app's window take the keys back.
pub fn step_aside(app: &AppHandle) {
    if KEY.load(Ordering::SeqCst) {
        hide(app);
        std::thread::sleep(std::time::Duration::from_millis(80));
    }
}

/// Shows the popup again where it was, with the keyboard (Replace hid it
/// and then could not paste).
pub fn show_again(app: &AppHandle) {
    HIDDEN.store(false, Ordering::SeqCst);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = handle.get_webview_panel(LABEL) {
            panel.show_and_make_key();
        }
    });
}

/// Closes the popup and unpins it. The window goes first and the Space
/// behavior changes after: switching a visible window from every Space to
/// the active one can leave it counted as not on screen, and a hide that
/// checks that first would skip it and leave the popup open, unpinned.
pub fn hide(app: &AppHandle) {
    HIDDEN.store(true, Ordering::SeqCst);
    let was_pinned = mark_pinned(app, false);
    set_fixed(app, None);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Ok(panel) = handle.get_webview_panel(LABEL) {
            panel.hide();
            if was_pinned {
                panel.set_collection_behavior(behavior(false).value());
            }
        }
    });
}

/// The page saw a press on the header: from now on the popup stays where the
/// user puts it, and [`drag_to`] moves it with the mouse from here. The
/// window is moved by hand (not by the system's drag), which needs no live
/// mouse event and so works for this non-activating panel.
pub fn drag_start(app: &AppHandle) {
    let at = app
        .get_webview_window(LABEL)
        .and_then(|w| w.outer_position().ok());
    let mouse = app.cursor_position().ok();
    log::info!("popup drag start: window {at:?}, mouse {mouse:?}");
    if let Ok(mut placed) = app.state::<Anchor>().0.lock() {
        placed.dragged = true;
        placed.grab = mouse.zip(at);
    }
}

/// The mouse moved while the header is held: the window follows by the same
/// distance.
pub fn drag_to(app: &AppHandle) {
    let Some((from, origin)) = app.state::<Anchor>().0.lock().ok().and_then(|p| p.grab) else {
        return;
    };
    let (Ok(now), Some(window)) = (app.cursor_position(), app.get_webview_window(LABEL)) else {
        return;
    };
    let pos = PhysicalPosition {
        x: origin.x + (now.x - from.x).round() as i32,
        y: origin.y + (now.y - from.y).round() as i32,
    };
    let _ = window.set_position(Position::Physical(pos));
}

/// The header was let go.
pub fn drag_end(app: &AppHandle) {
    if let Ok(mut placed) = app.state::<Anchor>().0.lock() {
        placed.grab = None;
    }
}

/// Records (or forgets) the size the user gave the window and tells the page.
fn set_fixed(app: &AppHandle, size: Option<(f64, f64)>) {
    let changed = match app.state::<Anchor>().0.lock() {
        Ok(mut placed) => {
            let was = placed.fixed.is_some();
            placed.fixed = size;
            was != size.is_some()
        }
        Err(_) => false,
    };
    if changed {
        let _ = app.emit_to(LABEL, "popup:fixed", size.is_some());
    }
}

/// The page saw a press on a resize grip (`left`: the bottom-left one): the
/// window grows with the mouse from here ([`resize_to`]).
pub fn resize_start(app: &AppHandle, left: bool) {
    let window = app.get_webview_window(LABEL);
    let scale = window.as_ref().and_then(|w| {
        let scale = w.scale_factor().ok()?;
        let size = w.inner_size().ok()?;
        Some((size.width as f64 / scale, size.height as f64 / scale))
    });
    let right = window.as_ref().filter(|_| left).and_then(|w| {
        let pos = w.outer_position().ok()?;
        let size = w.outer_size().ok()?;
        Some(pos.x as f64 + size.width as f64)
    });
    let mouse = app.cursor_position().ok();
    if left && right.is_none() {
        // Without the right edge the window would grow the wrong way.
        return;
    }
    if let Ok(mut placed) = app.state::<Anchor>().0.lock() {
        // Where it is now stays: the window is the user's from here on.
        placed.dragged = true;
        placed.grow = mouse
            .zip(scale)
            .map(|(from, size)| Grow { from, size, right });
    }
}

/// The mouse moved while the grip is held: the window's size follows by the
/// same distance.
pub fn resize_to(app: &AppHandle) {
    let Some(Grow {
        from,
        size: (w0, h0),
        right,
    }) = app.state::<Anchor>().0.lock().ok().and_then(|p| p.grow)
    else {
        return;
    };
    let (Ok(now), Some(window)) = (app.cursor_position(), app.get_webview_window(LABEL)) else {
        return;
    };
    let Ok(scale) = window.scale_factor() else {
        return;
    };
    let dx = if right.is_some() {
        from.x - now.x
    } else {
        now.x - from.x
    };
    let width = (w0 + dx / scale).max(MIN_WIDTH);
    let height = (h0 + (now.y - from.y) / scale).max(MIN_FIXED_HEIGHT);
    set_fixed(app, Some((width, height)));
    place(app, height, width, false);
}

/// The grip was let go.
pub fn resize_end(app: &AppHandle) {
    if let Ok(mut placed) = app.state::<Anchor>().0.lock() {
        placed.grow = None;
    }
}

/// New content size from the page: resize, keep the popup on screen.
/// `menu`: the target language menu is open, which the page counts into the
/// height: that must never move the window (see `place`).
pub fn resize(app: &AppHandle, height: f64, width: f64, menu: bool) {
    if HIDDEN.load(Ordering::SeqCst) {
        return;
    }
    place(app, height.max(MIN_HEIGHT), width.max(MIN_WIDTH), menu);
}

/// Sizes the window (capped by the monitor) and positions it with
/// [`origin`]. The anchor lock is never held across a window call: those wait
/// for the main thread, which may itself be waiting for the lock (a resize
/// from the page while the hotkey shows the popup).
///
/// With `menu` the window stays exactly where it is: it only grows as far as
/// the screen allows from there, and the menu scrolls in what it got. A popup
/// in a corner would otherwise jump away (and stay there) when the menu opens.
fn place(app: &AppHandle, height: f64, width: f64, menu: bool) {
    let Some(window) = app.get_webview_window(LABEL) else {
        return;
    };
    let anchor = app.state::<Anchor>();
    let Some((mouse, above, dragged, kept, fixed, right)) = anchor.0.lock().ok().and_then(|p| {
        Some((
            p.mouse?,
            p.above,
            p.dragged,
            p.side,
            p.fixed,
            p.grow.and_then(|g| g.right),
        ))
    }) else {
        return;
    };
    // The user's size wins over the page's.
    let (width, height) = fixed.unwrap_or((width, height));
    let current = window.outer_position().ok();
    // A popup the user placed (or pinned) belongs to the screen it is on, not
    // to the one the mouse was on when it first opened.
    let (probe_x, probe_y) = match (dragged, current) {
        (true, Some(now)) => (now.x as f64 + 40.0, now.y as f64 + 40.0),
        _ => (mouse.x, mouse.y),
    };
    let monitor = app
        .monitor_from_point(probe_x, probe_y)
        .ok()
        .flatten()
        .or_else(|| app.monitor_from_point(mouse.x, mouse.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten());
    let Some(monitor) = monitor else {
        return;
    };
    let scale = monitor.scale_factor();
    let work = monitor.work_area();
    let area = Area {
        left: work.position.x as f64,
        top: work.position.y as f64,
        right: work.position.x as f64 + work.size.width as f64,
        bottom: work.position.y as f64 + work.size.height as f64,
    };
    let height = height.min(work.size.height as f64 / scale);
    let width = width.min(work.size.width as f64 / scale);
    if menu && let Some(now) = current {
        let room_w = (area.right - now.x as f64) / scale;
        let room_h = (area.bottom - now.y as f64) / scale;
        let _ = window.set_size(Size::Logical(LogicalSize {
            width: width.min(room_w).max(MIN_WIDTH.min(room_w)),
            height: height.min(room_h).max(MIN_HEIGHT.min(room_h)),
        }));
        return;
    }
    if dragged && current.is_none() {
        // Where it stands is unknown: change the size only, never guess a place.
        let _ = window.set_size(Size::Logical(LogicalSize { width, height }));
        return;
    }
    let side = match (dragged, current) {
        // The left grip moves the left edge: the right one stays.
        (true, Some(now)) => Side::Dropped(
            right.map_or(now.x as f64, |r| r - width * scale),
            now.y as f64,
        ),
        _ => kept,
    };
    let ((x, y), side) = origin(
        (mouse.x, mouse.y),
        above,
        side,
        (width * scale, height * scale),
        OFFSET * scale,
        area,
    );
    let pos = PhysicalPosition {
        x: x.round() as i32,
        y: y.round() as i32,
    };
    if dragged
        && let Some(now) = current
        && ((now.x - pos.x).abs() > 2 || (now.y - pos.y).abs() > 2)
    {
        // Size changes may push a popup back inside the screen; anything else
        // would be a jump, so leave a trace.
        log::info!(
            "popup moved: ({}, {}) to ({}, {}), size {width}x{height}, area {area:?}",
            now.x,
            now.y,
            pos.x,
            pos.y
        );
    }
    let _ = window.set_size(Size::Logical(LogicalSize { width, height }));
    let _ = window.set_position(Position::Physical(pos));
    // Kept only if the popup was not reopened at another mouse meanwhile.
    if let Ok(mut placed) = anchor.0.lock()
        && placed.mouse == Some(mouse)
    {
        placed.side = side;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Area = Area {
        left: 0.0,
        top: 0.0,
        right: 1000.0,
        bottom: 800.0,
    };
    const SIZE: (f64, f64) = (400.0, 300.0);

    #[test]
    fn fresh_opens_below_right_of_mouse() {
        assert_eq!(
            origin((100.0, 100.0), 100.0, Side::Fresh, SIZE, 8.0, AREA),
            ((108.0, 108.0), Side::Below)
        );
    }

    #[test]
    fn fresh_opens_above_when_no_room_below() {
        assert_eq!(
            origin((100.0, 700.0), 700.0, Side::Fresh, SIZE, 8.0, AREA),
            ((108.0, 392.0), Side::Above)
        );
    }

    #[test]
    fn above_taller_than_room_sticks_to_top() {
        let (pos, _) = origin(
            (100.0, 300.0),
            300.0,
            Side::Above,
            (400.0, 700.0),
            8.0,
            AREA,
        );
        assert_eq!(pos, (108.0, 0.0));
    }

    #[test]
    fn below_growing_past_bottom_shifts_up_instead_of_flipping() {
        // The direction menu adds height: the popup must not jump above the mouse.
        assert_eq!(
            origin(
                (100.0, 500.0),
                500.0,
                Side::Below,
                (400.0, 400.0),
                8.0,
                AREA
            ),
            ((108.0, 400.0), Side::Below)
        );
    }

    #[test]
    fn above_keeps_its_bottom_next_to_the_mouse() {
        assert_eq!(
            origin(
                (100.0, 700.0),
                700.0,
                Side::Above,
                (400.0, 200.0),
                8.0,
                AREA
            ),
            ((108.0, 492.0), Side::Above)
        );
    }

    #[test]
    fn above_hangs_from_the_top_of_the_selection() {
        // The selection spans y 640..700: below it there is no room, so the
        // popup sits over its top edge, not over the selected lines.
        assert_eq!(
            origin((100.0, 700.0), 640.0, Side::Fresh, SIZE, 8.0, AREA),
            ((108.0, 332.0), Side::Above)
        );
    }

    #[test]
    fn dropped_stays_where_dropped() {
        let (pos, _) = origin(
            (100.0, 100.0),
            100.0,
            Side::Dropped(500.0, 200.0),
            SIZE,
            8.0,
            AREA,
        );
        assert_eq!(pos, (500.0, 200.0));
    }

    #[test]
    fn dropped_grows_up_at_the_bottom() {
        let (pos, _) = origin(
            (100.0, 100.0),
            100.0,
            Side::Dropped(500.0, 600.0),
            SIZE,
            8.0,
            AREA,
        );
        assert_eq!(pos, (500.0, 500.0));
    }
}
