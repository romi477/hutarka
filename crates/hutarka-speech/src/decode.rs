//! Decodes a file's audio (or a video's sound track) to 16 kHz mono f32, the
//! format the speech models take.
//!
//! Follows Handy (MIT), `src-tauri/src/audio_toolkit/audio/decode.rs`, without
//! its Opus decoder:
//! https://github.com/cjpais/Handy/blob/939c9573a346/src-tauri/src/audio_toolkit/audio/decode.rs

use std::fs::File;
use std::path::Path;

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{Fft, FixedSync, Indexing, Resampler};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{CODEC_TYPE_NULL, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::FormatOptions;
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;

const RATE: usize = 16_000;
/// Frames the resampler takes per step.
const RESAMPLER_CHUNK_FRAMES: usize = 1024;

/// Why a file could not be decoded; the message names the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodeError(String);

impl std::fmt::Display for DecodeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DecodeError {}

/// The length of `path`'s first audio track as its header states it, read
/// without decoding; `None` when the file cannot be read or says none.
pub fn duration_ms(path: &Path) -> Option<u64> {
    let source = MediaSourceStream::new(Box::new(File::open(path).ok()?), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(extension);
    }
    let format = symphonia::default::get_probe()
        .format(
            &hint,
            source,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .ok()?
        .format;
    let params = &format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)?
        .codec_params;
    let rate = u64::from(params.sample_rate?);
    (rate > 0).then(|| params.n_frames.map(|n| n * 1000 / rate))?
}

/// The whole of `path`'s first audio track, downmixed to mono and resampled
/// to 16 kHz.
pub fn decode(path: &Path) -> Result<Vec<f32>, DecodeError> {
    let name = path.display();
    let file = File::open(path).map_err(|e| DecodeError(format!("cannot open {name}: {e}")))?;
    let source = MediaSourceStream::new(Box::new(file), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(extension);
    }
    let mut format = symphonia::default::get_probe()
        .format(
            &hint,
            source,
            &FormatOptions::default(),
            &MetadataOptions::default(),
        )
        .map_err(|_| DecodeError(format!("unsupported audio format: {name}")))?
        .format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or_else(|| DecodeError(format!("no audio track in {name}")))?;
    let track_id = track.id;
    // The length the container promises, when it says one.
    let promised = track.codec_params.n_frames;
    let mut decoder = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|_| DecodeError(format!("unsupported audio format: {name}")))?;
    let broken = |e: &dyn std::fmt::Display| DecodeError(format!("broken audio in {name}: {e}"));

    // Built on the first packet, which gives the sample rate.
    let mut resampled: Option<Resampled> = None;
    let mut buffer: Option<SampleBuffer<f32>> = None;

    loop {
        let packet = match format.next_packet() {
            Ok(packet) => packet,
            // The end of the stream.
            Err(SymphoniaError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(e) => return Err(broken(&e)),
        };
        if packet.track_id() != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            // Skipping a damaged packet would pull every later line earlier.
            Err(e) => return Err(broken(&e)),
        };
        let spec = *decoded.spec();
        let channels = spec.channels.count().max(1);
        let resampled = match &mut resampled {
            None => resampled.insert(Resampled::new(spec.rate).map_err(|e| broken(&e))?),
            Some(r) if r.rate != spec.rate => {
                return Err(broken(&"the sample rate changes partway through"));
            }
            Some(r) => r,
        };
        let buffer = match &mut buffer {
            Some(b) if b.capacity() >= decoded.capacity() * channels => b,
            _ => buffer.insert(SampleBuffer::new(decoded.capacity() as u64, spec)),
        };
        buffer.copy_interleaved_ref(decoded);
        resampled
            .push(
                buffer
                    .samples()
                    .chunks_exact(channels)
                    .map(|frame| frame.iter().sum::<f32>() / channels as f32),
            )
            .map_err(|e| broken(&e))?;
    }

    let resampled = resampled.ok_or_else(|| DecodeError(format!("no audio track in {name}")))?;
    // A file that ends early reads like a normal end; only its length tells.
    // Half a second of slack for codecs whose promised length is approximate.
    if let Some(promised) = promised {
        let slack = resampled.rate as u64 / 2;
        if (resampled.input_len as u64).saturating_add(slack) < promised {
            return Err(broken(&format_args!(
                "the file is cut short: {:.1} s of {:.1} s",
                resampled.input_len as f64 / resampled.rate as f64,
                promised as f64 / resampled.rate as f64,
            )));
        }
    }
    log::debug!(
        "decoded {:.1} s of audio at {} Hz from {name}",
        resampled.input_len as f64 / resampled.rate as f64,
        resampled.rate,
    );
    resampled.finish().map_err(|e| broken(&e))
}

/// Mono audio at the file's rate in, 16 kHz out, one resampler step at a
/// time, so the file's audio is never held whole at its own rate.
struct Resampled {
    rate: u32,
    /// Input frames taken in so far.
    input_len: usize,
    /// `None` when the file is already at 16 kHz.
    stage: Option<Stage>,
    output: Vec<f32>,
}

struct Stage {
    resampler: Fft<f32>,
    /// Input not yet resampled: less than one step, plus the latest packet.
    pending: Vec<f32>,
    /// One step's output.
    scratch: Vec<f32>,
    /// Output frames of the resampler's delay still to drop.
    delay_left: usize,
}

impl Resampled {
    fn new(rate: u32) -> Result<Self, String> {
        let stage = if rate as usize == RATE {
            None
        } else {
            let resampler = Fft::<f32>::new(
                rate as usize,
                RATE,
                RESAMPLER_CHUNK_FRAMES,
                1,
                FixedSync::Input,
            )
            .map_err(|e| format!("cannot resample from {rate} Hz: {e}"))?;
            Some(Stage {
                pending: Vec::with_capacity(2 * resampler.input_frames_max()),
                scratch: vec![0.0; resampler.output_frames_max()],
                delay_left: resampler.output_delay(),
                resampler,
            })
        };
        Ok(Self {
            rate,
            input_len: 0,
            stage,
            output: Vec::new(),
        })
    }

    /// The 16 kHz length of `input_len` frames at the file's rate.
    fn expected_len(&self, input_len: usize) -> usize {
        match &self.stage {
            Some(stage) => (stage.resampler.resample_ratio() * input_len as f64).ceil() as usize,
            None => input_len,
        }
    }

    fn push(&mut self, samples: impl Iterator<Item = f32>) -> Result<(), String> {
        let Some(stage) = self.stage.as_mut() else {
            let before = self.output.len();
            self.output.extend(samples);
            self.input_len += self.output.len() - before;
            return Ok(());
        };
        let before = stage.pending.len();
        stage.pending.extend(samples);
        self.input_len += stage.pending.len() - before;
        let mut taken = 0;
        while stage.pending.len() - taken >= stage.resampler.input_frames_next() {
            taken += stage.step(taken, None, &mut self.output)?;
        }
        stage.pending.drain(..taken);
        Ok(())
    }

    fn finish(mut self) -> Result<Vec<f32>, String> {
        let expected = self.expected_len(self.input_len);
        let Some(mut stage) = self.stage.take() else {
            return Ok(self.output);
        };
        let left = stage.pending.len();
        if left > 0 {
            stage.step(0, Some(left), &mut self.output)?;
        }
        // The resampler holds back its delay's worth; silence pushes it out.
        while self.output.len() < expected {
            stage.step(0, Some(0), &mut self.output)?;
        }
        self.output.truncate(expected);
        Ok(self.output)
    }
}

impl Stage {
    /// Resamples one step of `pending` from `offset` (or only `partial` of
    /// it, padded with silence) into `output`. Returns the frames it took.
    fn step(
        &mut self,
        offset: usize,
        partial: Option<usize>,
        output: &mut Vec<f32>,
    ) -> Result<usize, String> {
        let resample_error = |e: &dyn std::fmt::Display| format!("resampling failed: {e}");
        let input = InterleavedSlice::new(&self.pending[..], 1, self.pending.len())
            .map_err(|e| resample_error(&e))?;
        let scratch_len = self.scratch.len();
        let mut out = InterleavedSlice::new_mut(&mut self.scratch[..], 1, scratch_len)
            .map_err(|e| resample_error(&e))?;
        let mut indexing = Indexing::new().input_offset(offset);
        indexing.partial_len = partial;
        let (taken, produced) = self
            .resampler
            .process_into_buffer(&input, &mut out, Some(&indexing))
            .map_err(|e| resample_error(&e))?;
        let dropped = self.delay_left.min(produced);
        self.delay_left -= dropped;
        output.extend_from_slice(&self.scratch[dropped..produced]);
        Ok(taken)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hound::{SampleFormat, WavSpec, WavWriter};

    fn tone(rate: u32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|i| (i as f32 / rate as f32 * 440.0 * std::f32::consts::TAU).sin() * 0.5)
            .collect()
    }

    fn write_wav(path: &Path, rate: u32, channels: u16, mono: &[f32]) {
        let spec = WavSpec {
            channels,
            sample_rate: rate,
            bits_per_sample: 16,
            sample_format: SampleFormat::Int,
        };
        let mut writer = WavWriter::create(path, spec).unwrap();
        for &s in mono {
            for _ in 0..channels {
                writer.write_sample((s * i16::MAX as f32) as i16).unwrap();
            }
        }
        writer.finalize().unwrap();
    }

    fn rms(s: &[f32]) -> f32 {
        (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt()
    }

    #[test]
    fn decodes_16k_mono_wav_unchanged_in_length() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write_wav(&path, 16_000, 1, &tone(16_000, 32_000));
        assert_eq!(decode(&path).unwrap().len(), 32_000);
    }

    #[test]
    fn resamples_44k_stereo_to_16k_mono() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stereo.wav");
        let source = tone(44_100, 3 * 44_100);
        write_wav(&path, 44_100, 2, &source);
        let out = decode(&path).unwrap();
        assert_eq!(out.len(), 48_000);
        let ratio = rms(&out[1600..46_400]) / rms(&source);
        assert!((0.9..1.1).contains(&ratio), "rms ratio {ratio}");
    }

    #[test]
    fn decodes_m4a_from_afconvert() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("a.wav");
        let m4a = dir.path().join("a.m4a");
        write_wav(&wav, 44_100, 1, &tone(44_100, 2 * 44_100));
        let status = std::process::Command::new("/usr/bin/afconvert")
            .args(["-f", "m4af", "-d", "aac"])
            .arg(&wav)
            .arg(&m4a)
            .status()
            .unwrap();
        assert!(status.success());
        let out = decode(&m4a).unwrap();
        // AAC adds priming and padding: within 0.1 s of 2 s.
        assert!((30_400..=33_600).contains(&out.len()), "{}", out.len());
        assert!(rms(&out[4000..28_000]) > 0.25);
    }

    #[test]
    fn duration_is_read_from_the_header() {
        let dir = tempfile::tempdir().unwrap();
        let wav = dir.path().join("a.wav");
        let m4a = dir.path().join("a.m4a");
        write_wav(&wav, 44_100, 1, &tone(44_100, 3 * 44_100));
        assert_eq!(duration_ms(&wav), Some(3000));
        let status = std::process::Command::new("/usr/bin/afconvert")
            .args(["-f", "m4af", "-d", "aac"])
            .arg(&wav)
            .arg(&m4a)
            .status()
            .unwrap();
        assert!(status.success());
        let ms = duration_ms(&m4a).unwrap();
        assert!((2900..=3100).contains(&ms), "{ms}");
        assert_eq!(duration_ms(Path::new("/nonexistent/a.m4a")), None);
    }

    #[test]
    fn text_file_is_unsupported() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("notes.txt");
        std::fs::write(&path, "not audio at all").unwrap();
        let err = decode(&path).unwrap_err().to_string();
        assert!(err.starts_with("unsupported audio format"), "{err}");
    }

    #[test]
    fn missing_file_cannot_be_opened() {
        let err = decode(Path::new("/nonexistent/a.wav"))
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("cannot open /nonexistent/a.wav"), "{err}");
    }

    #[test]
    fn wav_cut_short_of_its_header_length_is_broken() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cut.wav");
        write_wav(&path, 16_000, 1, &tone(16_000, 3 * 16_000));
        // Keep the header (which still says 3 s) and the first second.
        let bytes = std::fs::read(&path).unwrap();
        std::fs::write(&path, &bytes[..44 + 2 * 16_000]).unwrap();
        let err = decode(&path).unwrap_err().to_string();
        assert!(err.starts_with("broken audio in"), "{err}");
        assert!(err.contains("cut short"), "{err}");
    }

    fn resample_in_packets(mono: &[f32], rate: u32, packet: usize) -> Vec<f32> {
        let mut resampled = Resampled::new(rate).unwrap();
        for chunk in mono.chunks(packet) {
            resampled.push(chunk.iter().copied()).unwrap();
        }
        resampled.finish().unwrap()
    }

    #[test]
    fn resampling_keeps_length_and_timing_whatever_the_packet_size() {
        for rate in [16_000, 44_100, 48_000] {
            for frames in [500, rate as usize + 337] {
                let mono = tone(rate, frames);
                let whole = resample_in_packets(&mono, rate, frames);
                let expected_len = (frames as f64 * 16_000.0 / rate as f64).ceil() as usize;
                assert_eq!(whole.len(), expected_len, "{rate} Hz, {frames} frames");
                for packet in [333, 4096] {
                    assert_eq!(resample_in_packets(&mono, rate, packet), whole);
                }
                // Delay trimmed: within half a sample of the 16 kHz tone.
                let reference = tone(16_000, whole.len());
                let interior = 100..whole.len().saturating_sub(100);
                let max_error = interior
                    .map(|i| (whole[i] - reference[i]).abs())
                    .fold(0.0f32, f32::max);
                assert!(max_error < 0.04, "{rate} Hz: error {max_error}");
            }
        }
    }
}
