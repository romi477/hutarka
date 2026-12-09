//! FIFO for finished meeting transcriptions. Closing the window leaves jobs running.
use crate::{
    meeting::{
        Meetings, folders, live_model,
        protocol::Track,
        transcribe::{self, Progress},
        voices,
    },
    meeting_history::folder_in,
    settings::MeetingLanguage,
};
use hutarka_speech::{LocalEngine, ModelId, SpeechError, VoiceSpan, catalog};
use serde::Serialize;
use std::{
    collections::{HashMap, VecDeque},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Emitter, State};

pub const MISSING_SPEAKERS: &str =
    "Voices need Sortformer (speakers): download it in Settings › Speech";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Transcribe(ModelId),
    Voices,
}

impl JobKind {
    fn label(self) -> &'static str {
        match self {
            Self::Transcribe(_) => "transcribe",
            Self::Voices => "voices",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStatus {
    pub folder: String,
    pub kind: &'static str,
    pub state: &'static str,
    pub progress: Option<Progress>,
    pub error: Option<String>,
}

struct Job {
    dir: PathBuf,
    kind: JobKind,
    cancel: AtomicBool,
}
impl Job {
    fn status(&self, state: &'static str) -> JobStatus {
        JobStatus {
            folder: self
                .dir
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            kind: self.kind.label(),
            state,
            progress: None,
            error: None,
        }
    }
}

#[derive(Default)]
struct Queue {
    running: Option<(Arc<Job>, JobStatus)>,
    waiting: VecDeque<Arc<Job>>,
    voice_errors: HashMap<PathBuf, String>,
}

impl Queue {
    fn contains(&self, dir: &Path, kind: &str) -> bool {
        self.running
            .iter()
            .map(|(job, _)| job)
            .chain(&self.waiting)
            .any(|job| job.dir == dir && job.kind.label() == kind)
    }

    fn status(&self, dir: &Path) -> Option<JobStatus> {
        if let Some((job, status)) = &self.running
            && job.dir == dir
        {
            return Some(status.clone());
        }
        self.waiting
            .iter()
            .find(|j| j.dir == dir)
            .map(|j| j.status("waiting"))
    }
}

type Runner = dyn Fn(&Path, &JobKind, &dyn Fn() -> bool, &dyn Fn(Progress)) -> Result<usize, String>
    + Send
    + Sync;
type Emit = dyn Fn(JobStatus) + Send + Sync;
/// Called with the folder after one of its jobs ended.
pub type Settled = dyn Fn(&Path) + Send + Sync;

#[derive(Clone)]
pub struct Transcriptions {
    models: PathBuf,
    queue: Arc<Mutex<Queue>>,
    submission: Arc<Mutex<()>>,
    runner: Arc<Runner>,
    emit: Arc<Emit>,
    settled: Arc<Settled>,
}

impl Transcriptions {
    pub fn new(
        app: AppHandle,
        models_dir: PathBuf,
        dictionary: Arc<crate::dictionary::DictionaryFile>,
    ) -> Self {
        let models = models_dir.clone();
        let settled_app = app.clone();
        let mut this = Self::with_runner(
            models_dir,
            Arc::new(move |dir, kind, cancelled, progress| {
                let engine = LocalEngine::new(models.clone());
                match *kind {
                    JobKind::Transcribe(model) => {
                        let local = transcribe::Local {
                            engine,
                            model,
                            cancelled,
                        };
                        transcribe::run(dir, &local, &dictionary.current(), cancelled, progress)
                    }
                    JobKind::Voices => run_voices(dir, cancelled, progress, |pcm| {
                        engine.diarize(pcm, cancelled)
                    }),
                }
            }),
            Arc::new(move |s| {
                if let Err(e) = app.emit("meeting:transcribe", s) {
                    log::warn!("meeting:transcribe: {e}");
                }
            }),
        );
        this.settled = Arc::new(move |dir| crate::live_window::settle_folder(&settled_app, dir));
        this
    }

    fn with_runner(models: PathBuf, runner: Arc<Runner>, emit: Arc<Emit>) -> Self {
        Self {
            models,
            queue: Default::default(),
            submission: Default::default(),
            runner,
            emit,
            settled: Arc::new(|_| {}),
        }
    }

    pub fn status(&self, dir: &Path) -> Option<JobStatus> {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status(dir)
    }

    pub fn is_transcribing(&self, dir: &Path) -> bool {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .contains(dir, "transcribe")
    }

    pub fn voices_status(&self, dir: &Path, recording: bool) -> &'static str {
        if recording || !dir.join("them.m4a").is_file() {
            "n/a"
        } else if folders::has_parts(dir) {
            "parts"
        } else if dir.join(voices::FILE).is_file() {
            "found"
        } else if self.speakers_ready() {
            "none"
        } else {
            "no_model"
        }
    }

    pub fn voice_error(&self, dir: &Path) -> Option<String> {
        self.queue.lock().ok()?.voice_errors.get(dir).cloned()
    }

    /// The Transcribe job for `dir` in `language`, or why it cannot run: the
    /// recording parts are not joined, or the model is not downloaded.
    fn transcribe_kind(&self, dir: &Path, language: MeetingLanguage) -> Result<JobKind, String> {
        if folders::has_parts(dir) {
            return Err(transcribe::PARTS.into());
        }
        let model = live_model(language);
        if !catalog::path_of(&self.models, model).is_file() {
            return Err(format!(
                "Transcribe needs {}: download it in Settings › Speech",
                catalog::entry(model).name
            ));
        }
        Ok(JobKind::Transcribe(model))
    }

    /// Transcribe as soon as a recording is finished (or its left-over parts
    /// joined), in the language chosen for the meeting. A meeting with no
    /// audio, or one already transcribed (a recovered one), is left alone;
    /// what is already queued for it too.
    pub fn transcribe_after_stop(
        &self,
        dir: PathBuf,
        language: MeetingLanguage,
    ) -> Result<(), String> {
        let _submission = self.submission.lock().map_err(|e| e.to_string())?;
        let audio = ["me.m4a", "them.m4a"]
            .iter()
            .any(|track| dir.join(track).is_file());
        if (!audio && !folders::has_parts(&dir)) || dir.join(transcribe::FILE).is_file() {
            return Ok(());
        }
        let kind = self.transcribe_kind(&dir, language)?;
        self.enqueue(dir, kind)
    }

    fn speakers_ready(&self) -> bool {
        catalog::path_of(&self.models, catalog::SPEAKERS).is_file()
    }

    #[cfg(test)]
    pub fn find_voices(&self, dir: PathBuf) -> Result<(), String> {
        let _submission = self.submission.lock().map_err(|e| e.to_string())?;
        self.enqueue_voices(dir)
    }

    fn enqueue_voices(&self, dir: PathBuf) -> Result<(), String> {
        if !dir.join("them.m4a").is_file() {
            return Ok(());
        }
        if folders::has_parts(&dir) {
            return Err("Voices are unavailable while recording parts remain unjoined".into());
        }
        if !self.speakers_ready() {
            return Err(MISSING_SPEAKERS.into());
        }
        self.enqueue(dir, JobKind::Voices)
    }

    pub fn while_idle<T>(
        &self,
        dir: &Path,
        change: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        self.if_idle(dir, change, || {
            Err("Wait for the transcription to finish".into())
        })?
    }

    /// Runs `idle` when no job works in the folder, `busy` otherwise; no job
    /// can be submitted for it meanwhile.
    pub fn if_idle<T>(
        &self,
        dir: &Path,
        idle: impl FnOnce() -> T,
        busy: impl FnOnce() -> T,
    ) -> Result<T, String> {
        let _submission = self.submission.lock().map_err(|e| e.to_string())?;
        Ok(if self.status(dir).is_some() {
            busy()
        } else {
            idle()
        })
    }

    fn enqueue(&self, dir: PathBuf, kind: JobKind) -> Result<(), String> {
        let mut q = self.queue.lock().map_err(|e| e.to_string())?;
        if q.contains(&dir, kind.label()) {
            return Ok(());
        }
        if kind == JobKind::Voices {
            q.voice_errors.remove(&dir);
        }
        let job = Arc::new(Job {
            dir,
            kind,
            cancel: AtomicBool::new(false),
        });
        if q.running.is_some() {
            (self.emit)(job.status("waiting"));
            q.waiting.push_back(job);
        } else {
            self.activate(&mut q, &job);
            let this = self.clone();
            if let Err(e) = std::thread::Builder::new()
                .name("meeting-transcribe".into())
                .spawn(move || this.work(job))
            {
                if let Some((job, _)) = q.running.take() {
                    if kind == JobKind::Voices {
                        q.voice_errors.insert(job.dir.clone(), e.to_string());
                    }
                    (self.emit)(JobStatus {
                        error: Some(e.to_string()),
                        ..job.status("failed")
                    });
                }
                return Err(e.to_string());
            }
        }
        Ok(())
    }

    fn activate(&self, queue: &mut Queue, job: &Arc<Job>) {
        let status = job.status("running");
        queue.running = Some((job.clone(), status.clone()));
        (self.emit)(status);
    }

    fn work(&self, mut job: Arc<Job>) {
        loop {
            let cancelled = || job.cancel.load(Ordering::Acquire);
            let label = job.kind.label();
            log::info!("meeting {label} started in {}", job.dir.display());
            let started = std::time::Instant::now();
            let result = (self.runner)(&job.dir, &job.kind, &cancelled, &|progress| {
                let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((_, status)) = &mut queue.running {
                    status.progress = Some(progress);
                    (self.emit)(status.clone());
                }
            });
            let took = started.elapsed().as_secs_f64();
            match &result {
                Ok(rows) => log::info!("meeting {label} wrote {rows} rows in {took:.1} s"),
                Err(e) => log::warn!("meeting {label} ended after {took:.1} s: {e}"),
            }
            let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
            queue.running = None;
            let status = match result {
                Ok(_) => job.status("done"),
                Err(e) if e == "cancelled" => job.status("cancelled"),
                Err(e) => JobStatus {
                    error: Some(e),
                    ..job.status("failed")
                },
            };
            if job.kind == JobKind::Voices
                && let Some(error) = &status.error
            {
                queue.voice_errors.insert(job.dir.clone(), error.clone());
            }
            (self.emit)(status);
            let next = queue.waiting.pop_front();
            if let Some(next) = &next {
                self.activate(&mut queue, next);
            }
            drop(queue);
            (self.settled)(&job.dir);
            let Some(next) = next else {
                return;
            };
            job = next;
        }
    }

    fn cancel(&self, dir: &Path) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((job, _)) = &queue.running
            && job.dir == dir
        {
            job.cancel.store(true, Ordering::Release);
        }
        queue.waiting.retain(|job| {
            if job.dir == dir {
                (self.emit)(job.status("cancelled"));
                false
            } else {
                true
            }
        });
    }
}

fn run_voices(
    dir: &Path,
    cancelled: &dyn Fn() -> bool,
    progress: &dyn Fn(Progress),
    diarize: impl FnOnce(Vec<f32>) -> Result<Vec<VoiceSpan>, SpeechError>,
) -> Result<usize, String> {
    if cancelled() {
        return Err("cancelled".into());
    }
    let pcm = hutarka_speech::decode(&dir.join("them.m4a")).map_err(|e| e.to_string())?;
    let total_ms = pcm.len() as u64 / 16;
    let report = |done_ms| {
        progress(Progress {
            track: Track::Them,
            done_ms,
            total_ms,
        })
    };
    report(0);
    let spans = diarize(pcm).map_err(|e| match e {
        SpeechError::Cancelled => "cancelled".into(),
        other => other.to_string(),
    })?;
    if cancelled() {
        return Err("cancelled".into());
    }
    voices::write(dir, &spans).map_err(|e| format!("Cannot save voices: {e}"))?;
    report(total_ms);
    Ok(spans.len())
}

#[tauri::command]
pub fn meeting_find_voices(
    folder: String,
    jobs: State<'_, Transcriptions>,
    meetings: State<'_, Meetings>,
) -> Result<(), String> {
    let _submission = jobs.submission.lock().map_err(|e| e.to_string())?;
    let dir = folder_in(meetings.root(), &folder)?;
    if meetings.status().dir.as_deref() == Some(&dir) {
        return Err("Stop the recording first".into());
    }
    jobs.enqueue_voices(dir)
}

#[tauri::command]
pub fn meeting_set_voice_name(
    app: AppHandle,
    folder: String,
    voice: u8,
    name: String,
    jobs: State<'_, Transcriptions>,
    meetings: State<'_, Meetings>,
) -> Result<(), String> {
    let _submission = jobs.submission.lock().map_err(|e| e.to_string())?;
    let dir = folder_in(meetings.root(), &folder)?;
    meetings.set_voice_name(&dir, voice, &name)?;
    app.emit_to(crate::windows::LIVE, "live:reload", folder)
        .map_err(|e| e.to_string())
}

/// Joins a voice into another (`into`), or gives it its own label again
/// (`into` missing).
#[tauri::command]
pub fn meeting_merge_voice(
    app: AppHandle,
    folder: String,
    voice: u8,
    into: Option<u8>,
    jobs: State<'_, Transcriptions>,
    meetings: State<'_, Meetings>,
) -> Result<(), String> {
    let _submission = jobs.submission.lock().map_err(|e| e.to_string())?;
    let dir = folder_in(meetings.root(), &folder)?;
    meetings.set_voice_merge(&dir, voice, into)?;
    app.emit_to(crate::windows::LIVE, "live:reload", folder)
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn meeting_transcribe(
    folder: String,
    language: MeetingLanguage,
    jobs: State<'_, Transcriptions>,
    meetings: State<'_, Meetings>,
    translations: State<'_, crate::translations::Translations>,
    corrections: State<'_, crate::corrections::Corrections>,
) -> Result<(), String> {
    let _submission = jobs.submission.lock().map_err(|e| e.to_string())?;
    let dir = folder_in(meetings.root(), &folder)?;
    if meetings.status().dir.as_deref() == Some(&dir) {
        return Err("Stop the recording first".into());
    }
    let kind = jobs.transcribe_kind(&dir, language)?;
    if jobs
        .queue
        .lock()
        .map_err(|e| e.to_string())?
        .contains(&dir, kind.label())
    {
        return Ok(());
    }
    translations.forget(&dir, transcribe::FILE);
    // The text is about to be replaced: a pass over the old one is moot.
    corrections.cancel(&dir);
    jobs.enqueue(dir, kind)
}

#[tauri::command]
pub fn meeting_transcribe_cancel(
    folder: String,
    jobs: State<'_, Transcriptions>,
    meetings: State<'_, Meetings>,
) -> Result<(), String> {
    jobs.cancel(&folder_in(meetings.root(), &folder)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};
    const MODEL: ModelId = ModelId::ParakeetUltra;
    const TIMEOUT: Duration = Duration::from_secs(3);

    fn setup(runner: Arc<Runner>) -> (Transcriptions, mpsc::Receiver<JobStatus>) {
        let (tx, rx) = mpsc::channel();
        (
            Transcriptions::with_runner(
                PathBuf::new(),
                runner,
                Arc::new(move |s| tx.send(s).unwrap()),
            ),
            rx,
        )
    }
    fn event(rx: &mpsc::Receiver<JobStatus>, folder: &str, state: &str) {
        let s = rx.recv_timeout(TIMEOUT).unwrap();
        assert_eq!((s.folder.as_str(), s.state), (folder, state));
    }

    #[test]
    fn voices_state_of_a_meeting() {
        let model_dir = tempfile::tempdir().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let (mut jobs, _) = setup(Arc::new(|_, _, _, _| panic!("unexpected job")));
        jobs.models = model_dir.path().into();
        assert_eq!(jobs.voices_status(dir.path(), false), "n/a");
        std::fs::write(dir.path().join("them.m4a"), []).unwrap();
        assert_eq!(jobs.voices_status(dir.path(), true), "n/a");
        assert_eq!(jobs.voices_status(dir.path(), false), "no_model");
        std::fs::write(catalog::path_of(model_dir.path(), catalog::SPEAKERS), []).unwrap();
        assert_eq!(jobs.voices_status(dir.path(), false), "none");
        voices::write(dir.path(), &[]).unwrap();
        assert_eq!(jobs.voices_status(dir.path(), false), "found");
    }

    #[test]
    fn unjoined_audio_cannot_be_labelled() {
        let dir = tempfile::tempdir().unwrap();
        let (jobs, events) = setup(Arc::new(|_, _, _, _| panic!("unexpected job")));
        std::fs::write(dir.path().join("them.m4a"), []).unwrap();
        std::fs::write(dir.path().join("them.1.m4a"), []).unwrap();
        assert_eq!(jobs.voices_status(dir.path(), false), "parts");
        assert!(
            jobs.find_voices(dir.path().into())
                .unwrap_err()
                .contains("unjoined")
        );
        assert!(events.try_recv().is_err());
    }

    #[test]
    fn empty_spans_still_write_a_file() {
        let dir = tempfile::tempdir().unwrap();
        // A short, silent mono PCM WAV. Symphonia probes its format from the header.
        let samples = [0u8; 320];
        let len = samples.len() as u32;
        let mut wav = b"RIFF".to_vec();
        wav.extend((36 + len).to_le_bytes());
        wav.extend(b"WAVEfmt ");
        wav.extend(16u32.to_le_bytes());
        wav.extend([1, 0, 1, 0]);
        wav.extend(16_000u32.to_le_bytes());
        wav.extend(32_000u32.to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend(len.to_le_bytes());
        wav.extend(samples);
        std::fs::write(dir.path().join("them.m4a"), wav).unwrap();
        assert_eq!(
            run_voices(dir.path(), &|| false, &|_| {}, |_| Ok(vec![])),
            Ok(0)
        );
        assert_eq!(voices::read(dir.path()).unwrap(), Some(vec![]));
    }

    #[test]
    fn voices_and_transcribe_of_one_meeting_both_run() {
        let (release, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        let (jobs, events) = setup(Arc::new(move |_, kind, _, _| {
            if *kind == JobKind::Voices {
                wait.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            }
            Ok(0)
        }));
        let dir = Path::new("A");
        jobs.enqueue(dir.into(), JobKind::Voices).unwrap();
        jobs.enqueue(dir.into(), JobKind::Voices).unwrap();
        jobs.enqueue(dir.into(), JobKind::Transcribe(MODEL))
            .unwrap();
        event(&events, "A", "running");
        event(&events, "A", "waiting");
        assert_eq!(jobs.status(dir).unwrap().kind, "voices");
        assert!(jobs.while_idle(dir, || Ok(())).is_err());
        release.send(()).unwrap();
        event(&events, "A", "done");
        assert_eq!(events.recv_timeout(TIMEOUT).unwrap().kind, "transcribe");
        event(&events, "A", "done");
    }

    #[test]
    fn a_job_in_the_folder_defers_its_changes_until_it_ends() {
        let (release, wait) = mpsc::channel();
        let wait = Mutex::new(wait);
        let (mut jobs, events) = setup(Arc::new(move |_, _, _, _| {
            wait.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            Ok(0)
        }));
        let (settled, ended) = mpsc::channel();
        jobs.settled = Arc::new(move |dir| settled.send(dir.to_owned()).unwrap());
        let dir = Path::new("A");
        jobs.enqueue(dir.into(), JobKind::Transcribe(MODEL))
            .unwrap();
        event(&events, "A", "running");
        assert_eq!(jobs.if_idle(dir, || "now", || "later").unwrap(), "later");
        assert_eq!(
            jobs.if_idle(Path::new("B"), || "now", || "later").unwrap(),
            "now"
        );
        release.send(()).unwrap();
        event(&events, "A", "done");
        assert_eq!(ended.recv_timeout(TIMEOUT).unwrap(), dir);
        assert_eq!(jobs.if_idle(dir, || "now", || "later").unwrap(), "now");
    }

    #[test]
    fn find_voices_without_them_audio_does_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (jobs, events) = setup(Arc::new(|_, _, _, _| panic!("unexpected job")));
        jobs.find_voices(dir.path().into()).unwrap();
        assert!(events.try_recv().is_err());
        std::fs::write(dir.path().join("them.m4a"), []).unwrap();
        assert_eq!(
            jobs.find_voices(dir.path().into()).unwrap_err(),
            MISSING_SPEAKERS
        );
    }

    #[test]
    fn jobs_run_in_order_and_waiting_job_can_be_cancelled() {
        let (tx, rx) = mpsc::channel();
        let rx = Mutex::new(rx);
        let (jobs, events) = setup(Arc::new(move |dir, _, _, _| {
            if dir == Path::new("A") {
                rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            }
            assert_ne!(dir, Path::new("C"));
            Ok(0)
        }));
        for name in ["A", "B", "C"] {
            jobs.enqueue(name.into(), JobKind::Transcribe(MODEL))
                .unwrap();
        }
        event(&events, "A", "running");
        event(&events, "B", "waiting");
        event(&events, "C", "waiting");
        assert_eq!(jobs.status(Path::new("A")).unwrap().state, "running");
        assert_eq!(jobs.status(Path::new("B")).unwrap().state, "waiting");
        assert!(jobs.while_idle(Path::new("B"), || Ok(())).is_err());
        jobs.cancel(Path::new("C"));
        event(&events, "C", "cancelled");
        tx.send(()).unwrap();
        event(&events, "A", "done");
        event(&events, "B", "running");
        event(&events, "B", "done");
        jobs.while_idle(Path::new("B"), || {
            assert!(jobs.status(Path::new("B")).is_none());
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn cancel_running_job() {
        let (tx, rx) = mpsc::channel();
        let rx = Mutex::new(rx);
        let (jobs, events) = setup(Arc::new(move |_, _, cancelled, _| {
            rx.lock().unwrap().recv_timeout(TIMEOUT).unwrap();
            assert!(cancelled());
            Err("cancelled".into())
        }));
        jobs.enqueue("A".into(), JobKind::Transcribe(MODEL))
            .unwrap();
        event(&events, "A", "running");
        jobs.cancel(Path::new("A"));
        tx.send(()).unwrap();
        event(&events, "A", "cancelled");
        assert!(jobs.status(Path::new("A")).is_none());
    }

    #[test]
    fn transcribing_after_stop_uses_the_meetings_language_and_its_model() {
        let models = tempfile::tempdir().unwrap();
        let meeting = tempfile::tempdir().unwrap();
        let (tx, seen) = mpsc::channel();
        let (tx_event, events) = mpsc::channel();
        let jobs = Transcriptions::with_runner(
            models.path().into(),
            Arc::new(move |_, kind, _, _| {
                tx.send(*kind).unwrap();
                Ok(0)
            }),
            Arc::new(move |s| tx_event.send(s).unwrap()),
        );
        let dir = meeting.path().to_owned();

        // No audio files: nothing to transcribe, and no complaint.
        jobs.transcribe_after_stop(dir.clone(), MeetingLanguage::Russian)
            .unwrap();
        assert!(events.recv_timeout(Duration::from_millis(100)).is_err());

        // Already transcribed: left alone, with or without the model.
        std::fs::write(dir.join(transcribe::FILE), []).unwrap();
        std::fs::write(dir.join("me.m4a"), []).unwrap();
        jobs.transcribe_after_stop(dir.clone(), MeetingLanguage::Russian)
            .unwrap();
        std::fs::remove_file(dir.join(transcribe::FILE)).unwrap();

        // Audio, but the model is not downloaded: the reason comes back.
        let err = jobs
            .transcribe_after_stop(dir.clone(), MeetingLanguage::Russian)
            .unwrap_err();
        assert!(
            err.contains("GigaAM") && err.contains("Settings › Speech"),
            "{err}"
        );

        // Downloaded: it runs with that language's model.
        std::fs::write(catalog::path_of(models.path(), ModelId::GigaamV3E2eCtc), []).unwrap();
        jobs.transcribe_after_stop(dir.clone(), MeetingLanguage::Russian)
            .unwrap();
        assert_eq!(
            seen.recv_timeout(TIMEOUT).unwrap(),
            JobKind::Transcribe(ModelId::GigaamV3E2eCtc)
        );
    }

    #[test]
    fn transcribing_after_stop_waits_for_the_parts_to_be_joined() {
        let models = tempfile::tempdir().unwrap();
        let meeting = tempfile::tempdir().unwrap();
        std::fs::write(catalog::path_of(models.path(), ModelId::ParakeetUltra), []).unwrap();
        // Only a part left, no joined file: still the reason, not silence.
        std::fs::write(meeting.path().join("me.2.m4a"), []).unwrap();
        let jobs = Transcriptions::with_runner(
            models.path().into(),
            Arc::new(|_, _, _, _| panic!("must not run")),
            Arc::new(|_| {}),
        );
        let err = jobs
            .transcribe_after_stop(meeting.path().into(), MeetingLanguage::Auto)
            .unwrap_err();
        assert_eq!(err, transcribe::PARTS);
    }
}
