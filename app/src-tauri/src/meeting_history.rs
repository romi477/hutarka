//! History › Meetings: every meeting folder with its length and live
//! transcript, and Manage, Copy, Export, Show in Finder and Delete for one.

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::meeting::Meetings;
use crate::meeting::live::journal;

/// One meeting in the list.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MeetingRow {
    /// The folder's name, which is how the window names the meeting.
    pub folder: String,
    pub name: Option<String>,
    pub transcribed: bool,
    pub transcript_lines: usize,
    pub transcribing: bool,
    /// The longer of the two audio files; `None` while recording or when
    /// neither file can be read.
    pub duration_ms: Option<u64>,
    /// It has a live transcript (`live.jsonl`).
    pub live: bool,
    /// Lines a reader sees (echo lines left out).
    pub lines: usize,
    /// It is the meeting recording now.
    pub recording: bool,
}

pub fn duration(dir: &Path) -> Option<u64> {
    ["me.m4a", "them.m4a"]
        .iter()
        .filter_map(|f| hutarka_speech::duration_ms(&dir.join(f)))
        .max()
}

/// `dir`'s row; `now` is the meeting recording now (its files are still
/// growing) and whether it is live: its `live.jsonl` only comes with the
/// first line.
pub fn row(dir: &Path, now: Option<(&Path, bool)>) -> MeetingRow {
    let recording = now.is_some_and(|(d, _)| d == dir);
    let live_now = recording && now.is_some_and(|(_, live)| live);
    let duration_ms = if recording { None } else { duration(dir) };
    let lines = journal::read_lines(dir)
        .map(|l| l.iter().filter(|l| !l.echo).count())
        .unwrap_or(0);
    MeetingRow {
        name: crate::meeting::name::read(dir),
        transcribed: dir.join(crate::meeting::transcribe::FILE).is_file(),
        transcript_lines: journal::read_file(dir, crate::meeting::transcribe::FILE)
            .map(|lines| lines.len())
            .unwrap_or(0),
        transcribing: false,
        folder: dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default(),
        duration_ms,
        live: live_now || dir.join(journal::FILE).is_file(),
        lines,
        recording,
    }
}

/// The meeting folder named `folder` under `root`. The name comes from the
/// window, so it must be a single existing folder name, never a path.
pub fn folder_in(root: &Path, folder: &str) -> Result<PathBuf, String> {
    let plain = !folder.is_empty()
        && folder != "."
        && folder != ".."
        && !folder.contains('/')
        && !folder.contains('\0');
    let dir = root.join(folder);
    if plain && dir.is_dir() {
        Ok(dir)
    } else {
        Err(format!("no meeting folder {folder}"))
    }
}

fn dir_of(app: &AppHandle, folder: &str) -> Result<PathBuf, String> {
    folder_in(app.state::<Meetings>().root(), folder)
}

/// Every meeting, newest first.
// Off the main thread: it reads whole journals.
#[tauri::command(async)]
pub fn meeting_list(app: AppHandle) -> Vec<MeetingRow> {
    let meetings = app.state::<Meetings>();
    let status = meetings.status();
    let now = status.dir.as_deref().map(|d| (d, status.live));
    crate::meeting::folders::recent(meetings.root(), usize::MAX)
        .iter()
        .map(|dir| {
            let mut item = row(dir, now);
            item.transcribing = app
                .state::<crate::transcriptions::Transcriptions>()
                .is_transcribing(dir);
            item
        })
        .collect()
}

#[tauri::command]
pub fn meeting_copy(app: AppHandle, folder: String) -> Result<(), String> {
    crate::live_window::copy_meeting(&app, &dir_of(&app, &folder)?)
}

/// Save panel, then a Markdown file; `false` when cancelled.
#[tauri::command]
pub async fn meeting_export(app: AppHandle, folder: String) -> Result<bool, String> {
    let dir = dir_of(&app, &folder)?;
    crate::live_window::export_meeting(&app, &dir, crate::windows::HISTORY)
}

/// Shows the meeting in the Live window.
#[tauri::command]
pub fn meeting_open(app: AppHandle, folder: String) -> Result<(), String> {
    let dir = dir_of(&app, &folder)?;
    let handle = app.clone();
    app.run_on_main_thread(move || crate::live_window::open_folder(&handle, dir))
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn meeting_reveal(app: AppHandle, folder: String) -> Result<(), String> {
    let dir = dir_of(&app, &folder)?;
    std::process::Command::new("open")
        .arg(&dir)
        .status()
        .map_err(|e| format!("cannot open {}: {e}", dir.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live_line(n: u64, echo: bool) -> String {
        let echo = if echo { r#","echo":true"# } else { "" };
        format!(
            r#"{{"n":{n},"start_ms":0,"end_ms":1,"track":"me","speaker":"Me","kind":"speech","text":"x"{echo}}}"#
        )
    }

    #[test]
    fn live_meeting_counts_shown_lines() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("2026-11-29_1907");
        std::fs::create_dir(&dir).unwrap();
        let rows = [live_line(1, false), live_line(2, true), live_line(3, false)].join("\n");
        std::fs::write(dir.join("live.jsonl"), rows + "\n").unwrap();
        let r = row(&dir, None);
        assert_eq!(r.folder, "2026-11-29_1907");
        assert!(r.live);
        assert_eq!(r.lines, 2);
        assert!(!r.recording);
        assert_eq!(r.duration_ms, None);
    }

    #[test]
    fn live_meeting_before_its_first_line_is_live() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("2026-11-29_1600");
        std::fs::create_dir(&dir).unwrap();
        assert!(row(&dir, Some((&dir, true))).live);
        assert!(!row(&dir, Some((&dir, false))).live);
    }

    #[test]
    fn saved_name_and_whole_audio_transcript_are_listed() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        crate::meeting::name::write(dir, "План").unwrap();
        std::fs::write(
            dir.join(crate::meeting::transcribe::FILE),
            format!("{}\n{}\n", live_line(1, false), live_line(2, false)),
        )
        .unwrap();
        let r = row(dir, None);
        assert_eq!(r.name.as_deref(), Some("План"));
        assert!(r.transcribed);
        assert_eq!(r.transcript_lines, 2);
    }

    #[test]
    fn audio_only_meeting_has_no_lines() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("2026-11-29_1600");
        std::fs::create_dir(&dir).unwrap();
        let r = row(&dir, None);
        assert!(!r.live);
        assert_eq!(r.lines, 0);
    }

    #[test]
    fn duration_is_the_longer_audio_file() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("2026-11-29_1600");
        std::fs::create_dir(&dir).unwrap();
        for (name, secs) in [("me", "2"), ("them", "3")] {
            let status = std::process::Command::new("/usr/bin/afconvert")
                .args(["-f", "m4af", "-d", "aac"])
                .arg(silence_wav(&dir, name, secs))
                .arg(dir.join(format!("{name}.m4a")))
                .status()
                .unwrap();
            assert!(status.success());
        }
        let ms = row(&dir, None).duration_ms.unwrap();
        // AAC adds priming and padding, more at 16 kHz.
        assert!((2900..=3200).contains(&ms), "{ms}");
        // Recording now: the files are still growing.
        let r = row(&dir, Some((&dir, false)));
        assert!(r.recording);
        assert_eq!(r.duration_ms, None);
    }

    /// A 16 kHz mono WAV of `secs` seconds of silence.
    fn silence_wav(dir: &Path, name: &str, secs: &str) -> PathBuf {
        let n: u32 = secs.parse::<u32>().unwrap() * 16_000;
        let mut wav = Vec::new();
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + n * 2).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt ");
        wav.extend_from_slice(&16u32.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&1u16.to_le_bytes());
        wav.extend_from_slice(&16_000u32.to_le_bytes());
        wav.extend_from_slice(&32_000u32.to_le_bytes());
        wav.extend_from_slice(&2u16.to_le_bytes());
        wav.extend_from_slice(&16u16.to_le_bytes());
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(n * 2).to_le_bytes());
        wav.resize(wav.len() + (n * 2) as usize, 0);
        let path = dir.join(format!("{name}.wav"));
        std::fs::write(&path, wav).unwrap();
        path
    }

    #[test]
    fn folder_must_be_a_plain_existing_name() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("2026-11-29_1907 standup")).unwrap();
        assert!(folder_in(root.path(), "2026-11-29_1907 standup").is_ok());
        assert!(folder_in(root.path(), "2026-11-29_1600").is_err());
        assert!(folder_in(root.path(), "..").is_err());
        assert!(folder_in(root.path(), "../meetings").is_err());
        assert!(folder_in(root.path(), "/etc").is_err());
        assert!(folder_in(root.path(), "").is_err());
    }
}
