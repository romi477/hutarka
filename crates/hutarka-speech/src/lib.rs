//! Hutarka's speech recognition, shared by the app (dictation) and the
//! `hutarka` CLI (`hutarka transcribe`): the model catalog, the transcribe-cpp
//! worker process and the local engine on top of it.

pub mod aec;
pub mod catalog;
mod decode;
mod engine;
#[allow(dead_code)] // Handy's streaming API and device listing, kept unused
pub mod engine_supervisor;
mod tidy;
pub use tidy::without_final_period;
mod voices;

pub use aec::{AEC_FRAME, EchoCanceller, cancel_echo};
pub use decode::{DecodeError, decode, duration_ms};
pub use engine::{LocalEngine, Segment, SpeechEngine, SpeechError, VoiceSpan, join_text};

use serde::{Deserialize, Serialize};

/// A local speech recognition model Hutarka can download and run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelId {
    #[serde(rename = "gigaam-v3-e2e-rnnt")]
    GigaamV3E2eRnnt,
    #[serde(rename = "gigaam-v3-e2e-ctc")]
    GigaamV3E2eCtc,
    #[serde(rename = "whisper-large-v3-turbo")]
    WhisperLargeV3Turbo,
    #[serde(rename = "parakeet-ultra")]
    ParakeetUltra,
    #[serde(rename = "sortformer-speakers")]
    SortformerSpeakers,
}

impl ModelId {
    /// GigaAM (either decoder): Russian only, recognized in short pieces.
    pub fn is_gigaam(self) -> bool {
        matches!(self, Self::GigaamV3E2eRnnt | Self::GigaamV3E2eCtc)
    }
}

/// The app's models folder, which the CLI reads too: `$HUTARKA_MODELS_DIR`,
/// else `~/Library/Application Support/dev.hutarka.app/models`.
pub fn default_models_dir() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("HUTARKA_MODELS_DIR") {
        return Some(dir.into());
    }
    let home = std::env::var_os("HOME")?;
    Some(std::path::PathBuf::from(home).join("Library/Application Support/dev.hutarka.app/models"))
}

/// Call first thing in `main`: when this process was launched as the
/// recognition worker (the executable re-launched by the engine supervisor),
/// runs the worker and exits. Otherwise returns.
pub fn run_worker_if_asked() {
    if engine_supervisor::is_worker_invocation() {
        std::process::exit(engine_supervisor::run_worker());
    }
}

mod dictionary;
pub use dictionary::{
    Dictionary, EXAMPLE, Found, FoundKind, literal_variant, mentions, prompt_block,
};
