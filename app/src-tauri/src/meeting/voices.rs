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

fn label(lines: &mut [Line], spans: &[VoiceSpan], names: &BTreeMap<u8, String>) {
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
            .map(|(i, _)| i as u8 + 1);
        line.speaker = match line.voice {
            Some(voice) => names
                .get(&voice)
                .cloned()
                .unwrap_or_else(|| format!("Voice {voice}")),
            None => "Them".into(),
        };
    }
}

pub fn read_lines(dir: &Path, file: &str) -> io::Result<Vec<Line>> {
    let mut lines = journal::read_file(dir, file)?;
    match read(dir) {
        Ok(Some(spans)) => label(&mut lines, &spans, &name::voice_names(dir)),
        Ok(None) => {}
        Err(e) => log::warn!("cannot read speaker spans in {}: {e}", dir.display()),
    }
    Ok(lines)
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
        label(&mut lines, &spans, &Default::default());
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
        label(&mut lines, &[span(1, 3, 2)], &[(2, "Аня".into())].into());
        assert_eq!((lines[0].voice, lines[0].speaker.as_str()), (None, "Me"));
        assert_eq!(
            (lines[1].voice, lines[1].speaker.as_str()),
            (Some(2), "Аня")
        );
        assert_eq!((lines[2].voice, lines[2].speaker.as_str()), (None, "Them"));
    }

    #[test]
    fn no_file_is_none_and_empty_file_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path()).unwrap(), None);
        write(dir.path(), &[]).unwrap();
        assert_eq!(read(dir.path()).unwrap(), Some(vec![]));
    }
}
