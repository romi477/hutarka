//! The Correct button's worker: one meeting at a time on its own thread. It
//! listens to the meeting once more with Parakeet Ultra (when that model is
//! downloaded), then sends the lines to the model in batches
//! (`meeting::correction`) and announces progress to the meeting window as
//! `meeting:correction`.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use hutarka_llm::Request;
use hutarka_speech::{Dictionary, LocalEngine, ModelId, Segment, catalog};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::dictionary::DictionaryFile;
use crate::lookup::AppState;
use crate::meeting::protocol::Track;
use crate::meeting::{correction, folders, name, transcribe};
use crate::windows;

/// A batch of 40 lines answers in about 1.5k tokens; this leaves room.
const MAX_TOKENS: u32 = 8192;
pub const NO_KEY: &str = crate::llm_text::NO_KEY;

/// What the window shows of a correction.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CorrectionStatus {
    pub folder: String,
    /// `live` or `transcript`: the text being corrected.
    pub source: &'static str,
    /// `waiting`, `running`, `done`, `failed` or `cancelled`.
    pub state: &'static str,
    /// Batches done of the total; the total is 0 until the lines are counted.
    pub done: usize,
    pub total: usize,
    /// Lines that changed, once done.
    pub changed: Option<usize>,
    pub error: Option<String>,
}

struct Job {
    dir: PathBuf,
    source_file: &'static str,
    cancel: AtomicBool,
}

impl Job {
    fn status(&self, state: &'static str) -> CorrectionStatus {
        CorrectionStatus {
            folder: self
                .dir
                .file_name()
                .map(|f| f.to_string_lossy().into_owned())
                .unwrap_or_default(),
            source: if self.source_file == transcribe::FILE {
                "transcript"
            } else {
                "live"
            },
            state,
            done: 0,
            total: 0,
            changed: None,
            error: None,
        }
    }
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Arc<Job>>,
    running: Option<(Arc<Job>, CorrectionStatus)>,
}

type Emit = dyn Fn(CorrectionStatus) + Send + Sync;

pub struct Corrections {
    queue: Arc<(Mutex<Queue>, Condvar)>,
    emit: Arc<Emit>,
}

impl Corrections {
    pub fn new(app: AppHandle, models: PathBuf) -> Self {
        let emitter = app.clone();
        let emit: Arc<Emit> = Arc::new(move |s: CorrectionStatus| {
            if let Err(e) = emitter.emit_to(windows::LIVE, "meeting:correction", s) {
                log::warn!("meeting:correction: {e}");
            }
        });
        let this = Corrections {
            queue: Default::default(),
            emit: emit.clone(),
        };
        let queue = this.queue.clone();
        std::thread::spawn(move || work(&app, &models, &queue, &*emit));
        this
    }

    /// Queues a correction of one transcript file. The same one already
    /// waiting or running is left alone; the other text of the meeting is an
    /// error (one pass per meeting at a time).
    pub fn start(&self, dir: PathBuf, source_file: &'static str) -> Result<(), String> {
        let (lock, wake) = &*self.queue;
        let mut q = lock.lock().map_err(|e| e.to_string())?;
        if let Some(job) = q
            .running
            .iter()
            .map(|(j, _)| j)
            .chain(q.waiting.iter())
            .find(|j| j.dir == dir)
        {
            return if job.source_file == source_file {
                Ok(())
            } else {
                Err(
                    "The other text of this meeting is being corrected: wait for it or cancel it"
                        .into(),
                )
            };
        }
        let job = Arc::new(Job {
            dir,
            source_file,
            cancel: AtomicBool::new(false),
        });
        (self.emit)(job.status("waiting"));
        q.waiting.push_back(job);
        wake.notify_one();
        Ok(())
    }

    /// Stops the meeting's correction: a waiting one is dropped, a running
    /// one stops before its next request. What was saved stays.
    pub fn cancel(&self, dir: &Path) {
        let Ok(mut q) = self.queue.0.lock() else {
            return;
        };
        if let Some((job, _)) = &q.running
            && job.dir == dir
        {
            job.cancel.store(true, Ordering::SeqCst);
        }
        let dropped: Vec<_> = q.waiting.iter().filter(|j| j.dir == dir).cloned().collect();
        q.waiting.retain(|j| j.dir != dir);
        for job in dropped {
            (self.emit)(job.status("cancelled"));
        }
    }

    /// The meeting's waiting or running correction.
    pub fn status(&self, dir: &Path) -> Option<CorrectionStatus> {
        let q = self.queue.0.lock().ok()?;
        if let Some((job, status)) = &q.running
            && job.dir == dir
        {
            return Some(status.clone());
        }
        q.waiting
            .iter()
            .find(|j| j.dir == dir)
            .map(|j| j.status("waiting"))
    }
}

fn work(app: &AppHandle, models: &Path, queue: &(Mutex<Queue>, Condvar), emit: &Emit) {
    let (lock, wake) = queue;
    loop {
        let job = {
            let Ok(mut q) = lock.lock() else { return };
            loop {
                if let Some(job) = q.waiting.pop_front() {
                    q.running = Some((job.clone(), job.status("running")));
                    break job;
                }
                q = match wake.wait(q) {
                    Ok(q) => q,
                    Err(_) => return,
                };
            }
        };
        emit(job.status("running"));
        let progress = |done: usize, total: usize| {
            let mut status = job.status("running");
            status.done = done;
            status.total = total;
            if let Ok(mut q) = lock.lock()
                && let Some((_, current)) = q.running.as_mut()
            {
                *current = status.clone();
            }
            emit(status);
        };
        let outcome = run(app, models, &job, &progress);
        let mut last = match &outcome {
            Ok(changed) => {
                let mut s = job.status("done");
                s.changed = Some(*changed);
                s
            }
            Err(e) if e == "cancelled" => job.status("cancelled"),
            Err(e) => {
                log::warn!("correction of {}: {e}", job.dir.display());
                let mut s = job.status("failed");
                s.error = Some(e.clone());
                s
            }
        };
        if let Ok(mut q) = lock.lock()
            && let Some((_, status)) = q.running.take()
        {
            last.done = status.done;
            last.total = status.total;
        }
        emit(last);
        crate::live_window::settle_folder(app, &job.dir);
    }
}

fn run(
    app: &AppHandle,
    models: &Path,
    job: &Job,
    progress: &dyn Fn(usize, usize),
) -> Result<usize, String> {
    let state = app.state::<AppState>();
    let settings = state.settings();
    let key = settings.api_key.trim().to_string();
    if key.is_empty() {
        return Err(NO_KEY.into());
    }
    let client = state.client_for(&key).map_err(describe_error)?;
    let cancelled = || job.cancel.load(Ordering::SeqCst);
    let dictionary = app.state::<Arc<DictionaryFile>>().current();
    let second = second_opinion(models, &job.dir, &dictionary, &cancelled)?;
    let prompt = settings.prompts.correction.clone();
    let mut complete = |text: String| -> Result<String, String> {
        let mut req = Request::new(prompt.model.clone(), prompt.system.clone(), text);
        req.effort = prompt.effort;
        req.max_tokens = MAX_TOKENS;
        tauri::async_runtime::block_on(client.complete(&req)).map_err(describe_error)
    };
    let topic = name::topic(&job.dir);
    let terms = dictionary.terms();
    let hints = correction::Hints {
        topic: topic.as_deref(),
        terms: &terms,
        second: &second,
    };
    correction::pass(
        &job.dir,
        job.source_file,
        &hints,
        &cancelled,
        &mut complete,
        progress,
    )
}

/// What Parakeet Ultra hears in the meeting, as a hint of what garbled words
/// were. Nothing when the model is not downloaded, the recording parts are
/// not joined or the recognition fails (the pass goes on without it); only
/// a cancel is an error.
fn second_opinion(
    models: &Path,
    dir: &Path,
    dictionary: &Dictionary,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<(Track, Segment)>, String> {
    if !catalog::path_of(models, ModelId::ParakeetUltra).is_file() || folders::has_parts(dir) {
        return Ok(vec![]);
    }
    let local = transcribe::Local {
        engine: LocalEngine::new(models.to_path_buf()),
        model: ModelId::ParakeetUltra,
        cancelled,
    };
    match transcribe::recognize_rows(dir, &local, dictionary, cancelled, &|_| {}) {
        Err(e) if e == "cancelled" => Err(e),
        Err(e) => {
            log::warn!("second recognizer for {}: {e}", dir.display());
            Ok(vec![])
        }
        Ok(rows) => Ok(rows),
    }
}

fn describe_error(e: hutarka_llm::Error) -> String {
    log::warn!("correction request: {e}");
    crate::llm_text::describe(&e)
}
