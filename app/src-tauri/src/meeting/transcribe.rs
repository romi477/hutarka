//! Recognize the finished audio tracks and publish their merged journal.
use super::{live::journal, protocol::Track};
use hutarka_speech::{Dictionary, LocalEngine, ModelId, Segment, SpeechError, cancel_echo, decode};
use serde::Serialize;
use std::{
    fs,
    io::{BufWriter, Write},
    path::Path,
};

pub const FILE: &str = "transcript.jsonl";
pub const PARTS: &str =
    "Recording parts are not joined: Transcribe would read only the start of the meeting";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub track: Track,
    pub done_ms: u64,
    pub total_ms: u64,
}

pub trait Recognize {
    fn recognize(
        &self,
        pcm: Vec<f32>,
        on_piece: &dyn Fn(usize, usize),
    ) -> Result<Vec<Segment>, String>;
}

pub struct Local<'a> {
    pub engine: LocalEngine,
    pub model: ModelId,
    pub cancelled: &'a dyn Fn() -> bool,
}

impl Recognize for Local<'_> {
    fn recognize(
        &self,
        pcm: Vec<f32>,
        on_piece: &dyn Fn(usize, usize),
    ) -> Result<Vec<Segment>, String> {
        match self
            .engine
            .transcribe_with_progress(self.model, pcm, None, self.cancelled, on_piece)
        {
            Ok(segments) => Ok(segments),
            Err(SpeechError::Empty) => Ok(vec![]),
            Err(SpeechError::Cancelled) => Err("cancelled".into()),
            Err(e) => Err(e.to_string()),
        }
    }
}

/// The mic without the call heard from the speakers: their track is what
/// the speakers played, on the same meeting time. Cancel stops it within a
/// second of audio.
fn without_echo(
    tracks: &mut [(Track, Vec<f32>)],
    cancelled: &dyn Fn() -> bool,
) -> Result<(), String> {
    let [(Track::Me, me), (Track::Them, them)] = tracks else {
        return Ok(());
    };
    cancel_echo(them, me, cancelled)
}

/// A "word" this short is one step of the recognizer's clock (80 ms), not
/// speech: on a quiet stretch it is the model making a sound up ("Угу." in a
/// silent mic, or in what the echo canceller left of the call).
const BLIP_MS: u64 = 240;
/// Level (of full scale) below which a stretch of a track is quiet: speech
/// measures at 0.01 or more, a silent mic at 0.001.
const QUIET: f32 = 60.0 / 32768.0;
/// Frame of the level measure.
const FRAME_MS: u64 = 10;

/// Mean square of each 10 ms of a track, kept to judge the recognized
/// segments after the audio went to the recognizer.
fn levels(pcm: &[f32]) -> Vec<f32> {
    pcm.chunks(16 * FRAME_MS as usize)
        .map(|f| f.iter().map(|x| x * x).sum::<f32>() / f.len() as f32)
        .collect()
}

/// Whether `s` is a made-up blip: shorter than `BLIP_MS` and the track is
/// quiet around it (a little before and after, where its sound would be).
fn is_blip(levels: &[f32], s: &Segment) -> bool {
    if s.end_ms.saturating_sub(s.start_ms) > BLIP_MS {
        return false;
    }
    let from = (s.start_ms.saturating_sub(100) / FRAME_MS) as usize;
    let to = (((s.end_ms + 200) / FRAME_MS) as usize + 1).min(levels.len());
    let frames = levels.get(from..to).unwrap_or(&[]);
    if frames.is_empty() {
        return false;
    }
    (frames.iter().sum::<f32>() / frames.len() as f32).sqrt() < QUIET
}

/// Recognizes both tracks of a finished meeting (the mic without the call
/// heard from the speakers) and returns the segments in meeting time, with
/// the dictionary applied. Writes nothing.
pub fn recognize_rows(
    dir: &Path,
    recognizer: &dyn Recognize,
    dictionary: &Dictionary,
    cancelled: &dyn Fn() -> bool,
    on_progress: &dyn Fn(Progress),
) -> Result<Vec<(Track, Segment)>, String> {
    let check = || {
        if cancelled() {
            Err("cancelled".to_owned())
        } else {
            Ok(())
        }
    };
    if super::folders::has_parts(dir) {
        return Err(PARTS.into());
    }
    let mut tracks = vec![];
    for (track, file) in [(Track::Me, "me.m4a"), (Track::Them, "them.m4a")] {
        check()?;
        let path = dir.join(file);
        if path.try_exists().map_err(|e| e.to_string())? {
            tracks.push((track, decode(&path).map_err(|e| format!("{file}: {e}"))?));
        }
    }
    if tracks.is_empty() {
        return Err("no audio in this meeting".into());
    }
    check()?;
    without_echo(&mut tracks, cancelled)?;
    let mut rows = vec![];
    for (track, pcm) in tracks {
        check()?;
        let total_ms = pcm.len() as u64 / 16; // decoded mono PCM at 16 kHz
        let report = |done_ms| {
            on_progress(Progress {
                track,
                done_ms,
                total_ms,
            })
        };
        report(0);
        let quiet = levels(&pcm);
        let mut segments = recognizer.recognize(pcm, &|done, total| {
            if total > 0 {
                report(total_ms * done as u64 / total as u64);
            }
        })?;
        check()?;
        report(total_ms);
        let heard = segments.len();
        segments.retain(|s| !is_blip(&quiet, s));
        if segments.len() < heard {
            log::info!(
                "transcribe: dropped {} blips of a quiet track",
                heard - segments.len()
            );
        }
        dictionary.apply_segments(&mut segments);
        segments.retain(|s| !hutarka_speech::is_word_scrap(&s.text, dictionary));
        rows.extend(segments.into_iter().map(|s| (track, s)));
    }
    rows.sort_by_key(|(track, s)| (s.start_ms, *track == Track::Them));
    Ok(rows)
}

pub fn run(
    dir: &Path,
    recognizer: &dyn Recognize,
    dictionary: &Dictionary,
    cancelled: &dyn Fn() -> bool,
    on_progress: &dyn Fn(Progress),
) -> Result<usize, String> {
    let check = || {
        if cancelled() {
            Err("cancelled".to_owned())
        } else {
            Ok(())
        }
    };
    let rows = recognize_rows(dir, recognizer, dictionary, cancelled, on_progress)?;
    let tmp = dir.join("transcript.jsonl.tmp");
    let write = || -> Result<(), String> {
        let mut writer = BufWriter::new(fs::File::create(&tmp).map_err(|e| e.to_string())?);
        for (i, (track, s)) in rows.iter().enumerate() {
            check()?;
            let row = journal::line(i as u64 + 1, *track, s.start_ms, s.end_ms, &s.text);
            serde_json::to_writer(&mut writer, &row).map_err(|e| e.to_string())?;
            writer.write_all(b"\n").map_err(|e| e.to_string())?;
        }
        writer.flush().map_err(|e| e.to_string())?;
        check()?;
        fs::rename(&tmp, dir.join(FILE)).map_err(|e| e.to_string())?;
        // Translations and corrections stay: each row carries the fingerprint
        // of its line, so only lines that changed lose theirs.
        Ok(())
    };
    if let Err(e) = write() {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    Ok(rows.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::collections::VecDeque;

    struct Fake(RefCell<VecDeque<Vec<Segment>>>);
    impl Recognize for Fake {
        fn recognize(
            &self,
            _: Vec<f32>,
            piece: &dyn Fn(usize, usize),
        ) -> Result<Vec<Segment>, String> {
            piece(1, 2);
            piece(2, 2);
            Ok(self.0.borrow_mut().pop_front().unwrap())
        }
    }

    fn fake(tracks: &[&[(u64, &str)]]) -> Fake {
        Fake(RefCell::new(
            tracks
                .iter()
                .map(|track| {
                    track
                        .iter()
                        .map(|&(start_ms, text)| Segment {
                            start_ms,
                            end_ms: start_ms + 1000,
                            text: text.into(),
                        })
                        .collect()
                })
                .collect(),
        ))
    }

    fn audio(dir: &Path, name: &str) {
        // afconvert accepts raw big-endian PCM wrapped in an AU header.
        let raw = dir.join("silence.au");
        let mut bytes = b".snd".to_vec();
        for field in [24u32, 32000, 3, 16000, 1] {
            bytes.extend(field.to_be_bytes());
        }
        bytes.resize(24 + 32000, 0);
        fs::write(&raw, bytes).unwrap();
        assert!(
            std::process::Command::new("/usr/bin/afconvert")
                .args(["-f", "m4af", "-d", "aac"])
                .arg(raw)
                .arg(dir.join(name))
                .status()
                .unwrap()
                .success()
        );
    }

    fn db(s: &[f32]) -> f32 {
        let e = s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32;
        10.0 * (e + 1e-12).log10()
    }

    #[test]
    fn the_call_from_the_speakers_is_taken_off_the_mic() {
        let mut x = 1u32;
        let them: Vec<f32> = (0..16_000 * 15)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((x >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.4
            })
            .collect();
        let leak: Vec<f32> = (0..them.len())
            .map(|i| if i >= 640 { them[i - 640] * 0.3 } else { 0.0 })
            .collect();
        let mut tracks = vec![(Track::Me, leak.clone()), (Track::Them, them.clone())];
        without_echo(&mut tracks, &|| false).unwrap();
        let tail = 16_000 * 8..;
        assert!(db(&tracks[0].1[tail.clone()]) < db(&leak[tail]) - 20.0);
        assert_eq!(tracks[1].1, them, "their track is left as it is");
        // No system track: the mic is left as it is.
        let mut alone = vec![(Track::Me, leak.clone())];
        without_echo(&mut alone, &|| false).unwrap();
        assert_eq!(alone[0].1, leak);
        // Cancel during it.
        let mut tracks = vec![(Track::Me, leak), (Track::Them, them)];
        assert_eq!(
            without_echo(&mut tracks, &|| true).unwrap_err(),
            "cancelled"
        );
    }

    fn segment(start_ms: u64, end_ms: u64) -> Segment {
        Segment {
            start_ms,
            end_ms,
            text: "Угу.".into(),
        }
    }

    #[test]
    fn a_blip_on_a_quiet_stretch_is_dropped_but_speech_and_long_lines_stay() {
        // 2 s quiet (noise floor), then 2 s of speech level.
        let mut pcm = vec![0.0005f32; 16_000 * 2];
        pcm.extend(std::iter::repeat_n(0.05f32, 16_000 * 2));
        let levels = levels(&pcm);
        assert!(is_blip(&levels, &segment(500, 580)), "80 ms in the quiet");
        assert!(!is_blip(&levels, &segment(2_500, 2_580)), "80 ms of speech");
        assert!(
            !is_blip(&levels, &segment(500, 1_500)),
            "a long line is not judged"
        );
        assert!(!is_blip(&levels, &segment(9_000, 9_080)), "past the end");
    }

    #[test]
    fn finished_transcript_uses_the_dictionary() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        audio(dir, "them.m4a");
        let dictionary = hutarka_speech::Dictionary::parse("пропертиз → properties").0;
        run(
            dir,
            &fake(&[&[(0, "пропертиз.")]]),
            &dictionary,
            &|| false,
            &|_| {},
        )
        .unwrap();
        let rows = journal::read_file(dir, FILE).unwrap();
        assert_eq!(rows[0].text, "properties.");
        assert_eq!((rows[0].start_ms, rows[0].end_ms), (0, 1000));
    }

    #[test]
    fn a_scrap_of_a_word_is_dropped_after_the_dictionary_had_its_say() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        audio(dir, "them.m4a");
        let dictionary = hutarka_speech::Dictionary::parse("йки → гайки").0;
        let heard = [(0, "лин."), (5000, "пять."), (10_000, "йки.")];
        run(dir, &fake(&[&heard]), &dictionary, &|| false, &|_| {}).unwrap();
        let rows = journal::read_file(dir, FILE).unwrap();
        let texts: Vec<_> = rows.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["пять.", "гайки."]);
    }

    #[test]
    fn unjoined_parts_are_not_transcribed() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        audio(dir, "me.m4a");
        audio(dir, "me.1.m4a");
        assert_eq!(
            run(dir, &fake(&[]), &Dictionary::default(), &|| false, &|_| {}).unwrap_err(),
            PARTS
        );
        assert!(!dir.join(FILE).exists());
    }

    #[test]
    fn transcribing_again_keeps_translations_but_not_unmarked_rows() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        audio(dir, "them.m4a");
        fs::write(
            dir.join("transcript.ru.jsonl"),
            "{\"n\":1,\"text\":\"старое\"}\n",
        )
        .unwrap();
        fs::write(dir.join("live.ru.jsonl"), "{\"n\":1,\"text\":\"живое\"}\n").unwrap();
        fs::write(
            dir.join("transcript.fix.jsonl"),
            "{\"n\":1,\"text\":\"а\"}\n",
        )
        .unwrap();
        fs::write(dir.join("live.fix.jsonl"), "{\"n\":1,\"text\":\"б\"}\n").unwrap();
        run(
            dir,
            &fake(&[&[(0, "b")]]),
            &Dictionary::default(),
            &|| false,
            &|_| {},
        )
        .unwrap();
        // Kept: rows carry their line's fingerprint, so a changed line simply
        // has none. Rows without one never fit a replaced transcript.
        let lines = journal::read_file(dir, FILE).unwrap();
        assert!(dir.join("transcript.ru.jsonl").exists());
        assert!(dir.join("transcript.fix.jsonl").exists());
        let ru = crate::meeting::translation::read(dir, FILE, crate::translator::Lang::Ru, &lines);
        assert!(ru.unwrap().is_empty());
        assert!(
            crate::meeting::correction::read(dir, FILE, &lines)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn both_tracks_merge_with_progress_and_me_first_on_ties() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        audio(dir, "me.m4a");
        audio(dir, "them.m4a");
        let progress = RefCell::new(Vec::new());
        assert_eq!(
            run(
                dir,
                &fake(&[&[(0, "a"), (3000, "c")], &[(0, "b")]]),
                &Dictionary::default(),
                &|| false,
                &|p| progress.borrow_mut().push(p)
            )
            .unwrap(),
            3
        );
        let rows = journal::read_file(dir, FILE).unwrap();
        let fields: Vec<_> = rows
            .iter()
            .map(|r| (r.n, r.track, r.speaker.as_str(), r.text.as_str()))
            .collect();
        assert_eq!(
            fields,
            [
                (1, Track::Me, "Me", "a"),
                (2, Track::Them, "Them", "b"),
                (3, Track::Me, "Me", "c")
            ]
        );
        for track in [Track::Me, Track::Them] {
            let events = progress.borrow();
            let last = events.iter().rfind(|p| p.track == track).unwrap();
            assert!(last.total_ms > 0);
            assert_eq!(last.done_ms, last.total_ms);
        }
    }

    #[test]
    fn one_track_rerun_can_replace_text_with_silence() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        audio(dir, "them.m4a");
        assert_eq!(
            run(
                dir,
                &fake(&[&[(0, "hello")]]),
                &Dictionary::default(),
                &|| false,
                &|_| {}
            )
            .unwrap(),
            1
        );
        assert_eq!(
            run(
                dir,
                &fake(&[&[]]),
                &Dictionary::default(),
                &|| false,
                &|_| {}
            )
            .unwrap(),
            0
        );
        assert_eq!(fs::read(dir.join(FILE)).unwrap(), b"");
    }

    #[test]
    fn missing_audio_and_cancellation_publish_nothing() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        assert_eq!(
            run(dir, &fake(&[]), &Dictionary::default(), &|| false, &|_| {}).unwrap_err(),
            "no audio in this meeting"
        );
        audio(dir, "me.m4a");
        let cancelled = Cell::new(false);
        assert_eq!(
            run(
                dir,
                &fake(&[&[(0, "a")]]),
                &Dictionary::default(),
                &|| cancelled.get(),
                &|p| { cancelled.set(p.done_ms > 0) }
            )
            .unwrap_err(),
            "cancelled"
        );
        assert!(!dir.join(FILE).exists());
        assert!(!dir.join("transcript.jsonl.tmp").exists());
    }
}
