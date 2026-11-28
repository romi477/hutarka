//! Speech recognition behind one interface. The local engine runs
//! transcribe-cpp in a worker process ([`crate::engine_supervisor`]); a cloud
//! engine (ElevenLabs) can implement the same trait later.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use transcribe_cpp::{Backend, RunOptions};

use crate::dictation::mode::SpeechModelId;
use crate::engine_supervisor::{DeviceSelector, EngineSupervisor, LoadSpec};
use crate::models;
use crate::translator::Lang;

const RATE: usize = 16_000;
/// Models other than Whisper take at most about 30 s per run.
const MAX_CHUNK: usize = 30 * RATE;
/// A long recording is cut at its quietest 100 ms between 20 and 30 s.
const MIN_CHUNK: usize = 20 * RATE;
const FRAME: usize = RATE / 10;

#[derive(Debug)]
pub enum SpeechError {
    ModelMissing(SpeechModelId),
    Engine(String),
    Empty,
    /// The caller gave up (Esc) before all pieces were recognized.
    Cancelled,
}

impl std::fmt::Display for SpeechError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpeechError::ModelMissing(id) => {
                write!(f, "{} is not downloaded", models::entry(*id).name)
            }
            SpeechError::Engine(e) => write!(f, "recognition failed: {e}"),
            SpeechError::Empty => write!(f, "no speech recognized"),
            SpeechError::Cancelled => write!(f, "recognition cancelled"),
        }
    }
}

pub trait SpeechEngine: Send + Sync {
    /// Starts loading `model` in the background (called when recording
    /// starts, so it is ready when recording stops).
    fn preload(&self, model: SpeechModelId);
    /// `cancelled` is asked between pieces of long audio; true stops the
    /// work with [`SpeechError::Cancelled`].
    fn transcribe(
        &self,
        model: SpeechModelId,
        pcm: Vec<f32>,
        language: Lang,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, SpeechError>;
}

/// Recognizes `pieces` one by one with `run_one`, asking `cancelled` before
/// each, so a cancelled dictation frees the engine after the current piece.
fn run_pieces(
    pieces: Vec<Range<usize>>,
    mut cancelled: impl FnMut() -> bool,
    mut run_one: impl FnMut(Range<usize>) -> Result<String, SpeechError>,
) -> Result<Vec<String>, SpeechError> {
    let mut texts = Vec::with_capacity(pieces.len());
    for piece in pieces {
        if cancelled() {
            return Err(SpeechError::Cancelled);
        }
        texts.push(run_one(piece)?);
    }
    Ok(texts)
}

/// transcribe-cpp in a worker process; one model loaded at a time.
pub struct LocalEngine {
    models_dir: PathBuf,
    supervisor: EngineSupervisor,
    state: Mutex<Loaded>,
}

#[derive(Default)]
struct Loaded {
    model: Option<SpeechModelId>,
    long_form: bool,
    last_used: Option<Instant>,
}

impl LocalEngine {
    pub fn new(models_dir: PathBuf) -> Self {
        LocalEngine {
            models_dir,
            supervisor: EngineSupervisor::new(true),
            state: Mutex::new(Loaded::default()),
        }
    }

    pub fn is_loaded(&self, model: SpeechModelId) -> bool {
        self.state
            .lock()
            .map(|s| s.model == Some(model))
            .unwrap_or(false)
    }

    /// Frees the model (and the worker's memory) after `idle` unused.
    pub fn unload_if_idle(&self, idle: Duration) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        if state.model.is_some() && state.last_used.is_some_and(|t| t.elapsed() >= idle) {
            log::info!(
                "speech model unloaded after {} min idle",
                idle.as_secs() / 60
            );
            state.model = None;
            drop(self.supervisor.unload());
        }
    }

    /// Loads `model` unless it is the loaded one. Holds the state lock, so a
    /// preload and a transcription never load twice.
    fn ensure(&self, state: &mut Loaded, model: SpeechModelId) -> Result<(), SpeechError> {
        if state.model == Some(model) {
            return Ok(());
        }
        let path = models::path_of(&self.models_dir, model);
        if !path.is_file() {
            return Err(SpeechError::ModelMissing(model));
        }
        let started = Instant::now();
        let info = self
            .supervisor
            .load(LoadSpec {
                path,
                backend: Backend::Auto,
                device: DeviceSelector::Auto,
            })
            .map_err(|e| SpeechError::Engine(e.to_string()))?;
        log::info!(
            "speech model {} loaded in {} ms on {}",
            models::entry(model).file,
            started.elapsed().as_millis(),
            info.device
        );
        state.model = Some(model);
        state.long_form = info.supports_long_form;
        Ok(())
    }
}

impl SpeechEngine for LocalEngine {
    fn preload(&self, model: SpeechModelId) {
        if let Ok(mut state) = self.state.lock() {
            state.last_used = Some(Instant::now());
            if let Err(e) = self.ensure(&mut state, model) {
                log::warn!("speech model preload: {e}");
            }
        }
    }

    fn transcribe(
        &self,
        model: SpeechModelId,
        pcm: Vec<f32>,
        language: Lang,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<String, SpeechError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| SpeechError::Engine("engine lock poisoned".into()))?;
        state.last_used = Some(Instant::now());
        self.ensure(&mut state, model)?;
        let code = serde_json::to_value(language)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string));
        let run = RunOptions {
            language: code,
            ..Default::default()
        };
        let pieces = if state.long_form {
            std::iter::once(0..pcm.len()).collect()
        } else {
            chunks(&pcm)
        };
        let texts = run_pieces(pieces, cancelled, |piece| {
            self.supervisor
                .transcribe(pcm[piece].to_vec(), run.clone())
                .map(|t| t.text)
                .map_err(|e| {
                    // A crashed worker loses the model: load again next time.
                    state.model = None;
                    SpeechError::Engine(e.to_string())
                })
        })?;
        state.last_used = Some(Instant::now());
        let text = join(texts);
        if text.is_empty() {
            return Err(SpeechError::Empty);
        }
        Ok(text)
    }
}

/// Pieces of at most 30 s, each cut at the quietest 100 ms frame between
/// 20 and 30 s into it.
fn chunks(pcm: &[f32]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    while pcm.len() - start > MAX_CHUNK {
        let from = start + MIN_CHUNK;
        let to = start + MAX_CHUNK - FRAME;
        let cut = (from..=to)
            .step_by(FRAME / 2)
            .min_by(|&a, &b| energy(&pcm[a..a + FRAME]).total_cmp(&energy(&pcm[b..b + FRAME])))
            .unwrap_or(to);
        out.push(start..cut);
        start = cut;
    }
    out.push(start..pcm.len());
    out
}

fn energy(frame: &[f32]) -> f32 {
    frame.iter().map(|s| s * s).sum()
}

fn join(texts: Vec<String>) -> String {
    texts
        .iter()
        .map(|t| t.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_audio_is_one_chunk() {
        let pcm = vec![0.1; 10 * RATE];
        let whole: Vec<_> = std::iter::once(0..pcm.len()).collect();
        assert_eq!(chunks(&pcm), whole);
    }

    #[test]
    fn long_audio_splits_at_the_quietest_moment_between_20_and_30_s() {
        let mut pcm = vec![0.3_f32; 70 * RATE];
        // Silence at 25 s and at 52 s.
        for s in &mut pcm[25 * RATE..25 * RATE + RATE / 5] {
            *s = 0.0;
        }
        for s in &mut pcm[52 * RATE..52 * RATE + RATE / 5] {
            *s = 0.0;
        }
        let got = chunks(&pcm);
        assert_eq!(got.len(), 3);
        let cut1 = got[0].end as f64 / RATE as f64;
        let cut2 = got[1].end as f64 / RATE as f64;
        assert!((25.0..25.2).contains(&cut1), "{cut1}");
        assert!((52.0..52.2).contains(&cut2), "{cut2}");
        assert_eq!(got[2].end, pcm.len());
        assert!(got.windows(2).all(|w| w[0].end == w[1].start));
    }

    #[test]
    fn join_skips_empty_pieces() {
        assert_eq!(
            join(vec![" Привет.".into(), "".into(), "Как дела? ".into()]),
            "Привет. Как дела?"
        );
    }

    #[test]
    fn cancel_stops_before_the_next_piece() {
        let mut ran = 0;
        let mut checks = 0;
        let out = run_pieces(
            vec![0..1, 1..2, 2..3],
            || {
                checks += 1;
                checks > 1
            },
            |_| {
                ran += 1;
                Ok(String::from("кусок"))
            },
        );
        assert!(matches!(out, Err(SpeechError::Cancelled)));
        assert_eq!(ran, 1);
    }

    #[test]
    fn uncancelled_pieces_all_run() {
        let out = run_pieces(vec![0..1, 1..2], || false, |r| Ok(r.start.to_string()));
        assert_eq!(out.expect("texts"), vec!["0", "1"]);
    }

    #[test]
    fn local_engine_reports_missing_model() {
        let dir = std::env::temp_dir().join(format!("hutarka-models-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let engine = LocalEngine::new(dir);
        match engine.transcribe(
            SpeechModelId::GigaamV3E2eRnnt,
            vec![0.0; 1600],
            Lang::Ru,
            &|| false,
        ) {
            Err(SpeechError::ModelMissing(SpeechModelId::GigaamV3E2eRnnt)) => {}
            other => panic!("{other:?}"),
        }
    }

    /// Needs a downloaded model and a 16 kHz mono WAV of Russian speech:
    /// HUTARKA_TEST_MODEL=<dir with the gguf> HUTARKA_TEST_WAV=<file>
    /// HUTARKA_TRANSCRIBE_WORKER_EXE=<built hutarka-app> cargo test -- --ignored
    #[test]
    #[ignore]
    fn transcribes_a_russian_wav() {
        let dir = std::path::PathBuf::from(std::env::var("HUTARKA_TEST_MODEL").expect("model dir"));
        let wav = std::env::var("HUTARKA_TEST_WAV").expect("wav");
        let pcm = read_wav_16k_mono(std::path::Path::new(&wav));
        let engine = LocalEngine::new(dir);
        let started = std::time::Instant::now();
        let text = engine
            .transcribe(SpeechModelId::GigaamV3E2eRnnt, pcm, Lang::Ru, &|| false)
            .expect("text");
        eprintln!("{} ms: {text}", started.elapsed().as_millis());
        assert!(!text.trim().is_empty());
    }

    fn read_wav_16k_mono(path: &std::path::Path) -> Vec<f32> {
        let bytes = std::fs::read(path).expect("read wav");
        // 16-bit PCM after a 44-byte header.
        bytes[44..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0)
            .collect()
    }
}
