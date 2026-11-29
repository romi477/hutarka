//! Menu bar icon and its menu. Pattern from Handy's `tray.rs` (MIT).

use std::sync::Mutex;
use tauri::image::Image;

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, Wry};

use crate::dictation::coordinator::Dictation;
use crate::journal;
use crate::lookup::AppState;
use crate::meeting::{self, Meetings, State};
use crate::microphone;
use crate::windows;

/// The menu's `Recording · 12:34` line, updated every second without
/// rebuilding the menu (a rebuild would close it while open).
static TIME_LINE: Mutex<Option<MenuItem<Wry>>> = Mutex::new(None);
/// The microphones in the Microphone submenu, by position (`mic-<i>`), and
/// the list the menu was built from, to rebuild it when devices change.
static MICS: Mutex<Vec<microphone::Microphone>> = Mutex::new(Vec::new());
/// Whether the menu was built with the muted-microphone line.
static MUTED: Mutex<bool> = Mutex::new(false);

/// Dictations in the Recent submenu.
const RECENT: usize = 5;

pub const TRAY_ICON: &[u8] = include_bytes!("../icons/tray.png");

/// Menu label for a dictation: its first line, at most 40 characters.
fn recent_label(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return "(empty)".into();
    }
    let first = trimmed.lines().next().unwrap_or_default();
    let cut: String = first.chars().take(40).collect();
    if cut.chars().count() < trimmed.chars().count() {
        format!("{cut}…")
    } else {
        cut
    }
}

fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let recent = app.state::<Dictation>().recent();
    let modes = app.state::<AppState>().settings().modes;
    let has_ok = journal::last_ok(&recent).is_some();
    let menu = Menu::new(app)?;
    append_meeting(app, &menu)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "translate",
        "Translate",
        true,
        None::<&str>,
    )?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "paste-last",
        "Paste last dictation",
        has_ok,
        None::<&str>,
    )?)?;
    menu.append(&MenuItem::with_id(
        app,
        "copy-last",
        "Copy last dictation",
        has_ok,
        None::<&str>,
    )?)?;
    let submenu = Submenu::with_id(app, "recent", "Recent dictations", !recent.is_empty())?;
    for (i, record) in recent.iter().take(RECENT).enumerate() {
        submenu.append(&MenuItem::with_id(
            app,
            format!("recent-{i}"),
            recent_label(&record.text),
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&submenu)?;
    menu.append(&MenuItem::with_id(
        app,
        "history",
        "History…",
        true,
        None::<&str>,
    )?)?;
    if !modes.is_empty() {
        menu.append(&PredefinedMenuItem::separator(app)?)?;
        for mode in &modes {
            let label = format!("{} — double-tap {}", mode.name, mode.key.label());
            menu.append(&MenuItem::new(app, label, false, None::<&str>)?)?;
        }
    }
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    append_mics(app, &menu)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "settings",
        "Settings…",
        true,
        Some("CmdOrCtrl+,"),
    )?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "quit",
        "Quit Hutarka",
        true,
        Some("CmdOrCtrl+Q"),
    )?)?;
    Ok(menu)
}

/// `Recording · 12:34`, `Paused · 12:34` or `Finishing the recording…`.
fn time_line(status: &meeting::Status) -> String {
    if status.stopping {
        return "Finishing the recording…".into();
    }
    let what = if status.state == State::Paused {
        "Paused"
    } else {
        "Recording"
    };
    format!("{what} · {}", meeting::elapsed_label(status.elapsed_ms))
}

/// The meeting items: Record, or the recording's time with Pause/Resume and
/// Stop; a warning or error line; Recent meetings; Open meetings folder.
fn append_meeting(app: &AppHandle, menu: &Menu<Wry>) -> tauri::Result<()> {
    let meetings = app.state::<Meetings>();
    let status = meetings.status();
    // Set after building, never held across a menu call: those wait for
    // the main thread.
    let mut time_item = None;
    if status.state == State::Idle {
        let record = Submenu::with_id(app, "meeting-record", "Record meeting", true)?;
        record.append(&MenuItem::with_id(
            app,
            "meeting-record-audio",
            "Audio only",
            true,
            None::<&str>,
        )?)?;
        record.append(&MenuItem::with_id(
            app,
            "meeting-record-live",
            "Live transcript",
            true,
            None::<&str>,
        )?)?;
        menu.append(&record)?;
    } else {
        let line = MenuItem::new(app, time_line(&status), false, None::<&str>)?;
        menu.append(&line)?;
        time_item = Some(line);
        let (id, label) = if status.state == State::Paused {
            ("meeting-resume", "Resume")
        } else {
            ("meeting-pause", "Pause")
        };
        menu.append(&MenuItem::with_id(
            app,
            id,
            label,
            !status.stopping,
            None::<&str>,
        )?)?;
        menu.append(&MenuItem::with_id(
            app,
            "meeting-stop",
            "Stop recording",
            !status.stopping,
            None::<&str>,
        )?)?;
        if status.live || status.live_error.is_some() {
            menu.append(&MenuItem::with_id(
                app,
                "meeting-live-show",
                "Show live transcript",
                true,
                None::<&str>,
            )?)?;
        }
    }
    *TIME_LINE.lock().unwrap_or_else(|p| p.into_inner()) = time_item;
    let notice = status
        .error
        .clone()
        .or(status.warning.map(|w| w.label().to_string()));
    if let Some(notice) = notice {
        menu.append(&MenuItem::new(app, notice, false, None::<&str>)?)?;
    }
    let live_notice = status
        .live_error
        .clone()
        .or(status.live_warning.map(|w| w.label().to_string()));
    if let Some(notice) = live_notice {
        menu.append(&MenuItem::new(app, notice, false, None::<&str>)?)?;
    }
    let recent = meeting::folders::recent(meetings.root(), RECENT);
    let submenu = Submenu::with_id(app, "meetings", "Recent meetings", !recent.is_empty())?;
    for (i, dir) in recent.iter().enumerate() {
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        submenu.append(&MenuItem::with_id(
            app,
            format!("meeting-open-{i}"),
            name,
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&submenu)?;
    menu.append(&MenuItem::with_id(
        app,
        "meetings-folder",
        "Open meetings folder",
        true,
        None::<&str>,
    )?)?;
    Ok(())
}

/// `Microphone: <name>` with the Mac's default input and every device, the
/// chosen one checked, for dictation and meetings (a meeting recording
/// switches at once); a line when macOS has it muted.
fn append_mics(app: &AppHandle, menu: &Menu<Wry>) -> tauri::Result<()> {
    let mics = microphone::list();
    let chosen = app.state::<AppState>().settings().microphone;
    let label = format!("Microphone: {}", microphone::label(app, &mics));
    let submenu = Submenu::with_id(app, "mics", label, true)?;
    let default_name = mics
        .iter()
        .find(|m| m.is_default)
        .map_or_else(String::new, |m| format!(" ({})", m.name));
    submenu.append(&CheckMenuItem::with_id(
        app,
        "mic-default",
        format!("Mac default{default_name}"),
        true,
        chosen.is_none(),
        None::<&str>,
    )?)?;
    submenu.append(&PredefinedMenuItem::separator(app)?)?;
    for (i, mic) in mics.iter().enumerate() {
        submenu.append(&CheckMenuItem::with_id(
            app,
            format!("mic-{i}"),
            &mic.name,
            true,
            chosen.as_deref() == Some(mic.uid.as_str()),
            None::<&str>,
        )?)?;
    }
    if let Some(uid) = &chosen
        && !mics.iter().any(|m| &m.uid == uid)
    {
        submenu.append(&CheckMenuItem::new(
            app,
            format!("{uid} (not connected)"),
            false,
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&submenu)?;
    *MICS.lock().unwrap_or_else(|p| p.into_inner()) = mics;
    let muted = microphone::chosen_muted(app);
    if muted {
        menu.append(&MenuItem::new(
            app,
            microphone::MUTED_LABEL,
            false,
            None::<&str>,
        )?)?;
    }
    *MUTED.lock().unwrap_or_else(|p| p.into_inner()) = muted;
    Ok(())
}

fn mic_action(app: &AppHandle, id: &str) {
    let uid = if id == "mic-default" {
        None
    } else {
        let Some(i) = id
            .strip_prefix("mic-")
            .and_then(|i| i.parse::<usize>().ok())
        else {
            return;
        };
        let mics = MICS.lock().unwrap_or_else(|p| p.into_inner());
        let Some(mic) = mics.get(i) else {
            return;
        };
        Some(mic.uid.clone())
    };
    if let Err(e) = microphone::choose(app, uid) {
        log::error!("cannot choose the microphone: {e}");
    }
}

/// Every second while a meeting records: the time line moves on. Every few
/// seconds: a microphone plugged in or out, or muted or unmuted, rebuilds
/// the menu.
pub fn start_clock(app: &AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || {
        let mut tick: u32 = 0;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            tick = tick.wrapping_add(1);
            if tick.is_multiple_of(3) {
                let now = microphone::list();
                let changed = *MICS.lock().unwrap_or_else(|p| p.into_inner()) != now
                    || *MUTED.lock().unwrap_or_else(|p| p.into_inner())
                        != microphone::chosen_muted(&app);
                if changed {
                    refresh(&app);
                }
            }
            let status = app.state::<Meetings>().status();
            if status.state == State::Idle {
                continue;
            }
            let line = TIME_LINE.lock().unwrap_or_else(|p| p.into_inner()).clone();
            if let Some(line) = line {
                let _ = line.set_text(time_line(&status));
            }
        }
    });
}

/// Opens a folder in Finder.
fn reveal(path: &std::path::Path) {
    if let Err(e) = std::process::Command::new("open").arg(path).status() {
        log::error!("cannot open {}: {e}", path.display());
    }
}

/// The menu's meeting actions; Record and Stop block (Stop up to 30 s and
/// the join), so they run off the main thread.
fn meeting_action(app: &AppHandle, id: &str) -> bool {
    let handle = app.clone();
    match id {
        "meeting-record-audio" | "meeting-record-live" => {
            let live = id == "meeting-record-live";
            std::thread::spawn(move || {
                let _ = crate::start_meeting(&handle, live);
            });
        }
        "meeting-live-show" => crate::live_window::open(app),
        "meeting-pause" => {
            app.state::<Meetings>().pause();
            refresh(app);
        }
        "meeting-resume" => {
            app.state::<Meetings>().resume();
            refresh(app);
        }
        "meeting-stop" => {
            std::thread::spawn(move || handle.state::<Meetings>().stop());
        }
        "meetings-folder" => {
            let root = app.state::<Meetings>().root().to_path_buf();
            if let Err(e) = std::fs::create_dir_all(&root) {
                log::error!("cannot create {}: {e}", root.display());
            }
            reveal(&root);
        }
        _ => {
            let Some(i) = id
                .strip_prefix("meeting-open-")
                .and_then(|i| i.parse::<usize>().ok())
            else {
                return false;
            };
            let meetings = app.state::<Meetings>();
            if let Some(dir) = meeting::folders::recent(meetings.root(), RECENT).get(i) {
                reveal(dir);
            }
        }
    }
    true
}

/// Rebuilds the menu: after a dictation, when modes change, and when a
/// meeting starts, stops or warns. Queued on the main thread and never
/// waited for, so any thread can call it, holding any lock, and rebuilds
/// land in the order they were asked for.
pub fn refresh(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || rebuild(&handle));
}

fn rebuild(app: &AppHandle) {
    crate::dictation::feedback::show_rest_icon(app);
    let built = menu(app);
    match (app.tray_by_id("main"), built) {
        (Some(tray), Ok(menu)) => {
            let _ = tray.set_menu(Some(menu));
        }
        (_, Err(e)) => log::error!("cannot build the tray menu: {e}"),
        _ => {}
    }
}

/// Paste last dictation: once the menu has closed, the app the user was
/// in is in front again.
fn paste_last(app: &AppHandle) {
    let recent = app.state::<Dictation>().recent();
    let Some(text) = journal::last_ok(&recent).map(|r| r.text.clone()) else {
        return;
    };
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(150));
        let result = if crate::selection::accessibility_trusted() {
            crate::paste::paste_text(&handle, &text)
        } else {
            crate::paste::copy_text(&handle, &text)
        };
        if let Err(e) = result {
            log::error!("paste last dictation: {e}");
        }
    });
}

fn copy(app: &AppHandle, text: &str) {
    if let Err(e) = crate::paste::copy_text(app, text) {
        log::error!("copy dictation: {e}");
    }
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    TrayIconBuilder::with_id("main")
        .icon(Image::from_bytes(TRAY_ICON)?)
        .icon_as_template(true)
        .tooltip("Hutarka")
        .menu(&menu(app)?)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "translate" => crate::lookup::trigger(app),
            "paste-last" => paste_last(app),
            "copy-last" => {
                let recent = app.state::<Dictation>().recent();
                if let Some(r) = journal::last_ok(&recent) {
                    copy(app, &r.text);
                }
            }
            "history" => windows::open_history(app),
            "settings" => windows::open_settings(app, None),
            "quit" => app.exit(0),
            id if id.starts_with("meeting") => {
                meeting_action(app, id);
            }
            id if id.starts_with("mic-") => mic_action(app, id),
            id => {
                if let Some(i) = id
                    .strip_prefix("recent-")
                    .and_then(|i| i.parse::<usize>().ok())
                    && let Some(r) = app.state::<Dictation>().recent().get(i)
                {
                    copy(app, &r.text);
                }
            }
        })
        .build(app)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_label_is_the_first_line_cut_at_40_chars() {
        assert_eq!(recent_label("Привет, мир."), "Привет, мир.");
        assert_eq!(recent_label("one\ntwo"), "one…");
        let long = "а".repeat(50);
        assert_eq!(recent_label(&long), format!("{}…", "а".repeat(40)));
        assert_eq!(recent_label("  "), "(empty)");
    }
}
