//! Ported from Yogurt (MIT), app/src/main/asr/echoDetect.ts:
//! https://github.com/FrigadeHQ/yogurt/blob/26e49a41f7a3d87acb9761ca76d5d27314d963d3/app/src/main/asr/echoDetect.ts
//! Changed in Hutarka: Rust; the verbatim counter (no longer evidence in
//! Yogurt either) is left out.
//!
//! Is the other side's voice reaching the mic (no headphones)? Decided from
//! the audio, not the words: the mic's loudness envelope is compared with
//! the system track's over 2 s windows while both carry sound; their voice
//! from the speakers makes the two move together, a little late, at the same
//! lag every time. Two people talking over each other correlate now and
//! then, at random lags; so echo is a rate (a good share of the active
//! windows) at a steady lag, never a count. Without this evidence no line is
//! ever marked as an echo.
//!
//! Once the room's lag is known, each mic line is also judged on its own
//! span (`over`): the windows have holes, and the leak's level on the mic
//! tells the person's own voice apart from their copy. The envelopes of the
//! last two hours are kept (10 ms blocks, 2.9 MB a track) and every verdict
//! given is remembered.

use std::collections::{HashMap, HashSet};

use super::echo::{EchoAudio, Moment};
use crate::meeting::protocol::Track;

const BLOCK_MS: i64 = 10;
const WINDOW_BLOCKS: i64 = 200;
const WINDOW_MS: i64 = WINDOW_BLOCKS * BLOCK_MS;
const MAX_LAG_BLOCKS: i64 = 30;
/// Two hours of envelope; a line is judged within seconds of being said and
/// its verdict kept.
const RING_BLOCKS: i64 = 2 * 3600 * 100;
/// Them is talking in a window from this mean level up; the mic shows
/// something from this up.
const THEM_LOUD: f32 = 0.004;
const ME_SOME: f32 = 0.0006;
const CORRELATED: f64 = 0.6;
/// Evidence: at least this many windows with both sides active, and either
/// most of them correlated (a room has more than one path from the speakers
/// to the mic, so the lag can split in two), or a good share of them at one
/// steady lag.
const MIN_ACTIVE: usize = 10;
const MIN_RATE: f64 = 0.4;
const MIN_STEADY: f64 = 0.7;
const STRONG_RATE: f64 = 0.55;
/// A line is judged on its own audio only with this much of their speech
/// inside it (blocks of 10 ms).
const LINE_MIN_SPEAKING: usize = 20;
/// A scrap of a word is judged on its own audio with this much of their
/// speech inside it (blocks of 10 ms), if the mic followed it closely.
const SCRAP_MIN_SPEAKING: usize = 10;
const FOLLOW_CORR: f64 = 0.75;
/// A lag behind this share of the correlated windows is one the room has.
const KNOWN_LAG_SHARE: f64 = 0.2;
const LAG_SLACK: i64 = 2;
/// The mic over the whole line may be this many times the leak's usual
/// level and still be judged by the words.
const LOUD_RATIO: f64 = 2.0;
/// Nothing on the mic but their voice: it follows their track closely, at
/// the leak's level, over a good part of the line.
const PURE_CORR: f64 = 0.8;
const PURE_RATIO: f64 = 1.5;
const PURE_COVER: f64 = 0.4;

pub struct EchoDetector {
    env: [Vec<f32>; 2],
    latest: [i64; 2],
    next_check: i64,
    /// Windows where both sides carried sound.
    pub active: usize,
    /// Of those, the windows where the mic followed the system track: at
    /// what lag (blocks), and how loud the mic was next to their track.
    lags: Vec<i64>,
    ratios: Vec<f64>,
    correlated: HashSet<i64>,
    verdicts: HashMap<(u64, u64), Moment>,
}

impl Default for EchoDetector {
    fn default() -> Self {
        Self::new()
    }
}

fn index(track: Track) -> usize {
    match track {
        Track::Me => 0,
        Track::Them => 1,
    }
}

const ME: usize = 0;
const THEM: usize = 1;

fn mean(xs: &[f32]) -> f64 {
    xs.iter().map(|&x| x as f64).sum::<f64>() / xs.len().max(1) as f64
}

fn pearson(a: &[f32], b: &[f32]) -> f64 {
    let n = a.len().min(b.len());
    if n == 0 {
        return 0.0;
    }
    let (ma, mb) = (mean(&a[..n]), mean(&b[..n]));
    let (mut cov, mut va, mut vb) = (0.0, 0.0, 0.0);
    for i in 0..n {
        let (x, y) = (a[i] as f64 - ma, b[i] as f64 - mb);
        cov += x * y;
        va += x * x;
        vb += y * y;
    }
    if va > 0.0 && vb > 0.0 {
        cov / (va * vb).sqrt()
    } else {
        0.0
    }
}

impl EchoDetector {
    pub fn new() -> Self {
        Self {
            env: [
                vec![0.0; RING_BLOCKS as usize],
                vec![0.0; RING_BLOCKS as usize],
            ],
            latest: [-1, -1],
            next_check: WINDOW_BLOCKS,
            active: 0,
            lags: Vec::new(),
            ratios: Vec::new(),
            correlated: HashSet::new(),
            verdicts: HashMap::new(),
        }
    }

    /// Windows where the mic followed their track.
    #[cfg(test)]
    pub fn windows(&self) -> usize {
        self.lags.len()
    }

    pub fn push(&mut self, track: Track, ms: u64, samples: &[f32]) {
        let k = index(track);
        let first = ms as i64 / BLOCK_MS;
        let per = (16 * BLOCK_MS) as usize;
        // A jump forward (a pause, a restart) leaves blocks from two hours
        // ago in the ring: they are silence now.
        if first > self.latest[k] + 1 {
            for i in (self.latest[k] + 1).max(first - RING_BLOCKS)..first {
                self.env[k][i.rem_euclid(RING_BLOCKS) as usize] = 0.0;
            }
        }
        for (b, block) in samples.chunks(per).enumerate() {
            let sum: f32 = block.iter().map(|x| x * x).sum();
            let idx = first + b as i64;
            self.env[k][idx.rem_euclid(RING_BLOCKS) as usize] = (sum / block.len() as f32).sqrt();
            if idx > self.latest[k] {
                self.latest[k] = idx;
            }
        }
        // A window is looked at once both tracks have reached past it (the
        // mic's lagged blocks included); a gap in either track lets the
        // window go unchecked rather than hold every later one.
        loop {
            let ready = self.latest[THEM] >= self.next_check - 1
                && self.latest[ME] >= self.next_check + MAX_LAG_BLOCKS - 1;
            if ready {
                self.check(self.next_check - WINDOW_BLOCKS, self.next_check);
                self.next_check += WINDOW_BLOCKS;
                continue;
            }
            if self.latest[THEM] > self.next_check + 2 * WINDOW_BLOCKS {
                self.next_check += WINDOW_BLOCKS;
                continue;
            }
            break;
        }
    }

    /// Still in the ring: recorded, and within the last two hours.
    fn in_ring(&self, k: usize, idx: i64) -> bool {
        idx >= 0 && idx <= self.latest[k] && idx > self.latest[k] - RING_BLOCKS
    }

    /// A block nobody recorded (before the first sound, a pause, after the
    /// latest) is silence.
    fn at(&self, k: usize, idx: i64) -> f32 {
        if self.in_ring(k, idx) {
            self.env[k][idx.rem_euclid(RING_BLOCKS) as usize]
        } else {
            0.0
        }
    }

    /// One 2 s window of their track against the mic's, at lags of 0 to
    /// 300 ms.
    fn check(&mut self, from: i64, to: i64) {
        let them: Vec<f32> = (from..to).map(|i| self.at(THEM, i)).collect();
        let me: Vec<Vec<f32>> = (0..=MAX_LAG_BLOCKS)
            .map(|lag| (from..to).map(|i| self.at(ME, i + lag)).collect())
            .collect();
        if mean(&them) < THEM_LOUD as f64 || mean(&me[0]) < ME_SOME as f64 {
            return;
        }
        self.active += 1;
        // Only the moments they are speaking count: the person's own words
        // in the same window would drown a faint leak.
        let speaking: Vec<bool> = them.iter().map(|&v| v >= THEM_LOUD).collect();
        let pick = |xs: &[f32]| -> Vec<f32> {
            xs.iter()
                .zip(&speaking)
                .filter(|(_, s)| **s)
                .map(|(x, _)| *x)
                .collect()
        };
        let t = pick(&them);
        if t.len() < 20 {
            return;
        }
        let (mut best, mut best_lag) = (0.0, 0);
        for (lag, m) in me.iter().enumerate() {
            let c = pearson(&t, &pick(m));
            if c > best {
                best = c;
                best_lag = lag;
            }
        }
        if best >= CORRELATED {
            self.lags.push(best_lag as i64);
            self.ratios.push(mean(&pick(&me[best_lag])) / mean(&t));
            self.correlated.insert(from / WINDOW_BLOCKS);
        }
    }

    fn lag_counts(&self) -> HashMap<i64, usize> {
        let mut count = HashMap::new();
        for &l in &self.lags {
            *count.entry(l).or_default() += 1;
        }
        count
    }

    /// The lags the room has shown (blocks).
    fn known_lags(&self) -> Vec<i64> {
        let mut lags: Vec<i64> = self
            .lag_counts()
            .into_iter()
            .filter(|&(_, n)| n as f64 / self.lags.len() as f64 >= KNOWN_LAG_SHARE)
            .map(|(l, _)| l)
            .collect();
        lags.sort_unstable();
        lags
    }

    /// The leak's usual level on the mic, as a share of their track's: the
    /// middle of the correlated windows.
    fn gain(&self) -> f64 {
        let mut r = self.ratios.clone();
        r.sort_by(f64::total_cmp);
        r.get(r.len() / 2).copied().unwrap_or(0.0)
    }
}

impl EchoAudio for EchoDetector {
    /// Echo has been heard in this meeting: a steady share of the active
    /// windows, at one lag.
    fn present(&self) -> bool {
        let rate = self.lags.len() as f64 / self.active.max(1) as f64;
        if self.active < MIN_ACTIVE || rate < MIN_RATE {
            return false;
        }
        if rate >= STRONG_RATE {
            return true;
        }
        let counts = self.lag_counts();
        let Some((&mode, _)) = counts.iter().max_by_key(|&(l, n)| (*n, -*l)) else {
            return false;
        };
        let steady = self.lags.iter().filter(|l| (*l - mode).abs() <= 1).count();
        steady as f64 / self.lags.len() as f64 >= MIN_STEADY
    }

    /// The mic followed the system track in the window holding this moment.
    fn correlated_at(&self, ms: i64) -> bool {
        self.correlated.contains(&ms.div_euclid(WINDOW_MS))
    }

    /// A mic line judged by its own audio. `None` before the room's lag is
    /// known, and for audio older than two hours never asked about. Their
    /// voice hardly inside the line: none of the three.
    fn over(&mut self, start_ms: u64, end_ms: u64) -> Option<Moment> {
        let key = (start_ms, end_ms);
        if let Some(m) = self.verdicts.get(&key) {
            return Some(*m);
        }
        let known = self.known_lags();
        if known.is_empty() {
            return None;
        }
        let a = start_ms as i64 / BLOCK_MS;
        let b = (end_ms as i64 + BLOCK_MS - 1) / BLOCK_MS;
        if !self.in_ring(THEM, a) || !self.in_ring(ME, a) {
            return None;
        }
        let them: Vec<f32> = (a..b).map(|i| self.at(THEM, i)).collect();
        let speaking = them.iter().filter(|&&v| v >= THEM_LOUD).count();
        let verdict = if speaking < SCRAP_MIN_SPEAKING {
            Moment::default()
        } else {
            // The whole span, pauses included: the person's own words in the
            // pauses pull the correlation down and the level up, as they
            // should.
            let (mut best, mut best_lag) = (0.0, known[0]);
            for &k in &known {
                for lag in (k - LAG_SLACK).max(0)..=(k + LAG_SLACK).min(MAX_LAG_BLOCKS) {
                    let me: Vec<f32> = (a..b).map(|i| self.at(ME, i + lag)).collect();
                    let c = pearson(&them, &me);
                    if c > best {
                        best = c;
                        best_lag = lag;
                    }
                }
            }
            let me: Vec<f32> = (a..b).map(|i| self.at(ME, i + best_lag)).collect();
            let ratio = mean(&me) / mean(&them);
            let g = self.gain();
            let cover = speaking as f64 / (b - a).max(1) as f64;
            let loud = ratio <= LOUD_RATIO * g;
            let enough = speaking >= LINE_MIN_SPEAKING;
            Moment {
                correlated: enough && best >= CORRELATED,
                loud: enough && loud,
                pure: enough && best >= PURE_CORR && ratio <= PURE_RATIO * g && cover >= PURE_COVER,
                follows: best >= FOLLOW_CORR && loud,
            }
        };
        self.verdicts.insert(key, verdict);
        Some(verdict)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 16_000;

    struct Rnd(u64);
    impl Rnd {
        fn next(&mut self) -> f32 {
            self.0 = (self.0.wrapping_mul(1_103_515_245).wrapping_add(12_345)) & 0x7fff_ffff;
            self.0 as f32 / 0x7fff_ffff as f32
        }
    }

    /// Speech-like bursts: 300 ms on, 200 ms off, with a tone inside.
    fn bursts(sec: f32, amp: f32, seed: u64) -> Vec<f32> {
        let mut r = Rnd(seed);
        (0..(sec * RATE as f32) as usize)
            .map(|i| {
                let t = i as f32 / RATE as f32;
                let on = if t % 0.5 < 0.3 { 1.0 } else { 0.02 };
                amp * on * ((i as f32 / 7.0).sin() * 0.6 + (r.next() - 0.5) * 0.8)
            })
            .collect()
    }

    /// Speech-like bursts with random lengths and pauses.
    fn speech(sec: usize, seed: u64, amp: f32) -> Vec<f32> {
        let mut r = Rnd(seed);
        let mut out = vec![0.0; sec * RATE];
        let mut i = 0;
        while i < out.len() {
            let on = ((0.08 + r.next() * 0.25) * RATE as f32) as usize;
            let long = r.next() < 0.15;
            let off = ((0.03 + r.next() * if long { 0.6 } else { 0.12 }) * RATE as f32) as usize;
            let a = amp * (0.3 + r.next());
            for k in 0..on {
                if i >= out.len() {
                    break;
                }
                out[i] = a
                    * (std::f32::consts::PI * k as f32 / on as f32).sin()
                    * (r.next() - 0.5)
                    * 2.0;
                i += 1;
            }
            for _ in 0..off {
                if i >= out.len() {
                    break;
                }
                out[i] = 0.001 * (r.next() - 0.5);
                i += 1;
            }
        }
        out
    }

    /// The other side leaking into the mic: quieter, late.
    fn leak(them: &[f32], gain: f32, delay_ms: usize) -> Vec<f32> {
        let d = delay_ms * 16;
        (0..them.len())
            .map(|i| if i >= d { gain * them[i - d] } else { 0.0 })
            .collect()
    }

    fn run(me: &[f32], them: &[f32]) -> EchoDetector {
        let mut det = EchoDetector::new();
        let mut i = 0;
        while i < me.len().max(them.len()) {
            if i < them.len() {
                det.push(
                    Track::Them,
                    (i / 16) as u64,
                    &them[i..(i + 1600).min(them.len())],
                );
            }
            if i < me.len() {
                det.push(Track::Me, (i / 16) as u64, &me[i..(i + 1600).min(me.len())]);
            }
            i += 1600;
        }
        det
    }

    #[test]
    fn headphones_give_no_echo() {
        let them = bursts(12.0, 0.3, 1);
        assert!(!run(&vec![0.0; them.len()], &them).present());
        let own: Vec<f32> = bursts(12.0, 0.3, 7)
            .iter()
            .enumerate()
            .map(|(i, v)| {
                if (i as f32 / RATE as f32) % 0.7 < 0.35 {
                    *v
                } else {
                    0.01 * v
                }
            })
            .collect();
        assert!(!run(&own, &them).present());
    }

    #[test]
    fn their_voice_from_the_speakers_is_echo() {
        let them = bursts(24.0, 0.3, 1);
        let det = run(&leak(&them, 0.3, 60), &them);
        assert!(det.present());
        assert!(det.windows() >= 3);
    }

    #[test]
    fn talking_over_each_other_is_never_echo() {
        for me_amp in [0.2, 0.002] {
            for seed in 1..=5u64 {
                let det = run(
                    &speech(180, seed * 104_729 + 3, me_amp),
                    &speech(180, seed * 7919, 0.2),
                );
                assert!(!det.present(), "mic amp {me_amp} seed {seed}");
            }
        }
    }

    #[test]
    fn a_real_leak_is_heard_within_a_minute() {
        let them = speech(60, 7919, 0.2);
        let det = run(&leak(&them, 0.3, 60), &them);
        assert!(det.present());
        assert!(det.correlated_at(30_000));
    }

    #[test]
    fn two_paths_from_the_speakers_still_count() {
        let them = bursts(30.0, 0.3, 1);
        let half = 15 * RATE;
        let me = [leak(&them[..half], 0.3, 60), leak(&them[half..], 0.3, 140)].concat();
        assert!(run(&me, &them).present());
    }

    #[test]
    fn ten_active_windows_are_needed() {
        let them = bursts(24.0, 0.3, 1);
        let det = run(&leak(&them, 0.3, 60), &them);
        assert!(det.active >= 10 && det.present());
        let short = bursts(16.0, 0.3, 1);
        let det = run(&leak(&short, 0.3, 60), &short);
        assert!(det.active < 10 && !det.present());
    }

    #[test]
    fn a_line_of_pure_leak_is_judged_pure() {
        let them = bursts(24.0, 0.3, 1);
        let mut det = run(&leak(&them, 0.3, 60), &them);
        let m = det.over(14_000, 18_000).expect("lag known");
        assert!(m.correlated && m.loud && m.pure, "{m:?}");
        assert_eq!(det.over(14_000, 18_000), Some(m));
    }

    #[test]
    fn a_scrap_of_leak_follows_but_is_not_judged_pure() {
        let them = bursts(24.0, 0.3, 1);
        let mut det = run(&leak(&them, 0.3, 60), &them);
        // 150 ms inside one of their bursts: too little of them for the
        // whole-line verdicts, enough for a scrap.
        let m = det.over(14_100, 14_250).expect("lag known");
        assert!(m.follows && !m.correlated && !m.pure, "{m:?}");
    }

    #[test]
    fn a_scrap_louder_than_the_leak_does_not_follow() {
        let them = bursts(24.0, 0.3, 1);
        let mut me = leak(&them, 0.3, 60);
        for v in &mut me[14_100 * 16..14_250 * 16] {
            *v *= 10.0;
        }
        let mut det = run(&me, &them);
        let m = det.over(14_100, 14_250).expect("lag known");
        assert!(!m.follows, "{m:?}");
    }

    #[test]
    fn nothing_is_judged_before_the_lag_is_known() {
        let mut det = EchoDetector::new();
        assert_eq!(det.over(0, 2000), None);
    }
}
