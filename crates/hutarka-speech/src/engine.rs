//! Speech recognition behind one interface. The local engine runs
//! transcribe-cpp in a worker process ([`crate::engine_supervisor`]); a cloud
//! engine (ElevenLabs) can implement the same trait later. Used by dictation
//! in the app and by `hutarka transcribe`.

use std::ops::Range;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use transcribe_cpp::{Backend, RunOptions, SortformerPreset, Transcript};

use crate::ModelId;
use crate::catalog;
use crate::engine_supervisor::{DeviceSelector, EngineError, EngineSupervisor, LoadSpec};

// The offline preset gave more unambiguous lines on the 57-minute fixture.
const DIARIZE_PRESET: SortformerPreset = SortformerPreset::VeryHighLatency;

const RATE: usize = 16_000;
/// Models other than Whisper take at most about 30 s per run.
const MAX_CHUNK: usize = 30 * RATE;
/// A long recording is cut at its quietest 100 ms between 20 and 30 s.
const MIN_CHUNK: usize = 20 * RATE;
const FRAME: usize = RATE / 10;
/// Long-form models (GigaAM, Parakeet) take a whole recording in one run, up
/// to what one worker request carries (about 70 minutes); longer audio is cut
/// at its quietest moment between 50 and 60 minutes.
const LONG_MAX_PIECE: usize = 60 * 60 * RATE;
const LONG_MIN_PIECE: usize = 50 * 60 * RATE;
const _: () = assert!(LONG_MAX_PIECE * 4 <= crate::engine_supervisor::protocol::MAX_SECTION_BYTES);

#[derive(Debug)]
pub enum SpeechError {
    ModelMissing(ModelId),
    Engine(String),
    Empty,
    /// The caller gave up (Esc) before all pieces were recognized.
    Cancelled,
}

impl std::fmt::Display for SpeechError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SpeechError::ModelMissing(id) => {
                write!(f, "{} is not downloaded", catalog::entry(*id).name)
            }
            SpeechError::Engine(e) => write!(f, "recognition failed: {e}"),
            SpeechError::Empty => write!(f, "no speech recognized"),
            SpeechError::Cancelled => write!(f, "recognition cancelled"),
        }
    }
}

/// A piece of recognized speech, with times from the start of the audio.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}

/// A span of speech attributed to one of Sortformer's four voices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct VoiceSpan {
    pub start_ms: u64,
    pub end_ms: u64,
    pub voice: u8,
}

/// The whole text: the segments' texts trimmed and joined by spaces.
pub fn join_text(segments: &[Segment]) -> String {
    segments
        .iter()
        .map(|s| s.text.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

pub trait SpeechEngine: Send + Sync {
    /// Starts loading `model` in the background (called when recording
    /// starts, so it is ready when recording stops).
    fn preload(&self, model: ModelId);
    /// `cancelled` is asked between pieces of long audio; true stops the
    /// work with [`SpeechError::Cancelled`].
    fn transcribe(
        &self,
        model: ModelId,
        pcm: Vec<f32>,
        language: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<Segment>, SpeechError>;
}

/// Recognizes `pieces` one by one with `run_one`, asking `cancelled` before
/// each, so a cancelled dictation frees the engine after the current piece.
fn run_pieces<T>(
    pieces: Vec<Range<usize>>,
    mut cancelled: impl FnMut() -> bool,
    mut run_one: impl FnMut(Range<usize>) -> Result<T, SpeechError>,
) -> Result<Vec<T>, SpeechError> {
    let mut out = Vec::with_capacity(pieces.len());
    for piece in pieces {
        if cancelled() {
            return Err(SpeechError::Cancelled);
        }
        out.push(run_one(piece)?);
    }
    Ok(out)
}

fn ms(samples: usize) -> u64 {
    (samples as u64 * 1000) / RATE as u64
}

/// The model's segments for a piece starting `start` samples into the audio,
/// shifted to audio time. Blank segments are dropped; a piece whose model
/// gave text but no timed segments becomes one segment over the piece.
fn timed(start: usize, len: usize, t: &Transcript) -> Vec<Segment> {
    let offset = ms(start);
    let segments: Vec<Segment> = t
        .segments
        .iter()
        .filter(|s| !s.text.trim().is_empty())
        .map(|s| Segment {
            start_ms: offset + s.t0_ms.max(0) as u64,
            end_ms: offset + s.t1_ms.max(0) as u64,
            text: s.text.trim().to_string(),
        })
        .collect();
    let segments_timed = segments.iter().any(|s| s.end_ms > s.start_ms);
    let text = t.text.trim();
    if text.is_empty() {
        return if segments_timed { segments } else { Vec::new() };
    }
    // Word or token times give sentences (Parakeet's segments span 30 s;
    // GigaAM gives only tokens); then the model's segments (Whisper).
    let words: Vec<Unit> = t
        .words
        .iter()
        .map(|w| (w.t0_ms, w.t1_ms, format!(" {}", w.text.trim())))
        .collect();
    let tokens: Vec<Unit> = t
        .tokens
        .iter()
        .map(|k| (k.t0_ms, k.t1_ms, k.text.replace('\u{2581}', " ")))
        .collect();
    for units in [&words, &tokens] {
        if let Some(Units::Sentences(found)) = from_units(offset, text, units) {
            return found;
        }
    }
    if segments_timed {
        return segments;
    }
    for units in [&words, &tokens] {
        if let Some(Units::Bounds(found)) = from_units(offset, text, units) {
            return vec![found];
        }
    }
    vec![Segment {
        start_ms: offset,
        end_ms: offset + ms(len),
        text: text.to_string(),
    }]
}

/// A silence this long between words starts a new segment.
const PAUSE_MS: i64 = 1500;

/// A word or token: start ms, end ms, text with a leading space where a word
/// starts.
type Unit = (i64, i64, String);

/// What timed words or tokens give.
enum Units {
    /// One segment per sentence (or stretch up to a pause): the units spell
    /// the text.
    Sentences(Vec<Segment>),
    /// The units do not spell the text: one segment from the first unit's
    /// start to the last unit's end.
    Bounds(Segment),
}

/// Segments from timed words or tokens; None when they carry no times.
fn from_units(offset: u64, text: &str, units: &[Unit]) -> Option<Units> {
    let units: Vec<&Unit> = units.iter().filter(|u| !u.2.trim().is_empty()).collect();
    let (first, last) = (units.first()?, units.last()?);
    if !units.iter().any(|u| u.1 > u.0) {
        return None;
    }
    let at = |t: i64| offset + t.max(0) as u64;
    let squash = |s: &str| s.split_whitespace().collect::<String>();
    let spelled: String = units.iter().map(|u| u.2.as_str()).collect();
    if squash(&spelled) != squash(text) {
        return Some(Units::Bounds(Segment {
            start_ms: at(first.0),
            end_ms: at(last.1),
            text: text.to_string(),
        }));
    }
    // Segments end at units ending in . ? ! … or before a pause of
    // PAUSE_MS; their text is cut from `text` (which keeps the model's
    // spacing) by non-space character count.
    let mut out: Vec<Segment> = Vec::new();
    let mut rest = text;
    let mut sentence: Vec<&Unit> = Vec::new();
    for (i, unit) in units.iter().enumerate() {
        sentence.push(unit);
        let ends =
            unit.2.trim_end().ends_with(['.', '?', '!', '…']) && !ends_with_abbreviation(&sentence);
        let pause = units
            .get(i + 1)
            .is_some_and(|next| next.0 - unit.1 >= PAUSE_MS);
        if ends || pause || i + 1 == units.len() {
            let chars: usize = sentence.iter().map(|u| squash(&u.2).chars().count()).sum();
            let (head, tail) = split_after_chars(rest, chars);
            rest = tail;
            let words = head.trim();
            match out.last_mut() {
                // Punctuation alone (a full stop timed late) ends the segment
                // before it.
                Some(prev) if !words.chars().any(char::is_alphanumeric) => {
                    prev.text.push_str(words);
                }
                _ => out.push(Segment {
                    start_ms: at(sentence[0].0),
                    end_ms: at(unit.1),
                    text: words
                        .trim_start_matches([',', ';', ':'])
                        .trim_start()
                        .to_string(),
                }),
            }
            sentence.clear();
        }
    }
    Some(Units::Sentences(out))
}

/// Words whose full stop does not end a sentence.
const ABBREVIATIONS: [&str; 12] = [
    "mr.", "mrs.", "ms.", "dr.", "prof.", "st.", "jr.", "sr.", "vs.", "e.g.", "i.e.", "т.",
];

/// Whether the units so far end with an abbreviation such as "Mr.".
fn ends_with_abbreviation(units: &[&Unit]) -> bool {
    let joined: String = units.iter().map(|u| u.2.as_str()).collect();
    joined
        .split_whitespace()
        .next_back()
        .is_some_and(|w| ABBREVIATIONS.contains(&w.to_lowercase().as_str()))
}

/// `s` split after its first `n` non-whitespace characters.
fn split_after_chars(s: &str, n: usize) -> (&str, &str) {
    let mut seen = 0;
    for (i, c) in s.char_indices() {
        if seen == n {
            return s.split_at(i);
        }
        if !c.is_whitespace() {
            seen += 1;
        }
    }
    (s, "")
}

/// transcribe-cpp in a worker process; one model loaded at a time.
pub struct LocalEngine {
    models_dir: PathBuf,
    supervisor: EngineSupervisor,
    state: Mutex<Loaded>,
}

#[derive(Default)]
struct Loaded {
    model: Option<ModelId>,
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

    pub fn is_loaded(&self, model: ModelId) -> bool {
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
    fn ensure(&self, state: &mut Loaded, model: ModelId) -> Result<(), SpeechError> {
        if state.model == Some(model) {
            return Ok(());
        }
        let path = catalog::path_of(&self.models_dir, model);
        if !path.is_file() {
            return Err(SpeechError::ModelMissing(model));
        }
        let started = Instant::now();
        state.model = None;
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
            catalog::entry(model).file,
            started.elapsed().as_millis(),
            info.device
        );
        state.model = Some(model);
        state.long_form = info.supports_long_form;
        Ok(())
    }
}

impl SpeechEngine for LocalEngine {
    fn preload(&self, model: ModelId) {
        if let Ok(mut state) = self.state.lock() {
            state.last_used = Some(Instant::now());
            if let Err(e) = self.ensure(&mut state, model) {
                log::warn!("speech model preload: {e}");
            }
        }
    }

    fn transcribe(
        &self,
        model: ModelId,
        pcm: Vec<f32>,
        language: Option<&str>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<Segment>, SpeechError> {
        self.transcribe_with_progress(model, pcm, language, cancelled, &|_, _| {})
    }
}

impl LocalEngine {
    /// Finds the voices in a 16 kHz recording in the isolated worker.
    pub fn diarize(
        &self,
        pcm: Vec<f32>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<VoiceSpan>, SpeechError> {
        self.diarize_with_preset(pcm, DIARIZE_PRESET, cancelled)
    }

    fn diarize_with_preset(
        &self,
        pcm: Vec<f32>,
        preset: SortformerPreset,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<VoiceSpan>, SpeechError> {
        if cancelled() {
            return Err(SpeechError::Cancelled);
        }
        if pcm.is_empty() {
            return Ok(Vec::new());
        }
        let mut state = self
            .state
            .lock()
            .map_err(|_| SpeechError::Engine("engine lock poisoned".into()))?;
        self.ensure(&mut state, catalog::SPEAKERS)?;
        let mark = self.supervisor.cancel_mark();
        let response = self.supervisor.diarize_since(mark, pcm, preset, cancelled);
        state.last_used = Some(Instant::now());
        let segments = response.map_err(|e| {
            state.model = None;
            match e {
                EngineError::Cancelled => SpeechError::Cancelled,
                _ => SpeechError::Engine(e.to_string()),
            }
        })?;
        let mut spans: Vec<_> = segments
            .into_iter()
            .filter_map(|s| {
                let start_ms = s.t0_ms.max(0) as u64;
                let end_ms = s.t1_ms.max(0) as u64;
                ((1..=4).contains(&s.speaker_id) && end_ms > start_ms).then_some(VoiceSpan {
                    start_ms,
                    end_ms,
                    voice: s.speaker_id as u8,
                })
            })
            .collect();
        spans.sort_by_key(|s| (s.start_ms, s.voice));
        Ok(spans)
    }

    /// [`SpeechEngine::transcribe`] that also calls `on_piece(done, total)`
    /// after each piece of long audio.
    pub fn transcribe_with_progress(
        &self,
        model: ModelId,
        pcm: Vec<f32>,
        language: Option<&str>,
        cancelled: &dyn Fn() -> bool,
        on_piece: &dyn Fn(usize, usize),
    ) -> Result<Vec<Segment>, SpeechError> {
        let mut state = self
            .state
            .lock()
            .map_err(|_| SpeechError::Engine("engine lock poisoned".into()))?;
        state.last_used = Some(Instant::now());
        self.ensure(&mut state, model)?;
        let run = RunOptions {
            language: language.map(str::to_string),
            ..Default::default()
        };
        let pieces = if state.long_form {
            chunks_between(&pcm, LONG_MIN_PIECE, LONG_MAX_PIECE)
        } else {
            chunks(&pcm)
        };
        let total = pieces.len();
        let mut done = 0;
        let parts = run_pieces(pieces, cancelled, |piece| {
            let result = self
                .supervisor
                .transcribe(pcm[piece.clone()].to_vec(), run.clone())
                .map(|t| timed(piece.start, piece.len(), &t))
                .map_err(|e| {
                    // A crashed worker loses the model: load again next time.
                    state.model = None;
                    SpeechError::Engine(e.to_string())
                });
            done += 1;
            on_piece(done, total);
            result
        })?;
        state.last_used = Some(Instant::now());
        let segments: Vec<Segment> = parts.into_iter().flatten().collect();
        if join_text(&segments).is_empty() {
            return Err(SpeechError::Empty);
        }
        Ok(segments)
    }
}

/// Pieces of at most 30 s, each cut at the quietest 100 ms frame between
/// 20 and 30 s into it.
fn chunks(pcm: &[f32]) -> Vec<Range<usize>> {
    chunks_between(pcm, MIN_CHUNK, MAX_CHUNK)
}

/// Pieces of at most `max` samples, each cut at the quietest 100 ms frame
/// between `min` and `max` into it.
fn chunks_between(pcm: &[f32], min: usize, max: usize) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    while pcm.len() - start > max {
        let from = start + min;
        let to = start + max - FRAME;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn diarize_without_the_model_is_model_missing() {
        let dir =
            std::env::temp_dir().join(format!("hutarka-missing-speakers-{}", std::process::id()));
        let engine = LocalEngine::new(dir);
        assert!(matches!(
            engine.diarize(vec![0.0; RATE], &|| false),
            Err(SpeechError::ModelMissing(ModelId::SortformerSpeakers))
        ));
        assert!(engine.diarize(Vec::new(), &|| false).unwrap().is_empty());
        assert!(matches!(
            engine.diarize(vec![0.0; RATE], &|| true),
            Err(SpeechError::Cancelled)
        ));
    }

    #[test]
    #[ignore = "requires a downloaded Sortformer model and a built worker"]
    fn diarize_silent_audio_returns_no_voices() {
        let engine = LocalEngine::new(crate::default_models_dir().expect("model directory"));
        let spans = engine
            .diarize(vec![0.0; 10 * RATE], &|| false)
            .expect("diarize silence");
        assert!(spans.is_empty(), "{spans:?}");
    }

    #[test]
    #[ignore = "requires a downloaded Sortformer model and a recording with multiple voices"]
    fn diarize_finds_two_voices() {
        let engine = LocalEngine::new(crate::default_models_dir().expect("model directory"));
        let audio = std::env::var("HUTARKA_DIARIZE_WAV").expect("audio path");
        let pcm = crate::decode(std::path::Path::new(&audio)).expect("decode audio");
        let spans = if let Some(dir) = std::env::var_os("HUTARKA_DIARIZE_BENCH_DIR") {
            let dir = PathBuf::from(dir);
            engine.preload(catalog::SPEAKERS);
            let started = Instant::now();
            let baseline = engine
                .diarize_with_preset(pcm.clone(), SortformerPreset::Default, &|| false)
                .expect("diarize with default preset");
            eprintln!(
                "Default: {:.2} s, {} spans",
                started.elapsed().as_secs_f64(),
                baseline.len()
            );
            std::fs::write(
                dir.join("default.json"),
                serde_json::to_vec(&baseline).unwrap(),
            )
            .unwrap();
            let started = Instant::now();
            let offline = engine
                .diarize_with_preset(pcm, SortformerPreset::VeryHighLatency, &|| false)
                .expect("diarize with offline preset");
            eprintln!(
                "VeryHighLatency: {:.2} s, {} spans",
                started.elapsed().as_secs_f64(),
                offline.len()
            );
            std::fs::write(
                dir.join("very-high-latency.json"),
                serde_json::to_vec(&offline).unwrap(),
            )
            .unwrap();
            offline
        } else {
            engine.diarize(pcm, &|| false).expect("diarize")
        };
        assert!(spans.windows(2).all(|w| w[0].start_ms <= w[1].start_ms));
        let speakers: std::collections::BTreeSet<_> = spans.iter().map(|s| s.voice).collect();
        assert!(speakers.len() >= 2, "{speakers:?}");
    }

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
    fn long_form_audio_is_cut_at_the_long_limits() {
        let pcm = vec![0.3_f32; 3 * RATE];
        let got = chunks_between(&pcm, RATE, 2 * RATE);
        assert_eq!(got.len(), 2);
        assert!((RATE..2 * RATE).contains(&got[0].end));
        assert_eq!(got[1], got[0].end..pcm.len());
    }

    fn seg(start_ms: u64, end_ms: u64, text: &str) -> Segment {
        Segment {
            start_ms,
            end_ms,
            text: text.into(),
        }
    }

    fn model_segment(t0_ms: i64, t1_ms: i64, text: &str) -> transcribe_cpp::Segment {
        transcribe_cpp::Segment {
            t0_ms,
            t1_ms,
            text: text.into(),
            ..Default::default()
        }
    }

    #[test]
    fn join_text_skips_empty_segments() {
        assert_eq!(
            join_text(&[
                seg(0, 1, " Привет."),
                seg(1, 2, ""),
                seg(2, 3, "Как дела? ")
            ]),
            "Привет. Как дела?"
        );
    }

    #[test]
    fn segments_are_shifted_by_the_piece_offset() {
        let t = Transcript {
            text: "hello".into(),
            segments: vec![model_segment(1000, 2500, " hello")],
            ..Default::default()
        };
        assert_eq!(
            timed(30 * RATE, 25 * RATE, &t),
            vec![seg(31_000, 32_500, "hello")]
        );
    }

    #[test]
    fn text_without_segments_becomes_one_segment_over_the_piece() {
        let t = Transcript {
            text: " hello ".into(),
            ..Default::default()
        };
        assert_eq!(
            timed(30 * RATE, 25 * RATE, &t),
            vec![seg(30_000, 55_000, "hello")]
        );
    }

    fn token(t0_ms: i64, t1_ms: i64, text: &str) -> transcribe_cpp::Token {
        transcribe_cpp::Token {
            t0_ms,
            t1_ms,
            text: text.into(),
            ..Default::default()
        }
    }

    #[test]
    fn timed_tokens_give_one_segment_per_sentence() {
        // GigaAM: no segments, SentencePiece tokens with times.
        let t = Transcript {
            text: "Всё хорошо. Закончу тесты?".into(),
            tokens: vec![
                token(4000, 4040, "▁Всё"),
                token(4320, 4360, "▁хорошо"),
                token(4800, 4840, "."),
                token(5560, 5600, "▁За"),
                token(5680, 5720, "кончу"),
                token(6200, 6240, "▁тесты"),
                token(6680, 6720, "?"),
            ],
            ..Default::default()
        };
        assert_eq!(
            timed(30 * RATE, 30 * RATE, &t),
            vec![
                seg(34_000, 34_840, "Всё хорошо."),
                seg(35_560, 36_720, "Закончу тесты?")
            ]
        );
    }

    #[test]
    fn timed_words_give_one_segment_per_sentence() {
        let word = |t0_ms, t1_ms, text: &str| transcribe_cpp::Word {
            t0_ms,
            t1_ms,
            text: text.into(),
            ..Default::default()
        };
        let t = Transcript {
            text: "Hello team. Bye.".into(),
            words: vec![
                word(100, 300, "Hello"),
                word(350, 600, "team."),
                word(2000, 2300, "Bye."),
            ],
            ..Default::default()
        };
        assert_eq!(
            timed(0, 10 * RATE, &t),
            vec![seg(100, 600, "Hello team."), seg(2000, 2300, "Bye.")]
        );
    }

    #[test]
    fn sentence_text_keeps_the_model_spacing() {
        // The tokens miss a word start the text has ("в" + "новом").
        let t = Transcript {
            text: "Привет. Речь в новом модуле.".into(),
            tokens: vec![
                token(0, 40, "▁Привет"),
                token(400, 440, "."),
                token(1000, 1040, "▁Речь"),
                token(1300, 1340, "▁в"),
                token(1400, 1440, "новом"),
                token(1800, 1840, "▁модуле"),
                token(2000, 2040, "."),
            ],
            ..Default::default()
        };
        assert_eq!(
            timed(0, 10 * RATE, &t),
            vec![
                seg(0, 440, "Привет."),
                seg(1000, 2040, "Речь в новом модуле.")
            ]
        );
    }

    #[test]
    fn timed_words_win_over_coarse_segments() {
        // Parakeet: one segment per 30 s, words with times.
        let word = |t0_ms, t1_ms, text: &str| transcribe_cpp::Word {
            t0_ms,
            t1_ms,
            text: text.into(),
            ..Default::default()
        };
        let t = Transcript {
            text: "How you doing? We've aged.".into(),
            segments: vec![model_segment(0, 29_000, "How you doing? We've aged.")],
            words: vec![
                word(100, 300, "How"),
                word(300, 500, "you"),
                word(500, 900, "doing?"),
                word(4000, 4300, "We've"),
                word(4300, 4800, "aged."),
            ],
            ..Default::default()
        };
        assert_eq!(
            timed(0, 30 * RATE, &t),
            vec![
                seg(100, 900, "How you doing?"),
                seg(4000, 4800, "We've aged.")
            ]
        );
    }

    #[test]
    fn an_abbreviation_does_not_end_a_sentence() {
        let word = |t0_ms, t1_ms, text: &str| transcribe_cpp::Word {
            t0_ms,
            t1_ms,
            text: text.into(),
            ..Default::default()
        };
        let t = Transcript {
            text: "Hi, Mr. President. Bye.".into(),
            words: vec![
                word(0, 200, "Hi,"),
                word(200, 400, "Mr."),
                word(400, 900, "President."),
                word(1000, 1200, "Bye."),
            ],
            ..Default::default()
        };
        assert_eq!(
            timed(0, 10 * RATE, &t),
            vec![seg(0, 900, "Hi, Mr. President."), seg(1000, 1200, "Bye.")]
        );
    }

    #[test]
    fn a_long_pause_ends_a_segment_without_a_full_stop() {
        let t = Transcript {
            text: "Новый модуль, закончу тесты.".into(),
            tokens: vec![
                token(0, 40, "▁Новый"),
                token(300, 340, "▁модуль"),
                token(34_880, 34_920, ","),
                token(35_080, 35_120, "▁закончу"),
                token(36_200, 36_240, "▁тесты"),
                token(37_480, 37_520, "."),
            ],
            ..Default::default()
        };
        assert_eq!(
            timed(0, 40 * RATE, &t),
            vec![
                seg(0, 340, "Новый модуль"),
                seg(34_880, 37_520, "закончу тесты.")
            ]
        );
    }

    #[test]
    fn a_late_full_stop_joins_the_segment_before_it() {
        let t = Transcript {
            text: "Закончу тесты. Привет.".into(),
            tokens: vec![
                token(35_080, 35_120, "▁Закончу"),
                token(35_640, 35_680, "▁тесты"),
                token(67_480, 67_520, "."),
                token(67_680, 67_720, "▁Привет"),
                token(68_000, 68_040, "."),
            ],
            ..Default::default()
        };
        assert_eq!(
            timed(0, 70 * RATE, &t),
            vec![
                seg(35_080, 35_680, "Закончу тесты."),
                seg(67_680, 68_040, "Привет.")
            ]
        );
    }

    #[test]
    fn tokens_that_do_not_spell_the_text_bound_one_segment() {
        // Post-processing changed the text ("двадцать" -> "20").
        let t = Transcript {
            text: "Сделаю 20 тестов.".into(),
            tokens: vec![
                token(1000, 1040, "▁Сделаю"),
                token(1500, 1540, "▁двадцать"),
                token(2000, 2040, "▁тестов"),
                token(2300, 2340, "."),
            ],
            ..Default::default()
        };
        assert_eq!(
            timed(0, 10 * RATE, &t),
            vec![seg(1000, 2340, "Сделаю 20 тестов.")]
        );
    }

    #[test]
    fn untimed_segments_fall_back_to_the_piece() {
        let t = Transcript {
            text: "a b".into(),
            segments: vec![model_segment(0, 0, "a"), model_segment(0, 0, "b")],
            ..Default::default()
        };
        assert_eq!(timed(0, 10 * RATE, &t), vec![seg(0, 10_000, "a b")]);
    }

    #[test]
    fn blank_segments_are_dropped_and_negative_times_clamp() {
        let t = Transcript {
            text: "x".into(),
            segments: vec![model_segment(-20, 400, "x"), model_segment(400, 900, "  ")],
            ..Default::default()
        };
        assert_eq!(timed(RATE, RATE, &t), vec![seg(1000, 1400, "x")]);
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
            ModelId::GigaamV3E2eRnnt,
            vec![0.0; 1600],
            Some("ru"),
            &|| false,
        ) {
            Err(SpeechError::ModelMissing(ModelId::GigaamV3E2eRnnt)) => {}
            other => panic!("{other:?}"),
        }
    }

    /// Needs a downloaded model and a 16 kHz mono WAV of Russian speech:
    /// HUTARKA_TEST_MODEL=<dir with the gguf> HUTARKA_TEST_WAV=<file>
    /// HUTARKA_TRANSCRIBE_WORKER_EXE=<built hutarka or hutarka-app> cargo test -- --ignored
    #[test]
    #[ignore]
    fn transcribes_a_russian_wav() {
        let dir = std::path::PathBuf::from(std::env::var("HUTARKA_TEST_MODEL").expect("model dir"));
        let wav = std::env::var("HUTARKA_TEST_WAV").expect("wav");
        let pcm = read_wav_16k_mono(std::path::Path::new(&wav));
        let engine = LocalEngine::new(dir);
        let started = std::time::Instant::now();
        let segments = engine
            .transcribe(ModelId::GigaamV3E2eRnnt, pcm, Some("ru"), &|| false)
            .expect("text");
        let text = join_text(&segments);
        eprintln!("{} ms: {text}\n{segments:?}", started.elapsed().as_millis());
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
