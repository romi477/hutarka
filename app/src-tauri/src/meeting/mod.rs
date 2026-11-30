//! Meeting recording: runs the `yogurt-audio` helper into a folder under
//! `~/Hutarka/meetings`, with a live transcript when asked.

pub mod folders;
pub mod live;
pub mod name;
pub mod protocol;
pub mod session;
pub mod transcribe;
pub mod translation;

use std::path::PathBuf;
use std::sync::Arc;

use hutarka_speech::{LocalEngine, ModelId, Segment, SpeechEngine, SpeechError, catalog};
use tauri::{AppHandle, Manager};

use crate::settings::MeetingLanguage;

pub use session::{LiveFactory, Meetings, Mode, State, Status, elapsed_label};

/// A live meeting's recognizer in its own worker process; the worker exits
/// when the meeting's transcript is done with it. Each piece goes to the
/// model of the Meeting language at that moment, so changing it mid-meeting
/// applies from the next piece (the worker swaps the model, ~1 s).
struct Local {
    engine: LocalEngine,
    language: Arc<dyn Fn() -> MeetingLanguage + Send + Sync>,
}

impl Local {
    fn model(&self) -> ModelId {
        live_model((self.language)())
    }
}

impl live::Transcriber for Local {
    fn transcribe(&self, pcm: Vec<f32>) -> Result<Vec<Segment>, String> {
        match self.engine.transcribe(self.model(), pcm, None, &|| false) {
            Ok(segments) => Ok(segments),
            Err(SpeechError::Empty) => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// The model live meetings recognize with, for the Meeting language
/// (Settings › Audio capture, and the Live window).
pub fn live_model(language: MeetingLanguage) -> ModelId {
    match language {
        MeetingLanguage::Auto => ModelId::ParakeetUltra,
        MeetingLanguage::Russian => ModelId::GigaamV3E2eRnnt,
    }
}

/// Whether the Meeting language's model is downloaded; the error says
/// which one to download.
pub fn live_model_ready(
    models_dir: &std::path::Path,
    language: MeetingLanguage,
) -> Result<(), String> {
    let model = live_model(language);
    if catalog::path_of(models_dir, model).is_file() {
        Ok(())
    } else {
        Err(format!(
            "Live transcript needs {}: download it in Settings › Speech",
            catalog::entry(model).name
        ))
    }
}

/// Live meetings recognize with the Meeting language's model, apart from
/// dictation's engine. A recording starts only when that model is there.
pub fn live_factory(
    models_dir: PathBuf,
    language: impl Fn() -> MeetingLanguage + Send + Sync + 'static,
) -> LiveFactory {
    let language: Arc<dyn Fn() -> MeetingLanguage + Send + Sync> = Arc::new(language);
    Box::new(move |_dir| {
        let model = live_model(language());
        live_model_ready(&models_dir, language())?;
        let engine = Arc::new(Local {
            engine: LocalEngine::new(models_dir.clone()),
            language: language.clone(),
        });
        let warm = engine.clone();
        std::thread::spawn(move || warm.engine.preload(model));
        Ok(engine)
    })
}

/// The recorder: next to the app's binary (Tauri puts the sidecar in
/// `Contents/MacOS`), or where `build.rs` compiled it (`cargo run`).
pub fn helper_path() -> PathBuf {
    if let Some(beside) = std::env::current_exe()
        .ok()
        .map(|exe| exe.with_file_name("yogurt-audio"))
        && beside.is_file()
    {
        return beside;
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("binaries/yogurt-audio-aarch64-apple-darwin")
}

/// `~/Hutarka/meetings`.
pub fn meetings_root() -> PathBuf {
    crate::journal::journal_root().join("meetings")
}

pub fn is_recording(app: &AppHandle) -> bool {
    state(app) != State::Idle
}

pub fn state(app: &AppHandle) -> State {
    app.try_state::<Meetings>()
        .map_or(State::Idle, |m| m.status().state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_language_change_reaches_the_next_piece() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let russian = Arc::new(AtomicBool::new(false));
        let flag = russian.clone();
        let local = Local {
            engine: LocalEngine::new(PathBuf::from("/nonexistent")),
            language: Arc::new(move || {
                if flag.load(Ordering::SeqCst) {
                    MeetingLanguage::Russian
                } else {
                    MeetingLanguage::Auto
                }
            }),
        };
        assert_eq!(local.model(), ModelId::ParakeetUltra);
        russian.store(true, Ordering::SeqCst);
        assert_eq!(local.model(), ModelId::GigaamV3E2eRnnt);
    }

    #[test]
    fn a_live_language_needs_its_model() {
        let models = tempfile::tempdir().unwrap();
        let err = live_model_ready(models.path(), MeetingLanguage::Russian).unwrap_err();
        assert!(
            err.contains("GigaAM") && err.contains("Settings › Speech"),
            "{err}"
        );
        std::fs::write(
            catalog::path_of(models.path(), ModelId::GigaamV3E2eRnnt),
            [],
        )
        .unwrap();
        assert_eq!(
            live_model_ready(models.path(), MeetingLanguage::Russian),
            Ok(())
        );
    }

    #[test]
    fn meeting_language_picks_the_live_model() {
        assert_eq!(live_model(MeetingLanguage::Auto), ModelId::ParakeetUltra);
        assert_eq!(
            live_model(MeetingLanguage::Russian),
            ModelId::GigaamV3E2eRnnt
        );
    }
}

pub(crate) mod voices;
