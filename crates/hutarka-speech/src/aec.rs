//! Echo cancellation for a meeting's mic track. Without headphones the mic
//! hears the call from the speakers; the computer's own sound (the other
//! track) is exactly what the speakers played, so WebRTC's AEC3 (the `aec3`
//! crate, MIT or BSD-3-Clause) subtracts it from the mic. Muting in the call
//! app does not stop this: the mic stays open for Hutarka.
//!
//! 16 kHz mono, 10 ms frames. Noise suppression and gain control are off:
//! the recognizer wants the voice as it was, only without the call in it.

use aec3::nodes::audio::AudioFormat;
use aec3::pipelines::linear::{self, LinearPipeline};
use std::sync::mpsc;

/// Samples in one 10 ms frame at 16 kHz.
pub const AEC_FRAME: usize = 160;

/// AEC3 on one thread (the `aec3` pipeline is not `Send`).
struct Pipeline(LinearPipeline);

impl Pipeline {
    fn new() -> Result<Self, String> {
        let format = AudioFormat::ten_ms(16_000, 1);
        linear::builder(format, format)
            .enable_noise_suppression(false)
            .enable_gain_controller2(false)
            .build()
            .map(Self)
            .map_err(|e| format!("echo canceller: {e}"))
    }

    /// Frames of `render` and `capture` (as long as each other, whole
    /// frames) into `out`.
    fn run(&mut self, render: &[f32], capture: &[f32], out: &mut Vec<f32>) -> Result<(), String> {
        for (r, c) in render.chunks(AEC_FRAME).zip(capture.chunks(AEC_FRAME)) {
            out.extend_from_slice(&self.frame(r, c)?);
        }
        Ok(())
    }

    /// One frame of each; the mic frame without the echo.
    fn frame(&mut self, render: &[f32], capture: &[f32]) -> Result<[f32; AEC_FRAME], String> {
        let fail = |e| format!("echo canceller: {e}");
        self.0.handle_render_frame(render).map_err(fail)?;
        let mut f = [0.0; AEC_FRAME];
        // Nothing comes out only while the pipeline fills: silence then.
        self.0
            .process_capture_frame(capture, &mut f)
            .map_err(fail)?;
        Ok(f)
    }
}

type Job = (Vec<f32>, Vec<f32>);

/// Removes the speakers' sound (render) from the mic (capture) as it
/// streams in, both on the same timeline. Runs on a thread of its own,
/// which ends when this is dropped.
pub struct EchoCanceller {
    jobs: mpsc::Sender<Job>,
    done: mpsc::Receiver<Result<Vec<f32>, String>>,
}

impl EchoCanceller {
    pub fn new() -> Result<Self, String> {
        let (jobs, todo) = mpsc::channel::<Job>();
        let (tell, done) = mpsc::channel();
        let (ready_tx, ready) = mpsc::channel();
        std::thread::Builder::new()
            .name("echo-canceller".into())
            .spawn(move || {
                let mut pipeline = match Pipeline::new() {
                    Ok(p) => {
                        let _ = ready_tx.send(Ok(()));
                        p
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                for (render, capture) in todo {
                    let mut out = Vec::with_capacity(capture.len());
                    let r = pipeline.run(&render, &capture, &mut out).map(|()| out);
                    if tell.send(r).is_err() {
                        return;
                    }
                }
            })
            .map_err(|e| format!("echo canceller: {e}"))?;
        ready
            .recv()
            .map_err(|_| "echo canceller: its thread ended".to_string())??;
        Ok(Self { jobs, done })
    }

    /// Whole frames: `render` is what the speakers played, `capture` what
    /// the mic heard over the same time (as long as `render`, a multiple of
    /// [`AEC_FRAME`]). Returns the mic without the echo.
    pub fn process(&mut self, render: Vec<f32>, capture: Vec<f32>) -> Result<Vec<f32>, String> {
        if render.len() != capture.len() || !capture.len().is_multiple_of(AEC_FRAME) {
            return Err("echo canceller: not whole matching frames".into());
        }
        let gone = || "echo canceller: its thread ended".to_string();
        self.jobs.send((render, capture)).map_err(|_| gone())?;
        self.done.recv().map_err(|_| gone())?
    }
}

/// What [`cancel_echo`] returns when `cancelled` said so.
pub const CANCELLED: &str = "cancelled";

/// Frames between checks of `cancelled`: a second of audio.
const FRAMES_PER_CHECK: usize = 100;

/// A whole mic track (`capture`, changed in place) without the echo of
/// `render` (the system track, same start); past the end of `render` the
/// speakers count as silent. Frame by frame, with no copies of the tracks;
/// `cancelled` is asked every second of audio, and a yes ends it with
/// [`CANCELLED`], `capture` then half done.
pub fn cancel_echo(
    render: &[f32],
    capture: &mut [f32],
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let mut pipeline = Pipeline::new()?;
    let (mut r, mut c) = ([0.0; AEC_FRAME], [0.0; AEC_FRAME]);
    for (i, frame) in capture.chunks_mut(AEC_FRAME).enumerate() {
        if i % FRAMES_PER_CHECK == 0 && cancelled() {
            return Err(CANCELLED.into());
        }
        let at = i * AEC_FRAME;
        r.fill(0.0);
        if at < render.len() {
            let theirs = &render[at..(at + AEC_FRAME).min(render.len())];
            r[..theirs.len()].copy_from_slice(theirs);
        }
        c.fill(0.0);
        c[..frame.len()].copy_from_slice(frame);
        let out = pipeline.frame(&r, &c)?;
        frame.copy_from_slice(&out[..frame.len()]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: usize = 16_000;

    /// Speech-like noise: a cheap pseudo-random signal with a syllable
    /// envelope, so the canceller has something broadband to learn from.
    fn voice(seconds: usize, seed: u32) -> Vec<f32> {
        let mut x = seed;
        (0..seconds * RATE)
            .map(|i| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let noise = (x >> 8) as f32 / (1u32 << 24) as f32 - 0.5;
                let syllable = ((i as f32 / RATE as f32) * 4.0 * std::f32::consts::PI)
                    .sin()
                    .abs();
                noise * 0.5 * syllable
            })
            .collect()
    }

    fn tone(seconds: usize) -> Vec<f32> {
        (0..seconds * RATE)
            .map(|i| 0.2 * (i as f32 * 2.0 * std::f32::consts::PI * 440.0 / RATE as f32).sin())
            .collect()
    }

    fn db(s: &[f32]) -> f32 {
        let e = s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32;
        10.0 * (e + 1e-12).log10()
    }

    /// The mic as the room makes it: their voice 40 ms late and 10 dB down.
    fn leak(render: &[f32]) -> Vec<f32> {
        let lag = 40 * RATE / 1000;
        (0..render.len())
            .map(|i| if i >= lag { render[i - lag] * 0.3 } else { 0.0 })
            .collect()
    }

    #[test]
    fn their_voice_on_the_mic_is_removed() {
        let render = voice(20, 7);
        let capture = leak(&render);
        let mut out = capture.clone();
        cancel_echo(&render, &mut out, &|| false).unwrap();
        // After it has learned the room (the last 10 s).
        let tail = 10 * RATE..;
        let before = db(&capture[tail.clone()]);
        let after = db(&out[tail]);
        assert!(
            after < before - 20.0,
            "echo {before:.1} dB, after {after:.1} dB"
        );
    }

    #[test]
    fn the_persons_own_voice_stays() {
        // Their voice for 10 s, then only the person speaking for 5 s.
        let mut render = voice(10, 3);
        render.extend(vec![0.0; 5 * RATE]);
        let mut capture = leak(&render);
        let own = tone(5);
        capture[10 * RATE..].copy_from_slice(&own);
        let mut out = capture.clone();
        cancel_echo(&render, &mut out, &|| false).unwrap();
        let kept = db(&out[11 * RATE..]);
        let said = db(&own[RATE..]);
        assert!(kept > said - 6.0, "said {said:.1} dB, kept {kept:.1} dB");
    }

    #[test]
    fn streaming_gives_what_the_whole_track_gives() {
        fn send<T: Send>(_: &T) {}
        let render = voice(3, 11);
        let capture = leak(&render);
        let mut whole = capture.clone();
        cancel_echo(&render, &mut whole, &|| false).unwrap();
        let mut aec = EchoCanceller::new().unwrap();
        send(&aec);
        let mut streamed = Vec::new();
        let step = AEC_FRAME * 7;
        for at in (0..capture.len()).step_by(step) {
            let end = (at + step).min(capture.len());
            streamed.extend(
                aec.process(render[at..end].to_vec(), capture[at..end].to_vec())
                    .unwrap(),
            );
        }
        assert_eq!(streamed, whole);
        assert!(aec.process(vec![0.0; 10], vec![0.0; 10]).is_err());
    }

    #[test]
    fn cancel_stops_it_within_a_second_of_audio() {
        let render = voice(20, 5);
        let mut capture = leak(&render);
        let before = capture.clone();
        let checks = std::cell::Cell::new(0);
        let cancelled = || {
            checks.set(checks.get() + 1);
            checks.get() > 1
        };
        assert_eq!(
            cancel_echo(&render, &mut capture, &cancelled),
            Err(CANCELLED.to_string())
        );
        // One second went through, the rest was not touched.
        assert_ne!(capture[..RATE], before[..RATE]);
        assert_eq!(capture[2 * RATE..], before[2 * RATE..]);
    }

    #[test]
    fn a_short_or_missing_render_counts_as_silence() {
        let capture = tone(2);
        let mut out = capture.clone();
        cancel_echo(&[], &mut out, &|| false).unwrap();
        assert!(db(&out[RATE..]) > db(&capture[RATE..]) - 6.0);
        // Not a whole number of frames.
        let mut odd = capture[..AEC_FRAME * 3 + 17].to_vec();
        cancel_echo(&capture[..100], &mut odd, &|| false).unwrap();
        assert_eq!(odd.len(), AEC_FRAME * 3 + 17);
    }
}
