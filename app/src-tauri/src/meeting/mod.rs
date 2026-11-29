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

pub use session::{LiveFactory, Meetings, Mode, State, Status, elapsed_label};

/// Parakeet Ultra in its own worker process, for one live meeting; the
/// worker exits when the meeting's transcript is done with it.
struct Parakeet(LocalEngine);

impl live::Transcriber for Parakeet {
    fn transcribe(&self, pcm: Vec<f32>) -> Result<Vec<Segment>, String> {
        match self
            .0
            .transcribe(ModelId::ParakeetUltra, pcm, None, &|| false)
        {
            Ok(segments) => Ok(segments),
            Err(SpeechError::Empty) => Ok(Vec::new()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Live meetings recognize with Parakeet Ultra (Russian, English, Polish
/// and more in one model), apart from dictation's engine.
pub fn live_factory(models_dir: PathBuf) -> LiveFactory {
    Box::new(move |_dir| {
        if !catalog::path_of(&models_dir, ModelId::ParakeetUltra).is_file() {
            return Err(
                "Live transcript needs Parakeet Ultra: download it in Settings › Speech".into(),
            );
        }
        let engine = Arc::new(Parakeet(LocalEngine::new(models_dir.clone())));
        let warm = engine.clone();
        std::thread::spawn(move || warm.0.preload(ModelId::ParakeetUltra));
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
