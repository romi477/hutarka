//! FIFO for finished meeting transcriptions. Closing the window leaves jobs running.
use crate::{
    meeting::{
        Meetings, live_model,
        transcribe::{self, Progress},
    },
    meeting_history::folder_in,
    settings::MeetingLanguage,
};
use hutarka_speech::{LocalEngine, ModelId, catalog};
use serde::Serialize;
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
};
use tauri::{AppHandle, Emitter, State};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JobStatus {
    pub folder: String,
    pub state: &'static str,
    pub progress: Option<Progress>,
    pub error: Option<String>,
}

struct Job {
    dir: PathBuf,
    model: ModelId,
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
}

impl Queue {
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

type Runner = dyn Fn(&Path, ModelId, &dyn Fn() -> bool, &dyn Fn(Progress)) -> Result<usize, String>
    + Send
    + Sync;
type Emit = dyn Fn(JobStatus) + Send + Sync;

#[derive(Clone)]
pub struct Transcriptions {
    models: PathBuf,
    queue: Arc<Mutex<Queue>>,
    submission: Arc<Mutex<()>>,
    runner: Arc<Runner>,
    emit: Arc<Emit>,
}

impl Transcriptions {
    pub fn new(app: AppHandle, models_dir: PathBuf) -> Self {
        let models = models_dir.clone();
        Self::with_runner(
            models_dir,
            Arc::new(move |dir, model, cancelled, progress| {
                let local = transcribe::Local {
                    engine: LocalEngine::new(models.clone()),
                    model,
                    cancelled,
                };
                transcribe::run(dir, &local, cancelled, progress)
            }),
            Arc::new(move |s| {
                if let Err(e) = app.emit("meeting:transcribe", s) {
                    log::warn!("meeting:transcribe: {e}");
                }
            }),
        )
    }

    fn with_runner(models: PathBuf, runner: Arc<Runner>, emit: Arc<Emit>) -> Self {
        Self {
            models,
            queue: Default::default(),
            submission: Default::default(),
            runner,
            emit,
        }
    }

    pub fn status(&self, dir: &Path) -> Option<JobStatus> {
        self.queue
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .status(dir)
    }

    pub fn while_idle<T>(
        &self,
        dir: &Path,
        rename: impl FnOnce() -> Result<T, String>,
    ) -> Result<T, String> {
        let _submission = self.submission.lock().map_err(|e| e.to_string())?;
        if self.status(dir).is_some() {
            return Err("Wait for the transcription to finish".into());
        }
        rename()
    }

    fn enqueue(&self, dir: PathBuf, model: ModelId) -> Result<(), String> {
        let mut q = self.queue.lock().map_err(|e| e.to_string())?;
        if q.status(&dir).is_some() {
            return Ok(());
        }
        let job = Arc::new(Job {
            dir,
            model,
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
                let failed = q.running.take().map(|(job, _)| JobStatus {
                    error: Some(e.to_string()),
                    ..job.status("failed")
                });
                if let Some(status) = failed {
                    (self.emit)(status);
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
            log::info!(
                "transcribing {} with {}",
                job.dir.display(),
                catalog::entry(job.model).name
            );
            let started = std::time::Instant::now();
            let result = (self.runner)(&job.dir, job.model, &cancelled, &|progress| {
                let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((_, status)) = &mut queue.running {
                    status.progress = Some(progress);
                    (self.emit)(status.clone());
                }
            });
            let took = started.elapsed().as_secs_f64();
            match &result {
                Ok(rows) => log::info!("transcribed {rows} lines in {took:.1} s"),
                Err(e) => log::warn!("transcription ended after {took:.1} s: {e}"),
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
            (self.emit)(status);
            let Some(next) = queue.waiting.pop_front() else {
                return;
            };
            self.activate(&mut queue, &next);
            job = next;
        }
    }

    fn cancel(&self, dir: &Path) {
        let mut queue = self.queue.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((job, _)) = &queue.running
            && job.dir == dir
        {
            job.cancel.store(true, Ordering::Release);
        } else if let Some(i) = queue.waiting.iter().position(|j| j.dir == dir)
            && let Some(job) = queue.waiting.remove(i)
        {
            (self.emit)(job.status("cancelled"));
        }
    }
}

#[tauri::command]
pub fn meeting_transcribe(
    folder: String,
    language: MeetingLanguage,
    jobs: State<'_, Transcriptions>,
    meetings: State<'_, Meetings>,
    translations: State<'_, crate::translations::Translations>,
) -> Result<(), String> {
    let _submission = jobs.submission.lock().map_err(|e| e.to_string())?;
    let dir = folder_in(meetings.root(), &folder)?;
    if meetings.status().dir.as_deref() == Some(&dir) {
        return Err("Stop the recording first".into());
    }
    let model = live_model(language);
    if !catalog::path_of(&jobs.models, model).is_file() {
        return Err(format!(
            "Transcribe needs {}: download it in Settings › Speech",
            catalog::entry(model).name
        ));
    }
    translations.forget(&dir, transcribe::FILE);
    jobs.enqueue(dir, model)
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
            jobs.enqueue(name.into(), MODEL).unwrap();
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
        jobs.enqueue("A".into(), MODEL).unwrap();
        event(&events, "A", "running");
        jobs.cancel(Path::new("A"));
        tx.send(()).unwrap();
        event(&events, "A", "cancelled");
        assert!(jobs.status(Path::new("A")).is_none());
    }
}
