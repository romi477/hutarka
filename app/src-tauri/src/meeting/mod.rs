//! Meeting recording: runs the `yogurt-audio` helper into a folder under
//! `~/Hutarka/meetings`, with a live transcript when asked.

pub mod folders;
pub mod live;
pub mod protocol;
pub mod session;

use std::path::PathBuf;
use std::sync::Arc;

use hutarka_speech::{LocalEngine, ModelId, Segment, SpeechEngine, SpeechError, catalog};
use tauri::{AppHandle, Manager};

use crate::settings::MeetingLanguage;

pub use session::{LiveFactory, Meetings, Mode, State, Status, elapsed_label};

/// A live meeting's model in its own worker process; the worker exits when
/// the meeting's transcript is done with it.
struct Local {
    engine: LocalEngine,
    model: ModelId,
}

impl live::Transcriber for Local {
    fn transcribe(&self, pcm: Vec<f32>) -> Result<Vec<Segment>, String> {
        match self.engine.transcribe(self.model, pcm, None, &|| false) {
            Ok(segments) => Ok(segments),
            Err(SpeechError::Empty) => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// The model live meetings recognize with, for Settings › Audio capture's
/// Meeting language.
pub fn live_model(language: MeetingLanguage) -> ModelId {
    match language {
        MeetingLanguage::Auto => ModelId::ParakeetUltra,
        MeetingLanguage::Russian => ModelId::GigaamV3E2eRnnt,
    }
}

/// Live meetings recognize with the Meeting language's model (read when a
/// recording starts), apart from dictation's engine.
pub fn live_factory(
    models_dir: PathBuf,
    language: impl Fn() -> MeetingLanguage + Send + Sync + 'static,
) -> LiveFactory {
    Box::new(move |_dir| {
        let model = live_model(language());
        if !catalog::path_of(&models_dir, model).is_file() {
            return Err(format!(
                "Live transcript needs {}: download it in Settings › Speech",
                catalog::entry(model).name
            ));
        }
        let engine = Arc::new(Local {
            engine: LocalEngine::new(models_dir.clone()),
            model,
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
    fn meeting_language_picks_the_live_model() {
        assert_eq!(live_model(MeetingLanguage::Auto), ModelId::ParakeetUltra);
        assert_eq!(
            live_model(MeetingLanguage::Russian),
            ModelId::GigaamV3E2eRnnt
        );
    }
}
