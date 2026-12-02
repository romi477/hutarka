//! Reads what `yogurt-audio record` writes to stdout: JSON lines, a `pcm`
//! line followed by its float samples (protocol at the top of
//! `app/native/yogurt-audio/main.swift`). Audio-only meetings drop the samples;
//! live ones transcribe them.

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

/// A meeting track: the microphone or the computer's sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Track {
    Me,
    Them,
}

impl Track {
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "me" => Some(Self::Me),
            "them" => Some(Self::Them),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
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
    /// How loud each track is, 0 to 1 (-60 dB to 0 dB), 10 times a second.
    Level {
        me: f32,
        them: f32,
    },
    /// 16 kHz mono samples of one track, the first at meeting time `ms`.
    Pcm {
        track: Track,
        ms: u64,
        samples: Vec<f32>,
    },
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
                let mut bytes = Vec::new();
                (&mut r).take(n * 4).read_to_end(&mut bytes)?;
                if (bytes.len() as u64) < n * 4 {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "yogurt-audio output ended inside audio samples",
                    ));
                }
                match value["track"].as_str().and_then(Track::from_name) {
                    Some(track) => Event::Pcm {
                        track,
                        ms: value["ms"].as_f64().unwrap_or(0.0).max(0.0) as u64,
                        samples: bytes
                            .as_chunks::<4>()
                            .0
                            .iter()
                            .map(|b| f32::from_le_bytes(*b))
                            .collect(),
                    },
                    None => Event::Other,
                }
            }
            Some("warn") => match value["code"].as_str().and_then(Warning::from_code) {
                Some(w) => Event::Warn(w),
                None => Event::Other,
            },
            Some("mic") => Event::Mic {
                name: value["name"].as_str().map(str::to_string),
            },
            Some("level") => Event::Level {
                me: value["me"].as_f64().unwrap_or(0.0) as f32,
                them: value["them"].as_f64().unwrap_or(0.0) as f32,
            },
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
        pcm_on("me", 0, samples)
    }

    fn pcm_on(track: &str, ms: u64, samples: &[f32]) -> Vec<u8> {
        let mut b = format!(
            "{{\"ms\":{ms},\"n\":{},\"t\":\"pcm\",\"track\":\"{track}\"}}\n",
            samples.len()
        )
        .into_bytes();
        for s in samples {
            b.extend_from_slice(&s.to_le_bytes());
        }
        b
    }

    #[test]
    fn pcm_samples_are_read_and_next_line_too() {
        let mut b = pcm_on("them", 480, &[0.1, 0.2, 0.3]);
        b.extend_from_slice(b"{\"code\":\"no-system-audio\",\"t\":\"warn\"}\n");
        assert_eq!(
            events(&b).unwrap(),
            [
                Event::Pcm {
                    track: Track::Them,
                    ms: 480,
                    samples: vec![0.1, 0.2, 0.3]
                },
                Event::Warn(Warning::NoSystemAudio)
            ]
        );
    }

    #[test]
    fn pcm_of_an_unknown_track_is_skipped() {
        let mut b = pcm_on("other", 0, &[0.1, 0.2]);
        b.extend_from_slice(b"{\"t\":\"level\",\"me\":0.1,\"them\":0}\n");
        assert_eq!(
            events(&b).unwrap(),
            [Event::Other, Event::Level { me: 0.1, them: 0.0 }]
        );
    }

    #[test]
    fn payload_bytes_that_look_like_newlines_do_not_split() {
        // 0x0A0A0A0A as a float: every byte is a newline.
        let mut b = pcm(&[f32::from_le_bytes([10, 10, 10, 10]); 2]);
        b.extend_from_slice(b"{\"t\":\"level\",\"me\":0.1,\"them\":0}\n");
        let got = events(&b).unwrap();
        assert!(matches!(&got[0], Event::Pcm { samples, .. } if samples.len() == 2));
        assert_eq!(got[1], Event::Level { me: 0.1, them: 0.0 });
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
