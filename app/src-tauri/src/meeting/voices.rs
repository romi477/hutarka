//! Speaker spans are separate from both transcript journals so either source
//! can be labelled without modifying its saved rows.

use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
};

use hutarka_speech::VoiceSpan;

use super::{
    live::journal::{self, Line},
    name,
    protocol::Track,
};

pub const FILE: &str = "voices.jsonl";

fn valid(span: &VoiceSpan) -> bool {
    (1..=4).contains(&span.voice) && span.start_ms < span.end_ms
}

pub fn write(dir: &Path, spans: &[VoiceSpan]) -> io::Result<()> {
    let mut spans: Vec<_> = spans.iter().copied().filter(valid).collect();
    spans.sort_by_key(|s| (s.start_ms, s.voice));
    let mut assigned = BTreeMap::new();
    let tmp = dir.join("voices.jsonl.tmp");
    let result = (|| {
        let mut file = BufWriter::new(File::create(&tmp)?);
        for mut span in spans {
            let next = assigned.len() as u8 + 1;
            span.voice = *assigned.entry(span.voice).or_insert(next);
            serde_json::to_writer(&mut file, &span)?;
            file.write_all(b"\n")?;
        }
        file.flush()?;
        fs::rename(&tmp, dir.join(FILE))
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub fn read(dir: &Path) -> io::Result<Option<Vec<VoiceSpan>>> {
    let file = match File::open(dir.join(FILE)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut spans = Vec::new();
    for row in BufReader::new(file).split(b'\n') {
        let row = row?;
        if let Ok(span) = serde_json::from_slice::<VoiceSpan>(&row)
            && valid(&span)
        {
            spans.push(span);
        }
    }
    Ok(Some(spans))
}

/// A voice with less speech than this, and under [`MINOR_SHARE`] of all of
/// it, is taken for a blip of another voice (a quiet "Mm-hmm" the model
/// gave a slot of its own), not a person.
const MINOR_MS: u64 = 60_000;
/// One in this many parts of the speech: 5 %.
const MINOR_SHARE: u64 = 20;

/// Folds the minor voices into the others, span by span, into the voice
/// whose nearest speech is closest in time (the one who was talking when
/// the blip came). With no voice but minor ones, the one with most speech
/// stays. The voices left are numbered again from 1, so the labels have no
/// hole where a minor one was. The saved spans are left as they are: this
/// runs on every read, so a change here reaches meetings already found.
pub(crate) fn merge_minor(spans: Vec<VoiceSpan>) -> Vec<VoiceSpan> {
    let mut talk = [0_u64; 5];
    for s in &spans {
        talk[usize::from(s.voice)] += s.end_ms - s.start_ms;
    }
    let all: u64 = talk.iter().sum();
    let minor = |v: u8| {
        let ms = talk[usize::from(v)];
        ms < MINOR_MS && ms * MINOR_SHARE < all
    };
    // The voice with most speech (the first on a tie) is never minor.
    let top = (1..=4_u8).max_by_key(|&v| (talk[usize::from(v)], std::cmp::Reverse(v)));
    let minor = |v: u8| minor(v) && Some(v) != top;
    if !spans.iter().any(|s| minor(s.voice)) {
        return spans;
    }
    let majors: Vec<VoiceSpan> = spans.iter().copied().filter(|s| !minor(s.voice)).collect();
    let left: std::collections::BTreeSet<u8> = majors.iter().map(|m| m.voice).collect();
    spans
        .into_iter()
        .map(|mut span| {
            if minor(span.voice) {
                let gap = |m: &VoiceSpan| {
                    span.start_ms
                        .saturating_sub(m.end_ms)
                        .max(m.start_ms.saturating_sub(span.end_ms))
                };
                if let Some(near) = majors.iter().min_by_key(|m| (gap(m), m.voice)) {
                    span.voice = near.voice;
                }
            }
            span.voice = 1 + left.range(..span.voice).count() as u8;
            span
        })
        .collect()
}

fn label(
    lines: &mut [Line],
    spans: &[VoiceSpan],
    names: &BTreeMap<u8, String>,
    merges: &BTreeMap<u8, u8>,
) {
    let mut their_lines: Vec<_> = lines
        .iter_mut()
        .filter(|l| l.track == Track::Them)
        .collect();
    their_lines.sort_by_key(|l| l.start_ms);
    let mut spans: Vec<_> = spans.iter().collect();
    spans.sort_by_key(|s| s.start_ms);
    let mut first = 0;
    for line in their_lines {
        while spans
            .get(first)
            .is_some_and(|span| span.end_ms <= line.start_ms)
        {
            first += 1;
        }
        let mut overlap = [0u64; 4];
        for span in spans[first..]
            .iter()
            .take_while(|s| s.start_ms < line.end_ms)
        {
            let start = line.start_ms.max(span.start_ms);
            let end = line.end_ms.min(span.end_ms);
            let total = &mut overlap[usize::from(span.voice) - 1];
            *total = total.saturating_add(end.saturating_sub(start));
        }
        // max_by_key chooses the last tie, so visit the lower voice last.
        line.voice = overlap
            .iter()
            .enumerate()
            .rev()
            .max_by_key(|&(_, ms)| ms)
            .filter(|&(_, &ms)| ms > 0)
            .map(|(i, _)| i as u8 + 1)
            .map(|voice| merges.get(&voice).copied().unwrap_or(voice));
        line.speaker = match line.voice {
            Some(voice) => names
                .get(&voice)
                .cloned()
                .unwrap_or_else(|| format!("Voice {voice}")),
            None => "Them".into(),
        };
    }
}

/// What the user did to `Them`, the other side's lines no found voice
/// claims (all of them while no voices are found): merged into a voice, or
/// named. Applied after the voices label the rest.
fn them(lines: &mut [Line], names: &BTreeMap<u8, String>, merges: &BTreeMap<u8, u8>) {
    for line in lines
        .iter_mut()
        .filter(|l| l.track == Track::Them && l.voice.is_none())
    {
        if let Some(&voice) = merges.get(&name::THEM) {
            line.voice = Some(voice);
            line.speaker = names
                .get(&voice)
                .cloned()
                .unwrap_or_else(|| format!("Voice {voice}"));
        } else if let Some(given) = names.get(&name::THEM) {
            line.speaker.clone_from(given);
        }
    }
}

/// The voices of the whole meeting as the lines show them: after the
/// automatic and the manual merges, with their labels, by number. Empty while
/// no voices are found. Not the voices of one text, so a voice that spoke
/// only in the Live text can be merged into one that spoke only in the
/// Transcribed one.
pub fn found(dir: &Path) -> Vec<(u8, String)> {
    let spans = match read(dir) {
        Ok(Some(spans)) => merge_minor(spans),
        Ok(None) => return vec![],
        Err(e) => {
            log::warn!("cannot read speaker spans in {}: {e}", dir.display());
            return vec![];
        }
    };
    let names = name::voice_names(dir);
    let merges = name::voice_merges(dir);
    let numbers: std::collections::BTreeSet<u8> = spans
        .iter()
        .map(|s| merges.get(&s.voice).copied().unwrap_or(s.voice))
        .collect();
    numbers
        .into_iter()
        .map(|voice| {
            let label = names
                .get(&voice)
                .cloned()
                .unwrap_or_else(|| format!("Voice {voice}"));
            (voice, label)
        })
        .collect()
}

pub fn read_lines(dir: &Path, file: &str) -> io::Result<Vec<Line>> {
    Ok(labeled(dir, journal::read_file(dir, file)?))
}

/// The journal's lines with the voice labels the window shows: the same
/// lines (one read of the file), their speakers named.
pub fn labeled(dir: &Path, mut lines: Vec<Line>) -> Vec<Line> {
    match read(dir) {
        Ok(Some(spans)) => label(
            &mut lines,
            &merge_minor(spans),
            &name::voice_names(dir),
            &name::voice_merges(dir),
        ),
        Ok(None) => {}
        Err(e) => log::warn!("cannot read speaker spans in {}: {e}", dir.display()),
    }
    them(
        &mut lines,
        &name::voice_names(dir),
        &name::voice_merges(dir),
    );
    lines
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::live::journal;

    fn span(start_ms: u64, end_ms: u64, voice: u8) -> hutarka_speech::VoiceSpan {
        hutarka_speech::VoiceSpan {
            start_ms,
            end_ms,
            voice,
        }
    }

    #[test]
    fn voices_are_numbered_by_first_appearance() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), &[span(4, 5, 3), span(2, 3, 1), span(0, 2, 3)]).unwrap();
        assert_eq!(
            read(dir.path()).unwrap().unwrap(),
            [span(0, 2, 1), span(2, 3, 2), span(4, 5, 1)]
        );
    }

    #[test]
    fn a_line_gets_the_longest_overlapping_voice() {
        let mut lines = [journal::line(
            1,
            crate::meeting::protocol::Track::Them,
            0,
            4000,
            "Hi",
        )];
        let spans = [span(0, 1000, 2), span(1000, 2500, 1), span(2500, 4000, 2)];
        label(&mut lines, &spans, &Default::default(), &Default::default());
        assert_eq!(lines[0].voice, Some(2));
        assert_eq!(lines[0].speaker, "Voice 2");
    }

    #[test]
    fn names_replace_voice_labels_and_me_lines_are_untouched() {
        use crate::meeting::protocol::Track::{Me, Them};
        let mut lines = [
            journal::line(1, Me, 1, 3, "Hi"),
            journal::line(2, Them, 1, 3, "Hi"),
            journal::line(3, Them, 3, 4, "Hi"),
        ];
        label(
            &mut lines,
            &[span(1, 3, 2)],
            &[(2, "Аня".into())].into(),
            &Default::default(),
        );
        assert_eq!((lines[0].voice, lines[0].speaker.as_str()), (None, "Me"));
        assert_eq!(
            (lines[1].voice, lines[1].speaker.as_str()),
            (Some(2), "Аня")
        );
        assert_eq!((lines[2].voice, lines[2].speaker.as_str()), (None, "Them"));
    }

    #[test]
    fn a_blip_voice_joins_the_voice_talking_next_to_it() {
        // Voice 1 speaks for minutes, voice 3 for a few minutes elsewhere,
        // voice 2 only says "Mm-hmm" twice.
        let spans = vec![
            span(0, 100_000, 1),
            span(100_500, 101_000, 2),
            span(200_000, 300_000, 3),
            span(299_000, 299_400, 2),
            span(500_000, 600_000, 1),
        ];
        let merged = merge_minor(spans.clone());
        assert_eq!(
            merged.iter().map(|s| s.voice).collect::<Vec<_>>(),
            // Voice 3 is the second one left, so it is Voice 2.
            [1, 1, 2, 2, 1]
        );
        // The times are as they were.
        assert!(
            merged
                .iter()
                .zip(&spans)
                .all(|(a, b)| (a.start_ms, a.end_ms) == (b.start_ms, b.end_ms))
        );
    }

    #[test]
    fn a_second_person_with_little_to_say_in_a_short_call_stays() {
        // 40 s and 20 s: under a minute each, but a third of the speech.
        let spans = vec![span(0, 40_000, 1), span(41_000, 61_000, 2)];
        assert_eq!(merge_minor(spans.clone()), spans);
        // Nothing but blips: the voice with most speech stays.
        let blips = vec![span(0, 2_000, 1), span(3_000, 4_000, 2)];
        assert_eq!(merge_minor(blips.clone()), blips);
        assert!(merge_minor(vec![]).is_empty());
    }

    #[test]
    fn found_lists_the_voices_of_the_whole_meeting_after_merges() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        assert!(found(dir).is_empty());
        write(
            dir,
            &[
                span(0, 100_000, 1),
                span(100_000, 200_000, 2),
                span(200_000, 300_000, 3),
                span(300_000, 303_000, 4),
            ],
        )
        .unwrap();
        // Voice 4 is a blip, folded into a neighbour by merge_minor.
        let label = |n: u8| (n, format!("Voice {n}"));
        assert_eq!(found(dir), [label(1), label(2), label(3)]);
        name::set_voice_name(dir, 2, "Аня").unwrap();
        name::merge_voice(dir, 3, 1).unwrap();
        assert_eq!(found(dir), [label(1), (2, "Аня".to_string())]);
        name::split_voice(dir, 3).unwrap();
        assert_eq!(found(dir).len(), 3);
    }

    #[test]
    fn a_hand_made_merge_gives_lines_the_target_voice() {
        use crate::meeting::protocol::Track::Them;
        let mut lines = [
            journal::line(1, Them, 1, 3, "Hi"),
            journal::line(2, Them, 5, 8, "Yes"),
        ];
        let names = [(1, "Аня".into())].into();
        label(
            &mut lines,
            &[span(1, 3, 1), span(5, 8, 3)],
            &names,
            &[(3, 1)].into(),
        );
        assert_eq!(
            lines.map(|l| (l.voice, l.speaker)),
            [(Some(1), "Аня".to_string()), (Some(1), "Аня".to_string())]
        );
    }

    #[test]
    fn them_can_be_named_and_merged_into_a_voice() {
        use crate::meeting::protocol::Track::{Me, Them};
        let rows = || {
            vec![
                journal::line(1, Me, 0, 1_000, "Hi"),
                journal::line(2, Them, 2_000, 3_000, "Hello"),
                journal::line(3, Them, 4_000, 5_000, "Yes"),
            ]
        };
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let mut file = journal::Journal::open(dir).unwrap();
        for l in rows() {
            file.append(l.track, l.start_ms, l.end_ms, &l.text, false)
                .unwrap();
        }
        let speakers = |lines: Vec<Line>| {
            lines
                .into_iter()
                .map(|l| (l.voice, l.speaker))
                .collect::<Vec<_>>()
        };
        // No voices found: Them is one speaker, and can be named.
        name::set_voice_name(dir, name::THEM, "Olivia").unwrap();
        assert_eq!(
            speakers(read_lines(dir, journal::FILE).unwrap()),
            [
                (None, "Me".to_string()),
                (None, "Olivia".to_string()),
                (None, "Olivia".to_string())
            ]
        );
        // Voices found, one of them not covering the second Them line: that
        // line keeps the name given to Them, the first has its voice's.
        write(dir, &[span(2_000, 3_000, 1)]).unwrap();
        assert_eq!(
            speakers(read_lines(dir, journal::FILE).unwrap()),
            [
                (None, "Me".to_string()),
                (Some(1), "Voice 1".to_string()),
                (None, "Olivia".to_string())
            ]
        );
        // Merged into Voice 1: both are that voice.
        name::merge_voice(dir, name::THEM, 1).unwrap();
        assert_eq!(
            speakers(read_lines(dir, journal::FILE).unwrap()),
            [
                (None, "Me".to_string()),
                (Some(1), "Voice 1".to_string()),
                (Some(1), "Voice 1".to_string())
            ]
        );
    }

    #[test]
    fn no_file_is_none_and_empty_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path()).unwrap(), None);
        write(dir.path(), &[]).unwrap();
        assert_eq!(read(dir.path()).unwrap(), Some(vec![]));
    }
}
