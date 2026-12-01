//! The live mic without the call heard from the speakers (no headphones;
//! muting in the call app leaves the mic open for Hutarka). The two tracks
//! arrive from the helper separately, in buffers stamped with meeting time;
//! each 10 ms of the mic goes through the echo canceller together with
//! their track at the same moment. A mic frame waits for their audio up to
//! [`WAIT`], then counts the speakers as silent (no system audio, paused).

use std::collections::VecDeque;

use hutarka_speech::{AEC_FRAME, EchoCanceller};

/// Samples per ms at 16 kHz.
const PER_MS: u64 = 16;
/// The mic waits this long (in samples) for their audio of the same moment.
const WAIT: u64 = 16_000;
/// A jump in a track's time over this (samples) is a new stretch: a pause,
/// a restart. Smaller ones are the helper's rounding to whole ms.
const GAP: u64 = 50 * PER_MS;
/// Their audio kept ahead of the mic, at most (samples).
const RENDER_KEPT: usize = 10 * 16_000;

/// Cleaned mic audio: meeting time of the first sample, and the samples.
pub type Cleaned = (u64, Vec<f32>);

pub struct MicCleaner {
    /// None once the canceller failed: the mic passes as it is.
    aec: Option<EchoCanceller>,
    /// Their audio from sample `render_at` on.
    render: VecDeque<f32>,
    render_at: u64,
    heard_them: bool,
    /// Mic audio from sample `mic_at` on, not yet through the canceller.
    mic: Vec<f32>,
    mic_at: Option<u64>,
}

impl Default for MicCleaner {
    fn default() -> Self {
        Self::new()
    }
}

impl MicCleaner {
    pub fn new() -> Self {
        let aec = EchoCanceller::new()
            .map_err(|e| log::error!("live transcript without echo cancelling: {e}"))
            .ok();
        Self {
            aec,
            render: VecDeque::new(),
            render_at: 0,
            heard_them: false,
            mic: Vec::new(),
            mic_at: None,
        }
    }

    /// Their audio; returns the mic audio it let through.
    pub fn push_them(&mut self, ms: u64, samples: &[f32]) -> Vec<Cleaned> {
        let at = ms * PER_MS;
        let end = self.render_at + self.render.len() as u64;
        if !self.heard_them || at + GAP < end || at > end + RENDER_KEPT as u64 {
            // A new stretch; past a long pause nothing kept would be needed.
            self.render.clear();
            self.render_at = at;
        } else if at > end + GAP {
            // Silence on their side in between.
            self.render
                .extend(std::iter::repeat_n(0.0, (at - end) as usize));
        }
        self.heard_them = true;
        self.render.extend(samples);
        self.keep_render_short();
        self.drain(false)
    }

    /// Mic audio; returns the mic audio ready now, without the echo.
    pub fn push_mic(&mut self, ms: u64, samples: &[f32]) -> Vec<Cleaned> {
        let at = ms * PER_MS;
        let mut out = Vec::new();
        if let Some(start) = self.mic_at {
            let end = start + self.mic.len() as u64;
            if at.abs_diff(end) > GAP {
                out = self.drain(true);
                self.mic_at = None;
            }
        }
        if self.mic_at.is_none() {
            self.mic_at = Some(at);
        }
        self.mic.extend_from_slice(samples);
        out.extend(self.drain(false));
        out
    }

    /// The meeting ended: the rest of the mic goes out.
    pub fn flush(&mut self) -> Vec<Cleaned> {
        let out = self.drain(true);
        self.mic_at = None;
        out
    }

    /// At most [`RENDER_KEPT`] of their audio, the latest: also when the mic
    /// never comes (it did not start).
    fn keep_render_short(&mut self) {
        if self.render.len() > RENDER_KEPT {
            let old = self.render.len() - RENDER_KEPT;
            self.render.drain(..old);
            self.render_at += old as u64;
        }
    }

    /// Their audio over `[at, at + AEC_FRAME)`; silence where there is none.
    fn render_frame(&self, at: u64) -> [f32; AEC_FRAME] {
        let mut f = [0.0; AEC_FRAME];
        for (i, x) in f.iter_mut().enumerate() {
            let k = at + i as u64;
            if k >= self.render_at
                && let Some(v) = self.render.get((k - self.render_at) as usize)
            {
                *x = *v;
            }
        }
        f
    }

    /// Mic frames whose moment their audio covers (or waited long enough
    /// for); with `all`, every frame, the last one padded.
    fn drain(&mut self, all: bool) -> Vec<Cleaned> {
        let Some(start) = self.mic_at else {
            return Vec::new();
        };
        if self.aec.is_none() || !self.heard_them {
            // Nothing to cancel: the mic as it is, at once.
            self.mic_at = Some(start + self.mic.len() as u64);
            let mic = std::mem::take(&mut self.mic);
            return if mic.is_empty() {
                Vec::new()
            } else {
                vec![(start / PER_MS, mic)]
            };
        }
        let mic_end = start + self.mic.len() as u64;
        let render_end = self.render_at + self.render.len() as u64;
        let mut done = 0usize;
        let (mut render, mut capture) = (Vec::new(), Vec::new());
        loop {
            let at = start + done as u64;
            let left = self.mic.len() - done;
            if left == 0 || (left < AEC_FRAME && !all) {
                break;
            }
            let covered = render_end >= at + AEC_FRAME as u64;
            if !covered && !all && mic_end < at + WAIT {
                break;
            }
            let n = left.min(AEC_FRAME);
            render.extend_from_slice(&self.render_frame(at));
            capture.extend_from_slice(&self.mic[done..done + n]);
            capture.resize(render.len(), 0.0);
            done += n;
        }
        let raw = self.mic[..done].to_vec();
        let mut cleaned = match self.aec.as_mut().map(|a| a.process(render, capture)) {
            Some(Ok(out)) => out,
            Some(Err(e)) => {
                log::error!("live transcript: echo cancelling stopped: {e}");
                self.aec = None;
                raw
            }
            None => raw,
        };
        cleaned.truncate(done);
        self.mic.drain(..done);
        let next = start + done as u64;
        self.mic_at = Some(next);
        // Their audio before the mic's moment is not needed again.
        if next > self.render_at {
            let old = ((next - self.render_at) as usize).min(self.render.len());
            self.render.drain(..old);
            self.render_at += old as u64;
        }
        self.keep_render_short();
        if cleaned.is_empty() {
            Vec::new()
        } else {
            vec![(start / PER_MS, cleaned)]
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 16_000;

    fn noise(seconds: usize) -> Vec<f32> {
        let mut x = 9u32;
        (0..seconds * RATE)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((x >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.4
            })
            .collect()
    }

    fn leak(them: &[f32]) -> Vec<f32> {
        (0..them.len())
            .map(|i| if i >= 640 { them[i - 640] * 0.3 } else { 0.0 })
            .collect()
    }

    fn db(s: &[f32]) -> f32 {
        let e = s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32;
        10.0 * (e + 1e-12).log10()
    }

    /// Joins pieces, checking they follow on with no gap or overlap.
    fn joined(pieces: &[Cleaned], from_ms: u64) -> Vec<f32> {
        let mut out = Vec::new();
        for (ms, s) in pieces {
            assert_eq!(*ms, from_ms + out.len() as u64 / PER_MS, "pieces follow on");
            out.extend_from_slice(s);
        }
        out
    }

    #[test]
    fn without_their_audio_the_mic_passes_at_once() {
        let mut c = MicCleaner::new();
        let mic = noise(1);
        let out = c.push_mic(500, &mic);
        assert_eq!(out, vec![(500, mic)]);
    }

    #[test]
    fn their_voice_is_taken_off_the_mic_as_buffers_arrive() {
        let them = noise(15);
        let mic = leak(&them);
        let mut c = MicCleaner::new();
        let mut pieces = Vec::new();
        // Buffers of 100 ms, the mic's a little before theirs (as the
        // helper sends them), their first one at the same time.
        let step = RATE / 10;
        for (i, at) in (0..them.len()).step_by(step).enumerate() {
            let ms = (at / 16) as u64;
            let got = c.push_mic(ms, &mic[at..at + step]);
            match i {
                0 => assert_eq!(got.len(), 1, "before any of theirs, as it is"),
                1.. => assert!(got.is_empty(), "the mic waits for their audio"),
            }
            pieces.extend(got);
            pieces.extend(c.push_them(ms, &them[at..at + step]));
        }
        pieces.extend(c.flush());
        let out = joined(&pieces, 0);
        assert_eq!(out.len(), mic.len());
        let tail = 8 * RATE..;
        assert!(db(&out[tail.clone()]) < db(&mic[tail]) - 20.0);
    }

    #[test]
    fn the_mic_stops_waiting_once_their_audio_stops() {
        let mut c = MicCleaner::new();
        c.push_them(0, &noise(1));
        let mic = noise(3);
        let out = joined(&c.push_mic(0, &mic), 0);
        // Their second: cleaned; then frames up to WAIT behind the mic's end.
        assert!(out.len() >= mic.len() - WAIT as usize - AEC_FRAME);
        assert!(out.len() <= mic.len() - WAIT as usize + AEC_FRAME);
        let rest = joined(&c.flush(), out.len() as u64 / PER_MS);
        assert_eq!(out.len() + rest.len(), mic.len());
    }

    #[test]
    fn a_pause_starts_a_new_stretch_of_the_mic() {
        let mut c = MicCleaner::new();
        let them = noise(1);
        c.push_them(0, &them);
        let mic = leak(&them);
        let first = joined(&c.push_mic(0, &mic), 0);
        assert_eq!(first.len(), mic.len());
        // After a 10 s pause, both resume.
        let mut out = c.push_mic(11_000, &mic[..1600]);
        out.extend(c.push_them(11_000, &them[..1600]));
        assert_eq!(joined(&out, 11_000).len(), 1600);
    }

    #[test]
    fn their_audio_without_the_mic_is_kept_short() {
        let mut c = MicCleaner::new();
        // A minute of theirs, no mic at all (it did not start).
        for s in 0..60 {
            c.push_them(s * 1000, &noise(1));
        }
        assert!(c.render.len() <= RENDER_KEPT);
        // An hour's pause on their side is not filled with silence.
        c.push_them(3_660_000, &noise(1));
        assert!(c.render.len() <= RENDER_KEPT);
        assert_eq!(c.render_at, 3_660_000 * PER_MS);
    }
}
