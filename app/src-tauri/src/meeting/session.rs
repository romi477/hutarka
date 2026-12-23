//! The recording: one `yogurt-audio record` at a time, paused and stopped
//! over its stdin, restarted as the next part of the same files if it dies,
//! its parts joined on Stop. Follows Yogurt's `app/src/main/capture.ts`.

use std::collections::HashSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::live::journal::Line;
use super::live::{Live, LiveWarning, MaxPiece, Transcriber};
use super::protocol::{Event, Warning, read_events};
use super::{folders, name, transcribe};
use crate::settings::MeetingLanguage;

use crate::dictionary::DictionaryFile;

/// Restarts after a crash, per meeting; the next crash ends the meeting.
const MAX_RESTARTS: u32 = 5;
/// Auto-stop: how long both sides stay silent before the recording stops.
const SILENCE_STOP: Duration = Duration::from_secs(5 * 60);
/// The last stretch of that wait, announced in the status.
const SILENCE_WARNING: Duration = Duration::from_secs(60);
/// Levels (0 to 1, -60 dB to 0 dB) from which a track counts as sound. The
/// computer's sound is digital silence when nobody speaks; the microphone
/// always has some noise, so it needs a higher bar.
const SOUND_THEM: f32 = 0.05;
const SOUND_ME: f32 = 0.3;
/// Stop waits this long for the live transcript to catch up.
const LIVE_WAIT: Duration = Duration::from_secs(20);
/// After the helper exits, Stop waits this long for its last output to be
/// read (the live transcript's last words).
const READER_WAIT: Duration = Duration::from_secs(2);

/// How a recording starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    AudioOnly,
    /// Audio plus `live.jsonl`, written as people speak.
    Live,
}

/// Makes the recognizer of a live meeting (its folder given); an error is
/// shown and the meeting records audio only.
pub type LiveFactory = Box<dyn Fn(&Path) -> Result<Arc<dyn Transcriber>, String> + Send + Sync>;
/// Called for every live line written, from any thread.
pub type OnLine = Arc<dyn Fn(&Line) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    Idle,
    Recording,
    Paused,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub state: State,
    /// Stop pressed: the files are being finished and joined.
    pub stopping: bool,
    pub dir: Option<PathBuf>,
    /// Meeting time: wall time since Record, pauses included (they are
    /// silence in the files).
    pub elapsed_ms: u64,
    #[serde(serialize_with = "warning_label")]
    pub warning: Option<Warning>,
    pub error: Option<String>,
    /// From the latest recording: `None` until the helper says whether it
    /// captures the computer's sound.
    pub system_audio: Option<bool>,
    /// The microphone recording now (while recording).
    pub mic_name: Option<String>,
    /// The recording writes a live transcript.
    pub live: bool,
    /// Why a live transcript was asked for but is not written; kept until
    /// the next recording.
    pub live_error: Option<String>,
    #[serde(serialize_with = "live_warning_label")]
    pub live_warning: Option<LiveWarning>,
    /// The latest recording, including its new location after Stop.
    pub last_dir: Option<PathBuf>,
    pub last_live: bool,
    pub name: Option<String>,
    /// The microphone is muted: nothing of it is recorded.
    pub muted: bool,
    /// The recording stops by itself after five minutes of silence.
    pub autostop: bool,
    /// Auto-stop is near: milliseconds left of the silence wait. `None`
    /// until its last minute.
    pub stops_in_ms: Option<u64>,
}

fn warning_label<S: serde::Serializer>(w: &Option<Warning>, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_some(&w.map(|w| w.label()))
}

fn live_warning_label<S: serde::Serializer>(
    w: &Option<LiveWarning>,
    s: S,
) -> Result<S::Ok, S::Error> {
    s.serialize_some(&w.map(|w| w.label()))
}

/// `12:34`, or `1:02:03` past an hour.
pub fn elapsed_label(ms: u64) -> String {
    let s = ms / 1000;
    let (h, m, s) = (s / 3600, s / 60 % 60, s % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// One run of the helper.
struct Run {
    child: Arc<Mutex<Child>>,
    stdin: Option<ChildStdin>,
    /// Signalled when its output has been read to the end.
    read: Option<std::sync::mpsc::Receiver<()>>,
}

#[derive(Default)]
struct Inner {
    state: Option<Meeting>,
    /// Bumped per meeting, so threads of an old one stand down.
    generation: u64,
    error: Option<String>,
    system_audio: Option<bool>,
    /// The chosen microphone's CoreAudio UID; `None` is the default input.
    mic: Option<String>,
    live_error: Option<String>,
    last_dir: Option<PathBuf>,
    last_live: bool,
    finishing_jobs: HashSet<PathBuf>,
}

impl Meeting {
    /// The meeting's time: since it began, without the pauses.
    fn elapsed(&self) -> Duration {
        let paused = self.paused_total + self.paused_since.map_or(Duration::ZERO, |t| t.elapsed());
        self.started.elapsed().saturating_sub(paused)
    }
}

struct Meeting {
    name: Option<String>,
    dir: PathBuf,
    started: Instant,
    paused: bool,
    /// Pauses already over, and when the current one began: a pause cuts
    /// the meeting's time (and the recorder's files) instead of filling it
    /// with silence.
    paused_total: Duration,
    paused_since: Option<Instant>,
    /// Restarts so far; the current run writes part `restarts`.
    restarts: u32,
    stopping: bool,
    run: Option<Run>,
    warning: Option<Warning>,
    /// The microphone recording now, as the helper reports it.
    mic_name: Option<String>,
    /// The live transcript, shared with the runs' readers.
    live: Option<Arc<Live>>,
    live_warning: Option<LiveWarning>,
    /// The microphone is muted (the helper records none of it).
    muted: bool,
    /// Stops after `silence_stop` without sound.
    autostop: bool,
    /// The last moment either side was heard (or the meeting began, or the
    /// person came back to it).
    last_sound: Instant,
    /// Auto-stop has begun stopping the meeting.
    autostopping: bool,
}

/// What a new recorder process starts as: which part of the meeting's files
/// it writes, the meeting time it begins at, and the state it is born in.
#[derive(Debug, Clone, Copy, Default)]
struct Launch {
    part: u32,
    start_ms: u64,
    paused: bool,
    muted: bool,
}

type OnFinished = Arc<dyn Fn(&Path) + Send + Sync>;
/// Called with the two levels (0 to 1) of every recorder report, the
/// meeting time (ms) it was made at and the meeting's folder name.
type OnLevel = Arc<dyn Fn(f32, f32, u64, &str) + Send + Sync>;
type OnMoved = Arc<dyn Fn(&Path, &Path) + Send + Sync>;

/// Where the Meeting language is kept (Settings), so a recording can start
/// in a language chosen for it.
struct LanguageStore {
    get: Box<dyn Fn() -> MeetingLanguage + Send + Sync>,
    set: Box<dyn Fn(MeetingLanguage) -> Result<(), String> + Send + Sync>,
}

struct LiveConfig {
    factory: LiveFactory,
    dictionary: Arc<DictionaryFile>,
    on_line: OnLine,
}

pub struct Meetings {
    helper: PathBuf,
    root: PathBuf,
    inner: Arc<Mutex<Inner>>,
    /// Signalled when a meeting ends (`finish`), for a Stop that came
    /// while another one was finishing it.
    ended: Arc<Condvar>,
    on_change: Arc<dyn Fn() + Send + Sync>,
    on_finished: Option<OnFinished>,
    on_moved: Option<OnMoved>,
    on_level: Option<OnLevel>,
    live: Option<Arc<LiveConfig>>,
    language: Option<Arc<LanguageStore>>,
    max_piece: MaxPiece,
    /// A new recording starts with Auto-stop on (Settings).
    autostop_default: Arc<AtomicBool>,
    silence_stop: Duration,
    stop_timeout: Duration,
    restart_delay: Duration,
}

impl Meetings {
    /// `on_change` is called (from any thread, with no lock held) whenever
    /// the status changes on its own: a warning, a restart, the end.
    pub fn new(helper: PathBuf, root: PathBuf, on_change: Box<dyn Fn() + Send + Sync>) -> Self {
        Self {
            helper,
            root,
            inner: Arc::default(),
            ended: Arc::default(),
            on_change: Arc::from(on_change),
            on_finished: None,
            on_moved: None,
            on_level: None,
            live: None,
            language: None,
            max_piece: MaxPiece::default(),
            autostop_default: Arc::default(),
            silence_stop: SILENCE_STOP,
            // Finishing pads a pause up to Stop: about 8 s for an hour.
            stop_timeout: Duration::from_secs(30),
            restart_delay: Duration::from_secs(1),
        }
    }

    /// Called (no lock held) after a meeting folder was renamed.
    pub fn with_moved(mut self, on_moved: OnMoved) -> Self {
        self.on_moved = Some(on_moved);
        self
    }

    fn report_move(&self, from: &Path, to: &Path) {
        if from != to
            && let Some(moved) = &self.on_moved
        {
            moved(from, to);
        }
    }

    /// Called with the two levels of every recorder report (10 a second) and
    /// the meeting time they belong to.
    pub fn with_level(mut self, on_level: OnLevel) -> Self {
        self.on_level = Some(on_level);
        self
    }

    pub fn with_finished(mut self, on_finished: OnFinished) -> Self {
        self.on_finished = Some(on_finished);
        self
    }

    /// The Meeting language: read to save with every new meeting, and set by
    /// [`Meetings::start_in`] before a live transcript starts recognizing.
    pub fn with_language(
        mut self,
        get: Box<dyn Fn() -> MeetingLanguage + Send + Sync>,
        set: Box<dyn Fn(MeetingLanguage) -> Result<(), String> + Send + Sync>,
    ) -> Self {
        self.language = Some(Arc::new(LanguageStore { get, set }));
        self
    }

    /// Lets recordings start in [`Mode::Live`].
    pub fn with_live(
        mut self,
        factory: LiveFactory,
        dictionary: Arc<DictionaryFile>,
        on_line: OnLine,
    ) -> Self {
        self.live = Some(Arc::new(LiveConfig {
            factory,
            dictionary,
            on_line,
        }));
        self
    }

    #[cfg(test)]
    fn with_timing(mut self, stop_timeout: Duration, restart_delay: Duration) -> Self {
        self.stop_timeout = stop_timeout;
        self.restart_delay = restart_delay;
        self
    }

    /// The longest piece of continuous speech the live transcript reads at
    /// once; setting it reaches a meeting recording now.
    pub fn set_max_piece_ms(&self, ms: u64) {
        self.max_piece.set_ms(ms);
    }

    /// Whether a new recording starts with Auto-stop on.
    pub fn set_autostop_default(&self, on: bool) {
        self.autostop_default.store(on, Ordering::Relaxed);
    }

    /// Where meeting folders go.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        lock(&self.inner)
    }

    pub fn status(&self) -> Status {
        let inner = self.lock();
        let mut status = Status {
            state: State::Idle,
            stopping: false,
            dir: None,
            elapsed_ms: 0,
            warning: None,
            error: inner.error.clone(),
            system_audio: inner.system_audio,
            mic_name: None,
            live: false,
            live_error: inner.live_error.clone(),
            live_warning: None,
            last_dir: inner.last_dir.clone(),
            last_live: inner.last_live,
            name: None,
            muted: false,
            autostop: false,
            stops_in_ms: None,
        };
        if let Some(m) = &inner.state {
            status.state = if m.paused {
                State::Paused
            } else {
                State::Recording
            };
            status.name = m.name.clone();
            status.stopping = m.stopping;
            status.dir = Some(m.dir.clone());
            status.elapsed_ms = m.elapsed().as_millis() as u64;
            status.warning = m.warning;
            status.mic_name = m.mic_name.clone();
            status.live = m.live.is_some();
            status.live_warning = m.live_warning;
            status.muted = m.muted;
            status.autostop = m.autostop;
            let down = inner.system_audio == Some(false) || inner.error.is_some();
            if m.autostop && !m.paused && !m.stopping && !down && m.run.is_some() {
                let left = self.silence_stop.saturating_sub(m.last_sound.elapsed());
                if left <= SILENCE_WARNING.min(self.silence_stop) {
                    status.stops_in_ms = Some(left.as_millis() as u64);
                }
            }
        }
        status
    }

    /// Saves the name; the folder moves to match it unless the meeting is
    /// still recording or being handed to the queue.
    pub fn set_name(&self, dir: &Path, name: &str) -> Result<PathBuf, String> {
        let mut inner = self.lock();
        name::write(dir, name).map_err(|e| format!("Cannot save meeting name: {e}"))?;
        let result = if let Some(m) = inner.state.as_mut().filter(|m| m.dir == dir) {
            let trimmed = name.trim();
            m.name = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            Ok(dir.to_owned())
        } else {
            Self::move_to_name(&mut inner, dir)
        };
        drop(inner);
        self.finish_rename(dir, result)
    }

    /// Saves the name and leaves the folder where it is: for a meeting a job
    /// is reading or writing by path. `sync_folder` moves it later.
    pub fn set_name_only(&self, dir: &Path, name: &str) -> Result<(), String> {
        let inner = self.lock();
        name::write(dir, name).map_err(|e| format!("Cannot save meeting name: {e}"))?;
        drop(inner);
        (self.on_change)();
        Ok(())
    }

    /// Moves a finished meeting's folder to match its saved name. The caller
    /// has made sure no job works in the folder.
    pub fn sync_folder(&self, dir: &Path) -> Result<PathBuf, String> {
        let mut inner = self.lock();
        let result = Self::move_to_name(&mut inner, dir);
        drop(inner);
        self.finish_rename(dir, result)
    }

    fn move_to_name(inner: &mut Inner, dir: &Path) -> Result<PathBuf, String> {
        if inner.state.as_ref().is_some_and(|m| m.dir == dir) || inner.finishing_jobs.contains(dir)
        {
            return Ok(dir.to_owned());
        }
        name::rename(dir)
            .inspect(|new_dir| {
                if inner.last_dir.as_deref() == Some(dir) {
                    inner.last_dir = Some(new_dir.clone());
                }
            })
            .map_err(|e| format!("Cannot rename meeting folder: {e}"))
    }

    fn finish_rename(
        &self,
        dir: &Path,
        result: Result<PathBuf, String>,
    ) -> Result<PathBuf, String> {
        if let Ok(new_dir) = &result {
            self.report_move(dir, new_dir);
        }
        (self.on_change)();
        result
    }

    /// Deletes a finished meeting's folder with `trash`; never the meeting
    /// recording or still being finished.
    pub fn delete(
        &self,
        dir: &Path,
        trash: impl FnOnce(&Path) -> Result<(), String>,
    ) -> Result<(), String> {
        let mut inner = self.lock();
        if inner.state.as_ref().is_some_and(|m| m.dir == dir) {
            return Err("Stop the recording first".into());
        }
        if inner.finishing_jobs.contains(dir) {
            return Err("Wait for the recording to be finished".into());
        }
        trash(dir)?;
        if inner.last_dir.as_deref() == Some(dir) {
            inner.last_dir = None;
        }
        drop(inner);
        (self.on_change)();
        Ok(())
    }

    /// What the meeting is about; allowed while it records.
    pub fn set_topic(&self, dir: &Path, value: &str) -> Result<(), String> {
        let _inner = self.lock();
        name::set_topic(dir, value).map_err(|e| format!("Cannot save the topic: {e}"))
    }

    /// Joins `voice` into `into`, or with `None` gives it its own label
    /// again.
    pub fn set_voice_merge(&self, dir: &Path, voice: u8, into: Option<u8>) -> Result<(), String> {
        let inner = self.lock();
        if inner.state.as_ref().is_some_and(|m| m.dir == dir) {
            return Err("Stop the recording first".into());
        }
        match into {
            Some(into) => name::merge_voice(dir, voice, into),
            None => name::split_voice(dir, voice),
        }
        .map_err(|e| format!("Cannot merge voices: {e}"))
    }

    pub fn set_voice_name(&self, dir: &Path, voice: u8, value: &str) -> Result<(), String> {
        let inner = self.lock();
        if inner.state.as_ref().is_some_and(|m| m.dir == dir) {
            return Err("Stop the recording first".into());
        }
        name::set_voice_name(dir, voice, value).map_err(|e| format!("Cannot save voice name: {e}"))
    }

    /// Starts an audio-only recording.
    #[cfg(test)]
    pub fn start(&self) -> Result<(), String> {
        self.start_with(Mode::AudioOnly)
    }

    /// The live transcript of the meeting `generation` in `dir`.
    fn make_live(&self, dir: &Path, generation: u64) -> Result<Live, String> {
        let live = self
            .live
            .as_ref()
            .ok_or("Live transcript is not available")?;
        let transcriber = (live.factory)(dir)?;
        let on_line = live.on_line.clone();
        let this = self.handle();
        Live::start(
            dir,
            transcriber,
            live.dictionary.clone(),
            self.max_piece.clone(),
            Box::new(move |line| on_line(line)),
            Box::new(move |w| {
                log::warn!("{}", w.label());
                {
                    let mut inner = this.lock();
                    if inner.generation != generation {
                        return;
                    }
                    if let Some(m) = inner.state.as_mut() {
                        m.live_warning = Some(w);
                    }
                }
                (this.on_change)();
            }),
        )
        .map_err(|e| format!("Cannot write the live transcript: {e}"))
    }

    /// Starts a recording in a new folder; does nothing while one is on.
    /// A live transcript that cannot start leaves an audio-only recording
    /// and says why in `live_error`.
    #[cfg(test)]
    pub fn start_with(&self, mode: Mode) -> Result<(), String> {
        self.start_in(mode, None).map(|_| ())
    }

    /// [`Meetings::start_with`] in `language` (`None`: the Meeting language
    /// as it is). The language is chosen and the recording begun under one
    /// lock, so a start that finds one recording changes nothing, and one
    /// that fails leaves the language as it was; a recording keeps its
    /// language in `meeting.json`. `Ok(true)` when a new recording started.
    pub fn start_in(&self, mode: Mode, language: Option<MeetingLanguage>) -> Result<bool, String> {
        let mut inner = self.lock();
        if inner.state.is_some() {
            return Ok(false);
        }
        inner.error = None;
        inner.live_error = None;
        let before = self.language.as_ref().map(|l| (l.get)());
        let chosen = language.or(before);
        // A language other than the Meeting language as it is.
        let switch = match (&self.language, language, before) {
            (Some(store), Some(new), Some(old)) if new != old => Some((store, new, old)),
            _ => None,
        };
        if let Some((store, new, _)) = switch
            && let Err(e) = (store.set)(new)
        {
            inner.error = Some(e.clone());
            return Err(e);
        }
        let revert = || {
            if let Some((store, _, old)) = switch
                && let Err(e) = (store.set)(old)
            {
                log::warn!("cannot put the Meeting language back: {e}");
            }
        };
        let now = chrono::Local::now().naive_local();
        let dir = folders::new_folder(&self.root, now).map_err(|e| {
            let msg = format!("Cannot create the meeting folder: {e}");
            inner.error = Some(msg.clone());
            revert();
            msg
        })?;
        inner.generation += 1;
        inner.system_audio = None;
        let generation = inner.generation;
        let mic = inner.mic.clone();
        let live = match mode {
            Mode::AudioOnly => None,
            Mode::Live => match self.make_live(&dir, generation) {
                Ok(live) => Some(Arc::new(live)),
                Err(e) => {
                    log::error!("{e}");
                    inner.live_error = Some(e);
                    None
                }
            },
        };
        match self.spawn(
            &dir,
            Launch::default(),
            mic.as_deref(),
            generation,
            live.clone(),
        ) {
            Ok(run) => {
                log::info!("meeting recording started in {}", dir.display());
                if let Some(chosen) = chosen
                    && let Err(e) = name::set_language(&dir, chosen)
                {
                    log::warn!("cannot save the meeting language in {}: {e}", dir.display());
                }
                inner.last_dir = Some(dir.clone());
                inner.last_live = live.is_some();
                inner.state = Some(Meeting {
                    name: name::read(&dir),
                    dir,
                    started: Instant::now(),
                    paused_total: Duration::ZERO,
                    paused_since: None,
                    paused: false,
                    restarts: 0,
                    stopping: false,
                    run: Some(run),
                    warning: None,
                    mic_name: None,
                    live,
                    live_warning: None,
                    muted: false,
                    autostop: self.autostop_default.load(Ordering::Relaxed),
                    last_sound: Instant::now(),
                    autostopping: false,
                });
                Ok(true)
            }
            Err(e) => {
                let msg = format!("Cannot start the recorder: {e}");
                log::error!("{msg}");
                inner.error = Some(msg.clone());
                revert();
                // Its callbacks take this lock.
                drop(inner);
                if let Some(live) = live {
                    live.finish(Duration::ZERO);
                }
                folders::remove_if_empty(&dir);
                Err(msg)
            }
        }
    }

    /// Chooses the microphone (a CoreAudio UID, `None` for the default
    /// input); a recording switches to it without stopping.
    pub fn set_mic(&self, uid: Option<String>) {
        let mut inner = self.lock();
        if inner.mic == uid {
            return;
        }
        inner.mic = uid.clone();
        if let Some(run) = inner.state.as_mut().and_then(|m| m.run.as_mut()) {
            let command = match &uid {
                Some(uid) => format!("mic {uid}"),
                None => "mic auto".into(),
            };
            send(run, &command);
        }
    }

    pub fn pause(&self) {
        self.set_paused(true);
    }

    pub fn resume(&self) {
        self.set_paused(false);
    }

    /// The menu and the meeting window both come here, so both see the
    /// change (`on_change`).
    fn set_paused(&self, paused: bool) {
        let mut inner = self.lock();
        let Some(m) = inner.state.as_mut() else {
            return;
        };
        if m.stopping || m.paused == paused {
            return;
        }
        m.paused = paused;
        if paused {
            m.paused_since = Some(Instant::now());
        } else {
            if let Some(since) = m.paused_since.take() {
                m.paused_total += since.elapsed();
            }
            m.last_sound = Instant::now();
        }
        if let Some(run) = m.run.as_mut() {
            send(run, if paused { "pause" } else { "resume" });
        }
        if let Some(live) = &m.live {
            if paused {
                live.pause();
            } else {
                live.resume();
            }
        }
        drop(inner);
        (self.on_change)();
    }

    /// Mutes or unmutes the microphone alone: while muted nothing of it is
    /// recorded (its time is silence in `me.m4a`), the computer's sound goes
    /// on, and only the other side counts for Auto-stop.
    pub fn set_muted(&self, muted: bool) {
        let mut inner = self.lock();
        let Some(m) = inner.state.as_mut() else {
            return;
        };
        if m.stopping || m.muted == muted {
            return;
        }
        m.muted = muted;
        m.last_sound = Instant::now();
        if let Some(run) = m.run.as_mut() {
            send(run, if muted { "mute" } else { "unmute" });
        }
        drop(inner);
        (self.on_change)();
    }

    /// Turns Auto-stop on or off for the meeting recording now; on, the
    /// wait starts over.
    pub fn set_autostop(&self, on: bool) {
        let mut inner = self.lock();
        let Some(m) = inner.state.as_mut() else {
            return;
        };
        if m.stopping || m.autostop == on {
            return;
        }
        m.autostop = on;
        m.last_sound = Instant::now();
        drop(inner);
        (self.on_change)();
    }

    /// A level from the helper: sound keeps the meeting going; the wait for
    /// silence runs out in a Stop of its own thread (the reader must go on
    /// reading while the helper finishes).
    fn heard(&self, generation: u64, me: f32, them: f32) {
        let (stop, changed) = {
            let mut inner = self.lock();
            if inner.generation != generation {
                return;
            }
            let down = inner.system_audio == Some(false) || inner.error.is_some();
            let Some(m) = inner.state.as_mut() else {
                return;
            };
            if m.paused || m.stopping {
                return;
            }
            let warned =
                m.autostop && m.last_sound.elapsed() + SILENCE_WARNING >= self.silence_stop;
            let heard = them >= SOUND_THEM || (!m.muted && me >= SOUND_ME);
            // Silence only counts while the recorder is really capturing: a
            // side that cannot be captured is not a quiet side. The wait
            // starts over once it is back.
            if heard || down || m.run.is_none() {
                m.last_sound = Instant::now();
                (false, warned)
            } else {
                let quiet =
                    m.autostop && !m.autostopping && m.last_sound.elapsed() >= self.silence_stop;
                if quiet {
                    m.autostopping = true;
                }
                (quiet, false)
            }
        };
        if changed {
            // The countdown in the window and the menu goes away.
            (self.on_change)();
        }
        if stop {
            log::info!(
                "meeting recording stopped by itself: {} s without sound",
                self.silence_stop.as_secs()
            );
            let this = self.handle();
            std::thread::spawn(move || this.stop_quiet(generation));
        }
    }

    /// Auto-stop's Stop: only if the meeting is still the one that went
    /// quiet and still is quiet (not paused since, Auto-stop still on).
    fn stop_quiet(&self, generation: u64) {
        {
            let mut inner = self.lock();
            if inner.generation != generation {
                return;
            }
            let down = inner.system_audio == Some(false) || inner.error.is_some();
            let Some(m) = inner.state.as_mut() else {
                return;
            };
            if m.stopping {
                return;
            }
            let still_quiet = m.autostop
                && !m.paused
                && !down
                && m.run.is_some()
                && m.last_sound.elapsed() >= self.silence_stop;
            if !still_quiet {
                m.autostopping = false;
                return;
            }
        }
        self.stop();
    }

    /// Stops the recording and returns once its files are final: the helper
    /// has finished them (or was killed after the timeout) and any parts are
    /// joined. A Stop while another is finishing waits for that one.
    pub fn stop(&self) {
        let (dir, run, restarts) = {
            let mut inner = self.lock();
            let generation = inner.generation;
            let Some(m) = inner.state.as_mut() else {
                return;
            };
            if m.stopping {
                let _ended = self
                    .ended
                    .wait_while(inner, |i| i.generation == generation)
                    .unwrap_or_else(|p| p.into_inner());
                return;
            }
            m.stopping = true;
            let mut run = m.run.take();
            if let Some(run) = run.as_mut() {
                send(run, "stop");
                // End of input also stops it.
                run.stdin = None;
            }
            (m.dir.clone(), run, m.restarts)
        };
        (self.on_change)();
        if let Some(run) = run {
            self.wait_or_kill(&run.child);
            if let Some(read) = run.read {
                let _ = read.recv_timeout(READER_WAIT);
            }
        }
        self.finish(&dir, restarts, None);
    }

    /// Joins any parts and clears the meeting; `error` ends it with one.
    fn finish(&self, dir: &Path, restarts: u32, error: Option<String>) {
        let live = self.lock().state.as_mut().and_then(|m| m.live.take());
        if let Some(live) = live {
            live.finish(LIVE_WAIT);
        }
        let joined = if restarts > 0 {
            join(&self.helper, dir)
        } else {
            Ok(())
        };
        let moved = {
            let mut inner = self.lock();
            // Only a named meeting moves: an unnamed `<date>_<time>_2` keeps
            // its folder.
            let moved = if name::read(dir).is_some() {
                name::rename(dir).unwrap_or_else(|e| {
                    log::warn!("Cannot rename meeting folder {}: {e}", dir.display());
                    dir.to_owned()
                })
            } else {
                dir.to_owned()
            };
            if self.on_finished.is_some() {
                // Protect the final path until the queue owns it. The callback
                // cannot run under this lock: submissions can check status.
                inner.finishing_jobs.insert(moved.clone());
            }
            inner.last_dir = Some(moved.clone());
            inner.state = None;
            inner.generation += 1;
            if let Some(e) = &error {
                log::error!("meeting recording ended: {e}");
            }
            // A track that could not be saved (already in `error`) stays
            // in front of the reason the meeting ended.
            let errors: Vec<String> = [inner.error.take(), error, joined.err()]
                .into_iter()
                .flatten()
                .collect();
            if !errors.is_empty() {
                inner.error = Some(errors.join("; "));
            }
            moved
        };
        self.ended.notify_all();
        log::info!("meeting recording finished in {}", moved.display());
        self.report_move(dir, &moved);
        if let Some(finished) = &self.on_finished {
            finished(&moved);
            self.lock().finishing_jobs.remove(&moved);
        }
        (self.on_change)();
    }

    fn wait_or_kill(&self, child: &Mutex<Child>) {
        let deadline = Instant::now() + self.stop_timeout;
        loop {
            let mut child = lock(child);
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => return,
                Ok(None) if Instant::now() >= deadline => {
                    log::warn!("yogurt-audio did not stop in time: killing it");
                    let _ = child.kill();
                    let _ = child.wait();
                    return;
                }
                Ok(None) => {}
            }
            drop(child);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Picks up at start what a quit or crash cut off: joins the parts left
    /// before their join (a join that fails is shown like a meeting's error),
    /// and finishes again the meetings whose Transcribe never ended.
    pub fn rejoin_interrupted(&self) {
        for dir in folders::recent(&self.root, usize::MAX) {
            if folders::has_parts(&dir) {
                log::info!("joining left-over parts in {}", dir.display());
                match join(&self.helper, &dir) {
                    Ok(()) => {
                        (self.on_change)();
                        // Like a Stop: the text and the voices follow.
                        if let Some(finished) = &self.on_finished {
                            finished(&dir);
                        }
                    }
                    Err(e) => {
                        let mut inner = self.lock();
                        if inner.state.is_none() {
                            inner.error = Some(e);
                            drop(inner);
                            (self.on_change)();
                        }
                    }
                }
            } else if name::language(&dir).is_some()
                && !dir.join(transcribe::FILE).is_file()
                && self.lock().state.as_ref().is_none_or(|m| m.dir != dir)
                && let Some(finished) = &self.on_finished
            {
                // Recorded, but the app went before its Transcribe was done.
                // A meeting without a saved language is older than the
                // automatic Transcribe and is left alone.
                finished(&dir);
            }
        }
    }

    /// Starts one helper run and the threads that read its output.
    fn spawn(
        &self,
        dir: &Path,
        launch: Launch,
        mic: Option<&str>,
        generation: u64,
        live: Option<Arc<Live>>,
    ) -> std::io::Result<Run> {
        let mut command = Command::new(&self.helper);
        command.arg("record").arg("--dir").arg(dir);
        if let Some(mic) = mic {
            command.args(["--mic", mic]);
        }
        // Born muted or paused, not told so after it has begun capturing.
        if launch.muted {
            command.arg("--muted");
        }
        if launch.paused {
            command.arg("--paused");
        }
        if launch.part > 0 {
            command
                .args(["--part", &launch.part.to_string()])
                .args(["--start-ms", &launch.start_ms.to_string()]);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child.stdin.take();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let child = Arc::new(Mutex::new(child));
        if let Some(stderr) = stderr {
            std::thread::spawn(move || {
                for line in BufReader::new(stderr).lines().map_while(Result::ok) {
                    log::info!("yogurt-audio: {line}");
                }
            });
        }
        let (read_tx, read) = std::sync::mpsc::channel();
        if let Some(stdout) = stdout {
            let this = self.handle();
            let child = child.clone();
            std::thread::spawn(move || this.watch(stdout, child, generation, live, read_tx));
        }
        Ok(Run {
            child,
            stdin,
            read: Some(read),
        })
    }

    /// A copy that shares the state, for threads.
    fn handle(&self) -> Meetings {
        Meetings {
            helper: self.helper.clone(),
            root: self.root.clone(),
            inner: self.inner.clone(),
            ended: self.ended.clone(),
            on_change: self.on_change.clone(),
            on_finished: self.on_finished.clone(),
            on_moved: self.on_moved.clone(),
            on_level: self.on_level.clone(),
            live: self.live.clone(),
            language: self.language.clone(),
            max_piece: self.max_piece.clone(),
            autostop_default: self.autostop_default.clone(),
            silence_stop: self.silence_stop,
            stop_timeout: self.stop_timeout,
            restart_delay: self.restart_delay,
        }
    }

    /// Reads one run's output to its end; an end that nobody asked for is a
    /// crash, and the run is replaced by the next part.
    fn watch(
        &self,
        stdout: impl std::io::Read,
        child: Arc<Mutex<Child>>,
        generation: u64,
        live: Option<Arc<Live>>,
        read: std::sync::mpsc::Sender<()>,
    ) {
        let result = read_events(BufReader::new(stdout), |event| {
            if let Event::Pcm { track, ms, samples } = &event {
                if let Some(live) = &live {
                    live.push(*track, *ms, samples);
                }
                return;
            }
            if let Event::Level { me, them } = &event {
                self.heard(generation, *me, *them);
                if let Some(on_level) = &self.on_level {
                    let at = self.lock().state.as_ref().map(|m| {
                        (
                            m.elapsed().as_millis() as u64,
                            m.dir
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .unwrap_or_default(),
                        )
                    });
                    if let Some((at, folder)) = at {
                        on_level(*me, *them, at, &folder);
                    }
                }
                return;
            }
            if let Event::Mic { name } = &event {
                log::info!("meeting microphone: {}", name.as_deref().unwrap_or("none"));
                {
                    let mut inner = self.lock();
                    if inner.generation != generation {
                        return;
                    }
                    if let Some(m) = inner.state.as_mut() {
                        m.mic_name = name.clone();
                        // The switch is over: the new mic is recording.
                        if m.warning == Some(Warning::DeviceChanged) {
                            m.warning = None;
                        }
                    }
                }
                (self.on_change)();
            }
            if let Event::SystemAudio = event {
                let mut inner = self.lock();
                if inner.generation == generation && inner.system_audio != Some(true) {
                    inner.system_audio = Some(true);
                    drop(inner);
                    (self.on_change)();
                }
                return;
            }
            if let Event::TrackError { track, message } = &event {
                log::error!("yogurt-audio: {track} track: {message}");
                {
                    let mut inner = self.lock();
                    if inner.generation != generation {
                        return;
                    }
                    inner.error = Some(track_error(track, message));
                }
                (self.on_change)();
                return;
            }
            if let Event::Warn(w) = event {
                log::warn!("yogurt-audio: {}", w.label());
                {
                    let mut inner = self.lock();
                    if inner.generation != generation {
                        return;
                    }
                    if w == Warning::NoSystemAudio {
                        inner.system_audio = Some(false);
                    }
                    if let Some(m) = inner.state.as_mut() {
                        m.warning = Some(w);
                    }
                }
                (self.on_change)();
            }
        });
        if let Err(e) = result {
            log::warn!("yogurt-audio output: {e}");
        }
        let _ = read.send(());
        // Polled, so Stop can still reach the child (and kill it) meanwhile.
        let status = loop {
            match lock(&child).try_wait() {
                Ok(Some(status)) => break Ok(status),
                Ok(None) => {}
                Err(e) => break Err(e),
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let crashed = {
            let inner = self.lock();
            inner.generation == generation
                && inner.state.as_ref().is_some_and(|m| {
                    !m.stopping
                        && m.run
                            .as_ref()
                            .is_some_and(|r| Arc::ptr_eq(&r.child, &child))
                })
        };
        if crashed {
            log::warn!("yogurt-audio stopped by itself ({status:?})");
            self.restart(generation);
        }
    }

    /// Replaces a run that died. `generation` is checked under the same lock
    /// that drops the run: by now the meeting may have been stopped and
    /// another started, whose run is not this one's to take.
    fn restart(&self, generation: u64) {
        let ended = {
            let mut inner = self.lock();
            if inner.generation != generation {
                return;
            }
            let Some(m) = inner.state.as_mut() else {
                return;
            };
            if m.stopping {
                return;
            }
            m.run = None;
            if m.restarts >= MAX_RESTARTS {
                m.stopping = true;
                Some((m.dir.clone(), m.restarts))
            } else {
                None
            }
        };
        if let Some((dir, restarts)) = ended {
            self.finish(&dir, restarts, Some("The recorder kept stopping".into()));
            return;
        }
        (self.on_change)();
        std::thread::sleep(self.restart_delay);
        let mut inner = self.lock();
        if inner.generation != generation {
            return;
        }
        let Some(m) = inner.state.as_mut() else {
            return;
        };
        if m.stopping {
            return;
        }
        m.restarts += 1;
        let (dir, part, start_ms, paused, muted, live) = (
            m.dir.clone(),
            m.restarts,
            m.elapsed().as_millis() as u64,
            m.paused,
            m.muted,
            m.live.clone(),
        );
        let mic = inner.mic.clone();
        let launch = Launch {
            part,
            start_ms,
            paused,
            muted,
        };
        match self.spawn(&dir, launch, mic.as_deref(), generation, live) {
            Ok(run) => {
                log::info!("yogurt-audio restarted as part {part}");
                if let Some(m) = inner.state.as_mut() {
                    m.run = Some(run);
                    // The wait for silence starts over with the new recorder.
                    m.last_sound = Instant::now();
                }
            }
            Err(e) => {
                if let Some(m) = inner.state.as_mut() {
                    m.stopping = true;
                }
                drop(inner);
                self.finish(
                    &dir,
                    part,
                    Some(format!("Cannot restart the recorder: {e}")),
                );
            }
        }
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn send(run: &mut Run, command: &str) {
    if let Some(stdin) = run.stdin.as_mut()
        && let Err(e) = writeln!(stdin, "{command}").and_then(|_| stdin.flush())
    {
        log::warn!("yogurt-audio {command}: {e}");
    }
}

/// The menu's line for a track the helper could not save.
fn track_error(track: &str, message: &str) -> String {
    let what = match track {
        "me" => "your microphone",
        "them" => "the system audio",
        other => other,
    };
    format!("Not saving {what}: {message}")
}

/// `yogurt-audio join`: one `me.m4a` and one `them.m4a` from the parts.
/// An error says the parts are still separate files in the folder.
fn join(helper: &Path, dir: &Path) -> Result<(), String> {
    let name = dir.file_name().unwrap_or_default().to_string_lossy();
    let failed = format!(
        "Recording {name} is in parts: me.m4a and them.m4a hold only the start, \
         the rest is in me.N.m4a and them.N.m4a"
    );
    match Command::new(helper)
        .arg("join")
        .arg("--dir")
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .output()
    {
        Ok(out) if out.status.success() => Ok(()),
        Ok(out) => {
            log::error!(
                "yogurt-audio join failed in {}: {}",
                dir.display(),
                String::from_utf8_lossy(&out.stderr).trim()
            );
            Err(failed)
        }
        Err(e) => {
            log::error!("cannot run yogurt-audio join: {e}");
            Err(failed)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::live::Transcriber;
    use crate::meeting::live::journal::read_lines;
    use crate::meeting::protocol::Track;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fake {
        _dir: tempfile::TempDir,
        root: PathBuf,
        log: PathBuf,
        meetings: Meetings,
        changes: Arc<AtomicUsize>,
        /// Live lines as `on_line` gave them.
        lines: Arc<Mutex<Vec<Line>>>,
    }

    /// Answers `piece of N ms` for each piece.
    struct Pieces;
    impl Transcriber for Pieces {
        fn transcribe(&self, pcm: Vec<f32>) -> Result<Vec<hutarka_speech::Segment>, String> {
            let len = pcm.len() as u64 / 16;
            Ok(vec![hutarka_speech::Segment {
                start_ms: 0,
                end_ms: len,
                text: format!("piece of {len} ms"),
            }])
        }
    }

    /// What the helper prints for `ms` of audio on both tracks from
    /// meeting time `from`: quiet, 2 s of speech, quiet.
    fn pcm_lines(from: u64, ms: usize) -> Vec<u8> {
        let mut out = Vec::new();
        for frame in 0..ms / 100 {
            let at = from + frame as u64 * 100;
            let talking = (1000..3000).contains(&(frame * 100));
            for track in ["me", "them"] {
                out.extend(
                    format!("{{\"ms\":{at},\"n\":1600,\"t\":\"pcm\",\"track\":\"{track}\"}}\n")
                        .bytes(),
                );
                // Different voices: the same sound on both would be the
                // mic hearing the speakers, and taken off it.
                let step = if track == "me" { 0.0864 } else { 0.157 };
                for i in 0..1600 {
                    let v = if talking {
                        0.05 * (i as f32 * step).sin()
                    } else {
                        0.0
                    };
                    out.extend(v.to_le_bytes());
                }
            }
        }
        out
    }

    #[derive(Default)]
    struct Opts {
        /// Parts that exit 1 after 0.2 s.
        crash: &'static str,
        /// Print no-system-audio instead of system-audio.
        warn: bool,
        /// Print neither (a helper still waiting for permission).
        quiet_sys: bool,
        /// Never read stdin.
        ignore_stop: bool,
        join_fails: bool,
        /// Report that them.m4a cannot be written.
        track_error: bool,
        /// Print 5 s of audio on both tracks (part N from meeting time
        /// N * 10 s).
        pcm: bool,
        /// The live transcript's model is not downloaded.
        model_missing: bool,
    }

    /// A stand-in for `yogurt-audio`: writes the files its arguments name,
    /// logs its arguments and stdin, and misbehaves on request.
    fn fake(o: Opts) -> Fake {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("meetings");
        let log = dir.path().join("calls.log");
        let script = dir.path().join("yogurt-audio");
        let sys = if o.warn {
            r#"echo '{"code":"no-system-audio","t":"warn"}'"#
        } else if o.quiet_sys {
            ""
        } else {
            r#"echo '{"t":"system-audio"}'"#
        };
        let body = format!(
            r#"#!/bin/sh
LOG='{log}'
cmd=$1; shift
echo "$cmd $*" >> "$LOG"
dir=; part=0
while [ $# -gt 0 ]; do
  case $1 in --dir) dir=$2; shift;; --part) part=$2; shift;; esac
  shift
done
if [ "$cmd" = join ]; then
  {join}
  rm -f "$dir"/me.*.m4a "$dir"/them.*.m4a
  echo x > "$dir/me.m4a"; echo x > "$dir/them.m4a"
  exit 0
fi
if [ "$part" = 0 ]; then suffix=; else suffix=".$part"; fi
echo x > "$dir/me$suffix.m4a"; echo x > "$dir/them$suffix.m4a"
echo '{{"name":"Mic","t":"mic","uid":null}}'
{sys}
{track}
[ -f "{pcm}.$part" ] && cat "{pcm}.$part"
case " {crash} " in *" $part "*) sleep 0.2; exit 1;; esac
{ignore}
while read line; do
  echo "stdin $line" >> "$LOG"
  [ "$line" = stop ] && exit 0
done
exit 0
"#,
            log = log.display(),
            pcm = dir.path().join("pcm").display(),
            crash = o.crash,
            join = if o.join_fails {
                "echo 'join: unreadable me.1.m4a' >&2; exit 1"
            } else {
                ""
            },
            track = if o.track_error {
                r#"echo '{"message":"disk full","t":"error","track":"them"}'"#
            } else {
                ""
            },
            ignore = if o.ignore_stop {
                "sleep 30; exit 0"
            } else {
                ""
            },
        );
        std::fs::write(&script, body).unwrap();
        if o.pcm {
            for part in 0..3u64 {
                let bytes = pcm_lines(part * 10_000, 5000);
                std::fs::write(dir.path().join(format!("pcm.{part}")), bytes).unwrap();
            }
        }
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let changes = Arc::new(AtomicUsize::new(0));
        let counter = changes.clone();
        // A helper that ignores stop is killed sooner; the others exit on
        // stop, and a slow machine must not get them killed first.
        let stop_timeout = if o.ignore_stop { 300 } else { 5000 };
        let meetings = Meetings::new(
            script,
            root.clone(),
            Box::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .with_timing(
            Duration::from_millis(stop_timeout),
            Duration::from_millis(50),
        );
        let lines = Arc::new(Mutex::new(Vec::new()));
        let seen = lines.clone();
        let missing = o.model_missing;
        let meetings = meetings.with_live(
            Box::new(move |_| {
                if missing {
                    Err("Live transcript needs Parakeet Ultra".to_string())
                } else {
                    Ok(Arc::new(Pieces) as Arc<dyn Transcriber>)
                }
            }),
            Arc::new(DictionaryFile::new(dir.path().join("dictionary.txt"))),
            Arc::new(move |line: &Line| seen.lock().unwrap().push(line.clone())),
        );
        Fake {
            _dir: dir,
            root,
            log,
            meetings,
            changes,
            lines,
        }
    }

    fn log(f: &Fake) -> String {
        std::fs::read_to_string(&f.log).unwrap_or_default()
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn wait_for(what: &str, mut cond: impl FnMut() -> bool) {
        let start = Instant::now();
        while !cond() {
            assert!(
                start.elapsed() < Duration::from_secs(5),
                "timed out: {what}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn start_creates_folder_and_stop_finishes_files() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        let status = f.meetings.status();
        assert_eq!(status.state, State::Recording);
        let dir = status.dir.unwrap();
        assert!(dir.starts_with(&f.root));
        wait_for("helper started", || log(&f).contains("record --dir"));
        f.meetings.stop();
        assert_eq!(f.meetings.status().state, State::Idle);
        assert!(!f.meetings.status().stopping);
        assert!(log(&f).contains("stdin stop"));
        assert_eq!(files(&dir), ["me.m4a", "them.m4a"]);
        assert!(!log(&f).contains("join"), "no restart, no join");
        // The mic report, stopping, stopped.
        assert!(f.changes.load(Ordering::SeqCst) >= 2);
    }

    #[test]
    fn a_pause_stops_the_meetings_clock() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        std::thread::sleep(Duration::from_millis(150));
        f.meetings.pause();
        let at_pause = f.meetings.status().elapsed_ms;
        assert!(at_pause >= 150, "{at_pause}");
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(f.meetings.status().elapsed_ms, at_pause, "frozen");
        f.meetings.resume();
        std::thread::sleep(Duration::from_millis(100));
        let after = f.meetings.status().elapsed_ms;
        assert!(after >= at_pause + 100, "{after}");
        assert!(after < at_pause + 350, "the pause is not counted: {after}");
        f.meetings.stop();
    }

    #[test]
    fn a_restart_during_a_pause_carries_on_at_the_time_of_the_pause() {
        let f = fake(Opts {
            crash: "0",
            ..Opts::default()
        });
        f.meetings.start().unwrap();
        f.meetings.pause();
        std::thread::sleep(Duration::from_millis(600));
        wait_for("restart", || log(&f).contains("--part 1 --start-ms"));
        let log_now = log(&f);
        let line = log_now
            .lines()
            .find(|l| l.contains("--part 1"))
            .unwrap_or_default();
        let start_ms: u64 = line
            .split("--start-ms ")
            .nth(1)
            .and_then(|r| r.split_whitespace().next())
            .and_then(|n| n.parse().ok())
            .unwrap_or(u64::MAX);
        assert!(line.contains("--paused"), "{line}");
        assert!(start_ms < 400, "paused time is not meeting time: {line}");
        f.meetings.stop();
    }

    #[test]
    fn pause_and_resume_reach_the_helper() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        f.meetings.pause();
        assert_eq!(f.meetings.status().state, State::Paused);
        f.meetings.resume();
        assert_eq!(f.meetings.status().state, State::Recording);
        f.meetings.stop();
        let log = log(&f);
        assert!(log.contains("stdin pause"), "{log}");
        assert!(log.contains("stdin resume"), "{log}");
    }

    #[test]
    fn pause_and_resume_announce_the_change_wherever_they_come_from() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        let before = f.changes.load(Ordering::SeqCst);
        f.meetings.pause();
        assert_eq!(f.changes.load(Ordering::SeqCst), before + 1);
        f.meetings.pause();
        assert_eq!(
            f.changes.load(Ordering::SeqCst),
            before + 1,
            "no change, no news"
        );
        f.meetings.resume();
        assert_eq!(f.changes.load(Ordering::SeqCst), before + 2);
        f.meetings.stop();
    }

    /// Feeds the meeting levels every 20 ms for `ms`.
    fn hear(f: &Fake, me: f32, them: f32, ms: u64) {
        let generation = f.meetings.lock().generation;
        let until = Instant::now() + Duration::from_millis(ms);
        while Instant::now() < until && f.meetings.status().state != State::Idle {
            f.meetings.heard(generation, me, them);
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn quiet_fake(autostop: bool) -> Fake {
        quiet_fake_with(Opts::default(), autostop)
    }

    fn quiet_fake_with(opts: Opts, autostop: bool) -> Fake {
        let mut f = fake(opts);
        f.meetings.silence_stop = Duration::from_millis(300);
        f.meetings.set_autostop_default(autostop);
        f
    }

    #[test]
    fn silence_stops_a_meeting_that_has_auto_stop() {
        let f = quiet_fake(true);
        f.meetings.start().unwrap();
        assert!(f.meetings.status().autostop);
        hear(&f, 0.0, 0.0, 3000);
        wait_for("stopped by silence", || {
            f.meetings.status().state == State::Idle
        });
        assert!(log(&f).contains("stdin stop"));
    }

    #[test]
    fn silence_never_stops_a_meeting_without_auto_stop() {
        let f = quiet_fake(false);
        f.meetings.start().unwrap();
        hear(&f, 0.0, 0.0, 700);
        assert_eq!(f.meetings.status().state, State::Recording);
        // The meeting's own choice wins over the default.
        f.meetings.set_autostop(true);
        hear(&f, 0.0, 0.0, 3000);
        wait_for("stopped by silence", || {
            f.meetings.status().state == State::Idle
        });
    }

    #[test]
    fn sound_from_either_side_keeps_the_meeting_going() {
        let f = quiet_fake(true);
        f.meetings.start().unwrap();
        hear(&f, 0.0, 0.5, 700);
        assert_eq!(f.meetings.status().state, State::Recording, "them");
        hear(&f, 0.5, 0.0, 700);
        assert_eq!(f.meetings.status().state, State::Recording, "me");
        f.meetings.stop();
    }

    #[test]
    fn a_side_that_cannot_be_captured_is_not_silence() {
        let f = quiet_fake_with(
            Opts {
                warn: true,
                ..Opts::default()
            },
            true,
        );
        f.meetings.start().unwrap();
        wait_for("no system audio", || {
            f.meetings.status().system_audio == Some(false)
        });
        f.meetings.set_muted(true);
        hear(&f, 0.0, 0.0, 1200);
        let status = f.meetings.status();
        assert_eq!(status.state, State::Recording);
        assert_eq!(status.stops_in_ms, None);
        f.meetings.stop();
    }

    #[test]
    fn a_quiet_stop_is_dropped_when_the_meeting_was_paused_meanwhile() {
        let f = quiet_fake(true);
        f.meetings.start().unwrap();
        let generation = f.meetings.lock().generation;
        std::thread::sleep(Duration::from_millis(400));
        f.meetings.pause();
        f.meetings.stop_quiet(generation);
        assert_eq!(f.meetings.status().state, State::Paused);
        f.meetings.resume();
        f.meetings.set_autostop(false);
        std::thread::sleep(Duration::from_millis(400));
        f.meetings.stop_quiet(generation);
        assert_eq!(f.meetings.status().state, State::Recording);
        f.meetings.stop();
    }

    #[test]
    fn the_countdown_goes_when_sound_comes_back() {
        let mut f = quiet_fake(true);
        // One second into the last minute.
        f.meetings.silence_stop = SILENCE_WARNING + Duration::from_secs(1);
        f.meetings.start().unwrap();
        std::thread::sleep(Duration::from_millis(1200));
        assert!(f.meetings.status().stops_in_ms.is_some());
        let before = f.changes.load(Ordering::SeqCst);
        hear(&f, 0.0, 0.5, 60);
        assert!(f.meetings.status().stops_in_ms.is_none());
        assert!(
            f.changes.load(Ordering::SeqCst) > before,
            "the window is told"
        );
        f.meetings.stop();
    }

    #[test]
    fn a_muted_microphone_does_not_count_as_sound() {
        let f = quiet_fake(true);
        f.meetings.start().unwrap();
        f.meetings.set_muted(true);
        assert!(f.meetings.status().muted);
        hear(&f, 0.9, 0.0, 3000);
        wait_for("stopped by silence", || {
            f.meetings.status().state == State::Idle
        });
        let log = log(&f);
        assert!(log.contains("stdin mute"), "{log}");
    }

    #[test]
    fn a_pause_is_not_silence_and_the_end_is_announced() {
        let f = quiet_fake(true);
        f.meetings.start().unwrap();
        f.meetings.pause();
        hear(&f, 0.0, 0.0, 700);
        assert_eq!(f.meetings.status().state, State::Paused);
        f.meetings.resume();
        // The wait is shorter than the last minute: the countdown shows.
        assert!(f.meetings.status().stops_in_ms.is_some());
        f.meetings.stop();
    }

    #[test]
    fn unmute_reaches_the_helper_and_a_restart_keeps_the_mute() {
        let f = fake(Opts {
            crash: "0",
            ..Opts::default()
        });
        f.meetings.start().unwrap();
        f.meetings.set_muted(true);
        wait_for("restart", || log(&f).contains("--part 1 --start-ms"));
        // The new recorder is born muted: no command for it to race with.
        let log_now = log(&f);
        let launch = log_now
            .lines()
            .find(|l| l.contains("--part 1"))
            .unwrap_or_default();
        assert!(launch.contains("--muted"), "{log_now}");
        f.meetings.set_muted(false);
        f.meetings.stop();
        assert!(log(&f).contains("stdin unmute"));
    }

    #[test]
    fn crash_restarts_as_next_part_with_meeting_time() {
        let f = fake(Opts {
            crash: "0",
            ..Opts::default()
        });
        f.meetings.start().unwrap();
        wait_for("restart", || log(&f).contains("--part 1 --start-ms"));
        assert_eq!(f.meetings.status().state, State::Recording);
        f.meetings.stop();
    }

    #[test]
    fn stop_after_a_restart_joins_parts() {
        let f = fake(Opts {
            crash: "0",
            ..Opts::default()
        });
        f.meetings.start().unwrap();
        let dir = f.meetings.status().dir.unwrap();
        wait_for("restart", || log(&f).contains("--part 1"));
        wait_for("part 1 files", || dir.join("me.1.m4a").exists());
        f.meetings.stop();
        assert!(log(&f).contains("join --dir"));
        assert_eq!(files(&dir), ["me.m4a", "them.m4a"]);
    }

    #[test]
    fn sixth_crash_ends_the_meeting_with_an_error() {
        let f = fake(Opts {
            crash: "0 1 2 3 4 5",
            ..Opts::default()
        });
        f.meetings.start().unwrap();
        let dir = f.meetings.status().dir.unwrap();
        wait_for("meeting ended", || f.meetings.status().state == State::Idle);
        let status = f.meetings.status();
        assert_eq!(status.error.as_deref(), Some("The recorder kept stopping"));
        assert!(log(&f).contains("--part 5"));
        assert!(!log(&f).contains("--part 6"));
        assert_eq!(files(&dir), ["me.m4a", "them.m4a"], "parts joined");
    }

    #[test]
    fn missing_helper_leaves_no_folder_and_reports() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("meetings");
        let meetings = Meetings::new(dir.path().join("nope"), root.clone(), Box::new(|| {}));
        assert!(meetings.start().is_err());
        let status = meetings.status();
        assert_eq!(status.state, State::Idle);
        assert!(status.error.is_some());
        assert!(folders::recent(&root, 5).is_empty());
    }

    #[test]
    fn no_system_audio_warning_is_in_status() {
        let f = fake(Opts {
            warn: true,
            ..Opts::default()
        });
        f.meetings.start().unwrap();
        wait_for("warning", || f.meetings.status().warning.is_some());
        let status = f.meetings.status();
        assert_eq!(status.warning, Some(Warning::NoSystemAudio));
        assert_eq!(status.system_audio, Some(false));
        f.meetings.stop();
        assert_eq!(
            f.meetings.status().system_audio,
            Some(false),
            "kept after stop"
        );
    }

    #[test]
    fn second_start_is_ignored() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        let dir = f.meetings.status().dir;
        f.meetings.start().unwrap();
        assert_eq!(f.meetings.status().dir, dir);
        f.meetings.stop();
        assert_eq!(folders::recent(&f.root, 5).len(), 1);
        assert_eq!(log(&f).matches("record --dir").count(), 1);
    }

    #[test]
    fn stop_kills_a_helper_that_ignores_stop() {
        let f = fake(Opts {
            ignore_stop: true,
            ..Opts::default()
        });
        f.meetings.start().unwrap();
        wait_for("helper started", || log(&f).contains("record --dir"));
        let started = Instant::now();
        std::thread::scope(|s| {
            s.spawn(|| f.meetings.stop());
            wait_for("stopping shown", || f.meetings.status().stopping);
        });
        assert!(started.elapsed() < Duration::from_secs(3));
        assert_eq!(f.meetings.status().state, State::Idle);
    }

    #[test]
    fn start_passes_the_chosen_mic() {
        let f = fake(Opts::default());
        f.meetings
            .set_mic(Some("BuiltInHeadphoneInputDevice".into()));
        f.meetings.start().unwrap();
        wait_for("helper started", || log(&f).contains("record --dir"));
        f.meetings.stop();
        assert!(
            log(&f).contains("--mic BuiltInHeadphoneInputDevice"),
            "{}",
            log(&f)
        );
    }

    #[test]
    fn switching_mic_while_recording_reaches_the_helper() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        wait_for("helper started", || log(&f).contains("record --dir"));
        f.meetings.set_mic(Some("USB-1".into()));
        f.meetings.set_mic(None);
        f.meetings.stop();
        let log = log(&f);
        assert!(log.contains("stdin mic USB-1"), "{log}");
        assert!(log.contains("stdin mic auto"), "{log}");
    }

    #[test]
    fn mic_in_use_comes_from_the_helper() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        wait_for("mic reported", || f.meetings.status().mic_name.is_some());
        assert_eq!(f.meetings.status().mic_name.as_deref(), Some("Mic"));
        f.meetings.stop();
    }

    #[test]
    fn stop_while_finishing_waits_for_the_files() {
        let f = fake(Opts {
            ignore_stop: true,
            ..Opts::default()
        });
        f.meetings.start().unwrap();
        wait_for("helper started", || log(&f).contains("record --dir"));
        std::thread::scope(|s| {
            s.spawn(|| f.meetings.stop());
            wait_for("stopping shown", || f.meetings.status().stopping);
            // Quit after Stop: returns only once the first Stop is done.
            f.meetings.stop();
            assert_eq!(f.meetings.status().state, State::Idle);
        });
    }

    #[test]
    fn stale_restart_leaves_the_next_meeting_alone() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        let old = f.meetings.lock().generation;
        f.meetings.stop();
        f.meetings.start().unwrap();
        wait_for("second helper", || {
            log(&f).matches("record --dir").count() == 2
        });
        // The first meeting's watcher, late after a crash.
        f.meetings.restart(old);
        assert!(
            f.meetings
                .lock()
                .state
                .as_ref()
                .is_some_and(|m| m.run.is_some())
        );
        f.meetings.stop();
        assert_eq!(log(&f).matches("stdin stop").count(), 2, "{}", log(&f));
        assert!(!log(&f).contains("--part"));
    }

    #[test]
    fn failed_join_is_reported() {
        let f = fake(Opts {
            crash: "0",
            join_fails: true,
            ..Opts::default()
        });
        f.meetings.start().unwrap();
        let dir = f.meetings.status().dir.unwrap();
        wait_for("part 1 files", || dir.join("me.1.m4a").exists());
        f.meetings.stop();
        let error = f.meetings.status().error.unwrap_or_default();
        assert!(error.contains("in parts"), "{error}");
        assert!(dir.join("me.1.m4a").exists());
    }

    /// `f` with its `Meetings` changed by `edit`.
    fn rebuilt(f: Fake, edit: impl FnOnce(Meetings) -> Meetings) -> Fake {
        let Fake {
            _dir,
            root,
            log,
            meetings,
            changes,
            lines,
        } = f;
        Fake {
            _dir,
            root,
            log,
            meetings: edit(meetings),
            changes,
            lines,
        }
    }

    /// A Meeting language kept in memory: the store and a way to read it.
    fn language_store(
        start: MeetingLanguage,
    ) -> (
        Arc<Mutex<MeetingLanguage>>,
        impl FnOnce(Meetings) -> Meetings,
    ) {
        let value = Arc::new(Mutex::new(start));
        let (get, set) = (value.clone(), value.clone());
        (value, move |m: Meetings| {
            m.with_language(
                Box::new(move || *get.lock().unwrap()),
                Box::new(move |l| {
                    *set.lock().unwrap() = l;
                    Ok(())
                }),
            )
        })
    }

    #[test]
    fn a_recording_keeps_the_language_it_started_in() {
        let (store, add) = language_store(MeetingLanguage::Auto);
        let f = rebuilt(fake(Opts::default()), add);
        assert_eq!(
            f.meetings
                .start_in(Mode::AudioOnly, Some(MeetingLanguage::Russian)),
            Ok(true)
        );
        let dir = f.meetings.status().dir.unwrap();
        assert_eq!(*store.lock().unwrap(), MeetingLanguage::Russian);
        assert_eq!(name::language(&dir), Some(MeetingLanguage::Russian));
        // A second start changes neither the language nor the meeting.
        assert_eq!(
            f.meetings.start_in(Mode::Live, Some(MeetingLanguage::Auto)),
            Ok(false)
        );
        assert_eq!(*store.lock().unwrap(), MeetingLanguage::Russian);
        assert_eq!(name::language(&dir), Some(MeetingLanguage::Russian));
        f.meetings.stop();

        // Without a choice (a hotkey) the language of the day is saved.
        f.meetings.start_in(Mode::AudioOnly, None).unwrap();
        let dir = f.meetings.status().dir.unwrap();
        assert_eq!(name::language(&dir), Some(MeetingLanguage::Russian));
        f.meetings.stop();
    }

    #[test]
    fn two_starts_at_once_make_one_recording_with_the_winners_language() {
        for _ in 0..5 {
            let (store, add) = language_store(MeetingLanguage::Auto);
            let f = rebuilt(fake(Opts::default()), add);
            let barrier = std::sync::Barrier::new(2);
            let started: Vec<(MeetingLanguage, bool)> = std::thread::scope(|scope| {
                let go = |language| {
                    let (meetings, barrier) = (&f.meetings, &barrier);
                    scope.spawn(move || {
                        barrier.wait();
                        (
                            language,
                            meetings.start_in(Mode::AudioOnly, Some(language)).unwrap(),
                        )
                    })
                };
                let (a, b) = (go(MeetingLanguage::Auto), go(MeetingLanguage::Russian));
                vec![a.join().unwrap(), b.join().unwrap()]
            });
            assert_eq!(started.iter().filter(|(_, new)| *new).count(), 1);
            let (winner, _) = started.into_iter().find(|(_, new)| *new).unwrap();
            let dir = f.meetings.status().dir.unwrap();
            assert_eq!(name::language(&dir), Some(winner));
            assert_eq!(*store.lock().unwrap(), winner);
            f.meetings.stop();
        }
    }

    #[test]
    fn a_start_that_fails_leaves_the_language_as_it_was() {
        let root = tempfile::tempdir().unwrap();
        let (store, add) = language_store(MeetingLanguage::Auto);
        let meetings = add(Meetings::new(
            root.path().join("no-such-helper"),
            root.path().join("meetings"),
            Box::new(|| {}),
        ));
        let err = meetings
            .start_in(Mode::AudioOnly, Some(MeetingLanguage::Russian))
            .unwrap_err();
        assert!(err.contains("Cannot start the recorder"), "{err}");
        assert_eq!(*store.lock().unwrap(), MeetingLanguage::Auto);
        assert!(folders::recent(&root.path().join("meetings"), 5).is_empty());
    }

    #[test]
    fn left_over_parts_joined_at_start_up_count_as_a_finished_recording() {
        let f = fake(Opts::default());
        let (tx, finished) = std::sync::mpsc::channel();
        let f = rebuilt(f, |m| {
            m.with_finished(Arc::new(move |dir| tx.send(dir.to_owned()).unwrap()))
        });
        let dir = f.root.join("2026-12-08_1100");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("me.2.m4a"), []).unwrap();
        f.meetings.rejoin_interrupted();
        assert_eq!(finished.recv_timeout(Duration::from_secs(2)).unwrap(), dir);
    }

    #[test]
    fn a_meeting_whose_transcribe_was_lost_is_finished_again_at_start_up() {
        let f = fake(Opts::default());
        let (tx, finished) = std::sync::mpsc::channel();
        let f = rebuilt(f, |m| {
            m.with_finished(Arc::new(move |dir| tx.send(dir.to_owned()).unwrap()))
        });
        let meeting = |name: &str| {
            let dir = f.root.join(name);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("me.m4a"), []).unwrap();
            dir
        };
        let lost = meeting("2026-12-20_1100");
        name::set_language(&lost, MeetingLanguage::Russian).unwrap();
        let done = meeting("2026-12-20_1200");
        name::set_language(&done, MeetingLanguage::Russian).unwrap();
        std::fs::write(done.join(transcribe::FILE), []).unwrap();
        // Older than the automatic Transcribe: no language saved.
        meeting("2026-11-20_1300");
        f.meetings.rejoin_interrupted();
        assert_eq!(finished.try_iter().collect::<Vec<_>>(), [lost]);
    }

    #[test]
    fn system_audio_is_on_only_when_the_helper_says() {
        let quiet = fake(Opts {
            quiet_sys: true,
            ..Opts::default()
        });
        quiet.meetings.start().unwrap();
        wait_for("mic reported", || {
            quiet.meetings.status().mic_name.is_some()
        });
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(quiet.meetings.status().system_audio, None);
        quiet.meetings.stop();
        assert_eq!(quiet.meetings.status().system_audio, None);

        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        wait_for("system audio", || {
            f.meetings.status().system_audio == Some(true)
        });
        f.meetings.stop();
    }

    #[test]
    fn track_error_is_shown_and_kept_after_stop() {
        let f = fake(Opts {
            track_error: true,
            ..Opts::default()
        });
        f.meetings.start().unwrap();
        wait_for("error", || f.meetings.status().error.is_some());
        assert_eq!(f.meetings.status().state, State::Recording);
        f.meetings.stop();
        assert_eq!(
            f.meetings.status().error.as_deref(),
            Some("Not saving the system audio: disk full")
        );
    }

    #[test]
    fn live_meeting_writes_live_jsonl() {
        let f = fake(Opts {
            pcm: true,
            ..Default::default()
        });
        f.meetings.start_with(Mode::Live).unwrap();
        let status = f.meetings.status();
        assert!(status.live && status.live_error.is_none());
        let dir = status.dir.unwrap();
        wait_for("helper started", || log(&f).contains("record --dir"));
        f.meetings.stop();
        let lines = read_lines(&dir).unwrap();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(
            lines
                .iter()
                .any(|l| l.track == Track::Me && l.start_ms == 1000)
        );
        assert!(
            lines
                .iter()
                .any(|l| l.track == Track::Them && l.start_ms == 1000)
        );
        assert_eq!(*f.lines.lock().unwrap(), lines);
        assert!(!f.meetings.status().live);
    }

    #[test]
    fn name_set_while_recording_waits_for_stop() {
        let f = fake(Opts::default());
        f.meetings.start_with(Mode::Live).unwrap();
        let dir = f.meetings.status().dir.unwrap();
        assert_eq!(f.meetings.set_name(&dir, " Ales ").unwrap(), dir);
        assert!(dir.is_dir());
        assert_eq!(f.meetings.status().name.as_deref(), Some("Ales"));
        f.meetings.stop();
        let status = f.meetings.status();
        let renamed = status.last_dir.unwrap();
        assert!(renamed.to_string_lossy().ends_with("_Ales"));
        assert!(renamed.is_dir() && !dir.exists());
        assert!(status.last_live);
    }

    #[test]
    fn a_finished_folder_cannot_move_before_the_callback_returns() {
        let f = fake(Opts::default());
        let (ready, finished) = std::sync::mpsc::channel();
        let (release, waiting) = std::sync::mpsc::channel();
        let waiting = Mutex::new(waiting);
        let meetings = f.meetings.with_finished(Arc::new(move |dir| {
            ready.send(dir.to_owned()).unwrap();
            waiting
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
        }));
        meetings.start().unwrap();
        let stop = meetings.handle();
        let thread = std::thread::spawn(move || stop.stop());
        let dir = finished.recv_timeout(Duration::from_secs(2)).unwrap();
        let rename = meetings.set_name(&dir, "Changed");
        release.send(()).unwrap();
        thread.join().unwrap();
        // The name is saved, the folder stays until the queue owns it.
        assert_eq!(rename.unwrap(), dir);
        assert_eq!(name::read(&dir).as_deref(), Some("Changed"));
        assert!(dir.is_dir());
        assert!(meetings.set_name(&dir, "Changed").unwrap().is_dir());
    }

    #[test]
    fn a_name_saved_without_moving_moves_the_folder_later() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        f.meetings.stop();
        let dir = f.meetings.status().last_dir.unwrap();
        f.meetings.set_name_only(&dir, "Later").unwrap();
        assert_eq!(name::read(&dir).as_deref(), Some("Later"));
        assert!(dir.is_dir());
        let moved = f.meetings.sync_folder(&dir).unwrap();
        assert!(moved.to_string_lossy().ends_with("_Later"));
        assert!(moved.is_dir() && !dir.exists());
        assert_eq!(f.meetings.status().last_dir, Some(moved));
    }

    #[test]
    fn renames_are_reported_from_stop_and_from_a_finished_meeting() {
        let f = fake(Opts::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let meetings = f.meetings.with_moved(Arc::new(move |from, to| {
            tx.send((from.to_owned(), to.to_owned())).unwrap()
        }));
        meetings.start().unwrap();
        let dir = meetings.status().dir.unwrap();
        meetings.set_name(&dir, "Sync").unwrap();
        assert!(rx.try_recv().is_err(), "a recording folder does not move");
        meetings.stop();
        let (from, synced) = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(from, dir);
        assert!(synced.to_string_lossy().ends_with("_Sync"));
        let renamed = meetings.set_name(&synced, "Review").unwrap();
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).unwrap(),
            (synced, renamed)
        );
    }

    #[test]
    fn a_stopped_meeting_can_be_deleted_but_not_one_recording() {
        let f = fake(Opts::default());
        let meetings = f.meetings;
        meetings.start().unwrap();
        let dir = meetings.status().dir.unwrap();
        let trash = |d: &Path| std::fs::remove_dir_all(d).map_err(|e| e.to_string());
        assert_eq!(
            meetings.delete(&dir, trash),
            Err("Stop the recording first".to_string())
        );
        assert!(dir.is_dir());
        meetings.stop();
        assert_eq!(meetings.status().last_dir.as_ref(), Some(&dir));
        meetings.delete(&dir, trash).unwrap();
        assert!(!dir.exists());
        assert_eq!(meetings.status().last_dir, None);
    }

    #[test]
    fn finish_reports_the_renamed_folder() {
        let f = fake(Opts::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let meetings = f
            .meetings
            .with_finished(Arc::new(move |dir| tx.send(dir.to_owned()).unwrap()));
        meetings.start().unwrap();
        let dir = meetings.status().dir.unwrap();
        meetings.set_name(&dir, "Sync").unwrap();
        meetings.stop();
        let finished = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(Some(&finished), meetings.status().last_dir.as_ref());
        assert!(finished.ends_with(format!(
            "{}_Sync",
            &dir.file_name().unwrap().to_string_lossy()[..15]
        )));
        assert!(finished.is_dir());
    }

    #[test]
    fn finish_reports_after_an_error_too() {
        let f = fake(Opts::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let meetings = f
            .meetings
            .with_finished(Arc::new(move |dir| tx.send(dir.to_owned()).unwrap()));
        std::fs::create_dir_all(meetings.root()).unwrap();
        let dir = tempfile::tempdir_in(meetings.root()).unwrap();
        meetings.finish(dir.path(), 0, Some("recorder failed".into()));
        assert_eq!(rx.recv_timeout(Duration::from_secs(2)).unwrap(), dir.path());
        assert_eq!(meetings.status().error.as_deref(), Some("recorder failed"));
    }

    #[test]
    fn finished_meeting_renames_at_once() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        f.meetings.stop();
        let dir = f.meetings.status().last_dir.unwrap();
        let renamed = f.meetings.set_name(&dir, "Sync").unwrap();
        assert!(renamed.to_string_lossy().ends_with("_Sync"));
        assert!(renamed.is_dir() && !dir.exists());
        assert_eq!(f.meetings.status().last_dir, Some(renamed));
    }

    #[test]
    fn second_meeting_in_a_minute_keeps_its_folder_without_a_name() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        f.meetings.stop();
        f.meetings.start().unwrap();
        let dir = f.meetings.status().dir.unwrap();
        f.meetings.stop();
        assert_eq!(f.meetings.status().last_dir, Some(dir.clone()));
        assert!(dir.is_dir());
    }

    #[test]
    fn meeting_without_a_name_keeps_its_folder() {
        let f = fake(Opts::default());
        f.meetings.start().unwrap();
        let dir = f.meetings.status().dir;
        assert_eq!(f.meetings.status().last_dir, dir);
        f.meetings.stop();
        let status = f.meetings.status();
        assert_eq!(status.last_dir, dir);
        assert!(!status.last_live);
    }

    #[test]
    fn audio_only_meeting_writes_no_live_file() {
        let f = fake(Opts {
            pcm: true,
            ..Default::default()
        });
        f.meetings.start().unwrap();
        let dir = f.meetings.status().dir.unwrap();
        assert!(!f.meetings.status().live);
        wait_for("helper started", || log(&f).contains("record --dir"));
        f.meetings.stop();
        assert_eq!(files(&dir), ["me.m4a", "them.m4a"]);
    }

    #[test]
    fn missing_model_records_audio_and_reports() {
        let f = fake(Opts {
            pcm: true,
            model_missing: true,
            ..Default::default()
        });
        f.meetings.start_with(Mode::Live).unwrap();
        let status = f.meetings.status();
        assert_eq!(status.state, State::Recording);
        assert!(!status.live);
        assert_eq!(
            status.live_error.as_deref(),
            Some("Live transcript needs Parakeet Ultra")
        );
        let dir = status.dir.unwrap();
        f.meetings.stop();
        assert_eq!(files(&dir), ["me.m4a", "them.m4a"]);
        // Shown until the next recording.
        assert!(f.meetings.status().live_error.is_some());
        f.meetings.start().unwrap();
        assert!(f.meetings.status().live_error.is_none());
        f.meetings.stop();
    }

    #[test]
    fn restart_keeps_live_lines_numbered() {
        let f = fake(Opts {
            pcm: true,
            crash: "0",
            ..Default::default()
        });
        f.meetings.start_with(Mode::Live).unwrap();
        let dir = f.meetings.status().dir.unwrap();
        wait_for("restarted", || log(&f).contains("--part 1"));
        wait_for("lines of both parts", || f.lines.lock().unwrap().len() >= 4);
        f.meetings.stop();
        let lines = read_lines(&dir).unwrap();
        assert_eq!(lines.iter().map(|l| l.n).collect::<Vec<_>>(), [1, 2, 3, 4]);
        // Part 1 carries on at meeting time 10 s.
        let after: Vec<Track> = lines
            .iter()
            .filter(|l| l.start_ms == 11_000)
            .map(|l| l.track)
            .collect();
        assert_eq!(after.len(), 2, "{lines:?}");
        assert!(after.contains(&Track::Me) && after.contains(&Track::Them));
    }

    #[test]
    fn elapsed_label_reads_like_a_clock() {
        assert_eq!(elapsed_label(0), "0:00");
        assert_eq!(elapsed_label(754_000), "12:34");
        assert_eq!(elapsed_label(3_723_000), "1:02:03");
    }
}
