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
use crate::tidy::tidy;
use crate::voices;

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
    /// Finds the voices in a 16 kHz recording in the isolated worker. A long
    /// recording goes in overlapping windows ([`crate::voices`]), because
    /// Sortformer loses its speakers over an hour or so.
    pub fn diarize(
        &self,
        pcm: Vec<f32>,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<Vec<VoiceSpan>, SpeechError> {
        let windows = voices::plan(pcm.len());
        if let [_] = windows.as_slice() {
            return self.diarize_with_preset(pcm, DIARIZE_PRESET, cancelled);
        }
        let mut found = Vec::with_capacity(windows.len());
        for range in windows {
            let offset_ms = (range.start / 16) as u64;
            let end_ms = (range.end / 16) as u64;
            let mut spans =
                self.diarize_with_preset(pcm[range].to_vec(), DIARIZE_PRESET, cancelled)?;
            for span in &mut spans {
                span.start_ms += offset_ms;
                span.end_ms += offset_ms;
            }
            found.push(voices::Window {
                range_ms: offset_ms..end_ms,
                spans,
            });
        }
        Ok(voices::stitch(found))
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
        if model.is_gigaam() {
            let pieces = short_pieces(&pcm);
            let total = pieces.len();
            let mut done = 0;
            let heard = pieces.iter().map(|p| p.heard.clone()).collect();
            let mut next = pieces.iter();
            let parts = run_pieces(heard, cancelled, |range| {
                let result = self
                    .supervisor
                    .transcribe(pcm[range.clone()].to_vec(), run.clone())
                    .map(|mut t| {
                        snap_word_starts(&mut t);
                        match next.next() {
                            Some(p) => timed(range.start, range.len(), &owned(&t, p)),
                            None => timed(range.start, range.len(), &t),
                        }
                    })
                    .map_err(|e| {
                        state.model = None;
                        SpeechError::Engine(e.to_string())
                    });
                done += 1;
                on_piece(done, total);
                result
            })?;
            state.last_used = Some(Instant::now());
            let segments = tidied(join_pieces(parts));
            if join_text(&segments).is_empty() {
                return Err(SpeechError::Empty);
            }
            return Ok(segments);
        }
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
        let segments = tidied(parts.into_iter().flatten().collect());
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

/// GigaAM was trained on utterances up to about 25 s and drops words on
/// long stretches of audio, even inside one 25 s window. A recording is
/// recognized in short pieces instead: each owns 4 to 10 s of the audio, cut
/// at its quietest 300 ms, and is recognized with 2 s more on each side so
/// a word at a cut is heard whole. Words go to the piece that owns their
/// middle, so none is lost or doubled.
const SHORT_MIN: usize = 4 * RATE;
const SHORT_MAX: usize = 10 * RATE;
const QUIET: usize = 3 * FRAME;
const CONTEXT: usize = 2 * RATE;

/// A short piece: the audio it owns, and the audio it is recognized from.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Piece {
    own: Range<usize>,
    heard: Range<usize>,
}

/// The whole audio as short pieces, back to back.
fn short_pieces(pcm: &[f32]) -> Vec<Piece> {
    let mut owns = Vec::new();
    let mut start = 0;
    while pcm.len() - start > SHORT_MAX {
        let from = start + SHORT_MIN;
        let to = start + SHORT_MAX - QUIET;
        let quietest = (from..=to)
            .step_by(FRAME / 2)
            .min_by(|&a, &b| energy(&pcm[a..a + QUIET]).total_cmp(&energy(&pcm[b..b + QUIET])))
            .unwrap_or(to);
        let cut = quietest + QUIET / 2;
        owns.push(start..cut);
        start = cut;
    }
    owns.push(start..pcm.len());
    owns.into_iter()
        .map(|own| Piece {
            heard: own.start.saturating_sub(CONTEXT)..(own.end + CONTEXT).min(pcm.len()),
            own,
        })
        .collect()
}

/// A lone "А" shorter than this is a click or a breath, not an answer.
const MIN_LONE_A_MS: u64 = 300;

/// Lines without hesitations, a leading dash, a lone dot or the scrap of a
/// word (see [`tidy`]); a line with nothing left goes, and so does a lone
/// "А" that lasted a blink.
fn tidied(segments: Vec<Segment>) -> Vec<Segment> {
    segments
        .into_iter()
        .filter_map(|s| {
            let text = tidy(&s.text)?;
            let lone_a = text.chars().filter(|c| c.is_alphanumeric()).count() == 1
                && text.to_lowercase().contains('а');
            if lone_a && s.end_ms.saturating_sub(s.start_ms) < MIN_LONE_A_MS {
                return None;
            }
            Some(Segment { text, ..s })
        })
        .collect()
}

/// Letters of one word this far apart: the first one's time is wrong.
const WORD_GAP_MS: i64 = 500;

/// GigaAM CTC gives the first token of a run at 0 ms, however late the word
/// is said ("▁П" at 0, "ривет" at 2.9 s). A token that starts a word and is
/// far ahead of the rest of that word is moved to just before it.
fn snap_word_starts(t: &mut Transcript) {
    for i in 0..t.tokens.len().saturating_sub(1) {
        let (k, next) = (&t.tokens[i], &t.tokens[i + 1]);
        if k.text.starts_with(['\u{2581}', ' '])
            && !next.text.starts_with(['\u{2581}', ' '])
            && next.text.chars().any(char::is_alphanumeric)
            && next.t0_ms - k.t1_ms > WORD_GAP_MS
        {
            let len = (k.t1_ms - k.t0_ms).max(0);
            let at = next.t0_ms;
            let k = &mut t.tokens[i];
            (k.t0_ms, k.t1_ms) = (at - len, at);
        }
    }
}

/// What piece `p` recognized (times from `p.heard.start`), cut to the words
/// whose middle lies in what it owns.
fn owned(t: &Transcript, p: &Piece) -> Transcript {
    let tokens = &t.tokens;
    if p.own == p.heard || !tokens.iter().any(|k| k.t1_ms > k.t0_ms) {
        return t.clone();
    }
    let base = ms(p.heard.start) as i64;
    let (own_from, own_to) = (ms(p.own.start) as i64, ms(p.own.end) as i64);
    // Words: a token beginning with ▁ starts one; pieces and punctuation
    // after it belong to it.
    let mut words: Vec<Range<usize>> = Vec::new();
    for (i, k) in tokens.iter().enumerate() {
        match words.last_mut() {
            Some(w) if !k.text.starts_with(['\u{2581}', ' ']) => w.end = i + 1,
            _ => words.push(i..i + 1),
        }
    }
    let kept: Vec<&Range<usize>> = words
        .iter()
        .filter(|w| {
            // Where its letters are: GigaAM CTC puts a full stop where the
            // pause after the word ends, maybe past the cut.
            let end = tokens[w.start..w.end]
                .iter()
                .rev()
                .find(|k| k.text.chars().any(char::is_alphanumeric))
                .unwrap_or(&tokens[w.end - 1])
                .t1_ms;
            let middle = base + (tokens[w.start].t0_ms + end) / 2;
            (own_from..own_to).contains(&middle)
        })
        .collect();
    let (Some(first), Some(last)) = (kept.first(), kept.last()) else {
        return Transcript::default();
    };
    let (a, b) = (first.start, last.end);
    let spell = |ks: &[transcribe_cpp::Token]| -> String {
        ks.iter().map(|k| k.text.replace('\u{2581}', " ")).collect()
    };
    let squash = |s: &str| s.split_whitespace().collect::<String>();
    let count = |s: &str| squash(s).chars().count();
    let text = if squash(&spell(tokens)) == squash(&t.text) {
        // Cut from the model's text, keeping its spacing.
        let (_, rest) = split_after_chars(&t.text, count(&spell(&tokens[..a])));
        split_after_chars(rest, count(&spell(&tokens[a..b])))
            .0
            .trim()
            .to_string()
    } else {
        spell(&tokens[a..b]).trim().to_string()
    };
    Transcript {
        text,
        tokens: tokens[a..b].to_vec(),
        ..Default::default()
    }
}

/// Words at a cut both pieces kept: each piece puts a word near the cut at
/// its own time, so both can count it as theirs. `next` starting before
/// `prev` ends and repeating its last words (up to 3) loses them.
fn drop_repeat(prev: &Segment, next: &mut Segment) {
    if next.start_ms >= prev.end_ms {
        return;
    }
    let plain = |w: &str| -> String {
        w.chars()
            .filter(|c| c.is_alphanumeric())
            .flat_map(char::to_lowercase)
            .collect()
    };
    let before: Vec<String> = prev.text.split_whitespace().map(plain).collect();
    let after: Vec<&str> = next.text.split_whitespace().collect();
    for k in (1..=3.min(before.len()).min(after.len())).rev() {
        let same = before[before.len() - k..]
            .iter()
            .zip(&after[..k])
            .all(|(a, b)| !a.is_empty() && *a == plain(b));
        if same {
            next.text = after[k..].join(" ");
            next.start_ms = next.start_ms.max(prev.end_ms).min(next.end_ms);
            return;
        }
    }
}

/// Pieces' segments in order; a sentence a cut split in two (the first part
/// ends without . ? ! … and the next follows within a pause) is one again.
fn join_pieces(parts: Vec<Vec<Segment>>) -> Vec<Segment> {
    let mut out: Vec<Segment> = Vec::new();
    for part in parts {
        let mut segments = part.into_iter().peekable();
        if let (Some(prev), Some(first)) = (out.last(), segments.peek_mut()) {
            drop_repeat(prev, first);
            if first.text.trim().is_empty() {
                segments.next();
            }
        }
        let Some(next) = segments.next() else {
            continue;
        };
        match out.last_mut() {
            Some(prev)
                if !prev.text.trim_end().ends_with(['.', '?', '!', '…'])
                    && next.start_ms < prev.end_ms + PAUSE_MS as u64 =>
            {
                prev.text = format!("{} {}", prev.text, next.text);
                prev.end_ms = next.end_ms;
            }
            _ => out.push(next),
        }
        out.extend(segments);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speech_with_pauses(seconds: usize, pauses_at: &[usize]) -> Vec<f32> {
        // Loud everywhere but 400 ms of silence at each `pauses_at` second.
        (0..seconds * RATE)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                if pauses_at
                    .iter()
                    .any(|&p| t >= p as f32 && t < p as f32 + 0.4)
                {
                    0.0
                } else {
                    0.3 * (i as f32 * 0.07).sin()
                }
            })
            .collect()
    }

    #[test]
    fn short_pieces_cover_the_audio_and_cut_in_pauses() {
        let pcm = speech_with_pauses(35, &[7, 15, 19, 28]);
        let pieces = short_pieces(&pcm);
        assert_eq!(pieces[0].own.start, 0);
        assert_eq!(pieces.last().unwrap().own.end, pcm.len());
        for w in pieces.windows(2) {
            assert_eq!(w[0].own.end, w[1].own.start, "back to back");
        }
        for p in &pieces {
            assert!(p.own.len() <= SHORT_MAX);
            assert_eq!(p.heard.start, p.own.start.saturating_sub(CONTEXT));
            assert_eq!(p.heard.end, (p.own.end + CONTEXT).min(pcm.len()));
        }
        for p in &pieces[..pieces.len() - 1] {
            assert!(p.own.len() >= SHORT_MIN);
            // In a pause: silence at the cut.
            assert_eq!(pcm[p.own.end], 0.0, "cut at {} s", p.own.end / RATE);
        }
        // Short audio: one piece, heard as it is.
        let one = short_pieces(&pcm[..8 * RATE]);
        assert_eq!(
            one,
            vec![Piece {
                own: 0..8 * RATE,
                heard: 0..8 * RATE
            }]
        );
    }

    #[test]
    fn a_piece_keeps_the_words_whose_middle_it_owns() {
        // Heard from 8 s; owns 10..20 s. "Закончу" straddles 10 s but its
        // middle is after it; "старое" and "лишнее" are context.
        let t = Transcript {
            text: "старое Закончу тесты. Ещё лишнее".into(),
            tokens: vec![
                token(500, 900, "▁старое"),
                token(1900, 1990, "▁За"),
                token(2000, 2300, "кончу"),
                token(4000, 4300, "▁тесты"),
                token(4300, 4340, "."),
                token(11_000, 11_400, "▁Ещё"),
                token(12_100, 12_500, "▁лишнее"),
            ],
            ..Default::default()
        };
        let p = Piece {
            own: 10 * RATE..20 * RATE,
            heard: 8 * RATE..22 * RATE,
        };
        let kept = owned(&t, &p);
        assert_eq!(kept.text, "Закончу тесты. Ещё");
        assert_eq!(kept.tokens.len(), 5);
        // Normalized text the tokens do not spell: rebuilt from the tokens.
        let t = Transcript {
            text: "старое 20 тестов".into(),
            tokens: vec![
                token(500, 900, "▁старое"),
                token(3000, 3300, "▁двадцать"),
                token(3400, 3800, "▁тестов"),
            ],
            ..Default::default()
        };
        assert_eq!(owned(&t, &p).text, "двадцать тестов");
    }

    #[test]
    fn a_word_start_put_at_the_first_frame_joins_its_word() {
        // GigaAM CTC gives a window's first token at 0 ms, however late
        // the word is said: "▁П" at 0, "ривет" at 2.9 s.
        let mut t = Transcript {
            text: "Привет. Глянь".into(),
            tokens: vec![
                token(0, 40, "▁П"),
                token(2880, 2920, "ри"),
                token(3000, 3120, "вет"),
                token(3240, 3280, "."),
                token(3440, 3720, "▁Глянь"),
            ],
            ..Default::default()
        };
        snap_word_starts(&mut t);
        assert_eq!((t.tokens[0].t0_ms, t.tokens[0].t1_ms), (2840, 2880));
        let segments = timed(0, 4 * RATE, &t);
        // Sentences: "Привет." whole, not "П" and "ривет.".
        assert_eq!(segments[0].text, "Привет.");
        assert_eq!(segments[0].start_ms, 2840);
        assert_eq!(segments[1].text, "Глянь");
        // Letters of one word close together stay as they are.
        let before = t.clone();
        snap_word_starts(&mut t);
        assert_eq!(t.tokens, before.tokens);
    }

    #[test]
    fn a_late_full_stop_does_not_move_a_word_over_the_cut() {
        // GigaAM CTC puts the full stop where the pause ends: "договора"
        // is said at 5.5..6.0 s, its "." comes at 7.8 s. The piece owns up
        // to 6.5 s, so the word is its own; the next piece does not get it.
        let t = Transcript {
            text: "копию договора. А Павлу".into(),
            tokens: vec![
                token(5080, 5120, "▁ко"),
                token(5200, 5360, "пию"),
                token(5480, 5520, "▁до"),
                token(5600, 6000, "говора"),
                token(7800, 7840, "."),
                token(8000, 8040, "▁А"),
                token(8240, 8520, "▁Павлу"),
            ],
            ..Default::default()
        };
        let here = Piece {
            own: 0..6 * RATE + RATE / 2,
            heard: 0..9 * RATE,
        };
        assert_eq!(owned(&t, &here).text, "копию договора.");
        let next = Piece {
            own: 6 * RATE + RATE / 2..12 * RATE,
            heard: 0..14 * RATE,
        };
        assert_eq!(owned(&t, &next).text, "А Павлу");
    }

    #[test]
    fn recognized_lines_are_tidied() {
        let seg = |a, text: &str| Segment {
            start_ms: a,
            end_ms: a + 500,
            text: text.into(),
        };
        assert_eq!(
            tidied(vec![
                seg(0, "— Э-э, да."),
                seg(1000, "."),
                seg(2000, "Хмм.")
            ]),
            vec![seg(0, "Да.")]
        );
    }

    #[test]
    fn a_lone_a_that_lasted_a_blink_goes() {
        let seg = |ms, text: &str| Segment {
            start_ms: 0,
            end_ms: ms,
            text: text.into(),
        };
        assert_eq!(
            tidied(vec![
                seg(40, "А."),
                seg(600, "А."),
                seg(40, "Да."),
                seg(40, "Я.")
            ]),
            vec![seg(600, "А."), seg(40, "Да."), seg(40, "Я.")]
        );
    }

    #[test]
    fn a_sentence_split_by_a_cut_is_joined() {
        let seg = |a, b, text: &str| Segment {
            start_ms: a,
            end_ms: b,
            text: text.into(),
        };
        let joined = join_pieces(vec![
            vec![seg(0, 2000, "Первая."), seg(2500, 9800, "Свой магазин")],
            vec![
                seg(10_100, 12_000, "создаёшь, там скрипт."),
                seg(12_500, 13_000, "Да."),
            ],
            vec![seg(20_000, 21_000, "после паузы")],
            vec![seg(30_000, 31_000, "Новая")],
        ]);
        assert_eq!(
            joined,
            vec![
                seg(0, 2000, "Первая."),
                seg(2500, 12_000, "Свой магазин создаёшь, там скрипт."),
                seg(12_500, 13_000, "Да."),
                seg(20_000, 21_000, "после паузы"),
                seg(30_000, 31_000, "Новая"),
            ]
        );
    }

    #[test]
    fn a_word_both_pieces_kept_at_a_cut_is_written_once() {
        let seg = |a, b, text: &str| Segment {
            start_ms: a,
            end_ms: b,
            text: text.into(),
        };
        // Each piece heard "есть" across the cut at its own time.
        let joined = join_pieces(vec![
            vec![seg(0, 6000, "У нас есть")],
            vec![seg(5900, 8000, "есть два варианта.")],
            vec![seg(8100, 9000, "Два, два.")],
            vec![seg(9100, 10_000, "Два варианта")],
        ]);
        assert_eq!(
            joined,
            vec![
                seg(0, 8000, "У нас есть два варианта."),
                seg(8100, 9000, "Два, два."),
                seg(9100, 10_000, "Два варианта"),
            ]
        );
        // Several words, and a piece left with nothing.
        let joined = join_pieces(vec![
            vec![seg(0, 6000, "отправь копию договора.")],
            vec![
                seg(5500, 6100, "Копию договора."),
                seg(7000, 8000, "А Павлу"),
            ],
        ]);
        assert_eq!(
            joined,
            vec![
                seg(0, 6000, "отправь копию договора."),
                seg(7000, 8000, "А Павлу")
            ]
        );
    }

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
