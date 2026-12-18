//! Menu bar icon and its menu. Pattern from Handy's `tray.rs` (MIT).

use std::sync::Mutex;
use tauri::image::Image;

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem, Submenu};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, Wry};

use crate::dictation::coordinator::Dictation;
use crate::lookup::AppState;
use crate::meeting::{self, Meetings, State};
use crate::microphone;
use crate::settings::MeetingLanguage;
use crate::windows;

/// The menu's `Recording · 12:34` line, updated every second without
/// rebuilding the menu (a rebuild would close it while open).
static TIME_LINE: Mutex<Option<MenuItem<Wry>>> = Mutex::new(None);
/// The microphones in the Microphone submenu, by position (`mic-<i>`), and
/// the list the menu was built from, to rebuild it when devices change.
static MICS: Mutex<Vec<microphone::Microphone>> = Mutex::new(Vec::new());
/// Whether the menu was built with the muted-microphone line.
static MUTED: Mutex<bool> = Mutex::new(false);

/// The mode being dictated right now (its recording is on), for the menu's
/// Stop item.
static DICTATING: Mutex<Option<String>> = Mutex::new(None);

/// Dictations in the Recent submenu.
const RECENT: usize = 5;
/// How far back a click is looked up, for a menu left open while newer
/// items arrived.
const CLICKABLE: usize = 50;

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

/// `text` as one short line for a menu item: its first line, cut at `max`
/// characters.
fn short(text: &str, max: usize) -> String {
    let first = text.trim().lines().next().unwrap_or_default();
    let cut: String = first.chars().take(max).collect();
    if cut.chars().count() < first.chars().count() {
        format!("{}…", cut.trim_end())
    } else {
        cut
    }
}

/// Menu label for a lookup: `source → translation`.
fn lookup_label(entry: &crate::journal::LookupEntry) -> String {
    format!("{} → {}", short(&entry.text, 24), short(&entry.result, 24))
}

/// Dictate: the modes, one click starts that mode as its key's double-tap
/// does; then the recent dictations.
fn append_dictation(app: &AppHandle, menu: &Menu<Wry>) -> tauri::Result<()> {
    let running = DICTATING.lock().unwrap_or_else(|p| p.into_inner()).clone();
    if let Some(mode) = running {
        // Recording: the line says so and Stop ends it, as the key's tap does.
        menu.append(&MenuItem::new(
            app,
            format!("Dictating · {mode}"),
            false,
            None::<&str>,
        )?)?;
        menu.append(&MenuItem::with_id(
            app,
            "dictate-stop",
            action(STOP, "Stop dictation"),
            true,
            None::<&str>,
        )?)?;
    } else {
        // A mode without a key has no double-tap to stand in for.
        let modes: Vec<_> = app
            .state::<AppState>()
            .settings()
            .modes
            .into_iter()
            .filter_map(|m| m.key.map(|k| (m.name, k)))
            .collect();
        let dictate = Submenu::with_id(app, "dictate", "Dictate", !modes.is_empty())?;
        for (name, key) in &modes {
            dictate.append(&MenuItem::with_id(
                app,
                format!("dictate-{}", key.key_code()),
                action(PLAY, name),
                true,
                None::<&str>,
            )?)?;
        }
        menu.append(&dictate)?;
    }
    let recent = app.state::<Dictation>().recent();
    let submenu = Submenu::with_id(app, "recent", "Open Dictation", !recent.is_empty())?;
    for record in recent.iter().take(RECENT) {
        // Named by the record, not its place: a dictation that finishes while
        // the menu is open moves every place down.
        submenu.append(&MenuItem::with_id(
            app,
            format!("recent-{}", record.ts),
            recent_label(&record.text),
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&submenu)?;
    Ok(())
}

/// Translate, then the recent lookups (a click pastes the translation).
fn append_translator(app: &AppHandle, menu: &Menu<Wry>) -> tauri::Result<()> {
    menu.append(&MenuItem::with_id(
        app,
        "translate",
        "Translate",
        true,
        None::<&str>,
    )?)?;
    let recent = crate::journal::recent_lookups(&crate::journal::journal_root(), 0, RECENT);
    let submenu = Submenu::with_id(app, "translations", "Open Translation", !recent.is_empty())?;
    for entry in &recent {
        submenu.append(&MenuItem::with_id(
            app,
            format!("translation-{}", entry.ts),
            lookup_label(entry),
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&submenu)?;
    Ok(())
}

/// The menu: the three actions (meeting, dictation, translation), each with
/// its recent items and a rule after it; History with the Dictionary; the
/// Microphone; Settings; the version and Quit.
fn menu(app: &AppHandle) -> tauri::Result<Menu<Wry>> {
    let menu = Menu::new(app)?;
    append_meeting(app, &menu)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    append_dictation(app, &menu)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    append_translator(app, &menu)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "history",
        "History",
        true,
        None::<&str>,
    )?)?;
    menu.append(&MenuItem::with_id(
        app,
        "dictionary",
        "Dictionary of misheard words",
        true,
        None::<&str>,
    )?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    append_mics(app, &menu)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::with_id(
        app,
        "settings",
        "Settings",
        true,
        Some("CmdOrCtrl+,"),
    )?)?;
    menu.append(&PredefinedMenuItem::separator(app)?)?;
    menu.append(&MenuItem::new(
        app,
        concat!("Hutarka ", env!("CARGO_PKG_VERSION")),
        false,
        None::<&str>,
    )?)?;
    menu.append(&MenuItem::with_id(
        app,
        "quit",
        "Quit Hutarka",
        true,
        Some("CmdOrCtrl+Q"),
    )?)?;
    Ok(menu)
}

const PLAY: &str = "\u{25B6}\u{FE0E}";
const PAUSE: &str = "\u{23F8}\u{FE0E}";
const STOP: &str = "\u{25A0}";
/// A flat microphone (the text form of U+1F3A4 draws in Apple Symbols, not as
/// the colour emoji), and the same with a prohibition sign for a muted one.
const MIC: &str = "\u{1F3A4}\u{FE0E}";
const MIC_OFF: &str = "\u{1F3A4}\u{FE0E}\u{20E0}";

fn action(glyph: &str, label: &str) -> String {
    format!("{glyph} {label}")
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
    let elapsed = meeting::elapsed_label(status.elapsed_ms);
    let mut line = match &status.name {
        Some(name) => format!("{what} · {name} · {elapsed}"),
        None => format!("{what} · {elapsed}"),
    };
    if status.muted {
        line.push_str(" · microphone muted");
    }
    if let Some(ms) = status.stops_in_ms {
        line.push_str(&format!(
            " · stops in {} without sound",
            meeting::elapsed_label(ms)
        ));
    }
    line
}

/// The meeting items: Record, or the recording's time with Pause/Resume and
/// Stop; a warning or error line; Open Meeting (the folder itself opens from Settings › Audio capture).
fn append_meeting(app: &AppHandle, menu: &Menu<Wry>) -> tauri::Result<()> {
    let meetings = app.state::<Meetings>();
    let status = meetings.status();
    // Set after building, never held across a menu call: those wait for
    // the main thread.
    let mut time_item = None;
    if status.state == State::Idle {
        // Each kind asks for the language first; the last one chosen is
        // checked (the hotkeys use it too).
        let last = app.state::<AppState>().settings().meeting_language;
        let record = Submenu::with_id(app, "meeting-record", "Record meeting", true)?;
        for (kind, label) in [("audio", "Audio only"), ("live", "Live transcript")] {
            let submenu = Submenu::with_id(app, format!("meeting-record-{kind}"), label, true)?;
            for language in MeetingLanguage::ALL {
                submenu.append(&CheckMenuItem::with_id(
                    app,
                    format!("meeting-record-{kind}-{}", language.id()),
                    language.label(),
                    true,
                    language == last,
                    None::<&str>,
                )?)?;
            }
            record.append(&submenu)?;
        }
        record.append(&PredefinedMenuItem::separator(app)?)?;
        record.append(&MenuItem::with_id(
            app,
            "meeting-youtube",
            "From YouTube link…",
            true,
            None::<&str>,
        )?)?;
        menu.append(&record)?;
    } else {
        menu.append(&MenuItem::with_id(
            app,
            "meeting-show",
            "Show meeting",
            true,
            None::<&str>,
        )?)?;
        let line = MenuItem::new(app, time_line(&status), false, None::<&str>)?;
        menu.append(&line)?;
        time_item = Some(line);
        let (id, label) = if status.state == State::Paused {
            ("meeting-resume", action(PLAY, "Resume"))
        } else {
            ("meeting-pause", action(PAUSE, "Pause"))
        };
        menu.append(&MenuItem::with_id(
            app,
            id,
            label,
            !status.stopping,
            None::<&str>,
        )?)?;
        let (mute_id, mute_label) = if status.muted {
            ("meeting-unmute", action(MIC_OFF, "Unmute microphone"))
        } else {
            ("meeting-mute", action(MIC, "Mute microphone"))
        };
        menu.append(&MenuItem::with_id(
            app,
            mute_id,
            mute_label,
            !status.stopping,
            None::<&str>,
        )?)?;
        menu.append(&MenuItem::with_id(
            app,
            "meeting-stop",
            action(STOP, "Stop recording"),
            !status.stopping,
            None::<&str>,
        )?)?;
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
    let submenu = Submenu::with_id(app, "meetings", "Open Meeting", !recent.is_empty())?;
    for dir in &recent {
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        submenu.append(&MenuItem::with_id(
            app,
            format!("meeting-open-{name}"),
            meeting::name::label(dir),
            true,
            None::<&str>,
        )?)?;
    }
    menu.append(&submenu)?;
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
            // The window counts the last minute of Auto-stop down.
            if status.stops_in_ms.is_some() {
                crate::live_window::emit_status(&app);
            }
        }
    });
}

/// `meeting-record-live-russian`: whether it is a live transcript, and the
/// language chosen.
fn record_choice(id: &str) -> Option<(bool, MeetingLanguage)> {
    let (kind, language) = id.strip_prefix("meeting-record-")?.split_once('-')?;
    let live = match kind {
        "audio" => false,
        "live" => true,
        _ => return None,
    };
    Some((live, MeetingLanguage::from_id(language)?))
}

/// The menu's meeting actions; Record and Stop block (Stop up to 30 s and
/// the join), so they run off the main thread.
fn meeting_action(app: &AppHandle, id: &str) -> bool {
    let handle = app.clone();
    if let Some((live, language)) = record_choice(id) {
        std::thread::spawn(move || {
            let _ = crate::start_meeting(&handle, live, Some(language));
        });
        return true;
    }
    match id {
        "meeting-show" => crate::live_window::open(app),
        "meeting-youtube" => crate::windows::open_import(app),
        "meeting-pause" => {
            app.state::<Meetings>().pause();
        }
        "meeting-resume" => {
            app.state::<Meetings>().resume();
        }
        "meeting-mute" => app.state::<Meetings>().set_muted(true),
        "meeting-unmute" => app.state::<Meetings>().set_muted(false),
        "meeting-stop" => {
            std::thread::spawn(move || handle.state::<Meetings>().stop());
        }
        _ => {
            let Some(folder) = id.strip_prefix("meeting-open-") else {
                return false;
            };
            let dir = app.state::<Meetings>().root().join(folder);
            if let Err(e) =
                app.run_on_main_thread(move || crate::live_window::open_folder(&handle, dir))
            {
                log::error!("cannot open meeting window: {e}");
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

/// Rebuilds the menu only, leaving the icon alone: a dictation is drawing it.
fn refresh_menu(app: &AppHandle) {
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || rebuild_menu(&handle));
}

/// Tells the menu which mode is recording a dictation (`None`: none is);
/// the menu changes only when that did.
pub fn dictating(app: &AppHandle, mode: Option<String>) {
    {
        let mut now = DICTATING.lock().unwrap_or_else(|p| p.into_inner());
        if *now == mode {
            return;
        }
        *now = mode;
    }
    refresh_menu(app);
}

fn rebuild(app: &AppHandle) {
    // A dictation's own icon (recording, recognizing) stays.
    if DICTATING
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .is_none()
    {
        crate::dictation::feedback::show_rest_icon(app);
    }
    rebuild_menu(app);
}

fn rebuild_menu(app: &AppHandle) {
    let built = menu(app);
    match (app.tray_by_id("main"), built) {
        (Some(tray), Ok(menu)) => {
            let _ = tray.set_menu(Some(menu));
        }
        (_, Err(e)) => log::error!("cannot build the tray menu: {e}"),
        _ => {}
    }
}

/// Time for the menu to close and the app under it to have its field back.
const PASTE_AFTER: std::time::Duration = std::time::Duration::from_millis(150);

/// Open Dictation and translations: into the app in front once the menu has closed.
fn paste_later(app: &AppHandle, text: String) {
    if !crate::selection::accessibility_trusted() {
        log::warn!("paste last dictation: no Accessibility permission");
        return;
    }
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(PASTE_AFTER);
        if let Err(e) = crate::paste::paste(&handle, &text) {
            log::error!("paste last dictation: {e}");
        }
    });
}

/// Starts the mode on `key` once the menu has closed, so the dictation
/// takes the app in front as its target.
fn dictate_later(app: &AppHandle, key: u16) {
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(PASTE_AFTER);
        crate::dictation::coordinator::send(
            &handle,
            crate::dictation::coordinator::Command::Key(crate::dictation::trigger::Action::Start(
                key,
            )),
        );
    });
}

pub fn build(app: &AppHandle) -> tauri::Result<()> {
    TrayIconBuilder::with_id("main")
        .icon(Image::from_bytes(TRAY_ICON)?)
        .icon_as_template(true)
        .tooltip("Hutarka")
        .menu(&menu(app)?)
        .show_menu_on_left_click(true)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "translate" => crate::lookup::trigger(app, None),
            "history" => windows::open_history(app),
            "dictionary" => crate::dictionary::open_from_menu(app),
            "settings" => windows::open_settings(app, None),
            "quit" => app.exit(0),
            id if id.starts_with("meeting") => {
                meeting_action(app, id);
            }
            id if id.starts_with("mic-") => mic_action(app, id),
            id => {
                if let Some(ts) = id.strip_prefix("recent-") {
                    let recent = app.state::<Dictation>().recent();
                    if let Some(r) = recent.iter().find(|r| r.ts == ts) {
                        paste_later(app, r.text.clone());
                    }
                } else if let Some(ts) = id.strip_prefix("translation-") {
                    let recent = crate::journal::recent_lookups(
                        &crate::journal::journal_root(),
                        0,
                        CLICKABLE,
                    );
                    if let Some(entry) = recent.iter().find(|e| e.ts == ts) {
                        paste_later(app, entry.result.clone());
                    }
                } else if id == "dictate-stop" {
                    crate::dictation::coordinator::send(
                        app,
                        crate::dictation::coordinator::Command::Key(
                            crate::dictation::trigger::Action::Stop,
                        ),
                    );
                } else if let Some(key) = id
                    .strip_prefix("dictate-")
                    .and_then(|k| k.parse::<u16>().ok())
                {
                    dictate_later(app, key);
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
    fn action_has_a_text_glyph_then_the_label() {
        assert_eq!(action(PAUSE, "Pause"), "\u{23F8}\u{FE0E} Pause");
    }

    #[test]
    fn time_line_shows_the_name() {
        let mut status =
            Meetings::new(Default::default(), Default::default(), Box::new(|| {})).status();
        status.state = State::Recording;
        status.elapsed_ms = 754_000;
        status.name = Some("Ales".into());
        assert_eq!(time_line(&status), "Recording · Ales · 12:34");
        status.name = None;
        assert_eq!(time_line(&status), "Recording · 12:34");
    }

    #[test]
    fn a_record_item_names_its_kind_and_language() {
        assert_eq!(
            record_choice("meeting-record-audio-russian"),
            Some((false, MeetingLanguage::Russian))
        );
        assert_eq!(
            record_choice("meeting-record-live-auto"),
            Some((true, MeetingLanguage::Auto))
        );
        for id in [
            "meeting-record-audio",
            "meeting-record-live",
            "meeting-record-live-klingon",
            "meeting-record-both-auto",
            "meeting-stop",
        ] {
            assert_eq!(record_choice(id), None, "{id}");
        }
    }

    #[test]
    fn recent_label_is_the_first_line_cut_at_40_chars() {
        assert_eq!(recent_label("Привет, мир."), "Привет, мир.");
        assert_eq!(recent_label("one\ntwo"), "one…");
        let long = "а".repeat(50);
        assert_eq!(recent_label(&long), format!("{}…", "а".repeat(40)));
        assert_eq!(recent_label("  "), "(empty)");
    }

    #[test]
    fn a_lookup_label_shows_the_source_and_the_translation() {
        use crate::translator::{Kind, Lang};
        let entry = |text: &str, result: &str| crate::journal::LookupEntry {
            ts: "2026-12-02T10:00:00+01:00".into(),
            mode: Kind::Text,
            to: Lang::Ru,
            text: text.into(),
            result: result.into(),
            model: "m".into(),
            ms: 1,
        };
        assert_eq!(lookup_label(&entry("hello", "привет")), "hello → привет");
        assert_eq!(lookup_label(&entry("one\ntwo", "один\nдва")), "one → один");
        let long = "а".repeat(40);
        assert_eq!(
            lookup_label(&entry(&long, &long)),
            format!("{0}… → {0}…", "а".repeat(24))
        );
    }
}
