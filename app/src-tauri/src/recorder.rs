//! Microphone recording for dictation: the chosen input device (Settings ›
//! General), else the Mac's default; 16 kHz mono,
//! kept in memory. The microphone is open only while a dictation records.

use handy_recorder::{AudioChunk, EndReason, ErrorKind, Recorder, RecorderConfig, Sink};

pub const RATE: usize = 16_000;
/// A dictation stops itself after five minutes.
pub const LIMIT_SAMPLES: usize = RATE * 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordError {
    PermissionDenied,
    NoDevice,
    Failed(String),
}

/// Collects samples up to [`LIMIT_SAMPLES`]; reaching it calls `on_limit`
/// once (on the recorder's delivery thread: it must not call `stop` itself).
struct LimitSink {
    samples: Vec<f32>,
    limit: usize,
    on_limit: Option<Box<dyn FnOnce() + Send>>,
}

impl Sink for LimitSink {
    fn process_chunk(&mut self, chunk: AudioChunk<'_>) {
        let real = &chunk.samples[..chunk.valid_frames * chunk.channels as usize];
        let room = self.limit.saturating_sub(self.samples.len());
        self.samples
            .extend_from_slice(&real[..real.len().min(room)]);
        if self.samples.len() >= self.limit
            && let Some(on_limit) = self.on_limit.take()
        {
            on_limit();
        }
    }
}

impl From<handy_recorder::Error> for RecordError {
    fn from(error: handy_recorder::Error) -> Self {
        match error.kind() {
            ErrorKind::PermissionDenied => RecordError::PermissionDenied,
            ErrorKind::DeviceUnavailable => RecordError::NoDevice,
            _ => RecordError::Failed(error.to_string()),
        }
    }
}

impl std::fmt::Display for RecordError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RecordError::PermissionDenied => write!(f, "Microphone permission needed"),
            RecordError::NoDevice => write!(f, "No microphone found"),
            RecordError::Failed(e) => write!(f, "Recording failed: {e}"),
        }
    }
}

/// What a stopped recording gives back.
pub struct Recorded {
    pub samples: Vec<f32>,
    /// The microphone failed (unplugged, for example) before the stop: the
    /// samples are only the start of what was said.
    pub interrupted: bool,
}

/// A running recording. Dropping it discards the audio.
pub struct Mic {
    recorder: Recorder<LimitSink>,
}

impl Mic {
    /// Opens `device` (a CoreAudio UID; `None`, or a device that is not
    /// connected, is the Mac's default input) and starts recording. `on_limit` runs once
    /// when the five-minute limit is reached, `on_failure` once when the
    /// microphone fails mid-recording; both on a recorder thread, so they
    /// should hand off to whoever calls [`Mic::stop`].
    pub fn start(
        device: Option<&str>,
        on_limit: impl FnOnce() + Send + 'static,
        on_failure: impl FnOnce() + Send + 'static,
    ) -> Result<Mic, RecordError> {
        let on_failure = std::sync::Arc::new(std::sync::Mutex::new(Some(on_failure)));
        let open = |device: Option<String>| {
            let on_failure = on_failure.clone();
            let config = RecorderConfig {
                device,
                ..RecorderConfig::speech()
            };
            Recorder::open_with_failure_handler(config, move |error| {
                log::warn!("microphone failed: {error}");
                if let Some(f) = on_failure.lock().ok().and_then(|mut f| f.take()) {
                    f();
                }
            })
        };
        let recorder = match device {
            Some(uid) => match open(Some(crate::microphone::recorder_id(uid))) {
                Err(e) if e.kind() == ErrorKind::DeviceUnavailable => {
                    log::warn!("microphone {uid} is not connected: using the default input");
                    open(None)?
                }
                other => other?,
            },
            None => open(None)?,
        };
        log::info!("recording from {}", recorder.info().device.name);
        let sink = LimitSink {
            samples: Vec::with_capacity(RATE * 30),
            limit: LIMIT_SAMPLES,
            on_limit: Some(Box::new(on_limit)),
        };
        recorder
            .start(sink)
            .map_err(|e| RecordError::from(e.error))?;
        Ok(Mic { recorder })
    }

    /// Stops and returns the samples. Audio captured before a microphone
    /// failure is still returned, marked as interrupted.
    pub fn stop(self) -> Result<Recorded, RecordError> {
        let stopped = self.recorder.stop()?;
        let interrupted = matches!(stopped.end_reason, EndReason::RecorderFailed(_));
        if !stopped.is_complete() {
            log::warn!(
                "recording incomplete: {:?}, {} frames dropped",
                stopped.end_reason,
                stopped.dropped_frames
            );
        }
        let samples = stopped.sink.samples;
        log::info!("recorded {} samples", samples.len());
        if let Err(e) = self.recorder.close() {
            log::warn!("closing the microphone failed: {e}");
        }
        Ok(Recorded {
            samples,
            interrupted,
        })
    }

    /// Stops and throws the audio away.
    pub fn cancel(self) {
        if let Err(e) = self.recorder.close() {
            log::warn!("closing the microphone failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(samples: &[f32]) -> AudioChunk<'_> {
        AudioChunk {
            samples,
            sample_rate: 16_000,
            channels: 1,
            valid_frames: samples.len(),
        }
    }

    #[test]
    fn five_minute_limit_in_samples() {
        assert_eq!(LIMIT_SAMPLES, 16_000 * 300);
    }

    #[test]
    fn sink_stops_at_the_limit_and_calls_back_once() {
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = calls.clone();
        let mut sink = LimitSink {
            samples: Vec::new(),
            limit: 5,
            on_limit: Some(Box::new(move || {
                counter.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            })),
        };
        sink.process_chunk(chunk(&[0.1, 0.2, 0.3]));
        sink.process_chunk(chunk(&[0.4, 0.5, 0.6]));
        sink.process_chunk(chunk(&[0.7]));
        assert_eq!(sink.samples, vec![0.1, 0.2, 0.3, 0.4, 0.5]);
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[test]
    fn sink_skips_the_zero_padding_of_the_last_chunk() {
        let mut sink = LimitSink {
            samples: Vec::new(),
            limit: 100,
            on_limit: None,
        };
        sink.process_chunk(AudioChunk {
            samples: &[0.1, 0.2, 0.0, 0.0],
            sample_rate: 16_000,
            channels: 1,
            valid_frames: 2,
        });
        assert_eq!(sink.samples, vec![0.1, 0.2]);
    }
}
