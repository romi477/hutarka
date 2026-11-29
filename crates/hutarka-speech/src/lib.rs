//! Hutarka's speech recognition, shared by the app (dictation) and the
//! `hutarka` CLI (`hutarka transcribe`): the model catalog, the transcribe-cpp
//! worker process and the local engine on top of it.

pub mod catalog;
mod decode;
mod engine;
#[allow(dead_code)] // Handy's streaming API and device listing, kept unused
pub mod engine_supervisor;

pub use decode::{DecodeError, decode};
pub use engine::{LocalEngine, Segment, SpeechEngine, SpeechError, join_text};

use serde::{Deserialize, Serialize};

/// A local speech recognition model Hutarka can download and run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelId {
    #[serde(rename = "gigaam-v3-e2e-rnnt")]
    GigaamV3E2eRnnt,
    #[serde(rename = "whisper-large-v3-turbo")]
    WhisperLargeV3Turbo,
    #[serde(rename = "parakeet-ultra")]
    ParakeetUltra,
}

/// Call first thing in `main`: when this process was launched as the
/// recognition worker (the executable re-launched by the engine supervisor),
/// runs the worker and exits. Otherwise returns.
pub fn run_worker_if_asked() {
    if engine_supervisor::is_worker_invocation() {
        std::process::exit(engine_supervisor::run_worker());
    }
}
