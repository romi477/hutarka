//! From YouTube link…: a video's audio, downloaded with `yt-dlp`, becomes
//! a meeting folder holding only `them.m4a`.

use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};

use crate::meeting::{Meetings, folders, name};
use crate::settings::MeetingLanguage;
use crate::transcriptions::Transcriptions;
use crate::windows;

/// Downloads run in `<meetings>/.import-<ms>`: the dot keeps a half-done one
/// out of History (only folders starting with a date count).
const TMP_PREFIX: &str = ".import-";

/// The link, trimmed and with a scheme, when it names one YouTube video
/// (`watch?v=`, `youtu.be/`, `shorts/`, `live/`); playlists, channels and
/// other sites give `None`. Extra parameters (`&t=`, `&list=`) stay: yt-dlp
/// is told to take the one video.
pub fn video_url(input: &str) -> Option<String> {
    let link = input.trim();
    let rest = link
        .strip_prefix("https://")
        .or_else(|| link.strip_prefix("http://"))
        .unwrap_or(link);
    let (host, path) = rest.split_once('/')?;
    let (path, query) = path.split_once('?').unwrap_or((path, ""));
    let path = path.split('#').next().unwrap_or_default();
    let host = host.to_ascii_lowercase();
    let host = ["www.", "m.", "music."]
        .iter()
        .find_map(|p| host.strip_prefix(p))
        .unwrap_or(&host);
    let id = |s: &str| !s.is_empty() && !s.contains('/');
    let one_video = match host {
        "youtu.be" => id(path),
        "youtube.com" => {
            if path == "watch" {
                query
                    .split('&')
                    .any(|kv| kv.strip_prefix("v=").is_some_and(|v| !v.is_empty()))
            } else {
                path.strip_prefix("shorts/")
                    .or_else(|| path.strip_prefix("live/"))
                    .is_some_and(id)
            }
        }
        _ => false,
    };
    one_video.then(|| {
        if rest.len() == link.len() {
            format!("https://{link}")
        } else {
            link.to_owned()
        }
    })
}

/// The first of `candidates` that exists.
pub fn find_ytdlp(candidates: &[PathBuf]) -> Option<PathBuf> {
    candidates.iter().find(|p| p.is_file()).cloned()
}

/// Where Homebrew and pip put `yt-dlp`: an app started from Finder has no
/// shell PATH to search.
pub fn default_candidates() -> Vec<PathBuf> {
    let mut list = vec![
        PathBuf::from("/opt/homebrew/bin/yt-dlp"),
        PathBuf::from("/usr/local/bin/yt-dlp"),
    ];
    if let Some(home) = std::env::var_os("HOME") {
        list.push(PathBuf::from(home).join(".local/bin/yt-dlp"));
    }
    list
}

/// The audio of one video as `out_dir/them.m4a`: the m4a audio-only format
/// when there is one (no conversion), else the best audio turned into m4a
/// by ffmpeg. The title comes before the download as `TITLE …`, progress as
/// `PROGRESS 42.5%` lines.
pub fn args(url: &str, out_dir: &Path) -> Vec<String> {
    let out = out_dir.join("them.%(ext)s");
    [
        "--no-playlist",
        "--newline",
        "--no-warnings",
        "-f",
        "ba[ext=m4a]/ba",
        "-x",
        "--audio-format",
        "m4a",
        "-o",
        &out.to_string_lossy(),
        "-O",
        "before_dl:TITLE %(title)s",
        "--progress",
        "--progress-template",
        "download:PROGRESS %(progress._percent_str)s",
        url,
    ]
    .iter()
    .map(|s| (*s).to_owned())
    .collect()
}

/// What a line of yt-dlp's output says.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Title(String),
    Progress(f32),
    Error(String),
}

pub fn parse_line(line: &str) -> Option<Event> {
    let line = line.trim_end();
    if let Some(title) = line.strip_prefix("TITLE ") {
        return Some(Event::Title(title.trim().to_owned()));
    }
    if let Some(p) = line.strip_prefix("PROGRESS") {
        return p
            .trim()
            .trim_end_matches('%')
            .parse()
            .ok()
            .map(Event::Progress);
    }
    line.strip_prefix("ERROR:")
        .map(|e| Event::Error(e.trim().to_owned()))
}

/// Moves the downloaded `tmp/them.m4a` into a new meeting folder for `now`,
/// named after the video, with the language and link in `meeting.json`.
/// Returns the final folder; `tmp` is removed.
pub fn finish(
    tmp: &Path,
    root: &Path,
    now: chrono::NaiveDateTime,
    title: &str,
    url: &str,
    language: MeetingLanguage,
) -> io::Result<PathBuf> {
    let dir = folders::new_folder(root, now)?;
    if let Err(e) = std::fs::rename(tmp.join("them.m4a"), dir.join("them.m4a")) {
        folders::remove_if_empty(&dir);
        return Err(e);
    }
    name::write(&dir, title)?;
    name::set_language(&dir, language)?;
    name::set_source(&dir, url)?;
    let dir = name::rename(&dir)?;
    let _ = std::fs::remove_dir_all(tmp);
    Ok(dir)
}

/// Removes downloads left by a quit or a crash mid-import.
pub fn clean_stale(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        if entry.file_name().to_string_lossy().starts_with(TMP_PREFIX) {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// What the Import window is told.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImportEvent {
    Progress { percent: f32, title: Option<String> },
    Done { folder: PathBuf },
    Failed { error: String },
    Cancelled,
}

/// The import running now, as the Import window shows it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ImportStatus {
    pub url: String,
    pub title: Option<String>,
    pub percent: f32,
}

struct Job {
    status: ImportStatus,
    child: Option<Child>,
    cancelled: bool,
    error: Option<String>,
}

type OnEvent = Arc<dyn Fn(ImportEvent) + Send + Sync>;

/// One import at a time.
#[derive(Default)]
pub struct Imports {
    job: Arc<Mutex<Option<Job>>>,
}

fn lock(job: &Mutex<Option<Job>>) -> MutexGuard<'_, Option<Job>> {
    job.lock().unwrap_or_else(|e| e.into_inner())
}

impl Imports {
    pub fn status(&self) -> Option<ImportStatus> {
        lock(&self.job).as_ref().map(|j| j.status.clone())
    }

    /// Starts downloading `url` with `ytdlp` into a meeting under `root`;
    /// `on` hears progress and the end.
    pub fn start(
        &self,
        ytdlp: PathBuf,
        url: String,
        language: MeetingLanguage,
        root: PathBuf,
        on: OnEvent,
    ) -> Result<(), String> {
        let mut slot = lock(&self.job);
        if slot.is_some() {
            return Err("An import is already running".into());
        }
        let stamp = chrono::Utc::now().timestamp_millis();
        let tmp = root.join(format!("{TMP_PREFIX}{stamp}"));
        std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
        let child = spawn(&ytdlp, &url, &tmp).map_err(|e| {
            let _ = std::fs::remove_dir_all(&tmp);
            format!("Could not start yt-dlp: {e}")
        })?;
        *slot = Some(Job {
            status: ImportStatus {
                url: url.clone(),
                title: None,
                percent: 0.0,
            },
            child: Some(child),
            cancelled: false,
            error: None,
        });
        drop(slot);
        let job = self.job.clone();
        std::thread::spawn(move || run(job, tmp, root, url, language, on));
        Ok(())
    }

    /// On quit: cancels the download and waits up to `wait` for its folder
    /// to be removed (what is left is removed at the next start).
    pub fn stop(&self, wait: Duration) {
        self.cancel();
        let until = std::time::Instant::now() + wait;
        while self.status().is_some() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Stops the download (yt-dlp and the ffmpeg it may run).
    pub fn cancel(&self) {
        if let Some(job) = lock(&self.job).as_mut() {
            job.cancelled = true;
            if let Some(child) = &job.child {
                // Its own process group: the kill reaches ffmpeg too.
                unsafe { libc::killpg(child.id() as libc::pid_t, libc::SIGKILL) };
            }
        }
    }
}

fn spawn(ytdlp: &Path, url: &str, tmp: &Path) -> io::Result<Child> {
    use std::os::unix::process::CommandExt;
    let path = std::env::var("PATH").unwrap_or_default();
    Command::new(ytdlp)
        .args(args(url, tmp))
        .env("PATH", format!("/opt/homebrew/bin:/usr/local/bin:{path}"))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .spawn()
}

/// Reads one of yt-dlp's outputs into the job, telling `on` about progress.
fn read_output(job: &Mutex<Option<Job>>, out: impl Read, on: &OnEvent) {
    for line in BufReader::new(out).lines().map_while(Result::ok) {
        let Some(event) = parse_line(&line) else {
            continue;
        };
        let mut slot = lock(job);
        let Some(j) = slot.as_mut() else {
            return;
        };
        match event {
            Event::Title(t) => j.status.title = Some(t),
            Event::Progress(p) => j.status.percent = p,
            Event::Error(e) => {
                j.error = Some(e);
                continue;
            }
        }
        let progress = ImportEvent::Progress {
            percent: j.status.percent,
            title: j.status.title.clone(),
        };
        drop(slot);
        on(progress);
    }
}

fn run(
    job: Arc<Mutex<Option<Job>>>,
    tmp: PathBuf,
    root: PathBuf,
    url: String,
    language: MeetingLanguage,
    on: OnEvent,
) {
    let (stdout, stderr) = {
        let mut slot = lock(&job);
        let mut child = slot.as_mut().and_then(|j| j.child.as_mut());
        (
            child.as_mut().and_then(|c| c.stdout.take()),
            child.and_then(|c| c.stderr.take()),
        )
    };
    let errors = stderr.map(|err| {
        let (job, on) = (job.clone(), on.clone());
        std::thread::spawn(move || read_output(&job, err, &on))
    });
    if let Some(out) = stdout {
        read_output(&job, out, &on);
    }
    if let Some(errors) = errors {
        let _ = errors.join();
    }
    let exit = loop {
        let mut slot = lock(&job);
        let Some(j) = slot.as_mut() else {
            return;
        };
        let exit = match j.child.as_mut().map(Child::try_wait) {
            Some(Ok(None)) => None,
            Some(Ok(Some(status))) => Some(status.code()),
            _ => Some(None),
        };
        if let Some(exit) = exit {
            // Exited: its process group id is free for another process now.
            j.child = None;
            break exit;
        }
        drop(slot);
        std::thread::sleep(Duration::from_millis(50));
    };
    // The job stays until its folder is cleaned up, so a quit waiting in
    // `stop` sees the end of that too.
    let Some(done) = lock(&job).as_ref().map(|j| Job {
        status: j.status.clone(),
        child: None,
        cancelled: j.cancelled,
        error: j.error.clone(),
    }) else {
        return;
    };
    let event = if done.cancelled {
        ImportEvent::Cancelled
    } else if exit == Some(0) && tmp.join("them.m4a").is_file() {
        let title = done.status.title.unwrap_or_else(|| "YouTube".into());
        let now = chrono::Local::now().naive_local();
        match finish(&tmp, &root, now, &title, &url, language) {
            Ok(folder) => ImportEvent::Done { folder },
            Err(e) => ImportEvent::Failed {
                error: format!("Could not save the audio: {e}"),
            },
        }
    } else {
        ImportEvent::Failed {
            error: done.error.unwrap_or_else(|| match exit {
                Some(code) => format!("yt-dlp failed (exit {code})"),
                None => "yt-dlp stopped".into(),
            }),
        }
    };
    if !matches!(event, ImportEvent::Done { .. }) {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    lock(&job).take();
    on(event);
}

/// The video link and the yt-dlp to fetch it with, or what is wrong.
pub fn check(url: &str, candidates: &[PathBuf]) -> Result<(String, PathBuf), String> {
    let url = video_url(url).ok_or("Not a YouTube video link")?;
    let ytdlp = find_ytdlp(candidates).ok_or("Needs yt-dlp: run brew install yt-dlp")?;
    Ok((url, ytdlp))
}

/// Starts importing `url`; the Import window hears `import:event`. When it
/// is done, Transcribe is queued in `language` (as after Stop) and the
/// meeting window opens on it.
#[tauri::command]
pub fn youtube_import(
    url: String,
    language: MeetingLanguage,
    app: AppHandle,
    imports: State<'_, Imports>,
    meetings: State<'_, Meetings>,
) -> Result<(), String> {
    let (url, ytdlp) = check(&url, &default_candidates())?;
    let handle = app.clone();
    imports.start(
        ytdlp,
        url,
        language,
        meetings.root().to_owned(),
        Arc::new(move |event| imported(&handle, language, event)),
    )
}

fn imported(app: &AppHandle, language: MeetingLanguage, event: ImportEvent) {
    if let ImportEvent::Done { folder } = &event {
        let jobs = app.state::<Transcriptions>();
        if let Err(e) = jobs.transcribe_after_stop(folder.clone(), language) {
            log::info!("imported meeting not transcribed: {e}");
        }
        // Open Meeting lists recent folders only when the menu is rebuilt.
        crate::tray::refresh(app);
        let (handle, dir) = (app.clone(), folder.clone());
        let opened = app.run_on_main_thread(move || {
            crate::live_window::open_folder(&handle, dir);
            if let Some(window) = handle.get_webview_window(windows::IMPORT) {
                let _ = window.close();
            }
        });
        if let Err(e) = opened {
            log::error!("cannot open the imported meeting: {e}");
        }
    }
    let _ = app.emit_to(windows::IMPORT, "import:event", event);
}

#[tauri::command]
pub fn youtube_cancel(imports: State<'_, Imports>) {
    imports.cancel();
}

#[tauri::command]
pub fn youtube_status(imports: State<'_, Imports>) -> Option<ImportStatus> {
    imports.status()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_single_video_links() {
        for link in [
            "https://www.youtube.com/watch?v=abc&t=120s",
            "https://www.youtube.com/watch?v=abc&list=PL1&index=3",
            " https://youtu.be/abc?si=z ",
            "https://youtube.com/shorts/abc",
            "https://www.youtube.com/live/abc?feature=share",
            "https://m.youtube.com/watch?v=abc",
            "https://music.youtube.com/watch?v=abc",
            "youtube.com/watch?v=abc",
        ] {
            assert!(video_url(link).is_some(), "{link}");
        }
        assert_eq!(
            video_url(" https://youtu.be/abc?si=z ").as_deref(),
            Some("https://youtu.be/abc?si=z")
        );
    }

    #[test]
    fn refuses_other_links() {
        for link in [
            "https://www.youtube.com/playlist?list=PL1",
            "https://www.youtube.com/@channel",
            "https://www.youtube.com/watch?list=PL1",
            "https://youtu.be/",
            "https://vimeo.com/1",
            "https://notyoutube.com/watch?v=abc",
            "",
            "hello",
        ] {
            assert_eq!(video_url(link), None, "{link}");
        }
    }

    #[test]
    fn parses_title_progress_error() {
        assert_eq!(
            parse_line("TITLE Lecture: one"),
            Some(Event::Title("Lecture: one".into()))
        );
        assert_eq!(parse_line("PROGRESS  42.5%"), Some(Event::Progress(42.5)));
        assert_eq!(parse_line("PROGRESS N/A"), None);
        assert_eq!(
            parse_line("ERROR: [youtube] abc: Private video"),
            Some(Event::Error("[youtube] abc: Private video".into()))
        );
        assert_eq!(parse_line("[youtube] Extracting URL"), None);
    }

    #[test]
    fn import_refuses_a_playlist_link() {
        let d = tempfile::tempdir().unwrap();
        let bin = d.path().join("yt-dlp");
        std::fs::write(&bin, "").unwrap();
        let err = check(
            "https://www.youtube.com/playlist?list=PL1",
            std::slice::from_ref(&bin),
        );
        assert_eq!(err, Err("Not a YouTube video link".into()));
        assert_eq!(
            check("youtu.be/abc", std::slice::from_ref(&bin)),
            Ok(("https://youtu.be/abc".into(), bin))
        );
    }

    #[test]
    fn import_explains_missing_ytdlp() {
        let d = tempfile::tempdir().unwrap();
        let err = check("https://youtu.be/abc", &[d.path().join("yt-dlp")]);
        assert_eq!(err, Err("Needs yt-dlp: run brew install yt-dlp".into()));
    }

    #[test]
    fn finds_first_existing_ytdlp() {
        let d = tempfile::tempdir().unwrap();
        let first = d.path().join("a");
        let second = d.path().join("b");
        assert_eq!(find_ytdlp(&[first.clone(), second.clone()]), None);
        std::fs::write(&second, "").unwrap();
        assert_eq!(find_ytdlp(&[first, second.clone()]), Some(second));
    }

    #[test]
    fn args_keep_one_video_and_output() {
        let args = args("https://youtu.be/abc", Path::new("/tmp/x"));
        assert!(args.iter().any(|a| a == "--no-playlist"));
        let o = args.iter().position(|a| a == "-o").unwrap();
        assert_eq!(args[o + 1], "/tmp/x/them.%(ext)s");
        assert_eq!(
            args.last().map(String::as_str),
            Some("https://youtu.be/abc")
        );
    }

    use crate::settings::MeetingLanguage;
    use std::sync::mpsc;
    use std::time::Duration;

    fn at() -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 9)
            .unwrap()
            .and_hms_opt(10, 15, 0)
            .unwrap()
    }

    fn tmp_with_audio(root: &Path) -> PathBuf {
        let tmp = root.join(".import-1");
        std::fs::create_dir_all(&tmp).unwrap();
        std::fs::write(tmp.join("them.m4a"), "x").unwrap();
        tmp
    }

    #[test]
    fn finish_makes_a_named_meeting() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let tmp = tmp_with_audio(root);
        let dir = finish(
            &tmp,
            root,
            at(),
            "Lecture one",
            "https://youtu.be/x",
            MeetingLanguage::Russian,
        )
        .unwrap();
        assert_eq!(dir, root.join("2026-12-09_1015_Lecture one"));
        assert!(dir.join("them.m4a").is_file());
        assert!(!dir.join("me.m4a").exists());
        let name = crate::meeting::name::read(&dir);
        assert_eq!(name.as_deref(), Some("Lecture one"));
        let source = crate::meeting::name::source(&dir);
        assert_eq!(source.as_deref(), Some("https://youtu.be/x"));
        let language = crate::meeting::name::language(&dir);
        assert_eq!(language, Some(MeetingLanguage::Russian));
        assert!(!tmp.exists());
    }

    #[test]
    fn finish_cleans_a_slash_title() {
        let d = tempfile::tempdir().unwrap();
        let tmp = tmp_with_audio(d.path());
        let dir = finish(&tmp, d.path(), at(), "a/b: c", "u", MeetingLanguage::Auto).unwrap();
        assert_eq!(dir, d.path().join("2026-12-09_1015_a-b- c"));
    }

    #[test]
    fn clean_stale_leaves_meetings() {
        let d = tempfile::tempdir().unwrap();
        tmp_with_audio(d.path());
        std::fs::create_dir(d.path().join("2026-12-09_1015")).unwrap();
        clean_stale(d.path());
        assert!(!d.path().join(".import-1").exists());
        assert!(d.path().join("2026-12-09_1015").is_dir());
    }

    /// A stand-in for yt-dlp: `body` runs with `$dir` set to the `-o` folder.
    fn fake(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join("yt-dlp");
        let script = format!(
            "#!/bin/sh\nout=\"\"\nwhile [ $# -gt 0 ]; do [ \"$1\" = \"-o\" ] && out=\"$2\"; shift; done\ndir=$(dirname \"$out\")\n{body}\n"
        );
        std::fs::write(&path, script).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    fn start(
        imports: &Imports,
        ytdlp: PathBuf,
        root: &Path,
    ) -> (Result<(), String>, mpsc::Receiver<ImportEvent>) {
        let (tx, rx) = mpsc::channel();
        let started = imports.start(
            ytdlp,
            "https://youtu.be/x".into(),
            MeetingLanguage::Auto,
            root.to_owned(),
            Arc::new(move |e| {
                let _ = tx.send(e);
            }),
        );
        (started, rx)
    }

    fn last(rx: &mpsc::Receiver<ImportEvent>) -> Vec<ImportEvent> {
        let mut all = Vec::new();
        while let Ok(e) = rx.recv_timeout(Duration::from_secs(5)) {
            let end = !matches!(e, ImportEvent::Progress { .. });
            all.push(e);
            if end {
                break;
            }
        }
        all
    }

    fn imports_left(root: &Path) -> usize {
        std::fs::read_dir(root)
            .unwrap()
            .filter_map(Result::ok)
            .filter(|e| e.file_name().to_string_lossy().starts_with(".import-"))
            .count()
    }

    #[test]
    fn import_reports_progress_then_done() {
        let bin = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let ytdlp = fake(
            bin.path(),
            "echo 'TITLE T'\necho 'PROGRESS  50.0%' >&2\nprintf x > \"$dir/them.m4a\"",
        );
        let imports = Imports::default();
        let (started, rx) = start(&imports, ytdlp, root.path());
        started.unwrap();
        let events = last(&rx);
        assert!(events.contains(&ImportEvent::Progress {
            percent: 50.0,
            title: Some("T".into())
        }));
        let Some(ImportEvent::Done { folder }) = events.last() else {
            panic!("{events:?}");
        };
        assert!(folder.join("them.m4a").is_file());
        assert!(
            folder.to_string_lossy().ends_with("_T"),
            "{}",
            folder.display()
        );
        assert_eq!(imports_left(root.path()), 0);
        assert!(imports.status().is_none());
    }

    #[test]
    fn failed_import_leaves_nothing() {
        let bin = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let ytdlp = fake(bin.path(), "echo 'ERROR: Private video' >&2\nexit 1");
        let imports = Imports::default();
        let (started, rx) = start(&imports, ytdlp, root.path());
        started.unwrap();
        assert_eq!(
            last(&rx).last(),
            Some(&ImportEvent::Failed {
                error: "Private video".into()
            })
        );
        assert_eq!(imports_left(root.path()), 0);
        assert_eq!(std::fs::read_dir(root.path()).unwrap().count(), 0);
    }

    #[test]
    fn cancel_kills_the_download_and_a_second_is_refused() {
        let bin = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let ytdlp = fake(bin.path(), "echo 'TITLE T'\nsleep 30 & wait");
        let imports = Imports::default();
        let (started, rx) = start(&imports, ytdlp.clone(), root.path());
        started.unwrap();
        let (second, _rx2) = start(&imports, ytdlp, root.path());
        assert_eq!(second, Err("An import is already running".into()));
        std::thread::sleep(Duration::from_millis(300));
        let begun = std::time::Instant::now();
        imports.cancel();
        assert_eq!(last(&rx).last(), Some(&ImportEvent::Cancelled));
        assert!(begun.elapsed() < Duration::from_secs(2));
        assert_eq!(imports_left(root.path()), 0);
    }

    #[test]
    fn stop_on_quit_waits_for_the_cleanup() {
        let bin = tempfile::tempdir().unwrap();
        let root = tempfile::tempdir().unwrap();
        let ytdlp = fake(bin.path(), "sleep 30 & wait");
        let imports = Imports::default();
        let (started, _rx) = start(&imports, ytdlp, root.path());
        started.unwrap();
        std::thread::sleep(Duration::from_millis(300));
        imports.stop(Duration::from_secs(2));
        assert!(imports.status().is_none());
        assert_eq!(imports_left(root.path()), 0);
    }
}
