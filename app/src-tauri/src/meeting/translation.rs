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

/// Saved translations by line number; the last row of a line wins, broken
/// rows are skipped. No file: none.
pub fn read(dir: &Path, source_file: &str, to: Lang) -> io::Result<BTreeMap<u64, String>> {
    let file = match fs::File::open(path_for(dir, source_file, to)?) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e),
    };
    let mut out = BTreeMap::new();
    for raw in BufReader::new(file).split(b'\n') {
        if let Ok(row) = serde_json::from_slice::<Row>(&raw?) {
            out.insert(row.n, row.text);
        }
    }
    Ok(out)
}

/// Appends one translation. The folder must exist: a meeting renamed
/// meanwhile is an error, never a new folder.
pub fn append(dir: &Path, source_file: &str, to: Lang, n: u64, text: &str) -> io::Result<()> {
    let path = path_for(dir, source_file, to)?;
    if !dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "meeting folder is gone",
        ));
    }
    let mut row = serde_json::to_vec(&Row {
        n,
        text: text.to_string(),
    })?;
    row.push(b'\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&row)
}

/// Deletes the translations of a transcript file in every language (it
/// was replaced).
pub fn remove_all(dir: &Path, source_file: &str) -> io::Result<()> {
    for to in Lang::ALL {
        match fs::remove_file(path_for(dir, source_file, to)?) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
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
        append(d.path(), "live.jsonl", Lang::Ru, 3, "а").expect("append");
        std::fs::OpenOptions::new()
            .append(true)
            .open(d.path().join("live.ru.jsonl"))
            .and_then(|mut f| std::io::Write::write_all(&mut f, b"{\n"))
            .expect("broken row");
        append(d.path(), "live.jsonl", Lang::Ru, 3, "б").expect("append");
        append(d.path(), "live.jsonl", Lang::Ru, 5, "в").expect("append");
        let read = read(d.path(), "live.jsonl", Lang::Ru).expect("read");
        assert_eq!(
            read,
            BTreeMap::from([(3, "б".to_string()), (5, "в".to_string())])
        );
    }

    #[test]
    fn no_translation_file_is_an_empty_map() {
        let d = tempfile::tempdir().expect("dir");
        assert!(
            read(d.path(), "transcript.jsonl", Lang::Ru)
                .expect("read")
                .is_empty()
        );
        append(d.path(), "live.jsonl", Lang::De, 1, "Hallo").expect("append");
        assert!(
            read(d.path(), "live.jsonl", Lang::Ru)
                .expect("read")
                .is_empty()
        );
    }

    #[test]
    fn append_into_a_missing_folder_fails() {
        let d = tempfile::tempdir().expect("dir");
        let gone = d.path().join("gone");
        assert!(append(&gone, "live.jsonl", Lang::Ru, 1, "x").is_err());
        assert!(!gone.exists());
    }

    #[test]
    fn removing_translations_takes_every_language_and_keeps_the_other_source() {
        let d = tempfile::tempdir().expect("dir");
        append(d.path(), "live.jsonl", Lang::Ru, 1, "a").expect("append");
        append(d.path(), "transcript.jsonl", Lang::Ru, 1, "b").expect("append");
        append(d.path(), "transcript.jsonl", Lang::Es, 1, "c").expect("append");
        remove_all(d.path(), "transcript.jsonl").expect("remove");
        remove_all(d.path(), "transcript.jsonl").expect("missing is fine");
        assert!(!d.path().join("transcript.ru.jsonl").exists());
        assert!(!d.path().join("transcript.es.jsonl").exists());
        assert!(d.path().join("live.ru.jsonl").exists());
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
