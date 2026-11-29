//! Ported from Yogurt (MIT), app/src/main/asr/chunker.ts:
//! https://github.com/FrigadeHQ/yogurt/blob/26e49a41f7a3d87acb9761ca76d5d27314d963d3/app/src/main/asr/chunker.ts
//! Changed in Hutarka: Rust; no partials (the open piece read while someone
//! still talks); pieces are returned instead of passed to a callback.
//!
//! Cuts each track's audio into pieces of speech for the recognizer. Models
//! drop lines on long audio, so they only ever get short pieces cut at
//! pauses. A piece ends at 1 s of silence, or at the length limit (15 s
//! unless set shorter, see [`MaxPiece`]), cut at the quietest 100 ms in its
//! last 2 s.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::meeting::protocol::Track;

/// The longest piece of continuous speech, 4 to 15 s. Shared: a change
/// reaches the meeting recording now, from its open piece on. Shorter shows
/// fast talk sooner; longer gives the recognizer more to go on.
#[derive(Debug, Clone)]
pub struct MaxPiece(Arc<AtomicU64>);

impl MaxPiece {
    pub const MIN_MS: u64 = 4000;
    pub const MAX_MS: u64 = 15_000;

    pub fn ms(&self) -> u64 {
        self.0.load(Ordering::Relaxed)
    }

    pub fn set_ms(&self, ms: u64) {
        self.0
            .store(ms.clamp(Self::MIN_MS, Self::MAX_MS), Ordering::Relaxed);
    }

    fn wins(&self) -> usize {
        (self.ms() / 100) as usize
    }
}

impl Default for MaxPiece {
    fn default() -> Self {
        Self(Arc::new(AtomicU64::new(Self::MAX_MS)))
    }
}

/// A piece of one track's speech.
#[derive(Debug, Clone, PartialEq)]
pub struct Chunk {
    pub track: Track,
    /// Meeting time of the first sample.
    pub start_ms: u64,
    pub samples: Vec<f32>,
    /// How much of it is clearly speech (well over the track's noise
    /// floor): under 300 ms is a faint sound, not someone talking.
    pub clear_ms: u64,
    /// Ended by the 15 s limit, not a pause: the speech goes on in the next
    /// piece of the track, maybe mid-sentence.
    pub cut: bool,
}

const RATE: usize = 16_000;
/// 100 ms.
const WIN: usize = RATE / 10;
/// 1 s: at 600 ms a room conversation came out as 1-2 s scraps, which the
/// recognizer reads worse than whole sentences.
const SILENCE_WINS: usize = 10;
/// A little quiet at the end so the last word isn't clipped.
const KEEP_SILENCE_WINS: usize = 2;
const SEARCH_WINS: usize = 20;
const MIN_VOICED_WINS: usize = 3;
/// The track's noise floor is its quietest tenth over the last minute.
/// Speech is a window louder than 1.5x that, kept between -56 dB and
/// -34 dB: a quiet headset and a noisy room both work with a ratio, not a
/// level. The gate only has to find where someone may be talking. At 3x
/// the quietest fifth, a standup heard through a laptop's mic lost two
/// thirds of its words: with people talking all the time the quietest
/// fifth is already speech.
const FLOOR_SHARE: f64 = 0.1;
const SPEECH_FACTOR: f32 = 1.5;
/// Clearly speech: 3x a level of 3x the noise floor (that level kept within
/// the same limits). Over faint sounds whose loudest windows stayed under
/// this (-51 dB and below) a recognizer wrote "Thank you.", while the
/// quietest real sentence had several over it (-43 dB).
const LOUD_FACTOR: f32 = 3.0;
const CLEAR_FACTOR: f32 = 3.0;
const MIN_THRESHOLD: f32 = 0.0015;
const MAX_THRESHOLD: f32 = 0.02;
const START_THRESHOLD: f32 = 0.004;
const HISTORY_WINS: usize = 600;
const WARMUP_WINS: usize = 20;
/// A jump in meeting time bigger than this is a pause or a restart, not the
/// next frame.
const GAP_MS: f64 = 200.0;

struct Win {
    samples: Vec<f32>,
    rms: f32,
    voiced: bool,
    clear: bool,
}

struct Open {
    start_ms: u64,
    wins: Vec<Win>,
}

#[derive(Default)]
struct State {
    /// Meeting time where the next frame should start; `None` before the
    /// first.
    next: Option<f64>,
    /// Samples not yet a whole window.
    rest: Vec<f32>,
    /// The piece being collected.
    open: Option<Open>,
    /// Meeting time of the window being filled.
    win_start: u64,
    /// Loudness of the last minute of windows, for the noise floor.
    history: std::collections::VecDeque<f32>,
}

#[derive(Default)]
pub struct Chunker {
    tracks: [State; 2],
    max: MaxPiece,
}

fn index(track: Track) -> usize {
    match track {
        Track::Me => 0,
        Track::Them => 1,
    }
}

fn rms_of(xs: &[f32]) -> f32 {
    let sum: f32 = xs.iter().map(|x| x * x).sum();
    (sum / xs.len().max(1) as f32).sqrt()
}

/// A piece out of `wins`, unless it is too little speech to read.
fn emit(track: Track, start_ms: u64, wins: &[Win], cut: bool, out: &mut Vec<Chunk>) {
    if wins.iter().filter(|w| w.voiced).count() < MIN_VOICED_WINS {
        return;
    }
    out.push(Chunk {
        track,
        start_ms,
        samples: wins
            .iter()
            .flat_map(|w| w.samples.iter().copied())
            .collect(),
        clear_ms: wins.iter().filter(|w| w.clear).count() as u64 * 100,
        cut,
    });
}

/// A piece ended: trailing quiet beyond a little is cut off.
fn close(track: Track, st: &mut State, out: &mut Vec<Chunk>) {
    let Some(open) = st.open.take() else {
        return;
    };
    let mut end = open.wins.len();
    while end > 0 && !open.wins[end - 1].voiced {
        end -= 1;
    }
    let keep = open.wins.len().min(end + KEEP_SILENCE_WINS);
    emit(track, open.start_ms, &open.wins[..keep], false, out);
}

/// How loud speech may be (voiced) and clearly is (clear) on this track,
/// judged against what it sounds like when nobody talks.
fn thresholds(st: &mut State, rms: f32) -> (f32, f32) {
    st.history.push_back(rms);
    if st.history.len() > HISTORY_WINS {
        st.history.pop_front();
    }
    if st.history.len() < WARMUP_WINS {
        return (START_THRESHOLD, START_THRESHOLD * CLEAR_FACTOR);
    }
    let mut sorted: Vec<f32> = st.history.iter().copied().collect();
    sorted.sort_by(f32::total_cmp);
    let floor = sorted[(sorted.len() as f64 * FLOOR_SHARE) as usize];
    let level = |factor: f32| (floor * factor).clamp(MIN_THRESHOLD, MAX_THRESHOLD);
    (level(SPEECH_FACTOR), level(LOUD_FACTOR) * CLEAR_FACTOR)
}

fn add_window(track: Track, st: &mut State, w: Win, max_wins: usize, out: &mut Vec<Chunk>) {
    let Some(open) = st.open.as_mut() else {
        if w.voiced {
            st.open = Some(Open {
                start_ms: st.win_start,
                wins: vec![w],
            });
        }
        st.win_start += 100;
        return;
    };
    open.wins.push(w);
    st.win_start += 100;
    let quiet = open.wins.iter().rev().take_while(|w| !w.voiced).count();
    if quiet >= SILENCE_WINS {
        close(track, st, out);
        return;
    }
    if open.wins.len() >= max_wins {
        // The quietest of the last 2 s; the first of equals, so a flat run
        // cuts as early as it may.
        let from = open.wins.len() - SEARCH_WINS;
        let mut cut = from;
        for i in from..open.wins.len() {
            if open.wins[i].rms < open.wins[cut].rms {
                cut = i;
            }
        }
        let tail = open.wins.split_off(cut + 1);
        let head_start = open.start_ms;
        let head = std::mem::replace(&mut open.wins, tail);
        open.start_ms = head_start + head.len() as u64 * 100;
        if open.wins.is_empty() {
            st.open = None;
        }
        emit(track, head_start, &head, true, out);
    }
}

impl Chunker {
    #[cfg(test)]
    pub fn new() -> Self {
        Self::default()
    }

    /// Pieces of continuous speech end at `max`.
    pub fn with_max(max: MaxPiece) -> Self {
        Self {
            max,
            ..Self::default()
        }
    }

    /// `ms` is the meeting time of `samples[0]`; frames may be any size.
    /// Returns the pieces this frame finished.
    pub fn push(&mut self, track: Track, ms: u64, samples: &[f32]) -> Vec<Chunk> {
        let mut out = Vec::new();
        let max_wins = self.max.wins();
        let st = &mut self.tracks[index(track)];
        if st
            .next
            .is_some_and(|next| (ms as f64 - next).abs() > GAP_MS)
        {
            close(track, st, &mut out);
            st.next = None;
        }
        if st.next.is_none() {
            st.win_start = ms;
            st.rest.clear();
        }
        st.next = Some(ms as f64 + samples.len() as f64 / 16.0);
        let mut buf = std::mem::take(&mut st.rest);
        buf.extend_from_slice(samples);
        let (whole, rest) = buf.as_chunks::<WIN>();
        for frame in whole {
            let rms = rms_of(frame);
            let (voiced, clear) = thresholds(st, rms);
            let w = Win {
                samples: frame.to_vec(),
                rms,
                voiced: rms >= voiced,
                clear: rms >= clear,
            };
            add_window(track, st, w, max_wins, &mut out);
        }
        st.rest = rest.to_vec();
        out
    }

    /// The meeting ended: whatever is being collected goes out.
    pub fn flush(&mut self) -> Vec<Chunk> {
        let mut out = Vec::new();
        for track in [Track::Me, Track::Them] {
            let st = &mut self.tracks[index(track)];
            close(track, st, &mut out);
            st.rest.clear();
            st.next = None;
        }
        out
    }

    /// Someone on this track is mid-sentence: a piece is being collected.
    pub fn is_open(&self, track: Track) -> bool {
        self.tracks[index(track)].open.is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn silence(ms: usize) -> Vec<f32> {
        vec![0.0; ms * 16]
    }

    /// A 220 Hz tone at `amp` (rms is amp / √2).
    fn tone(ms: usize, amp: f32) -> Vec<f32> {
        (0..ms * 16)
            .map(|i| amp * (i as f32 * 2.0 * std::f32::consts::PI * 220.0 / 16_000.0).sin())
            .collect()
    }

    fn speech(ms: usize) -> Vec<f32> {
        tone(ms, 0.05)
    }

    /// Feeds `audio` from meeting time `start` in frames of `frame` samples.
    fn feed(c: &mut Chunker, track: Track, start: u64, audio: &[f32], frame: usize) -> Vec<Chunk> {
        let mut out = Vec::new();
        for (i, f) in audio.chunks(frame).enumerate() {
            out.extend(c.push(track, start + (i * frame / 16) as u64, f));
        }
        out
    }

    fn len_ms(c: &Chunk) -> u64 {
        c.samples.len() as u64 / 16
    }

    #[test]
    fn piece_ends_after_one_second_of_silence() {
        let audio = [silence(3000), speech(2000), silence(1200)].concat();
        let got = feed(&mut Chunker::new(), Track::Me, 0, &audio, 1600);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].track, Track::Me);
        assert_eq!(got[0].start_ms, 3000);
        assert_eq!(len_ms(&got[0]), 2200);
        assert_eq!(got[0].clear_ms, 2000);
    }

    #[test]
    fn long_speech_is_cut_by_fifteen_seconds() {
        let audio = [silence(3000), speech(20_000), silence(1200)].concat();
        let got = feed(&mut Chunker::new(), Track::Them, 0, &audio, 1600);
        assert_eq!(got.len(), 2);
        assert!(len_ms(&got[0]) <= 15_000);
        assert_eq!(got[1].start_ms, got[0].start_ms + len_ms(&got[0]));
        assert!(got[0].cut, "ended by the limit, speech goes on");
        assert!(!got[1].cut, "ended by a pause");
    }

    #[test]
    fn shorter_limit_cuts_sooner() {
        let max = MaxPiece::default();
        max.set_ms(6000);
        let audio = [silence(3000), speech(20_000), silence(1200)].concat();
        let got = feed(&mut Chunker::with_max(max), Track::Them, 0, &audio, 1600);
        assert!(got.len() >= 4, "{}", got.len());
        for c in &got[..got.len() - 1] {
            assert!(len_ms(c) <= 6000 && c.cut, "{}", len_ms(c));
        }
    }

    #[test]
    fn limit_change_reaches_the_open_piece() {
        let max = MaxPiece::default();
        let mut c = Chunker::with_max(max.clone());
        let first = feed(
            &mut c,
            Track::Me,
            0,
            &[silence(1000), speech(5000)].concat(),
            1600,
        );
        assert!(first.is_empty());
        max.set_ms(4000);
        let next = feed(&mut c, Track::Me, 6000, &speech(1000), 1600);
        assert_eq!(next.len(), 1);
        assert!(len_ms(&next[0]) <= 4000 + 100, "{}", len_ms(&next[0]));
    }

    #[test]
    fn limit_is_kept_between_four_and_fifteen_seconds() {
        let max = MaxPiece::default();
        assert_eq!(max.ms(), 15_000);
        max.set_ms(1000);
        assert_eq!(max.ms(), 4000);
        max.set_ms(60_000);
        assert_eq!(max.ms(), 15_000);
    }

    #[test]
    fn short_sound_is_dropped() {
        let audio = [silence(3000), speech(200), silence(1500)].concat();
        assert!(feed(&mut Chunker::new(), Track::Me, 0, &audio, 1600).is_empty());
    }

    #[test]
    fn faint_sound_is_voiced_but_not_clear() {
        // rms about 0.003: over the voiced floor (0.0015), under clear (0.0045).
        let audio = [silence(3000), tone(1000, 0.0042), silence(1200)].concat();
        let got = feed(&mut Chunker::new(), Track::Me, 0, &audio, 1600);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].clear_ms, 0);
    }

    #[test]
    fn time_jump_closes_the_open_piece() {
        let mut c = Chunker::new();
        let mut got = feed(
            &mut c,
            Track::Me,
            0,
            &[silence(3000), speech(2000)].concat(),
            1600,
        );
        assert!(got.is_empty() && c.is_open(Track::Me));
        got = feed(&mut c, Track::Me, 10_000, &speech(2000), 1600);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].start_ms, 3000);
        got = c.flush();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].start_ms, 10_000);
    }

    #[test]
    fn frames_of_any_size_line_up() {
        let audio = [
            silence(2000),
            speech(1500),
            silence(1500),
            speech(3000),
            silence(1200),
        ]
        .concat();
        let small = feed(&mut Chunker::new(), Track::Me, 500, &audio, 160);
        let odd = feed(&mut Chunker::new(), Track::Me, 500, &audio, 1000);
        assert_eq!(small.len(), 2);
        assert_eq!(small, odd);
    }

    #[test]
    fn tracks_are_cut_apart() {
        let mut c = Chunker::new();
        feed(
            &mut c,
            Track::Me,
            0,
            &[silence(2000), speech(1000)].concat(),
            1600,
        );
        assert!(c.is_open(Track::Me) && !c.is_open(Track::Them));
        feed(&mut c, Track::Them, 0, &silence(3000), 1600);
        assert!(c.is_open(Track::Me));
    }

    #[test]
    fn flush_gives_the_open_piece() {
        let mut c = Chunker::new();
        feed(
            &mut c,
            Track::Them,
            0,
            &[silence(2000), speech(1000)].concat(),
            1600,
        );
        let got = c.flush();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].start_ms, 2000);
        assert!(!c.is_open(Track::Them));
    }
}
