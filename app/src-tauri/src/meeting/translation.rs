//! Translations of a meeting's lines: `live.ru.jsonl` next to `live.jsonl`,
//! `transcript.ru.jsonl` next to `transcript.jsonl`, and the text sent to the
//! model for one line. Pure logic, no network.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::meeting::live::journal::{self, Line};
use crate::meeting::protocol::Track;
use crate::translator::Lang;

/// Which of the other side's lines Auto translates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Selection {
    /// Lines of a few words or more: no "yes", "sure, ok".
    #[default]
    Essential,
    /// Every line of theirs.
    Full,
}

/// Lines shorter than this are left out by Essential ("yes", "sure, ok").
const AUTO_MIN_WORDS: usize = 4;
/// Shown lines before the translated one, sent as context.
const CONTEXT_LINES: usize = 2;

#[derive(Serialize, Deserialize)]
struct Row {
    n: u64,
    text: String,
    /// `fingerprint` of the line this translates. A translation is bound to
    /// the words it was made from, not to a line number alone: Transcribe
    /// replaces the transcript and the numbers then mean other phrases. Rows
    /// from before this field have none: taken as they are for `live.jsonl`,
    /// which is never replaced, and never for `transcript.jsonl`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    src: Option<u64>,
}

/// A stable hash (FNV-1a, 64 bit) of what makes a line this line: its track,
/// its place on the meeting clock and its text.
pub fn fingerprint(line: &Line) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    };
    eat(line.speaker.as_bytes());
    eat(&[0]);
    eat(&line.start_ms.to_le_bytes());
    eat(&line.end_ms.to_le_bytes());
    eat(line.text.as_bytes());
    hash
}

/// The translations file of a transcript file in one language:
/// `live.jsonl` into German is `live.de.jsonl`.
pub fn file_for(source_file: &str, to: Lang) -> Option<String> {
    match source_file {
        "live.jsonl" | "transcript.jsonl" => Some(format!(
            "{}.{}.jsonl",
            source_file.trim_end_matches(".jsonl"),
            to.code()
        )),
        _ => None,
    }
}

fn path_for(dir: &Path, source_file: &str, to: Lang) -> io::Result<std::path::PathBuf> {
    file_for(source_file, to)
        .map(|f| dir.join(f))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unknown transcript file"))
}

/// Saved translations by line number, of the lines in `lines` (the transcript
/// as it is now): the last row of a line wins, broken rows are skipped, and so
/// is a row made from other words than the line has now (an answer for a line
/// the transcript no longer holds). No file: none.
pub fn read(
    dir: &Path,
    source_file: &str,
    to: Lang,
    lines: &[Line],
) -> io::Result<BTreeMap<u64, String>> {
    read_rows(
        &path_for(dir, source_file, to)?,
        lines,
        source_file == "live.jsonl",
    )
}

/// Appends the translation of `line`. The folder must exist: a meeting renamed
/// meanwhile is an error, never a new folder.
pub fn append(dir: &Path, source_file: &str, to: Lang, line: &Line, text: &str) -> io::Result<()> {
    append_row(dir, &path_for(dir, source_file, to)?, line, text)
}

/// The rows of a file of per-line answers (translations, corrections) that
/// still fit `lines`: the last row of a line wins, broken rows are skipped,
/// and so is a row made from other words than the line has now. A row with
/// no fingerprint counts only when `unmarked_fit`. No file: none.
pub(super) fn read_rows(
    path: &Path,
    lines: &[Line],
    unmarked_fit: bool,
) -> io::Result<BTreeMap<u64, String>> {
    let now: BTreeMap<u64, u64> = lines.iter().map(|l| (l.n, fingerprint(l))).collect();
    let file = match fs::File::open(path) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e),
    };
    let mut out = BTreeMap::new();
    for raw in BufReader::new(file).split(b'\n') {
        if let Ok(row) = serde_json::from_slice::<Row>(&raw?)
            && match row.src {
                Some(src) => now.get(&row.n) == Some(&src),
                None => unmarked_fit,
            }
        {
            out.insert(row.n, row.text);
        }
    }
    Ok(out)
}

/// Appends the answer for `line` to `path` in `dir`, with the line's
/// fingerprint. A folder gone (renamed meanwhile) is an error, never made anew.
pub(super) fn append_row(dir: &Path, path: &Path, line: &Line, text: &str) -> io::Result<()> {
    if !dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "meeting folder is gone",
        ));
    }
    let mut row = serde_json::to_vec(&Row {
        n: line.n,
        text: text.to_string(),
        src: Some(fingerprint(line)),
    })?;
    row.push(b'\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(path)?;
    // A last row cut short (a crash, a full disk) must not swallow this one.
    if crate::journal::ends_unfinished(&mut file)? {
        row.insert(0, b'\n');
    }
    file.write_all(&row)
}

/// Translated by Auto: the other side's lines; Essential only those of a
/// few words or more.
pub fn eligible(line: &Line, selection: Selection) -> bool {
    line.track == Track::Them
        && !line.echo
        && (selection == Selection::Full || line.text.split_whitespace().count() >= AUTO_MIN_WORDS)
}

/// The text sent for line `n`: up to two shown lines before it as context,
/// then the line. None when `n` is not a shown line.
pub fn user_text(lines: &[Line], n: u64, topic: Option<&str>) -> Option<String> {
    let shown = journal::shown(lines);
    let at = shown.iter().position(|l| l.n == n)?;
    let mut out = String::new();
    if let Some(topic) = topic.map(str::trim).filter(|t| !t.is_empty()) {
        out.push_str(&format!("<topic>\n{topic}\n</topic>\n"));
    }
    let context = &shown[at.saturating_sub(CONTEXT_LINES)..at];
    if !context.is_empty() {
        out.push_str("<context>\n");
        for l in context {
            out.push_str(&format!("{}: {}\n", l.speaker, l.text));
        }
        out.push_str("</context>\n");
    }
    out.push_str(&format!("<line>\n{}\n</line>", shown[at].text));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::live::journal;
    use crate::meeting::protocol::Track;
    use crate::translator::Lang;

    fn line(n: u64, track: Track, text: &str) -> Line {
        journal::line(n, track, n * 1000, n * 1000 + 900, text)
    }

    #[test]
    fn translation_files_sit_next_to_their_source() {
        assert_eq!(
            file_for("live.jsonl", Lang::Ru).as_deref(),
            Some("live.ru.jsonl")
        );
        assert_eq!(
            file_for("transcript.jsonl", Lang::De).as_deref(),
            Some("transcript.de.jsonl")
        );
        assert_eq!(file_for("x", Lang::Ru), None);
    }

    #[test]
    fn last_row_for_a_line_wins_and_broken_rows_are_skipped() {
        let d = tempfile::tempdir().expect("dir");
        let lines = [line(3, Track::Them, "a"), line(5, Track::Them, "c")];
        append(d.path(), "live.jsonl", Lang::Ru, &lines[0], "а").expect("append");
        std::fs::OpenOptions::new()
            .append(true)
            .open(d.path().join("live.ru.jsonl"))
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"{\n"))
            .expect("broken row");
        append(d.path(), "live.jsonl", Lang::Ru, &lines[0], "б").expect("append");
        append(d.path(), "live.jsonl", Lang::Ru, &lines[1], "в").expect("append");
        let read = read(d.path(), "live.jsonl", Lang::Ru, &lines).expect("read");
        assert_eq!(
            read,
            BTreeMap::from([(3, "б".to_string()), (5, "в".to_string())])
        );
    }

    #[test]
    fn a_translation_of_other_words_than_the_line_has_now_is_not_shown() {
        let d = tempfile::tempdir().expect("dir");
        let old = line(2, Track::Them, "we will ship it");
        append(
            d.path(),
            "transcript.jsonl",
            Lang::Ru,
            &old,
            "Мы выпустим это",
        )
        .expect("append");
        // Transcribe again: line 2 is another phrase now.
        let new = [line(2, Track::Them, "the budget is approved")];
        let shown = read(d.path(), "transcript.jsonl", Lang::Ru, &new).expect("read");
        assert!(shown.is_empty(), "{shown:?}");
        // A late answer for the old phrase does not hide the right one.
        append(
            d.path(),
            "transcript.jsonl",
            Lang::Ru,
            &new[0],
            "Бюджет утверждён",
        )
        .expect("append");
        append(
            d.path(),
            "transcript.jsonl",
            Lang::Ru,
            &old,
            "Мы выпустим это",
        )
        .expect("append");
        let shown = read(d.path(), "transcript.jsonl", Lang::Ru, &new).expect("read");
        assert_eq!(shown.get(&2).map(String::as_str), Some("Бюджет утверждён"));
        // The same words at another time are another line.
        let moved = [journal::line(
            2,
            Track::Them,
            9000,
            9900,
            "the budget is approved",
        )];
        assert!(
            read(d.path(), "transcript.jsonl", Lang::Ru, &moved)
                .expect("read")
                .is_empty()
        );
    }

    #[test]
    fn a_row_saved_before_fingerprints_is_taken_as_it_is() {
        let d = tempfile::tempdir().expect("dir");
        std::fs::write(
            d.path().join("live.ru.jsonl"),
            "{\"n\":1,\"text\":\"Привет\"}\n",
        )
        .expect("write");
        let lines = [line(1, Track::Them, "Hello")];
        let shown = read(d.path(), "live.jsonl", Lang::Ru, &lines).expect("read");
        assert_eq!(shown.get(&1).map(String::as_str), Some("Привет"));
    }

    #[test]
    fn no_translation_file_is_an_empty_map() {
        let d = tempfile::tempdir().expect("dir");
        assert!(
            read(d.path(), "transcript.jsonl", Lang::Ru, &[])
                .expect("read")
                .is_empty()
        );
        let one = [line(1, Track::Them, "Hello")];
        append(d.path(), "live.jsonl", Lang::De, &one[0], "Hallo").expect("append");
        assert!(
            read(d.path(), "live.jsonl", Lang::Ru, &one)
                .expect("read")
                .is_empty()
        );
    }

    #[test]
    fn a_row_cut_short_does_not_swallow_the_next() {
        let d = tempfile::tempdir().unwrap();
        let l = line(2, Track::Them, "Hello");
        let path = path_for(d.path(), "live.jsonl", Lang::Ru).unwrap();
        fs::write(&path, "{\"n\":1,\"te").unwrap();
        append(d.path(), "live.jsonl", Lang::Ru, &l, "Привет").unwrap();
        let rows = read_rows(&path, &[l], false).unwrap();
        assert_eq!(rows, BTreeMap::from([(2, "Привет".to_string())]));
    }

    #[test]
    fn append_into_a_missing_folder_fails() {
        let d = tempfile::tempdir().expect("dir");
        let gone = d.path().join("gone");
        assert!(
            append(
                &gone,
                "live.jsonl",
                Lang::Ru,
                &line(1, Track::Them, "x"),
                "x"
            )
            .is_err()
        );
        assert!(!gone.exists());
    }

    #[test]
    fn essential_takes_their_lines_of_four_words_full_takes_all_of_theirs() {
        use Selection::{Essential, Full};
        assert!(eligible(
            &line(1, Track::Them, "we will ship it"),
            Essential
        ));
        assert!(!eligible(&line(2, Track::Them, "yes sure ok"), Essential));
        assert!(eligible(&line(2, Track::Them, "yes sure ok"), Full));
        assert!(eligible(&line(2, Track::Them, "Yeah."), Full));
        for selection in [Essential, Full] {
            let mine = line(3, Track::Me, "one two three four five six");
            assert!(!eligible(&mine, selection));
            let mut echo = line(4, Track::Them, "one two three four five six");
            echo.echo = true;
            assert!(!eligible(&echo, selection));
        }
    }

    #[test]
    fn request_text_has_two_shown_lines_of_context() {
        let mut echo = line(3, Track::Them, "echo words here");
        echo.echo = true;
        let lines = vec![
            line(1, Track::Them, "first"),
            line(2, Track::Me, "second"),
            echo,
            line(4, Track::Them, "fourth"),
        ];
        let text = user_text(&lines, 4, None).expect("text");
        assert!(
            text.contains("Them: first\nMe: second\n</context>\n<line>\nfourth\n</line>"),
            "{text}"
        );
        assert!(!text.contains("echo words"), "{text}");
        assert!(
            user_text(&lines, 1, None)
                .expect("text")
                .starts_with("<line>\n")
        );
        assert_eq!(user_text(&lines, 3, None), None);
    }

    #[test]
    fn context_is_at_most_two_lines() {
        let lines: Vec<Line> = (1..=5)
            .map(|n| line(n, Track::Them, &format!("l{n}")))
            .collect();
        let text = user_text(&lines, 5, None).expect("text");
        assert!(!text.contains("l2"), "{text}");
        assert!(text.contains("Them: l3\nThem: l4\n"), "{text}");
    }

    #[test]
    fn the_topic_comes_first_and_an_empty_one_is_left_out() {
        let lines = vec![
            line(1, Track::Them, "first"),
            line(2, Track::Them, "second"),
        ];
        let text = user_text(&lines, 2, Some("  A podcast about Why  ")).expect("text");
        assert!(
            text.starts_with("<topic>\nA podcast about Why\n</topic>\n<context>\n"),
            "{text}"
        );
        assert_eq!(user_text(&lines, 2, Some("  ")), user_text(&lines, 2, None));
    }
}
