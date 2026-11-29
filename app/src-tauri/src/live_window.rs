//! The Live window: a live meeting's lines as they are written, pinnable
//! above other windows. Lines arrive as `live:line` events (sent by the
//! meeting), the state as `live:status`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::meeting::live::journal::{self, Line};
use crate::meeting::{self, Meetings, State, elapsed_label};
use crate::windows::LIVE;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LiveStatus {
    /// `recording`, `paused` or `ended` (also: nothing recorded yet).
    pub state: &'static str,
    pub elapsed_ms: u64,
    /// The meeting folder's name, empty when there is none.
    pub folder: String,
    /// Why the live transcript is not written, or what went wrong in it.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiveSnapshot {
    pub lines: Vec<Line>,
    pub status: LiveStatus,
}

/// A meeting opened from History › Meetings: the window shows it instead
/// of the live one until the menu's Show live transcript or a new live
/// recording.
#[derive(Default)]
pub struct Viewing(Mutex<Option<PathBuf>>);

impl Viewing {
    fn get(&self) -> Option<PathBuf> {
        self.0.lock().ok().and_then(|v| v.clone())
    }

    fn set(&self, dir: Option<PathBuf>) {
        if let Ok(mut v) = self.0.lock() {
            *v = dir;
        }
    }
}

/// The opened meeting to show as a finished one: not when it is gone, nor
/// when it is the meeting recording live now.
fn viewed(viewing: Option<&Path>, live_now: Option<&Path>) -> Option<PathBuf> {
    viewing
        .filter(|v| v.is_dir() && Some(*v) != live_now)
        .map(Path::to_path_buf)
}

fn folder_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// What the window shows now.
fn current(app: &AppHandle) -> (Option<PathBuf>, LiveStatus) {
    shown(&app.state::<Meetings>(), app.state::<Viewing>().get())
}

/// The meeting the window shows: one opened from History, else the live
/// recording now, else the newest folder with a live transcript.
fn shown(meetings: &Meetings, viewing: Option<PathBuf>) -> (Option<PathBuf>, LiveStatus) {
    let status = meetings.status();
    let live_dir = status
        .dir
        .as_deref()
        .filter(|_| status.live && status.state != State::Idle);
    if let Some(dir) = viewed(viewing.as_deref(), live_dir) {
        let folder = folder_name(&dir);
        let view = LiveStatus {
            state: "ended",
            elapsed_ms: 0,
            folder,
            error: None,
        };
        return (Some(dir), view);
    }
    let error = status
        .live_error
        .clone()
        .or(status.live_warning.map(|w| w.label().to_string()));
    let live_now = status.state != State::Idle && (status.live || status.live_error.is_some());
    // The live meeting now or the last one, even with no lines yet; else
    // (it was renamed or removed, or none since Hutarka started) the newest
    // folder with a live transcript.
    let dir = if live_now {
        status.dir.clone()
    } else {
        status.live_dir.clone().filter(|d| d.is_dir()).or_else(|| {
            meeting::folders::recent(meetings.root(), usize::MAX)
                .into_iter()
                .find(|d| d.join(journal::FILE).is_file())
        })
    };
    let state = match status.state {
        _ if !live_now => "ended",
        State::Paused => "paused",
        _ => "recording",
    };
    let folder = dir.as_deref().map(folder_name).unwrap_or_default();
    let live_status = LiveStatus {
        state,
        elapsed_ms: if live_now { status.elapsed_ms } else { 0 },
        folder,
        error: if live_now || status.state == State::Idle {
            error
        } else {
            None
        },
    };
    (dir, live_status)
}

/// Tells an open Live window the meeting's state (on every status change).
pub fn emit_status(app: &AppHandle) {
    if app.get_webview_window(LIVE).is_none() {
        return;
    }
    let (_, status) = current(app);
    let _ = app.emit_to(LIVE, "live:status", status);
}

/// Shows the Live window on the live meeting (or the last one), creating
/// it on first use.
pub fn open(app: &AppHandle) {
    app.state::<Viewing>().set(None);
    show(app);
}

/// Shows the Live window on `dir`, a meeting opened from History.
pub fn open_folder(app: &AppHandle, dir: PathBuf) {
    app.state::<Viewing>().set(Some(dir));
    show(app);
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LIVE) {
        let _ = window.emit("live:reload", ());
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let built = WebviewWindowBuilder::new(app, LIVE, WebviewUrl::App("src/live/index.html".into()))
        .title("Live transcript")
        .inner_size(400.0, 520.0)
        .min_inner_size(300.0, 240.0)
        .build();
    match built {
        Ok(window) => {
            let _ = window.set_focus();
        }
        Err(e) => log::error!("cannot open the Live window: {e}"),
    }
}

/// The lines a reader sees: time order, echo lines left out.
fn shown_lines(lines: &[Line]) -> Vec<&Line> {
    let mut kept: Vec<&Line> = lines.iter().filter(|l| !l.echo).collect();
    kept.sort_by_key(|l| (l.start_ms, l.n));
    kept
}

/// The lines as text to paste: `[1:05] Them: text` per line.
fn copy_text(lines: &[Line]) -> String {
    shown_lines(lines)
        .iter()
        .map(|l| format!("[{}] {}: {}", elapsed_label(l.start_ms), l.speaker, l.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The transcript as a Markdown file: the folder name as the title, then
/// `**[1:05] Them:** text` paragraphs.
fn export_text(folder: &str, lines: &[Line]) -> String {
    let mut out = format!("# {folder}\n");
    for l in shown_lines(lines) {
        out.push_str(&format!(
            "\n**[{}] {}:** {}\n",
            elapsed_label(l.start_ms),
            l.speaker,
            l.text
        ));
    }
    out
}

#[tauri::command]
pub fn live_snapshot(app: AppHandle) -> Result<LiveSnapshot, String> {
    let (dir, status) = current(&app);
    let lines = match dir {
        Some(dir) => journal::read_lines(&dir).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    Ok(LiveSnapshot { lines, status })
}

/// Pinned: above other windows, on every Space.
#[tauri::command]
pub fn live_set_pinned(app: AppHandle, pinned: bool) -> Result<(), String> {
    let window = app.get_webview_window(LIVE).ok_or("no Live window")?;
    window
        .set_always_on_top(pinned)
        .map_err(|e| e.to_string())?;
    window
        .set_visible_on_all_workspaces(pinned)
        .map_err(|e| e.to_string())
}

/// Pause or Resume from the window, as in the menu.
#[tauri::command]
pub fn live_pause(app: AppHandle, paused: bool) {
    let meetings = app.state::<Meetings>();
    if paused {
        meetings.pause();
    } else {
        meetings.resume();
    }
    crate::tray::refresh(&app);
    emit_status(&app);
}

/// Stop from the window: the files are finished in the background, and the
/// window hears `ended` when they are.
#[tauri::command]
pub fn live_stop(app: AppHandle) {
    std::thread::spawn(move || app.state::<Meetings>().stop());
}

#[tauri::command]
pub fn live_copy_all(app: AppHandle) -> Result<(), String> {
    match current(&app).0 {
        Some(dir) => copy_meeting(&app, &dir),
        None => copy_meeting_lines(&app, &[]),
    }
}

/// Copies `dir`'s transcript as `[1:05] Them: text` lines.
pub fn copy_meeting(app: &AppHandle, dir: &Path) -> Result<(), String> {
    let lines = journal::read_lines(dir).map_err(|e| e.to_string())?;
    copy_meeting_lines(app, &lines)
}

fn copy_meeting_lines(app: &AppHandle, lines: &[Line]) -> Result<(), String> {
    use tauri_plugin_clipboard_manager::ClipboardExt;
    app.clipboard()
        .write_text(copy_text(lines))
        .map_err(|e| e.to_string())
}

/// Asks where to save the shown transcript as Markdown and writes it.
/// `false` when the save panel was cancelled.
#[tauri::command]
pub async fn live_export(app: AppHandle) -> Result<bool, String> {
    let Some(dir) = current(&app).0 else {
        return Err("no live transcript to export".into());
    };
    export_meeting(&app, &dir, LIVE)
}

/// Save panel over the window `parent`, then `dir`'s transcript as
/// Markdown; `false` when cancelled. Blocks: call it off the main thread.
pub fn export_meeting(app: &AppHandle, dir: &Path, parent: &str) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;
    let folder = folder_name(dir);
    let lines = journal::read_lines(dir).map_err(|e| e.to_string())?;
    let mut panel = app
        .dialog()
        .file()
        .set_title("Export transcript")
        .set_file_name(format!("{folder}.md"))
        .add_filter("Markdown", &["md"]);
    if let Some(window) = app.get_webview_window(parent) {
        panel = panel.set_parent(&window);
    }
    let Some(path) = panel.blocking_save_file() else {
        return Ok(false);
    };
    let path = path.into_path().map_err(|e| e.to_string())?;
    std::fs::write(&path, export_text(&folder, &lines))
        .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::protocol::Track;

    fn line(n: u64, start_ms: u64, track: Track, text: &str, echo: bool) -> Line {
        Line {
            n,
            start_ms,
            end_ms: start_ms + 1000,
            track,
            speaker: journal::speaker(track).into(),
            kind: "speech".into(),
            text: text.into(),
            echo,
        }
    }

    #[test]
    fn copy_all_text_sorted_without_echo() {
        let lines = [
            line(1, 65_000, Track::Them, "Can you share the plan?", false),
            line(2, 61_000, Track::Me, "Да, но миграцию раньше", false),
            line(3, 65_200, Track::Me, "can you share the plan", true),
            line(4, 3_725_000, Track::Them, "Bye", false),
        ];
        assert_eq!(
            copy_text(&lines),
            "[1:01] Me: Да, но миграцию раньше\n[1:05] Them: Can you share the plan?\n[1:02:05] Them: Bye"
        );
    }

    #[test]
    fn opened_meeting_is_shown_unless_it_is_the_live_one() {
        let root = tempfile::tempdir().unwrap();
        let old = root.path().join("2026-11-29_1907");
        let live = root.path().join("2026-11-29_2026");
        std::fs::create_dir(&old).unwrap();
        std::fs::create_dir(&live).unwrap();
        assert_eq!(viewed(Some(&old), Some(&live)), Some(old.clone()));
        assert_eq!(viewed(Some(&old), None), Some(old.clone()));
        assert_eq!(viewed(Some(&live), Some(&live)), None);
        assert_eq!(viewed(None, Some(&live)), None);
        // Renamed or deleted since it was opened.
        assert_eq!(viewed(Some(&root.path().join("gone")), None), None);
    }

    #[test]
    fn export_is_markdown_with_the_meeting_title() {
        let lines = [
            line(1, 65_000, Track::Them, "Can you share the plan?", false),
            line(2, 61_000, Track::Me, "Да, но миграцию раньше", false),
            line(3, 65_200, Track::Me, "can you share the plan", true),
        ];
        assert_eq!(
            export_text("2026-11-29_1907_2", &lines),
            "# 2026-11-29_1907_2\n\n**[1:01] Me:** Да, но миграцию раньше\n\n**[1:05] Them:** Can you share the plan?\n"
        );
    }
}
