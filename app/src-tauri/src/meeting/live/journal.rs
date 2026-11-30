//! `live.jsonl` in a meeting folder: one recognized line per row, appended
//! and flushed as each is finished, never rewritten, so it can be read
//! (`tail -f`, an editor, MCP) while it grows.

use std::fs::{File, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::meeting::protocol::Track;

pub const FILE: &str = "live.jsonl";

/// One row of `live.jsonl`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    /// 1, 2, 3… in file order.
    pub n: u64,
    /// Meeting time, the same clock as the audio files.
    pub start_ms: u64,
    pub end_ms: u64,
    pub track: Track,
    /// `Me` or `Them`.
    pub speaker: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<u8>,
    /// `speech`.
    pub kind: String,
    pub text: String,
    /// A me line judged to be the other side's voice picked up by the mic.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub echo: bool,
}

pub fn speaker(track: Track) -> &'static str {
    match track {
        Track::Me => "Me",
        Track::Them => "Them",
    }
}

/// The lines a reader sees: time order, echo lines left out.
pub fn shown(lines: &[Line]) -> Vec<&Line> {
    let mut kept: Vec<&Line> = lines.iter().filter(|l| !l.echo).collect();
    kept.sort_by_key(|l| (l.start_ms, l.n));
    kept
}

pub fn line(n: u64, track: Track, start_ms: u64, end_ms: u64, text: &str) -> Line {
    Line {
        n,
        start_ms,
        end_ms,
        track,
        speaker: speaker(track).to_string(),
        voice: None,
        kind: "speech".to_string(),
        text: text.to_string(),
        echo: false,
    }
}

pub struct Journal {
    path: std::path::PathBuf,
    /// Opened at the first line, so a meeting with no speech has no file.
    file: Option<File>,
    next: u64,
}

impl Journal {
    /// `dir/live.jsonl`, created at the first line; numbering continues
    /// after the lines already there.
    pub fn open(dir: &Path) -> io::Result<Journal> {
        let last = read_lines(dir)?.last().map_or(0, |l| l.n);
        Ok(Journal {
            path: dir.join(FILE),
            file: None,
            next: last + 1,
        })
    }

    fn file(&mut self) -> io::Result<&mut File> {
        if self.file.is_none() {
            let mut file = OpenOptions::new()
                .create(true)
                .append(true)
                .open(&self.path)?;
            // A row cut off by a crash is ended, so the next one starts clean.
            let bytes = std::fs::read(&self.path)?;
            if bytes.last().is_some_and(|&b| b != b'\n') {
                file.write_all(b"\n")?;
            }
            self.file = Some(file);
        }
        self.file
            .as_mut()
            .ok_or_else(|| io::Error::other("no file"))
    }

    /// Writes one line and flushes it.
    pub fn append(
        &mut self,
        track: Track,
        start_ms: u64,
        end_ms: u64,
        text: &str,
        echo: bool,
    ) -> io::Result<Line> {
        let mut line = line(self.next, track, start_ms, end_ms, text);
        line.echo = echo;
        let mut row = serde_json::to_vec(&line).map_err(io::Error::other)?;
        row.push(b'\n');
        let file = self.file()?;
        file.write_all(&row)?;
        file.flush()?;
        self.next += 1;
        Ok(line)
    }
}

/// The lines of `dir/live.jsonl`; none when there is no file. A row that is
/// not a line (a crash in the middle of writing it) is skipped.
pub fn read_lines(dir: &Path) -> io::Result<Vec<Line>> {
    read_file(dir, FILE)
}

pub fn read_file(dir: &Path, file: &str) -> io::Result<Vec<Line>> {
    let reader = match File::open(dir.join(file)) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut out = Vec::new();
    // Bytes, not text: a row cut inside a letter must not hide the rows
    // before it.
    for row in BufReader::new(reader).split(b'\n') {
        let row = row?;
        match serde_json::from_slice::<Line>(&row) {
            Ok(line) => out.push(line),
            Err(_) if row.trim_ascii().is_empty() => {}
            Err(e) => log::warn!("{file}: skipped a broken row: {e}"),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(dir: &Path) -> Vec<String> {
        std::fs::read_to_string(dir.join(FILE))
            .unwrap()
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn lines_are_numbered_and_one_per_row() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = Journal::open(dir.path()).unwrap();
        let a = j
            .append(
                Track::Them,
                61_840,
                64_210,
                "Can you share the plan?",
                false,
            )
            .unwrap();
        j.append(Track::Me, 65_000, 66_000, "Да, скину", false)
            .unwrap();
        assert_eq!(a.n, 1);
        assert_eq!(
            rows(dir.path())[0],
            r#"{"n":1,"start_ms":61840,"end_ms":64210,"track":"them","speaker":"Them","kind":"speech","text":"Can you share the plan?"}"#
        );
        let lines = read_lines(dir.path()).unwrap();
        assert_eq!(lines.iter().map(|l| l.n).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(lines[1].speaker, "Me");
    }

    #[test]
    fn reopen_continues_numbering() {
        let dir = tempfile::tempdir().unwrap();
        Journal::open(dir.path())
            .unwrap()
            .append(Track::Me, 0, 1, "a", false)
            .unwrap();
        let b = Journal::open(dir.path())
            .unwrap()
            .append(Track::Me, 2, 3, "b", false)
            .unwrap();
        assert_eq!(b.n, 2);
    }

    #[test]
    fn echo_flag_only_when_set() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = Journal::open(dir.path()).unwrap();
        j.append(Track::Me, 0, 1, "a", true).unwrap();
        j.append(Track::Me, 2, 3, "b", false).unwrap();
        let rows = rows(dir.path());
        assert!(rows[0].ends_with(r#""echo":true}"#));
        assert!(!rows[1].contains("echo"));
        assert!(read_lines(dir.path()).unwrap()[0].echo);
    }

    #[test]
    fn broken_last_row_is_skipped() {
        let dir = tempfile::tempdir().unwrap();
        Journal::open(dir.path())
            .unwrap()
            .append(Track::Me, 0, 1, "a", false)
            .unwrap();
        let mut f = OpenOptions::new()
            .append(true)
            .open(dir.path().join(FILE))
            .unwrap();
        f.write_all(br#"{"n":2,"start_ms":5,"#).unwrap();
        assert_eq!(read_lines(dir.path()).unwrap().len(), 1);
    }

    #[test]
    fn row_cut_inside_a_letter_keeps_the_rows_before_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut j = Journal::open(dir.path()).unwrap();
        j.append(Track::Me, 0, 1, "Привет", false).unwrap();
        let mut bytes = std::fs::read(dir.path().join(FILE)).unwrap();
        bytes.extend_from_slice(r#"{"n":2,"text":"П"#.as_bytes());
        bytes.pop(); // half of П
        std::fs::write(dir.path().join(FILE), bytes).unwrap();
        let lines = read_lines(dir.path()).unwrap();
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, "Привет");
    }

    #[test]
    fn append_after_a_broken_row_starts_a_new_row() {
        let dir = tempfile::tempdir().unwrap();
        Journal::open(dir.path())
            .unwrap()
            .append(Track::Me, 0, 1, "a", false)
            .unwrap();
        let mut f = OpenOptions::new()
            .append(true)
            .open(dir.path().join(FILE))
            .unwrap();
        f.write_all(br#"{"n":2,"start_ms":5,"#).unwrap();
        let c = Journal::open(dir.path())
            .unwrap()
            .append(Track::Me, 6, 7, "c", false)
            .unwrap();
        assert_eq!(c.n, 2);
        let texts: Vec<String> = read_lines(dir.path())
            .unwrap()
            .into_iter()
            .map(|l| l.text)
            .collect();
        assert_eq!(texts, ["a", "c"]);
    }

    #[test]
    fn text_is_kept_exactly() {
        let dir = tempfile::tempdir().unwrap();
        let text = "Он сказал: \"ок\"\nи ушёл";
        Journal::open(dir.path())
            .unwrap()
            .append(Track::Them, 0, 1, text, false)
            .unwrap();
        assert_eq!(rows(dir.path()).len(), 1);
        assert_eq!(read_lines(dir.path()).unwrap()[0].text, text);
    }

    #[test]
    fn no_file_is_no_lines() {
        let dir = tempfile::tempdir().unwrap();
        assert!(read_lines(dir.path()).unwrap().is_empty());
    }

    #[test]
    fn no_file_until_the_first_line() {
        let dir = tempfile::tempdir().unwrap();
        let _j = Journal::open(dir.path()).unwrap();
        assert!(!dir.path().join(FILE).exists());
    }
}
