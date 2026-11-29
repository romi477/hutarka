//! Reads what `yogurt-audio record` writes to stdout: JSON lines, a `pcm`
//! line followed by its float samples (protocol at the top of
//! `app/native/yogurt-audio/main.swift`). Audio-only meetings drop the samples.

use std::io::{self, BufRead, Read};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Warning {
    NoSystemAudio,
    DeviceChanged,
    NoMic,
    MicGone,
}

impl Warning {
    fn from_code(code: &str) -> Option<Self> {
        Some(match code {
            "no-system-audio" => Self::NoSystemAudio,
            "device-changed" => Self::DeviceChanged,
            "no-mic" => Self::NoMic,
            "mic-gone" => Self::MicGone,
            _ => return None,
        })
    }

    /// One line for the menu and Settings.
    pub fn label(&self) -> &'static str {
        match self {
            Self::NoSystemAudio => "No system audio: allow it in System Settings",
            Self::DeviceChanged => "Audio device changed",
            Self::NoMic => "No microphone",
            Self::MicGone => "Microphone gone: back to the Mac's own",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Warn(Warning),
    Mic {
        name: Option<String>,
    },
    /// The computer's sound is being captured.
    SystemAudio,
    /// A track's file could not be opened, written or finished.
    TrackError {
        track: String,
        message: String,
    },
    Level,
    Pcm,
    Other,
}

/// Reads events until the end of the stream. A line that is not JSON is
/// logged and skipped; a stream that ends inside samples is an error.
pub fn read_events(mut r: impl BufRead, mut on: impl FnMut(Event)) -> io::Result<()> {
    let mut line = Vec::new();
    loop {
        line.clear();
        if r.read_until(b'\n', &mut line)? == 0 {
            return Ok(());
        }
        let value: serde_json::Value = match serde_json::from_slice(&line) {
            Ok(v) => v,
            Err(_) => {
                log::warn!(
                    "yogurt-audio: unreadable line: {}",
                    String::from_utf8_lossy(&line).trim()
                );
                continue;
            }
        };
        let event = match value["t"].as_str() {
            Some("pcm") => {
                let n = value["n"].as_u64().unwrap_or(0);
                let skipped = io::copy(&mut (&mut r).take(n * 4), &mut io::sink())?;
                if skipped < n * 4 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "yogurt-audio output ended inside audio samples",
                    ));
                }
                Event::Pcm
            }
            Some("warn") => match value["code"].as_str().and_then(Warning::from_code) {
                Some(w) => Event::Warn(w),
                None => Event::Other,
            },
            Some("mic") => Event::Mic {
                name: value["name"].as_str().map(str::to_string),
            },
            Some("level") => Event::Level,
            Some("system-audio") => Event::SystemAudio,
            Some("error") => Event::TrackError {
                track: value["track"].as_str().unwrap_or_default().to_string(),
                message: value["message"].as_str().unwrap_or_default().to_string(),
            },
            _ => Event::Other,
        };
        on(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(bytes: &[u8]) -> io::Result<Vec<Event>> {
        let mut out = Vec::new();
        read_events(bytes, |e| out.push(e))?;
        Ok(out)
    }

    fn pcm(samples: &[f32]) -> Vec<u8> {
        let mut b = format!(
            "{{\"ms\":0,\"n\":{},\"t\":\"pcm\",\"track\":\"me\"}}\n",
            samples.len()
        )
        .into_bytes();
        for s in samples {
            b.extend_from_slice(&s.to_le_bytes());
        }
        b
    }

    #[test]
    fn pcm_payload_is_skipped_and_next_line_read() {
        let mut b = pcm(&[0.1, 0.2, 0.3]);
        b.extend_from_slice(b"{\"code\":\"no-system-audio\",\"t\":\"warn\"}\n");
        assert_eq!(
            events(&b).unwrap(),
            [Event::Pcm, Event::Warn(Warning::NoSystemAudio)]
        );
    }

    #[test]
    fn payload_bytes_that_look_like_newlines_do_not_split() {
        // 0x0A0A0A0A as a float: every byte is a newline.
        let mut b = pcm(&[f32::from_le_bytes([10, 10, 10, 10]); 2]);
        b.extend_from_slice(b"{\"t\":\"level\",\"me\":0.1,\"them\":0}\n");
        assert_eq!(events(&b).unwrap(), [Event::Pcm, Event::Level]);
    }

    #[test]
    fn unknown_and_broken_lines_do_not_stop_reading() {
        let b = b"not json\n{\"t\":\"later\"}\n{\"name\":\"MacBook Pro Microphone\",\"t\":\"mic\",\"uid\":null}\n";
        assert_eq!(
            events(b).unwrap(),
            [
                Event::Other,
                Event::Mic {
                    name: Some("MacBook Pro Microphone".into())
                }
            ]
        );
    }

    #[test]
    fn system_audio_and_track_errors_are_read() {
        let b = b"{\"t\":\"system-audio\"}\n{\"message\":\"disk full\",\"t\":\"error\",\"track\":\"them\"}\n";
        assert_eq!(
            events(b).unwrap(),
            [
                Event::SystemAudio,
                Event::TrackError {
                    track: "them".into(),
                    message: "disk full".into()
                }
            ]
        );
    }

    #[test]
    fn eof_inside_a_payload_is_an_error() {
        let mut b = pcm(&[0.1, 0.2]);
        b.truncate(b.len() - 3);
        assert_eq!(events(&b).unwrap_err().kind(), io::ErrorKind::UnexpectedEof);
    }
}
