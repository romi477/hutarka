//! The Live window: a live meeting's lines as they are written, pinnable
//! above other windows. Lines arrive as `live:line` events (sent by the
//! meeting), the state as `live:status`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};

use crate::corrections::{CorrectionStatus, Corrections};
use crate::lookup::AppState;
use crate::meeting::live::journal::{self, Line};
use crate::meeting::protocol::Track;
use crate::meeting::translation::Selection;
use crate::meeting::{self, Meetings, State, correction, elapsed_label, translation, voices};
use crate::settings::MeetingLanguage;
use crate::transcriptions::{JobStatus, Transcriptions};
use crate::translations::{Job, Translations};
use crate::translator::Lang;
use crate::windows::LIVE;

/// Window width without and with Translate.
const NARROW: f64 = 480.0;
const WIDE: f64 = 960.0;

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveStatus {
    /// `recording`, `paused` or `ended` (also: nothing recorded yet).
    pub state: &'static str,
    pub elapsed_ms: u64,
    /// Stop asked (from the window or the menu), the files not final yet.
    pub stopping: bool,
    pub duration_ms: Option<u64>,
    pub name: Option<String>,
    /// What the meeting is about (sent to translation as context).
    pub topic: Option<String>,
    /// Where the reader left off (the start of a line, in meeting time).
    pub bookmark_ms: Option<u64>,
    /// The language chosen when it started (or changed since): the window's
    /// Transcribe starts with it. `None` for a meeting from before.
    pub language: Option<MeetingLanguage>,
    pub mode: &'static str,
    pub sources: Vec<&'static str>,
    pub job: Option<JobStatus>,
    pub voices: &'static str,
    pub voice_error: Option<String>,
    /// Voices joined by hand: the voice and the one it became.
    pub merged: BTreeMap<u8, u8>,
    /// Every voice of the meeting, whichever text is shown: what a voice can
    /// be merged into.
    pub found_voices: Vec<FoundVoice>,
    /// The meeting folder's name, empty when there is none.
    pub folder: String,
    /// Why the live transcript is not written, or what went wrong in it.
    pub error: Option<String>,
    /// While recording: the microphone is muted.
    pub muted: bool,
    /// While recording: the meeting stops by itself after five minutes of
    /// silence.
    pub autostop: bool,
    /// Auto-stop is in its last minute: milliseconds left.
    pub stops_in_ms: Option<u64>,
}

#[derive(Clone, Serialize)]
pub struct FoundVoice {
    pub voice: u8,
    pub speaker: String,
}

#[derive(Clone, Serialize)]
pub struct LiveSnapshot {
    pub lines: Vec<Line>,
    pub source: String,
    pub status: LiveStatus,
    /// Saved translations of the shown source, by line number.
    pub translations: BTreeMap<u64, String>,
    /// Lines of the shown source waiting or being translated.
    pub translating: Vec<u64>,
    /// Saved corrections of the shown source, by line number.
    pub corrections: BTreeMap<u64, String>,
    /// The meeting's correction, while one waits or runs.
    pub correcting: Option<CorrectionStatus>,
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
    let meetings = app.state::<Meetings>();
    let status = meetings.status();
    let active = status
        .dir
        .as_deref()
        .filter(|_| status.state != State::Idle);
    let dir = viewed(app.state::<Viewing>().get().as_deref(), active)
        .or_else(|| active.map(Path::to_owned))
        .or_else(|| status.last_dir.clone().filter(|p| p.is_dir()))
        .or_else(|| {
            meeting::folders::recent(meetings.root(), 1)
                .into_iter()
                .next()
        });
    let recording = active.is_some() && active == dir.as_deref();
    let last = dir.is_some() && dir == status.last_dir;
    let sources = dir.as_deref().map(available_sources).unwrap_or_default();
    let live = if recording {
        status.live
    } else {
        sources.contains(&"live") || (last && status.last_live)
    };
    let jobs = app.state::<Transcriptions>();
    let view = LiveStatus {
        state: if !recording {
            "ended"
        } else if status.state == State::Paused {
            "paused"
        } else {
            "recording"
        },
        mode: if live { "live" } else { "audio" },
        elapsed_ms: if recording { status.elapsed_ms } else { 0 },
        stopping: recording && status.stopping,
        duration_ms: dir
            .as_deref()
            .filter(|_| !recording)
            .and_then(crate::meeting_history::duration),
        folder: dir.as_deref().map(folder_name).unwrap_or_default(),
        name: dir.as_deref().and_then(meeting::name::read),
        topic: dir.as_deref().and_then(meeting::name::topic),
        bookmark_ms: dir.as_deref().and_then(meeting::name::bookmark),
        language: dir.as_deref().and_then(meeting::name::language),
        job: dir.as_deref().and_then(|p| jobs.status(p)),
        voices: dir
            .as_deref()
            .map_or("n/a", |p| jobs.voices_status(p, recording)),
        voice_error: dir.as_deref().and_then(|p| jobs.voice_error(p)),
        merged: dir
            .as_deref()
            .map(meeting::name::voice_merges)
            .unwrap_or_default(),
        found_voices: dir
            .as_deref()
            .filter(|_| !recording)
            .map(|p| {
                voices::found(p)
                    .into_iter()
                    .map(|(voice, speaker)| FoundVoice { voice, speaker })
                    .collect()
            })
            .unwrap_or_default(),
        sources,
        error: window_error(
            recording || last,
            status.error,
            status.live_error,
            status.live_warning,
        ),
        muted: recording && status.muted,
        autostop: recording && status.autostop,
        stops_in_ms: status.stops_in_ms.filter(|_| recording),
    };
    (dir, view)
}

/// What the window says went wrong with the meeting it shows (`shown`: the
/// recording or the last one): an audio track that is not saved first,
/// then the live transcript's error or warning.
fn window_error(
    shown: bool,
    recording: Option<String>,
    live_error: Option<String>,
    live_warning: Option<crate::meeting::live::LiveWarning>,
) -> Option<String> {
    if !shown {
        return None;
    }
    let live = live_error.or_else(|| live_warning.map(|w| w.label().to_string()));
    let all: Vec<String> = recording.into_iter().chain(live).collect();
    (!all.is_empty()).then(|| all.join("\n"))
}

fn available_sources(dir: &Path) -> Vec<&'static str> {
    [
        ("transcript", meeting::transcribe::FILE),
        ("live", journal::FILE),
    ]
    .into_iter()
    .filter_map(|(source, file)| dir.join(file).is_file().then_some(source))
    .collect()
}

fn source_file(dir: &Path, source: Option<&str>) -> Result<(&'static str, &'static str), String> {
    match source {
        Some("transcript") => Ok(("transcript", meeting::transcribe::FILE)),
        Some("live") => Ok(("live", journal::FILE)),
        None if dir.join(meeting::transcribe::FILE).is_file() => {
            Ok(("transcript", meeting::transcribe::FILE))
        }
        None => Ok(("live", journal::FILE)),
        Some(_) => Err("Unknown transcript source".into()),
    }
}

/// How loud each track is now, for the window's level strips; sent 10 times
/// a second, and only while the window is open. `at` is the meeting time in
/// milliseconds; `folder` names the meeting the sound belongs to.
pub fn emit_level(app: &AppHandle, me: f32, them: f32, at: u64, folder: &str) {
    if app.get_webview_window(LIVE).is_some() {
        let _ = app.emit_to(
            LIVE,
            "live:level",
            serde_json::json!({ "me": me, "them": them, "at": at, "folder": folder }),
        );
    }
}

/// Tells an open Live window the meeting's state (on every status change).
pub fn emit_status(app: &AppHandle) {
    if app.get_webview_window(LIVE).is_none() {
        return;
    }
    let (dir, status) = current(app);
    if let (Some(dir), Some(win)) = (dir, app.get_webview_window(LIVE)) {
        let _ = win.set_title(&meeting::name::label(&dir));
    }
    let _ = app.emit_to(LIVE, "live:status", status);
}

/// Shows the Live window on the live meeting (or the last one), creating
/// it on first use.
pub fn open(app: &AppHandle) {
    app.state::<Viewing>().set(None);
    show(app);
}

/// The screen the meeting window opens on: the one holding the mouse (the
/// menu bar icon or a window was just clicked), else the main one.
fn screen(app: &AppHandle) -> Option<tauri::Monitor> {
    app.cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or_else(|| app.primary_monitor().ok().flatten())
}

/// Narrowest the meeting window goes: a third of the screen's width, never
/// below `NARROW`.
fn min_width(app: &AppHandle) -> f64 {
    let third = screen(app)
        .map(|m| m.size().width as f64 / m.scale_factor() / 3.0)
        .unwrap_or(NARROW);
    third.round().max(NARROW)
}

/// Height of a window's title bar, which the inner size leaves out (a first
/// guess: `fill_height` measures the real one).
const TITLE_BAR: f64 = 28.0;

/// Where a new meeting window opens, in logical pixels: the left edge of the
/// screen's usable area (under the menu bar, above the Dock) and that area's
/// height. `None` when no screen is known: the system places it.
fn left_side(app: &AppHandle) -> Option<(f64, f64, f64)> {
    let monitor = screen(app)?;
    let scale = monitor.scale_factor();
    let work = monitor.work_area();
    let height = work.size.height as f64 / scale;
    Some((
        work.position.x as f64 / scale,
        work.position.y as f64 / scale,
        height.round(),
    ))
}

/// Makes a new window as high as the screen's usable area, whatever the real
/// height of its title bar is: measured on the window, not assumed (a guess
/// left a gap of about a centimeter at the bottom). `work` is the height of
/// that area in logical pixels.
fn fill_height(window: &tauri::WebviewWindow, work: f64) {
    let (Ok(inner), Ok(outer), Ok(scale)) = (
        window.inner_size(),
        window.outer_size(),
        window.scale_factor(),
    ) else {
        return;
    };
    let bar = (outer.height as f64 - inner.height as f64) / scale;
    let height = (work - bar).max(240.0).round();
    log::info!(
        "meeting window: area {work}, title bar {bar}, inner {} -> {height}",
        inner.height as f64 / scale
    );
    let _ = window.set_size(tauri::LogicalSize::new(inner.width as f64 / scale, height));
}

/// Shows the Live window on `dir`, a meeting opened from History.
pub fn open_folder(app: &AppHandle, dir: PathBuf) {
    app.state::<Viewing>().set(Some(dir));
    show(app);
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(LIVE) {
        emit_status(app);
        let _ = window.emit("live:reload", ());
        let _ = window.show();
        let _ = window.set_focus();
        return;
    }
    let side = left_side(app);
    let mut builder =
        WebviewWindowBuilder::new(app, LIVE, WebviewUrl::App("src/live/index.html".into()))
            .title(
                current(app)
                    .0
                    .as_deref()
                    .map(meeting::name::label)
                    .unwrap_or_else(|| "Meeting".into()),
            )
            .inner_size(
                if app.state::<AppState>().settings().meeting_translate {
                    WIDE
                } else {
                    min_width(app)
                },
                side.map_or(520.0, |(_, _, height)| height - TITLE_BAR),
            )
            .min_inner_size(min_width(app), 240.0)
            .accept_first_mouse(true);
    if let Some((x, y, _)) = side {
        builder = builder.position(x, y);
    }
    let built = builder.build();
    match built {
        Ok(window) => {
            if let Some((_, _, work)) = side {
                fill_height(&window, work);
            }
            let _ = window.set_focus();
        }
        Err(e) => log::error!("cannot open the Live window: {e}"),
    }
}

/// The lines as text to paste: `[1:05] Them: text` per line.
fn copy_text(lines: &[Line]) -> String {
    journal::shown(lines)
        .iter()
        .map(|l| format!("[{}] {}: {}", elapsed_label(l.start_ms), l.speaker, l.text))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The colored circle that marks a speaker in the Markdown export, as the
/// window colors them: Me blue, Voice 1 orange, 2 green, 3 yellow, 4 purple;
/// Them, before voices are found, white. A named voice keeps its number's
/// color. (A smaller dot would need inline HTML, which not every viewer
/// draws.)
fn dot(line: &Line) -> &'static str {
    match (line.track, line.voice) {
        (Track::Me, _) => "\u{1F535}",
        (_, Some(1)) => "\u{1F7E0}",
        (_, Some(2)) => "\u{1F7E2}",
        (_, Some(3)) => "\u{1F7E1}",
        (_, Some(4)) => "\u{1F7E3}",
        _ => "\u{26AA}",
    }
}

/// Whether `rest` (what follows an `&`) is the rest of an HTML entity:
/// `copy;`, `#65;` or `#x41;`. Markdown shows the character for those.
fn entity(rest: &str) -> bool {
    let (body, valid): (&str, fn(char) -> bool) = match rest.strip_prefix('#') {
        Some(num) => match num.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, |c| c.is_ascii_hexdigit()),
            None => (num, |c| c.is_ascii_digit()),
        },
        None => (rest, |c| c.is_ascii_alphanumeric()),
    };
    // The longest HTML entity name is 31 characters.
    let len = body.chars().take(32).take_while(|&c| valid(c)).count();
    len > 0 && body[len..].starts_with(';')
}

/// `text` as plain text in Markdown: on one line, with what Markdown reads
/// as markup (`*`, `_` outside a word, backticks, brackets, `<`, `>`, `~`,
/// `|`, `\`, and an `&` that opens an HTML entity) escaped, and a line that
/// would open a heading, quote or list (`#`, `-`, `+`, `=`, `1.` or `1)`
/// and a space) kept from doing it.
fn plain(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let chars: Vec<char> = flat.chars().collect();
    let mut out = String::with_capacity(flat.len());
    for (i, (at, c)) in flat.char_indices().enumerate() {
        let word = |at: Option<&char>| at.is_some_and(|c| c.is_alphanumeric());
        let escape = match c {
            '_' => !(i > 0 && word(chars.get(i - 1)) && word(chars.get(i + 1))),
            // `&` is one byte long: the entity would start right after it.
            '&' => entity(&flat[at + 1..]),
            _ => "\\`*[]<>~|".contains(c),
        };
        if escape {
            out.push('\\');
        }
        out.push(c);
    }
    let digits = out.chars().take_while(char::is_ascii_digit).count();
    let mut after = out[digits..].chars();
    let list_number = (1..=9).contains(&digits)
        && matches!(after.next(), Some('.' | ')'))
        && matches!(after.next(), None | Some(' '));
    if list_number {
        out.insert(digits, '\\');
    } else if out.starts_with(['#', '-', '+', '=']) {
        out.insert(0, '\\');
    }
    out
}

/// `text` as the text of a `#` heading: plain, and with trailing `#`s, which
/// Markdown takes for the heading's closing marker, kept as text.
fn heading(text: &str) -> String {
    let mut out = plain(text);
    let hashes = out.chars().rev().take_while(|&c| c == '#').count();
    let start = out.len() - hashes;
    if hashes > 0 && out[..start].ends_with(' ') {
        out.insert(start, '\\');
    }
    out
}

/// The transcript as a Markdown file: the folder name as the title, then a
/// turn per stretch of one speaker's lines, headed by their circle, their
/// name in bold and the time the turn starts (`🟠 **Voice 1** · 1:05`),
/// with the lines run together under it. A speaker is a track and a name:
/// two voices given one name are one speaker (the first one's circle), a
/// voice named `Me` is not the microphone.
fn export_text(folder: &str, lines: &[Line]) -> String {
    let mut out = format!("# {}\n", heading(folder));
    let mut turn: Option<(Track, &str)> = None;
    for l in journal::shown(lines) {
        let who = (l.track, l.speaker.as_str());
        if turn == Some(who) {
            out.push(' ');
        } else {
            // A blank line between turns; two spaces end the header's line
            // without starting a paragraph.
            out.push_str(if turn.is_some() { "\n\n" } else { "\n" });
            out.push_str(&format!(
                "{} **{}** \u{B7} {}  \n",
                dot(l),
                plain(&l.speaker),
                elapsed_label(l.start_ms)
            ));
            turn = Some(who);
        }
        out.push_str(&plain(&l.text));
    }
    if turn.is_some() {
        out.push('\n');
    }
    out
}

/// What the window shows of one transcript, from one read of its file.
struct View {
    /// The lines with their voice labels.
    lines: Vec<Line>,
    /// The journal's own lines: translations and corrections are bound to
    /// these, not to the labels.
    raw: Vec<Line>,
    /// The saved translations, by line number.
    translations: BTreeMap<u64, String>,
}

fn read_view(dir: &Path, file: &str, to: Lang) -> std::io::Result<View> {
    let raw = journal::read_file(dir, file)?;
    let translations = translation::read(dir, file, to, &raw)?;
    Ok(View {
        lines: voices::labeled(dir, raw.clone()),
        raw,
        translations,
    })
}

// Off the main thread: it reads whole journals.
#[tauri::command(async)]
pub fn live_snapshot(app: AppHandle, source: Option<String>) -> Result<LiveSnapshot, String> {
    let (dir, status) = current(&app);
    let (source, lines, translations, translating, corrections, correcting) = match dir {
        Some(dir) => {
            let (source, file) = source_file(&dir, source.as_deref())?;
            let to = app.state::<AppState>().settings().meeting_translate_to;
            let View {
                lines,
                raw,
                translations: shown,
            } = read_view(&dir, file, to).map_err(|e| e.to_string())?;
            let fixes = correction::read(&dir, file, &raw).map_err(|e| e.to_string())?;
            (
                source,
                lines,
                shown,
                app.state::<Translations>().pending(&dir, file, to),
                fixes,
                app.state::<Corrections>().status(&dir),
            )
        }
        None => (
            "live",
            Vec::new(),
            BTreeMap::new(),
            Vec::new(),
            BTreeMap::new(),
            None,
        ),
    };
    Ok(LiveSnapshot {
        lines,
        status,
        source: source.into(),
        translations,
        translating,
        corrections,
        correcting,
    })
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
}

/// Mute or unmute the microphone from the window, as in the menu.
#[tauri::command]
pub fn live_set_muted(app: AppHandle, muted: bool) {
    app.state::<Meetings>().set_muted(muted);
}

/// The window's Auto-stop checkbox: this meeting's own choice, over
/// Settings.
#[tauri::command]
pub fn live_set_autostop(app: AppHandle, on: bool) {
    app.state::<Meetings>().set_autostop(on);
}

/// Stop from the window: the files are finished in the background, and the
/// window hears `ended` when they are.
#[tauri::command]
pub fn live_stop(app: AppHandle) {
    std::thread::spawn(move || app.state::<Meetings>().stop());
}

/// The meeting folder the window's lines come from: the window names it,
/// so a command never acts on a meeting the window has not shown yet.
/// Empty: no meeting.
fn shown_dir(root: &Path, folder: &str) -> Result<Option<PathBuf>, String> {
    if folder.is_empty() {
        return Ok(None);
    }
    crate::meeting_history::folder_in(root, folder).map(Some)
}

#[tauri::command]
pub fn live_copy_all(
    app: AppHandle,
    folder: String,
    source: Option<String>,
    corrected: Option<bool>,
) -> Result<(), String> {
    match shown_dir(app.state::<Meetings>().root(), &folder)? {
        Some(dir) => copy_source(&app, &dir, source.as_deref(), corrected.unwrap_or(false)),
        None => copy_meeting_lines(&app, &[]),
    }
}

/// Copies `dir`'s transcript as `[1:05] Them: text` lines.
pub fn copy_meeting(app: &AppHandle, dir: &Path) -> Result<(), String> {
    copy_source(app, dir, None, false)
}

/// The lines of a transcript file as the window shows them: voice labels
/// and, when `corrected`, the corrected text where there is one.
fn read_shown(dir: &Path, file: &str, corrected: bool) -> Result<Vec<Line>, String> {
    let mut lines = voices::read_lines(dir, file).map_err(|e| e.to_string())?;
    if corrected {
        let raw = journal::read_file(dir, file).map_err(|e| e.to_string())?;
        let fixes = correction::read(dir, file, &raw).map_err(|e| e.to_string())?;
        for line in &mut lines {
            if let Some(text) = fixes.get(&line.n) {
                line.text.clone_from(text);
            }
        }
    }
    Ok(lines)
}

fn copy_source(
    app: &AppHandle,
    dir: &Path,
    source: Option<&str>,
    corrected: bool,
) -> Result<(), String> {
    let lines = read_shown(dir, source_file(dir, source)?.1, corrected)?;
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
pub async fn live_export(
    app: AppHandle,
    folder: String,
    source: Option<String>,
    corrected: Option<bool>,
) -> Result<bool, String> {
    let Some(dir) = shown_dir(app.state::<Meetings>().root(), &folder)? else {
        return Err("no live transcript to export".into());
    };
    export_source(
        &app,
        &dir,
        LIVE,
        source.as_deref(),
        corrected.unwrap_or(false),
    )
}

/// Save panel over the window `parent`, then `dir`'s transcript as
/// Markdown; `false` when cancelled. Blocks: call it off the main thread.
pub fn export_meeting(app: &AppHandle, dir: &Path, parent: &str) -> Result<bool, String> {
    export_source(app, dir, parent, None, false)
}
fn export_source(
    app: &AppHandle,
    dir: &Path,
    parent: &str,
    source: Option<&str>,
    corrected: bool,
) -> Result<bool, String> {
    use tauri_plugin_dialog::DialogExt;
    let folder = folder_name(dir);
    let lines = read_shown(dir, source_file(dir, source)?.1, corrected)?;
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
    std::fs::write(
        &path,
        export_text(&meeting::name::read(dir).unwrap_or(folder), &lines),
    )
    .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    Ok(true)
}

#[tauri::command]
pub fn live_set_name(app: AppHandle, folder: String, name: String) -> Result<(), String> {
    let meetings = app.state::<Meetings>();
    let dir = crate::meeting_history::folder_in(meetings.root(), &folder)?;
    let jobs = app.state::<crate::transcriptions::Transcriptions>();
    // The name is saved at once. The folder moves only when nothing reads or
    // writes it: a running job would lose its files.
    let correcting = app.state::<Corrections>().status(&dir).is_some();
    let kept = || meetings.set_name_only(&dir, &name).map(|()| dir.clone());
    let moved = jobs
        .if_idle(
            &dir,
            || {
                if correcting {
                    kept()
                } else {
                    meetings.set_name(&dir, &name)
                }
            },
            kept,
        )
        .and_then(|result| result)?;
    moved_to(&app, &dir, moved);
    Ok(())
}

fn moved_to(app: &AppHandle, from: &Path, to: PathBuf) {
    let viewing = app.state::<Viewing>();
    if viewing.get().as_deref() == Some(from) {
        viewing.set(Some(to.clone()));
    }
    // Before the status: the window keeps this meeting as it is (place,
    // text, sound) instead of opening the new folder as another one.
    let name = |p: &Path| {
        p.file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let _ = app.emit_to(LIVE, "live:moved", (name(from), name(&to)));
    emit_status(app);
    let _ = app.emit("meeting:renamed", ());
}

/// A job on the folder ended: when the name was saved meanwhile, the folder
/// moves to match it now, if nothing else works in it.
pub fn settle_folder(app: &AppHandle, dir: &Path) {
    if meeting::name::read(dir).is_none() || app.state::<Corrections>().status(dir).is_some() {
        return;
    }
    let meetings = app.state::<Meetings>();
    let jobs = app.state::<crate::transcriptions::Transcriptions>();
    match jobs
        .if_idle(dir, || meetings.sync_folder(dir), || Ok(dir.to_owned()))
        .and_then(|result| result)
    {
        Ok(moved) if moved != dir => moved_to(app, dir, moved),
        Ok(_) => {}
        Err(e) => log::warn!("meeting folder {}: {e}", dir.display()),
    }
}

#[tauri::command]
pub fn live_set_topic(app: AppHandle, folder: String, topic: String) -> Result<(), String> {
    let meetings = app.state::<Meetings>();
    let dir = crate::meeting_history::folder_in(meetings.root(), &folder)?;
    meetings.set_topic(&dir, &topic)?;
    emit_status(&app);
    Ok(())
}

/// The bookmark follows the playing line; no status is sent for it (the
/// window knows it already, and it is read again only when a meeting opens).
#[tauri::command]
pub fn live_set_bookmark(app: AppHandle, folder: String, ms: u64) -> Result<(), String> {
    let meetings = app.state::<Meetings>();
    let dir = crate::meeting_history::folder_in(meetings.root(), &folder)?;
    meeting::name::set_bookmark(&dir, ms).map_err(|e| e.to_string())
}

/// Auto's lines: eligible, in reading order, not translated or queued yet.
fn auto_lines(
    lines: &[Line],
    selection: Selection,
    done: &BTreeMap<u64, String>,
    pending: &[u64],
) -> Vec<u64> {
    journal::shown(lines)
        .into_iter()
        .filter(|l| {
            translation::eligible(l, selection)
                && !done.contains_key(&l.n)
                && !pending.contains(&l.n)
        })
        .map(|l| l.n)
        .collect()
}

/// The meeting folder and transcript file a window names.
fn translation_target(
    app: &AppHandle,
    folder: &str,
    source: &str,
) -> Result<(PathBuf, &'static str), String> {
    let dir = crate::meeting_history::folder_in(app.state::<Meetings>().root(), folder)?;
    let (_, file) = source_file(&dir, Some(source))?;
    Ok((dir, file))
}

/// Translates one line, before the lines Auto queued.
#[tauri::command]
pub fn meeting_translate(
    app: AppHandle,
    folder: String,
    source: String,
    to: Lang,
    n: u64,
) -> Result<(), String> {
    let (dir, source_file) = translation_target(&app, &folder, &source)?;
    app.state::<Translations>().ask(
        Job {
            dir,
            source_file,
            to,
            n,
        },
        true,
    );
    Ok(())
}

/// Queues every line Auto translates that has no translation yet.
#[tauri::command]
pub fn meeting_translate_auto(
    app: AppHandle,
    folder: String,
    source: String,
    to: Lang,
    selection: Selection,
) -> Result<(), String> {
    let (dir, source_file) = translation_target(&app, &folder, &source)?;
    let lines = journal::read_file(&dir, source_file).map_err(|e| e.to_string())?;
    let done = translation::read(&dir, source_file, to, &lines).map_err(|e| e.to_string())?;
    let jobs = app.state::<Translations>();
    jobs.keep_auto(&dir, source_file);
    if jobs.auto_paused(app.state::<AppState>().settings().api_key.trim()) {
        return Ok(());
    }
    let mut pending = jobs.pending(&dir, source_file, to);
    pending.extend(jobs.failed_lines(&dir, source_file, to));
    for n in auto_lines(&lines, selection, &done, &pending) {
        jobs.ask(
            Job {
                dir: dir.clone(),
                source_file,
                to,
                n,
            },
            false,
        );
    }
    Ok(())
}

/// Starts the LLM correction of the shown text of a finished meeting.
#[tauri::command]
pub fn meeting_correct(app: AppHandle, folder: String, source: String) -> Result<(), String> {
    let (dir, source_file) = translation_target(&app, &folder, &source)?;
    if app.state::<Meetings>().status().dir.as_deref() == Some(dir.as_path()) {
        return Err("Stop the recording first".into());
    }
    if app.state::<AppState>().settings().api_key.trim().is_empty() {
        return Err(crate::llm_text::NO_KEY.into());
    }
    if app.state::<Transcriptions>().is_transcribing(&dir) {
        return Err("Wait for Transcribe to finish: it replaces the text".into());
    }
    app.state::<Corrections>().start(dir, source_file)
}

/// Stops the meeting's correction; what was corrected stays.
#[tauri::command]
pub fn meeting_correct_cancel(app: AppHandle, folder: String) -> Result<(), String> {
    let dir = crate::meeting_history::folder_in(app.state::<Meetings>().root(), &folder)?;
    app.state::<Corrections>().cancel(&dir);
    Ok(())
}

/// Saves Translate, Auto, the language and Auto's selection; turning
/// Translate on makes the window twice as wide, off half as wide.
#[tauri::command]
pub fn live_set_translate(
    app: AppHandle,
    on: bool,
    auto: bool,
    to: Lang,
    selection: Selection,
) -> Result<(), String> {
    let before = app.state::<AppState>().settings();
    let auto_stays = on
        && auto
        && before.meeting_translate
        && before.meeting_translate_auto
        && before.meeting_translate_to == to
        && before.meeting_translate_selection == selection;
    if !auto_stays {
        app.state::<Translations>().drop_auto();
    }
    crate::lookup::save_settings(&app, |s| {
        s.meeting_translate = on;
        s.meeting_translate_auto = auto;
        s.meeting_translate_to = to;
        s.meeting_translate_selection = selection;
        Ok(())
    })?;
    // Only Translate changes the width; Auto and the choices do not.
    if on != before.meeting_translate
        && let Some(window) = app.get_webview_window(LIVE)
    {
        resize_for_translate(&app, &window, on)?;
    }
    Ok(())
}

/// Translate on: twice the window's width; off: half of it, never below
/// `min_width`. The window stays on its screen: it moves left when the
/// wider one would not fit, and is never wider than the usable area.
fn resize_for_translate(
    app: &AppHandle,
    window: &tauri::WebviewWindow,
    on: bool,
) -> Result<(), String> {
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let size = window
        .inner_size()
        .map_err(|e| e.to_string())?
        .to_logical::<f64>(scale);
    let wanted = if on {
        size.width * 2.0
    } else {
        size.width / 2.0
    };
    let mut width = wanted.max(min_width(app));
    let mut x = None;
    if let Ok(Some(monitor)) = window.current_monitor() {
        let work = monitor.work_area();
        let left = work.position.x as f64 / scale;
        let right = left + work.size.width as f64 / scale;
        width = width.min(right - left);
        if let Ok(pos) = window.outer_position() {
            let at = pos.x as f64 / scale;
            if at + width > right {
                x = Some((right - width).max(left));
            }
        }
    }
    window
        .set_size(tauri::LogicalSize::new(width, size.height))
        .map_err(|e| e.to_string())?;
    if let (Some(x), Ok(pos)) = (x, window.outer_position()) {
        window
            .set_position(tauri::LogicalPosition::new(x, pos.y as f64 / scale))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Asks, then moves a finished meeting's folder to the Trash: its audio,
/// transcripts, translations and voices. The meeting window closes if it
/// showed it.
#[tauri::command]
pub async fn meeting_delete(app: AppHandle, folder: String) -> Result<(), String> {
    use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
    let meetings = app.state::<Meetings>();
    let dir = crate::meeting_history::folder_in(meetings.root(), &folder)?;
    let label = meeting::name::read(&dir).unwrap_or_else(|| folder.clone());
    let mut ask = app
        .dialog()
        .message("Its audio, transcripts and translations go to the Trash.")
        .title(format!("Delete “{label}”?"))
        .kind(MessageDialogKind::Warning)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Move to Trash".into(),
            "Cancel".into(),
        ));
    // Over the window Delete was clicked in: History or the meeting window.
    let parent = [crate::windows::HISTORY, LIVE]
        .into_iter()
        .filter_map(|label| app.get_webview_window(label))
        .find(|w| w.is_focused().unwrap_or(false));
    if let Some(window) = parent {
        ask = ask.parent(&window);
    }
    if !ask.blocking_show() {
        return Ok(());
    }
    let shown = current(&app).0.as_deref() == Some(dir.as_path());
    app.state::<Corrections>().cancel(&dir);
    let jobs = app.state::<Transcriptions>();
    jobs.while_idle(&dir, || meetings.delete(&dir, move_to_trash))?;
    let translations = app.state::<Translations>();
    translations.forget(&dir, journal::FILE);
    translations.forget(&dir, meeting::transcribe::FILE);
    let viewing = app.state::<Viewing>();
    if viewing.get().as_deref() == Some(&dir) {
        viewing.set(None);
    }
    if shown && let Some(window) = app.get_webview_window(LIVE) {
        let _ = window.close();
    }
    let _ = app.emit("meeting:renamed", ());
    Ok(())
}

/// Moves `dir` to the Trash, where Finder can put it back.
fn move_to_trash(dir: &Path) -> Result<(), String> {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let url = NSURL::fileURLWithPath(&NSString::from_str(&dir.to_string_lossy()));
    NSFileManager::defaultManager()
        .trashItemAtURL_resultingItemURL_error(&url, None)
        .map_err(|e| {
            format!(
                "Cannot move {} to the Trash: {}",
                dir.display(),
                e.localizedDescription()
            )
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_translations_show_against_the_journals_lines_whatever_the_labels() {
        let d = tempfile::tempdir().expect("dir");
        let lines: Vec<Line> = [
            (1, Track::Them, "hello"),
            (2, Track::Me, "hi"),
            (3, Track::Them, "we ship"),
        ]
        .into_iter()
        .map(|(n, track, text)| journal::line(n, track, n * 1000, n * 1000 + 900, text))
        .collect();
        let mut f = std::fs::File::create(d.path().join("live.jsonl")).expect("file");
        for l in &lines {
            use std::io::Write;
            writeln!(f, "{}", serde_json::to_string(l).expect("json")).expect("write");
        }
        let span = |start_ms, end_ms, voice| hutarka_speech::VoiceSpan {
            start_ms,
            end_ms,
            voice,
        };
        voices::write(
            d.path(),
            &[
                span(0, 2000, 1),
                span(2000, 70_000, 2),
                span(70_000, 140_000, 1),
            ],
        )
        .expect("voices");
        // The translation row is saved against the journal's own line.
        translation::append(d.path(), "live.jsonl", Lang::Ru, &lines[2], "мы выпускаем")
            .expect("append");
        let view = read_view(d.path(), "live.jsonl", Lang::Ru).expect("view");
        assert_ne!(
            view.lines[2].speaker, view.raw[2].speaker,
            "the test needs a label"
        );
        assert_eq!(
            view.translations.get(&3).map(String::as_str),
            Some("мы выпускаем")
        );
        assert_eq!(view.lines.len(), view.raw.len());
    }

    fn line(n: u64, start_ms: u64, track: Track, text: &str, echo: bool) -> Line {
        Line {
            n,
            start_ms,
            end_ms: start_ms + 1000,
            track,
            speaker: journal::speaker(track).into(),
            voice: None,
            kind: "speech".into(),
            text: text.into(),
            echo,
        }
    }

    #[test]
    fn copy_and_export_act_on_the_folder_the_window_shows() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("2026-11-30_1007_A")).unwrap();
        assert_eq!(shown_dir(root.path(), ""), Ok(None));
        assert_eq!(
            shown_dir(root.path(), "2026-11-30_1007_A"),
            Ok(Some(root.path().join("2026-11-30_1007_A")))
        );
        assert!(shown_dir(root.path(), "2026-11-30_1008_B").is_err());
    }

    #[test]
    fn a_track_that_stops_saving_shows_before_live_problems() {
        use crate::meeting::live::LiveWarning::FallingBehind;
        let behind = Some(FallingBehind);
        assert_eq!(
            window_error(true, None, None, behind).as_deref(),
            Some(FallingBehind.label())
        );
        let stopped = Some("Live transcript stopped".to_string());
        assert_eq!(
            window_error(true, None, stopped.clone(), behind).as_deref(),
            Some("Live transcript stopped")
        );
        let disk = Some("them.m4a: disk full".to_string());
        assert_eq!(
            window_error(true, disk.clone(), stopped.clone(), behind).as_deref(),
            Some("them.m4a: disk full\nLive transcript stopped")
        );
        assert_eq!(window_error(false, disk, stopped, behind), None);
    }

    #[test]
    fn speaker_names_appear_in_copy_export_and_translation_context() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let mut journal = journal::Journal::open(dir).unwrap();
        journal
            .append(Track::Them, 0, 1000, "Hello", false)
            .unwrap();
        journal.append(Track::Me, 1100, 2000, "Hi", false).unwrap();
        let original = std::fs::read(dir.join(journal::FILE)).unwrap();
        voices::write(
            dir,
            &[hutarka_speech::VoiceSpan {
                start_ms: 0,
                end_ms: 1000,
                voice: 3,
            }],
        )
        .unwrap();
        meeting::name::set_voice_name(dir, 1, "Аня").unwrap();

        // Saved and live transcripts use the same spans and leave the journals intact.
        std::fs::write(dir.join(meeting::transcribe::FILE), &original).unwrap();
        for file in [journal::FILE, meeting::transcribe::FILE] {
            let rows = voices::read_lines(dir, file).unwrap();
            assert_eq!(copy_text(&rows), "[0:00] Аня: Hello\n[0:01] Me: Hi");
            assert!(export_text("Sync", &rows).contains("**Аня** · 0:00  \nHello"));
            assert!(
                translation::user_text(&rows, 2, None)
                    .unwrap()
                    .contains("Аня: Hello")
            );
            assert_eq!(std::fs::read(dir.join(file)).unwrap(), original);
        }
    }

    #[test]
    fn saved_transcript_is_preferred_and_live_remains_selectable() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        std::fs::write(dir.join(journal::FILE), "").unwrap();
        assert_eq!(source_file(dir, None).unwrap().0, "live");
        std::fs::write(dir.join(meeting::transcribe::FILE), "").unwrap();
        assert_eq!(available_sources(dir), ["transcript", "live"]);
        assert_eq!(source_file(dir, None).unwrap().0, "transcript");
        assert_eq!(source_file(dir, Some("live")).unwrap().1, journal::FILE);
        assert!(source_file(dir, Some("../other")).is_err());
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
    fn untranslated_eligible_lines() {
        let lines = [
            line(1, 5_000, Track::Them, "one two three four", false),
            line(2, 1_000, Track::Them, "we will ship it today", false),
            line(3, 2_000, Track::Me, "my own long line here", false),
            line(4, 3_000, Track::Them, "short one", false),
            line(5, 4_000, Track::Them, "an echo of four words", true),
            line(6, 6_000, Track::Them, "already done four words", false),
            line(7, 7_000, Track::Them, "queued already four words", false),
        ];
        let done = std::collections::BTreeMap::from([(6, "x".to_string())]);
        assert_eq!(
            auto_lines(&lines, Selection::Essential, &done, &[7]),
            vec![2, 1]
        );
        assert_eq!(
            auto_lines(&lines, Selection::Full, &done, &[7]),
            vec![2, 4, 1]
        );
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
            format!(
                "# 2026-11-29_1907_2\n\n{} **Me** \u{B7} 1:01  \nДа, но миграцию раньше\n\n{} **Them** \u{B7} 1:05  \nCan you share the plan?\n",
                "\u{1F535}", "\u{26AA}"
            )
        );
    }

    #[test]
    fn export_runs_a_speakers_lines_into_one_turn_with_their_circle() {
        let mut lines = [
            line(1, 1_000, Track::Them, "Hello.", false),
            line(2, 3_000, Track::Them, "How are you?", false),
            line(3, 5_000, Track::Me, "Fine.", false),
            line(4, 7_000, Track::Them, "Good.", false),
            line(5, 9_000, Track::Them, "Bye.", false),
        ];
        lines[0].voice = Some(1);
        lines[0].speaker = "Voice 1".into();
        lines[1].voice = Some(1);
        lines[1].speaker = "Voice 1".into();
        lines[3].voice = Some(2);
        lines[3].speaker = "Аня".into();
        lines[4].voice = Some(2);
        lines[4].speaker = "Аня".into();
        assert_eq!(
            export_text("M", &lines),
            format!(
                "# M\n\n{} **Voice 1** \u{B7} 0:01  \nHello. How are you?\n\n{} **Me** \u{B7} 0:05  \nFine.\n\n{} **Аня** \u{B7} 0:07  \nGood. Bye.\n",
                "\u{1F7E0}", "\u{1F535}", "\u{1F7E2}"
            )
        );
        // Voices 3 and 4.
        assert_eq!(
            [3, 4].map(|v| dot(&Line {
                voice: Some(v),
                ..line(1, 0, Track::Them, "x", false)
            })),
            ["\u{1F7E1}", "\u{1F7E3}"]
        );
    }

    #[test]
    fn export_gives_two_voices_with_one_name_one_turn() {
        let mut lines = [
            line(1, 1_000, Track::Them, "One.", false),
            line(2, 3_000, Track::Them, "Two.", false),
            line(3, 5_000, Track::Me, "Three.", false),
        ];
        for (i, voice) in [(0, 1), (1, 2)] {
            lines[i].voice = Some(voice);
            lines[i].speaker = "Анна".into();
        }
        // A person named like the microphone is still another speaker.
        lines[2].speaker = "Анна".into();
        assert_eq!(
            export_text("M", &lines),
            format!(
                "# M\n\n{} **Анна** \u{B7} 0:01  \nOne. Two.\n\n{} **Анна** \u{B7} 0:05  \nThree.\n",
                "\u{1F7E0}", "\u{1F535}"
            )
        );
    }

    #[test]
    fn export_keeps_spoken_text_from_turning_into_markup() {
        let mut lines = [
            line(1, 1_000, Track::Them, "# Plan\n\n> quote", false),
            line(2, 3_000, Track::Me, "1. one", false),
            line(
                3,
                5_000,
                Track::Them,
                "- dash and *star* and _under_ [link](x)",
                false,
            ),
            line(4, 7_000, Track::Me, "```code```", false),
        ];
        lines[0].speaker = "A**B".into();
        let md = export_text("M", &lines);
        assert!(
            md.contains("**A\\*\\*B** \u{B7} 0:01  \n\\# Plan \\> quote\n"),
            "{md}"
        );
        assert!(md.contains("  \n1\\. one\n"), "{md}");
        assert!(
            md.contains("  \n\\- dash and \\*star\\* and \\_under\\_ \\[link\\](x)\n"),
            "{md}"
        );
        assert!(md.contains("  \n\\`\\`\\`code\\`\\`\\`\n"), "{md}");
        assert_eq!(plain("2) b"), "2\\) b");
        assert_eq!(plain("3 apples. ok"), "3 apples. ok");
        assert_eq!(plain("  a \t b\n c "), "a b c");
    }

    #[test]
    fn export_keeps_numbers_words_and_ampersands_as_they_were_said() {
        // Only a real list marker (digits, a dot or bracket, a space or the
        // end) is escaped.
        assert_eq!(plain("1.5 million"), "1.5 million");
        assert_eq!(plain("2)вариант"), "2)вариант");
        assert_eq!(plain("1234567890. x"), "1234567890. x");
        assert_eq!(plain("12."), "12\\.");
        assert_eq!(plain("3) b"), "3\\) b");
        // An underscore inside a word is not emphasis.
        assert_eq!(plain("snake_case _on_ a_"), "snake_case \\_on\\_ a\\_");
        // An entity would show its character; other ampersands are plain.
        assert_eq!(plain("&copy; &#65; &#x41;"), "\\&copy; \\&#65; \\&#x41;");
        assert_eq!(plain("R&D &amp &; &# &x;"), "R&D &amp &; &# \\&x;");
    }

    #[test]
    fn export_title_keeps_its_trailing_hashes() {
        assert_eq!(heading("Review ###"), "Review \\###");
        assert_eq!(heading("C#"), "C#");
        assert_eq!(heading("Issue #12"), "Issue #12");
        assert_eq!(heading("###"), "\\###");
        assert_eq!(export_text("Review ##", &[]), "# Review \\##\n");
    }

    #[test]
    fn a_text_full_of_ampersands_is_escaped_in_linear_time() {
        let text = "&".repeat(200_000) + &"&a".repeat(1000);
        let started = std::time::Instant::now();
        assert_eq!(plain(&text), text);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        assert_eq!(
            plain(&format!("&{};", "a".repeat(40))),
            format!("&{};", "a".repeat(40))
        );
    }

    #[test]
    fn export_title_is_plain_text_too() {
        let md = export_text("Разбор [API](draft.md) &copy;", &[]);
        assert_eq!(md, "# Разбор \\[API\\](draft.md) \\&copy;\n");
        let mut lines = [line(1, 1_000, Track::Them, "&copy; and &#65;", false)];
        lines[0].speaker = "A&amp;B".into();
        let md = export_text("2026-12-08_1100_olivia-1", &lines);
        assert!(md.starts_with("# 2026-12-08_1100_olivia-1\n"), "{md}");
        assert!(md.contains("**A\\&amp;B**"), "{md}");
        assert!(md.contains("\\&copy; and \\&#65;"), "{md}");
    }

    #[test]
    fn export_without_lines_is_only_the_title() {
        assert_eq!(export_text("M", &[]), "# M\n");
    }
}
