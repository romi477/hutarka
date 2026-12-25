//! One dictation at a time: record while the mode's key is double-tapped,
//! recognize with the local model, run the mode's prompt, paste.
//!
//! Key actions arrive on the key listener's thread and are handed to one
//! coordinator thread, so the listener never waits for the microphone.
//! Recognition and the prompt run on a thread of their own; every result
//! carries its dictation id and is dropped when that dictation was cancelled.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::{AppHandle, Manager};

use super::keys_tap;
use super::mode::Mode;
use super::trigger::Action;
use crate::journal::{self, DictationRecord, DictationStatus};
use crate::lookup::AppState;
use crate::recorder::Mic;
use crate::selection::{self, Target};
use hutarka_speech::{LocalEngine, SpeechEngine, SpeechError};

/// Dictations kept in memory for the menu.
const KEEP: usize = 20;
/// A loaded model is unloaded after this long without a dictation.
pub const IDLE_UNLOAD: Duration = Duration::from_secs(15 * 60);

/// What the feedback panel shows. Sent to the panel as is.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum PanelState {
    Hidden,
    Recording {
        mode: String,
        started_ms: u64,
    },
    Transcribing {
        mode: String,
    },
    Correcting {
        mode: String,
    },
    /// Pasted into the field: shown briefly.
    Pasted {
        mode: String,
    },
    /// Not pasted (no text field, the field changed, or no Accessibility):
    /// the panel offers the text. Never left on the clipboard by itself.
    NotPasted {
        mode: String,
        text: String,
    },
    Error {
        mode: String,
        message: String,
        /// The audio is kept: Retry recognition.
        retry: bool,
        /// The prompt failed: Paste raw / Copy raw.
        raw: bool,
        /// A button to settings: "speech", "microphone", "accessibility".
        settings: Option<String>,
    },
}

// One value lives for the whole app: the size difference costs nothing.
#[allow(clippy::large_enum_variant)]
enum Phase {
    Idle,
    Recording {
        id: u64,
        mode: Mode,
        mic: Mic,
        target: Option<Target>,
        started: Instant,
    },
    Processing {
        id: u64,
        mode_id: String,
    },
    /// Recognition failed; the audio waits for Retry recognition.
    Failed {
        id: u64,
        mode: Mode,
        pcm: Vec<f32>,
        target: Option<Target>,
    },
    /// The result of `id` is being pasted and written to History.
    Delivering {
        id: u64,
    },
    /// The prompt failed; the raw text waits for Paste raw / Copy raw.
    PromptFailed {
        raw: String,
        target: Option<Target>,
    },
}

/// Takes dictation `id` from Processing to Delivering: from here on its
/// result is pasted and written even if Esc comes now. False when `id` was
/// cancelled or replaced.
fn claim(phase: &mut Phase, id: u64) -> bool {
    if phase.processing_id() != Some(id) {
        return false;
    }
    *phase = Phase::Delivering { id };
    true
}

/// Everything that changes the dictation's phase, run one at a time on the
/// coordinator thread. The main thread (Tauri commands) only sends these,
/// so it never waits for the phase lock while the coordinator waits for it.
#[derive(Debug, Clone)]
pub enum Command {
    Key(Action),
    /// Retry recognition with the kept audio.
    Retry,
    /// Paste raw (`true`) or Copy raw after the prompt failed.
    Raw(bool),
    /// The text that was not pasted: Open in Editor (`true`) or Copy.
    NotPasted(bool),
    /// The mode is being deleted: cancel its dictation if one runs.
    CancelMode(String),
    /// Recording `id` reached the five-minute limit.
    LimitReached(u64),
    /// The microphone of recording `id` failed.
    MicLost(u64),
}

/// What a stopped recording leads to.
#[derive(Debug, PartialEq, Eq)]
enum StopOutcome {
    Process,
    /// The microphone failed mid-phrase: an error, never a pasted result;
    /// `retry` when some audio is there to recognize on request.
    MicLost {
        retry: bool,
    },
}

fn stop_outcome(interrupted: bool, samples: usize) -> StopOutcome {
    if interrupted {
        StopOutcome::MicLost { retry: samples > 0 }
    } else {
        StopOutcome::Process
    }
}

/// Is recording `id` the one running (`current` is its id, if any)?
fn is_recording(current: Option<u64>, id: u64) -> bool {
    current == Some(id)
}

impl Phase {
    /// The id a recognition or prompt result must carry to be used.
    fn recording_id(&self) -> Option<u64> {
        match self {
            Phase::Recording { id, .. } => Some(*id),
            _ => None,
        }
    }

    fn processing_id(&self) -> Option<u64> {
        match self {
            Phase::Processing { id, .. } => Some(*id),
            _ => None,
        }
    }
}

pub struct Dictation {
    phase: Mutex<Phase>,
    next_id: AtomicU64,
    last: Mutex<VecDeque<DictationRecord>>,
    engine: Arc<LocalEngine>,
    actions: OnceLock<Sender<Command>>,
}

impl Dictation {
    pub fn new(models_dir: std::path::PathBuf) -> Self {
        let last = journal::recent_dictations(&journal::journal_root(), 0, KEEP);
        Dictation {
            phase: Mutex::new(Phase::Idle),
            next_id: AtomicU64::new(1),
            last: Mutex::new(last.into()),
            engine: Arc::new(LocalEngine::new(models_dir)),
            actions: OnceLock::new(),
        }
    }

    /// The newest dictations, newest first.
    pub fn recent(&self) -> Vec<DictationRecord> {
        self.last
            .lock()
            .map(|l| l.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub fn unload_if_idle(&self) {
        self.engine.unload_if_idle(IDLE_UNLOAD);
    }
}

/// Paste only into the place the dictation started in, when both are known.
pub(crate) fn should_paste(start: Option<&Target>, now: Option<&Target>) -> bool {
    matches!((start, now), (Some(start), Some(now)) if start.same(now))
}

/// The text to paste, the text for History, and the error, from the raw
/// recognition and the prompt's outcome (`Ok(raw)` when there is no prompt).
/// `lowercase`: the dictionary whose written forms keep their capital, when a
/// lone word is to be lower-cased.
fn finish(
    raw: &str,
    llm: Result<String, String>,
    drop_final_period: bool,
    lowercase: Option<&hutarka_speech::Dictionary>,
) -> (Option<String>, String, Option<String>) {
    match llm {
        Ok(text) => {
            let text = if drop_final_period {
                hutarka_speech::without_final_period(&text)
            } else {
                text
            };
            let text = match lowercase {
                Some(dictionary) => {
                    hutarka_speech::lowercase_single_word(&text, |w| dictionary.writes(w))
                }
                None => text,
            };
            (Some(text.clone()), text, None)
        }
        Err(e) => (None, raw.to_string(), Some(e)),
    }
}

fn remember(last: &mut VecDeque<DictationRecord>, record: DictationRecord) {
    last.push_front(record);
    last.truncate(KEEP);
}

/// Starts the coordinator thread and returns the handler for the key
/// listener.
pub fn spawn(app: &AppHandle) -> impl Fn(Action) + Send + Sync + 'static {
    let (tx, rx) = mpsc::channel::<Command>();
    let handle = app.clone();
    std::thread::Builder::new()
        .name("dictation".into())
        .spawn(move || {
            for command in rx {
                run(&handle, command);
            }
        })
        .ok();
    let state = app.state::<Dictation>();
    let _ = state.actions.set(tx.clone());
    let tx = Mutex::new(tx);
    move |action| {
        if let Ok(tx) = tx.lock() {
            let _ = tx.send(Command::Key(action));
        }
    }
}

/// Sends a command to the coordinator thread (from the panel, Settings or
/// the recording limit).
pub fn send(app: &AppHandle, command: Command) {
    if let Some(tx) = app.state::<Dictation>().actions.get() {
        let _ = tx.send(command);
    }
}

/// `state` for the log: dictated text stays out of it.
fn for_log(state: &PanelState) -> String {
    match state {
        PanelState::NotPasted { mode, .. } => format!("NotPasted {{ mode: {mode:?} }}"),
        _ => format!("{state:?}"),
    }
}

fn show(app: &AppHandle, state: PanelState) {
    log::info!("dictation panel: {}", for_log(&state));
    super::feedback::apply(app, &state);
    crate::panel::show(app, state);
}

fn set_listener(recording_key: Option<u16>, busy: bool) {
    keys_tap::set_recording(recording_key);
    keys_tap::set_busy(busy);
}

fn run(app: &AppHandle, command: Command) {
    match command {
        Command::Key(Action::Start(key)) => start(app, key),
        Command::Key(Action::Stop) => stop(app, false),
        Command::Key(Action::Cancel) => cancel(app),
        Command::Retry => retry_recognition(app),
        Command::Raw(paste) => use_raw(app, paste),
        Command::NotPasted(edit) => use_not_pasted(app, edit),
        Command::CancelMode(id) => cancel_mode(app, &id),
        Command::LimitReached(id) | Command::MicLost(id) => {
            let running = app
                .state::<Dictation>()
                .phase
                .lock()
                .map(|p| p.recording_id())
                .unwrap_or(None);
            // A late signal of an earlier recording must not stop a new one.
            if is_recording(running, id) {
                stop(app, matches!(command, Command::MicLost(_)));
            }
        }
    }
}

fn start(app: &AppHandle, key: u16) {
    let dictation = app.state::<Dictation>();
    let Ok(mut phase) = dictation.phase.lock() else {
        return;
    };
    if matches!(
        *phase,
        Phase::Recording { .. } | Phase::Processing { .. } | Phase::Delivering { .. }
    ) {
        log::info!("dictation: trigger ignored, one is already running");
        return;
    }
    let settings = app.state::<AppState>().settings();
    let Some(mode) = settings
        .modes
        .into_iter()
        .find(|m| m.key.is_some_and(|k| k.key_code() == key))
    else {
        set_listener(None, false);
        return;
    };
    let models_dir = dictation_models_dir(app);
    if !crate::models::path_of(&models_dir, mode.model).is_file() {
        log::warn!("dictation: model {:?} is not downloaded", mode.model);
        // Busy while the error panel is up, so Esc closes it.
        set_listener(None, true);
        *phase = Phase::Idle;
        show(
            app,
            PanelState::Error {
                mode: mode.name.clone(),
                message: format!(
                    "{} is not downloaded",
                    crate::models::entry(mode.model).name
                ),
                retry: false,
                raw: false,
                settings: Some("speech".into()),
            },
        );
        return;
    }
    let id = dictation.next_id.fetch_add(1, Ordering::SeqCst);
    let target = Target::capture();
    let limit_app = app.clone();
    let lost_app = app.clone();
    let device = app.state::<AppState>().settings().microphone;
    let mic = match Mic::start(
        device.as_deref(),
        move || {
            log::info!("dictation {id}: five-minute limit reached");
            send(&limit_app, Command::LimitReached(id));
        },
        move || send(&lost_app, Command::MicLost(id)),
    ) {
        Ok(mic) => mic,
        Err(e) => {
            log::warn!("dictation {id}: {e}");
            set_listener(None, true);
            *phase = Phase::Idle;
            let settings = matches!(e, crate::recorder::RecordError::PermissionDenied)
                .then(|| "microphone".to_string());
            show(
                app,
                PanelState::Error {
                    mode: mode.name.clone(),
                    message: e.to_string(),
                    retry: false,
                    raw: false,
                    settings,
                },
            );
            return;
        }
    };
    log::info!("dictation {id}: recording, mode {}", mode.id);
    set_listener(Some(key), true);
    // Load the model while the user speaks.
    let engine = dictation.engine.clone();
    let model = mode.model;
    std::thread::spawn(move || engine.preload(model));
    show(
        app,
        PanelState::Recording {
            mode: mode.name.clone(),
            started_ms: chrono::Local::now().timestamp_millis() as u64,
        },
    );
    *phase = Phase::Recording {
        id,
        mode,
        mic,
        target,
        started: Instant::now(),
    };
}

/// Stops the recording; `lost` when the microphone is known to have failed.
fn stop(app: &AppHandle, lost: bool) {
    let stopped_at = Instant::now();
    let dictation = app.state::<Dictation>();
    let Ok(mut phase) = dictation.phase.lock() else {
        return;
    };
    let Phase::Recording {
        id,
        mode,
        mic,
        target,
        started,
    } = std::mem::replace(&mut *phase, Phase::Idle)
    else {
        return;
    };
    keys_tap::set_recording(None);
    let rec_ms = started.elapsed().as_millis() as u64;
    let recorded = match mic.stop() {
        Ok(recorded) => recorded,
        Err(e) => {
            log::warn!("dictation {id}: {e}");
            keys_tap::set_busy(true);
            show(
                app,
                PanelState::Error {
                    mode: mode.name.clone(),
                    message: e.to_string(),
                    retry: false,
                    raw: false,
                    settings: None,
                },
            );
            return;
        }
    };
    let pcm = recorded.samples;
    if let StopOutcome::MicLost { retry } = stop_outcome(lost || recorded.interrupted, pcm.len()) {
        log::warn!("dictation {id}: microphone lost after {rec_ms} ms");
        *phase = if retry {
            Phase::Failed {
                id,
                mode: mode.clone(),
                pcm,
                target,
            }
        } else {
            Phase::Idle
        };
        drop(phase);
        keys_tap::set_busy(true);
        show(
            app,
            PanelState::Error {
                mode: mode.name.clone(),
                message: "The microphone was disconnected; the recording stopped".into(),
                retry,
                raw: false,
                settings: None,
            },
        );
        return;
    }
    *phase = Phase::Processing {
        id,
        mode_id: mode.id.clone(),
    };
    drop(phase);
    show(
        app,
        PanelState::Transcribing {
            mode: mode.name.clone(),
        },
    );
    let handle = app.clone();
    std::thread::spawn(move || process(&handle, id, mode, pcm, target, stopped_at, rec_ms));
}

fn cancel(app: &AppHandle) {
    let dictation = app.state::<Dictation>();
    let Ok(mut phase) = dictation.phase.lock() else {
        return;
    };
    match std::mem::replace(&mut *phase, Phase::Idle) {
        Phase::Recording { id, mic, .. } => {
            mic.cancel();
            log::info!("dictation {id}: cancelled while recording");
        }
        Phase::Processing { id, .. } => log::info!("dictation {id}: cancelled"),
        Phase::Delivering { id } => log::info!("dictation {id}: already pasting, panel closed"),
        Phase::Failed { .. } | Phase::PromptFailed { .. } | Phase::Idle => {}
    }
    set_listener(None, false);
    show(app, PanelState::Hidden);
}

/// Cancels a running dictation of mode `mode_id` (the mode is being deleted).
fn cancel_mode(app: &AppHandle, mode_id: &str) {
    let running = app
        .state::<Dictation>()
        .phase
        .lock()
        .map(|p| match &*p {
            Phase::Recording { mode, .. } => mode.id == mode_id,
            Phase::Processing { mode_id: m, .. } => m == mode_id,
            _ => false,
        })
        .unwrap_or(false);
    if running {
        cancel(app);
    }
}

/// Retry recognition after it failed, with the kept audio.
fn retry_recognition(app: &AppHandle) {
    let dictation = app.state::<Dictation>();
    let Ok(mut phase) = dictation.phase.lock() else {
        return;
    };
    let Phase::Failed {
        id,
        mode,
        pcm,
        target,
    } = std::mem::replace(&mut *phase, Phase::Idle)
    else {
        return;
    };
    *phase = Phase::Processing {
        id,
        mode_id: mode.id.clone(),
    };
    drop(phase);
    keys_tap::set_busy(true);
    show(
        app,
        PanelState::Transcribing {
            mode: mode.name.clone(),
        },
    );
    let rec_ms = (pcm.len() as u64 * 1000) / crate::recorder::RATE as u64;
    let handle = app.clone();
    std::thread::spawn(move || process(&handle, id, mode, pcm, target, Instant::now(), rec_ms));
}

/// Paste raw / Copy raw after the prompt failed.
fn use_raw(app: &AppHandle, paste: bool) {
    let dictation = app.state::<Dictation>();
    let Ok(mut phase) = dictation.phase.lock() else {
        return;
    };
    let Phase::PromptFailed { raw, target } = std::mem::replace(&mut *phase, Phase::Idle) else {
        return;
    };
    drop(phase);
    let delivered = if paste {
        deliver(app, &raw, target.as_ref())
    } else {
        crate::paste::copy_text(app, &raw).map(|()| true)
    };
    // Whatever panel stays up, Esc closes it.
    keys_tap::set_busy(!matches!(delivered, Ok(true)));
    match delivered {
        Ok(true) => show(app, PanelState::Hidden),
        Ok(false) => show(
            app,
            PanelState::NotPasted {
                mode: String::new(),
                text: raw,
            },
        ),
        Err(e) => {
            log::error!("dictation: {e}");
            show(
                app,
                PanelState::Error {
                    mode: String::new(),
                    message: e,
                    retry: false,
                    raw: false,
                    settings: None,
                },
            );
        }
    }
}

/// Copy / Open in Editor of the text that was not pasted; the panel closes.
fn use_not_pasted(app: &AppHandle, edit: bool) {
    let PanelState::NotPasted { mode, text } = crate::panel::snapshot() else {
        return;
    };
    if !edit && let Err(e) = crate::paste::copy_text(app, &text) {
        log::error!("dictation: {e}");
        show(
            app,
            PanelState::Error {
                mode,
                message: e,
                retry: false,
                raw: false,
                settings: None,
            },
        );
        return;
    }
    keys_tap::set_busy(false);
    show(app, PanelState::Hidden);
    if edit {
        crate::lookup::edit(app, text);
    }
}

fn dictation_models_dir(app: &AppHandle) -> std::path::PathBuf {
    app.path()
        .app_data_dir()
        .map(|d| d.join("models"))
        .unwrap_or_default()
}

/// Is `id` still the dictation being processed?
fn current(app: &AppHandle, id: u64) -> bool {
    app.state::<Dictation>()
        .phase
        .lock()
        .map(|p| p.processing_id() == Some(id))
        .unwrap_or(false)
}

/// Pastes `text` when `target` is still where the cursor is; the clipboard
/// is given back afterwards. True when pasted; otherwise nothing changes
/// (the panel offers the text, and the menu's Open Dictation keeps it).
fn deliver(app: &AppHandle, text: &str, target: Option<&Target>) -> Result<bool, String> {
    const MOVED: &str = "the target is no longer in front";
    let now = Target::capture();
    if target.is_some() && selection::accessibility_trusted() && should_paste(target, now.as_ref())
    {
        crate::popup::step_aside(app);
        // Asked with the popup away: some apps report their field only then.
        if Target::capture().is_some_and(|now| now.takes_no_text()) {
            return Ok(false);
        }
        // Checked again with the clipboard ours: waiting for it (an earlier
        // paste putting the clipboard back) leaves time to switch apps.
        let still_there = || {
            if should_paste(target, Target::capture().as_ref()) {
                Ok(())
            } else {
                Err(MOVED.to_owned())
            }
        };
        match crate::paste::paste_checked(app, text, still_there) {
            Ok(()) => Ok(true),
            Err(e) if e == MOVED => Ok(false),
            Err(e) => Err(e),
        }
    } else {
        if let (Some(start), Some(now)) = (target, now.as_ref())
            && (start.window_unknown() || now.window_unknown())
        {
            log::warn!("dictation: the app did not report its front window; not pasted");
        }
        Ok(false)
    }
}

fn process(
    app: &AppHandle,
    id: u64,
    mode: Mode,
    pcm: Vec<f32>,
    target: Option<Target>,
    stopped_at: Instant,
    rec_ms: u64,
) {
    let dictation = app.state::<Dictation>();
    let engine = dictation.engine.clone();
    let model_was_loaded = engine.is_loaded(mode.model);
    let asr_started = Instant::now();
    let recognized =
        engine.transcribe(mode.model, pcm.clone(), Some(mode.language.code()), &|| {
            !current(app, id)
        });
    let asr_ms = asr_started.elapsed().as_millis() as u64;
    if !current(app, id) {
        log::info!("dictation {id}: late recognition result dropped");
        return;
    }
    let heard = match recognized {
        Ok(segments) => hutarka_speech::join_text(&segments),
        Err(e) => {
            log::warn!("dictation {id}: recognition failed after {asr_ms} ms: {e}");
            let empty = matches!(e, SpeechError::Empty);
            let missing = matches!(e, SpeechError::ModelMissing(_));
            let Ok(mut phase) = dictation.phase.lock() else {
                return;
            };
            // Cancelled meanwhile, or a new dictation began: leave it alone.
            if phase.processing_id() != Some(id) {
                return;
            }
            *phase = if empty || missing {
                Phase::Idle
            } else {
                Phase::Failed {
                    id,
                    mode: mode.clone(),
                    pcm,
                    target,
                }
            };
            drop(phase);
            // An error panel is up either way: Esc closes it.
            keys_tap::set_busy(true);
            show(
                app,
                PanelState::Error {
                    mode: mode.name.clone(),
                    message: e.to_string(),
                    retry: !(empty || missing),
                    raw: false,
                    settings: missing.then(|| "speech".to_string()),
                },
            );
            return;
        }
    };
    log::info!(
        "dictation {id}: recognized {} chars in {asr_ms} ms (model {}loaded)",
        heard.chars().count(),
        if model_was_loaded { "" } else { "not " }
    );

    let dictionary = app
        .state::<Arc<crate::dictionary::DictionaryFile>>()
        .current();
    let raw = dictionary.apply(&heard);
    let (llm, llm_ms) = match &mode.prompt {
        None => (Ok(raw.clone()), None),
        Some(prompt) => {
            show(
                app,
                PanelState::Correcting {
                    mode: mode.name.clone(),
                },
            );
            let started = Instant::now();
            let block = hutarka_speech::prompt_block(&dictionary.found(&heard));
            let out = run_prompt(app, prompt, &raw, block.as_deref());
            (out, Some(started.elapsed().as_millis() as u64))
        }
    };
    let claimed = dictation
        .phase
        .lock()
        .map(|mut p| claim(&mut p, id))
        .unwrap_or(false);
    if !claimed {
        log::info!("dictation {id}: late prompt result dropped");
        return;
    }
    let settings = app.state::<AppState>().settings();
    let (paste, text, error) = finish(
        &raw,
        llm,
        settings.drop_final_period,
        settings.lowercase_single_word.then_some(&*dictionary),
    );
    let mut pasted = false;
    let mut deliver_error = None;
    if let Some(final_text) = &paste {
        match deliver(app, final_text, target.as_ref()) {
            Ok(p) => pasted = p,
            Err(e) => deliver_error = Some(e),
        }
    }
    let stop_to_paste_ms = stopped_at.elapsed().as_millis() as u64;
    let error = error.or(deliver_error);
    log::info!(
        "dictation {id}: rec {rec_ms} ms, asr {asr_ms} ms, llm {llm_ms:?} ms, stop to paste \
         {stop_to_paste_ms} ms, warm {model_was_loaded}, pasted {pasted}"
    );
    let record = DictationRecord {
        ts: chrono::Local::now().to_rfc3339(),
        kind: "dictation".into(),
        status: if error.is_some() {
            DictationStatus::Error
        } else {
            DictationStatus::Ok
        },
        mode: mode.name.clone(),
        language: mode.language,
        raw: heard,
        text,
        model: serde_json::to_value(mode.model)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        llm_model: mode.prompt.as_ref().map(|p| p.model.clone()),
        rec_ms,
        asr_ms,
        llm_ms,
        stop_to_paste_ms,
        model_was_loaded,
        error: error.clone(),
    };
    if let Err(e) = journal::append_dictation(
        &journal::journal_root(),
        &record,
        chrono::Local::now().date_naive(),
    ) {
        log::error!("cannot write the dictation journal: {e}");
    }
    if let Ok(mut last) = dictation.last.lock() {
        remember(&mut last, record);
    }
    crate::tray::refresh(app);
    let Ok(mut phase) = dictation.phase.lock() else {
        return;
    };
    // Esc while pasting closed the panel: nothing left to show.
    if !matches!(*phase, Phase::Delivering { id: d } if d == id) {
        return;
    }
    match (&paste, error) {
        (None, Some(message)) => {
            *phase = Phase::PromptFailed { raw, target };
            drop(phase);
            let settings = crate::llm_text::is_key_problem(&message).then(|| "general".to_string());
            show(
                app,
                PanelState::Error {
                    mode: mode.name.clone(),
                    message,
                    retry: false,
                    raw: true,
                    settings,
                },
            );
        }
        (_, Some(message)) => {
            *phase = Phase::Idle;
            drop(phase);
            keys_tap::set_busy(true);
            show(
                app,
                PanelState::Error {
                    mode: mode.name.clone(),
                    message,
                    retry: false,
                    raw: false,
                    settings: None,
                },
            );
        }
        (_, None) => {
            *phase = Phase::Idle;
            drop(phase);
            // Not pasted: the panel is up and Esc closes it.
            keys_tap::set_busy(!pasted);
            show(
                app,
                if pasted {
                    PanelState::Pasted {
                        mode: mode.name.clone(),
                    }
                } else {
                    PanelState::NotPasted {
                        mode: mode.name.clone(),
                        text: paste.unwrap_or_default(),
                    }
                },
            );
        }
    }
}

/// Take the single marked result. A missing or ambiguous result takes the
/// existing prompt-error path, where the raw transcript is still available.
fn dictation_result(answer: &str) -> Result<String, String> {
    const OPEN: &str = "<hutarka_result>";
    const CLOSE: &str = "</hutarka_result>";
    let invalid = || "The model did not return a single marked dictation result".to_owned();
    let (_, block) = answer.split_once(OPEN).ok_or_else(invalid)?;
    let (text, rest) = block.split_once(CLOSE).ok_or_else(invalid)?;
    let text = text.trim();
    if text.is_empty() || text.contains(OPEN) || rest.contains(OPEN) {
        return Err(invalid());
    }
    Ok(text.to_owned())
}

/// One request with the mode's prompt and a shared output format.
fn run_prompt(
    app: &AppHandle,
    prompt: &crate::settings::PromptSpec,
    raw: &str,
    dictionary_block: Option<&str>,
) -> Result<String, String> {
    let state = app.state::<AppState>();
    let key = state.settings().api_key.trim().to_string();
    if key.is_empty() {
        return Err(crate::llm_text::NO_KEY.into());
    }
    let client = state
        .client_for(&key)
        .map_err(|e| crate::llm_text::describe(&e))?;
    let mut system = prompt.system.clone();
    if let Some(block) = dictionary_block {
        system.push_str("\n\n");
        system.push_str(block);
    }
    system.push_str("\n\n");
    system.push_str(crate::settings::dictation_output_format());
    let mut req = hutarka_llm::Request::new(&prompt.model, system, raw);
    req.effort = prompt.effort;
    tauri::async_runtime::block_on(client.complete(&req))
        .map_err(|e| {
            log::warn!("dictation request: {e}");
            crate::llm_text::describe(&e)
        })
        .and_then(|answer| dictation_result(&answer))
}

#[tauri::command]
pub fn cancel_dictation(app: AppHandle) {
    send(&app, Command::Key(Action::Cancel));
}

#[tauri::command]
pub fn retry_dictation(app: AppHandle) {
    send(&app, Command::Retry);
}

#[tauri::command]
pub fn paste_raw(app: AppHandle) {
    send(&app, Command::Raw(true));
}

#[tauri::command]
pub fn copy_raw(app: AppHandle) {
    send(&app, Command::Raw(false));
}

#[tauri::command]
pub fn copy_not_pasted(app: AppHandle) {
    send(&app, Command::NotPasted(false));
}

#[tauri::command]
pub fn edit_not_pasted(app: AppHandle) {
    send(&app, Command::NotPasted(true));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translator::Lang;

    fn record(text: &str) -> DictationRecord {
        DictationRecord {
            ts: String::new(),
            kind: "dictation".into(),
            status: DictationStatus::Ok,
            mode: "Russian".into(),
            language: Lang::Ru,
            raw: text.into(),
            text: text.into(),
            model: String::new(),
            llm_model: None,
            rec_ms: 0,
            asr_ms: 0,
            llm_ms: None,
            stop_to_paste_ms: 0,
            model_was_loaded: false,
            error: None,
        }
    }

    #[test]
    fn dictation_extracts_only_the_final_text() {
        let answer = "First draft.\n\nWait, I need to correct that.\n\n<hutarka_result>\nВ этот класс нужно добавить properties из pending.\n</hutarka_result>\nSelf-check complete.";
        assert_eq!(
            dictation_result(answer).as_deref(),
            Ok("В этот класс нужно добавить properties из pending.")
        );
    }

    #[test]
    fn dictation_rejects_missing_empty_or_ambiguous_results() {
        for answer in [
            "Wait, let me redo it.",
            "<hutarka_result>Unfinished",
            "<hutarka_result>  </hutarka_result>",
            "<hutarka_result>First</hutarka_result><hutarka_result>Second</hutarka_result>",
        ] {
            assert!(dictation_result(answer).is_err(), "{answer}");
        }
    }

    #[test]
    fn dictated_text_stays_out_of_the_log() {
        let line = for_log(&PanelState::NotPasted {
            mode: "Russian".into(),
            text: "secret words".into(),
        });
        assert!(line.contains("Russian"));
        assert!(!line.contains("secret"));
    }

    #[test]
    fn should_paste_needs_both_targets_and_the_same_place() {
        // Pid 0 never matches the made-up targets; capture is not used here.
        let a = Target::for_test(10, Some(1), Some(100));
        let b = Target::for_test(10, Some(1), Some(100));
        let moved = Target::for_test(10, Some(1), Some(101));
        assert!(should_paste(Some(&a), Some(&b)));
        assert!(!should_paste(Some(&a), Some(&moved)));
        assert!(!should_paste(None, Some(&b)));
        assert!(!should_paste(Some(&a), None));
        assert!(!should_paste(None, None));
    }

    #[test]
    fn late_result_of_cancelled_dictation_is_dropped() {
        let running = Phase::Processing {
            id: 7,
            mode_id: "russian".into(),
        };
        assert_eq!(running.processing_id(), Some(7));
        // Cancelled: back to Idle, so dictation 7's result has no home.
        assert_eq!(Phase::Idle.processing_id(), None);
        let next = Phase::Processing {
            id: 8,
            mode_id: "russian".into(),
        };
        assert_ne!(next.processing_id(), Some(7));
    }

    #[test]
    fn claim_takes_only_its_own_processing_dictation() {
        let mut phase = Phase::Processing {
            id: 7,
            mode_id: "russian".into(),
        };
        assert!(!claim(&mut phase, 6));
        assert!(claim(&mut phase, 7));
        assert!(matches!(phase, Phase::Delivering { id: 7 }));
        // Claimed once: a second claim (or a cancelled one) gets nothing.
        assert!(!claim(&mut phase, 7));
        assert!(!claim(&mut Phase::Idle, 7));
    }

    #[test]
    fn last_keeps_twenty_newest() {
        let mut last = VecDeque::new();
        for i in 0..25 {
            remember(&mut last, record(&i.to_string()));
        }
        assert_eq!(last.len(), 20);
        assert_eq!(last.front().map(|r| r.text.as_str()), Some("24"));
        assert_eq!(last.back().map(|r| r.text.as_str()), Some("5"));
    }

    #[test]
    fn prompt_failure_keeps_raw_for_history() {
        let (paste, text, error) = finish("привет мир", Err("timeout".into()), true, None);
        assert_eq!(paste, None);
        assert_eq!(text, "привет мир");
        assert_eq!(error.as_deref(), Some("timeout"));

        let (paste, text, error) = finish("привет мир", Ok("Привет, мир.".into()), false, None);
        assert_eq!(paste.as_deref(), Some("Привет, мир."));
        assert_eq!(text, "Привет, мир.");
        assert_eq!(error, None);

        let (paste, text, _) = finish("привет мир", Ok("Привет, мир.".into()), true, None);
        assert_eq!(paste.as_deref(), Some("Привет, мир"));
        assert_eq!(text, "Привет, мир");
    }

    #[test]
    fn microphone_lost_mid_recording_is_an_error_not_a_result() {
        assert_eq!(stop_outcome(false, 16_000), StopOutcome::Process);
        // Lost with audio: Retry recognition can use what was recorded.
        assert_eq!(
            stop_outcome(true, 16_000),
            StopOutcome::MicLost { retry: true }
        );
        assert_eq!(stop_outcome(true, 0), StopOutcome::MicLost { retry: false });
    }

    #[test]
    fn only_the_running_recording_reacts_to_its_limit_or_loss() {
        assert!(is_recording(Some(7), 7));
        assert!(!is_recording(Some(8), 7));
        assert!(!is_recording(None, 7));
    }
}
