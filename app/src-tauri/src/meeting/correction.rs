//! The LLM correction pass over a meeting's lines: `live.fix.jsonl` next to
//! `live.jsonl`, `transcript.fix.jsonl` next to `transcript.jsonl`, the
//! batches sent to the model and its answers. Pure logic, no network.

use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::{self, BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use hutarka_speech::Segment;
use serde::{Deserialize, Serialize};

use crate::meeting::live::journal::{self, Line};
use crate::meeting::protocol::Track;
use crate::meeting::translation::fingerprint;

/// Shown lines corrected by one request.
pub const BATCH: usize = 40;
/// Shown lines before a batch, sent as context only.
pub const CONTEXT: usize = 3;
/// The second recognizer's text reaches this far past a batch on each side.
const SECOND_PAD_MS: u64 = 1500;

#[derive(Serialize, Deserialize)]
struct Row {
    n: u64,
    text: String,
    /// `fingerprint` of the line this corrects: a correction belongs to the
    /// words it was made from (Transcribe replaces the transcript). A row
    /// without it is not ours and is never shown.
    src: u64,
}

/// The corrections file of a transcript file: `live.jsonl` is
/// `live.fix.jsonl`.
pub fn file_for(source_file: &str) -> Option<String> {
    match source_file {
        "live.jsonl" | "transcript.jsonl" => Some(format!(
            "{}.fix.jsonl",
            source_file.trim_end_matches(".jsonl")
        )),
        _ => None,
    }
}

fn path_for(dir: &Path, source_file: &str) -> io::Result<PathBuf> {
    file_for(source_file)
        .map(|f| dir.join(f))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "unknown transcript file"))
}

/// Saved corrections by line number, of the lines in `lines` (the transcript
/// as it is now): the last row of a line wins, broken rows are skipped, and
/// so is a row made from other words than the line has now. No file: none.
pub fn read(dir: &Path, source_file: &str, lines: &[Line]) -> io::Result<BTreeMap<u64, String>> {
    let now: BTreeMap<u64, u64> = lines.iter().map(|l| (l.n, fingerprint(l))).collect();
    let file = match fs::File::open(path_for(dir, source_file)?) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
        Err(e) => return Err(e),
    };
    let mut out = BTreeMap::new();
    for raw in BufReader::new(file).split(b'\n') {
        if let Ok(row) = serde_json::from_slice::<Row>(&raw?)
            && now.get(&row.n) == Some(&row.src)
        {
            out.insert(row.n, row.text);
        }
    }
    Ok(out)
}

/// Appends the corrected text of `line`. The folder must exist: a meeting
/// renamed meanwhile is an error, never a new folder.
pub fn append(dir: &Path, source_file: &str, line: &Line, text: &str) -> io::Result<()> {
    let path = path_for(dir, source_file)?;
    if !dir.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "meeting folder is gone",
        ));
    }
    let mut row = serde_json::to_vec(&Row {
        n: line.n,
        text: text.to_string(),
        src: fingerprint(line),
    })?;
    row.push(b'\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&row)
}

/// Deletes the corrections of a transcript file (it was replaced). A missing
/// file is fine.
pub fn remove_all(dir: &Path, source_file: &str) -> io::Result<()> {
    match fs::remove_file(path_for(dir, source_file)?) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// One request: the lines to correct and the lines before them.
#[derive(Debug)]
pub struct Batch<'a> {
    pub context: Vec<&'a Line>,
    pub lines: Vec<&'a Line>,
}

/// The shown lines in reading order, [`BATCH`] at a time, each batch with up
/// to [`CONTEXT`] lines before it.
pub fn batches(lines: &[Line]) -> Vec<Batch<'_>> {
    let shown = journal::shown(lines);
    shown
        .chunks(BATCH)
        .enumerate()
        .map(|(i, chunk)| {
            let from = (i * BATCH).saturating_sub(CONTEXT);
            Batch {
                context: shown[from..i * BATCH].to_vec(),
                lines: chunk.to_vec(),
            }
        })
        .collect()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What the second recognizer heard while `batch` was said.
pub fn second_text(rows: &[(Track, Segment)], batch: &Batch<'_>) -> String {
    let (Some(first), Some(last)) = (batch.lines.first(), batch.lines.last()) else {
        return String::new();
    };
    let from = batch
        .lines
        .iter()
        .map(|l| l.start_ms)
        .min()
        .unwrap_or(first.start_ms)
        .saturating_sub(SECOND_PAD_MS);
    let to = batch
        .lines
        .iter()
        .map(|l| l.end_ms)
        .max()
        .unwrap_or(last.end_ms)
        .saturating_add(SECOND_PAD_MS);
    rows.iter()
        .filter(|(_, s)| s.start_ms < to && s.end_ms > from)
        .map(|(track, s)| {
            let who = if *track == Track::Me { "Me" } else { "Them" };
            format!("{who}: {}", one_line(&s.text))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The text sent for a batch. Blocks with nothing in them are left out.
pub fn user_text(
    batch: &Batch<'_>,
    topic: Option<&str>,
    terms: &[String],
    second: Option<&str>,
) -> String {
    let mut out = String::new();
    if let Some(topic) = topic.map(str::trim).filter(|t| !t.is_empty()) {
        out.push_str(&format!("<topic>\n{topic}\n</topic>\n"));
    }
    if !terms.is_empty() {
        out.push_str(&format!("<terms>\n{}\n</terms>\n", terms.join(", ")));
    }
    if let Some(second) = second.map(str::trim).filter(|t| !t.is_empty()) {
        out.push_str(&format!("<second>\n{second}\n</second>\n"));
    }
    if !batch.context.is_empty() {
        out.push_str("<context>\n");
        for l in &batch.context {
            out.push_str(&format!("{}: {}\n", l.speaker, one_line(&l.text)));
        }
        out.push_str("</context>\n");
    }
    out.push_str("<lines>\n");
    for l in &batch.lines {
        out.push_str(&format!("{}|{}|{}\n", l.n, l.speaker, one_line(&l.text)));
    }
    out.push_str("</lines>");
    out
}

#[derive(Deserialize)]
struct Item {
    n: u64,
    text: String,
}

/// The `[{"n":…,"text":…}]` array in an answer, whatever the model wrote
/// around it (a code fence, a sentence). None when there is no such array.
pub fn parse_answer(answer: &str) -> Option<Vec<(u64, String)>> {
    let start = answer.find('[')?;
    let end = answer.rfind(']')?;
    let items: Vec<Item> = serde_json::from_str(answer.get(start..=end)?).ok()?;
    Some(items.into_iter().map(|i| (i.n, i.text)).collect())
}

/// The corrections to save. A row counts when its line is in the batch and
/// its text is not empty and differs from what the line says now: the
/// recognized text, or the saved correction in `current` (so a second pass
/// that gives the original back replaces an older correction). Ignored: a
/// number the model used twice, a line it invented or dropped, and two
/// lines that swapped their texts; such a line keeps what it says.
pub fn accepted<'a>(
    batch: &Batch<'a>,
    answer: Vec<(u64, String)>,
    current: &BTreeMap<u64, String>,
) -> Vec<(&'a Line, String)> {
    let mut counts: BTreeMap<u64, usize> = BTreeMap::new();
    let mut texts: BTreeMap<u64, String> = BTreeMap::new();
    for (n, text) in answer {
        *counts.entry(n).or_default() += 1;
        texts.insert(n, one_line(&text));
    }
    let original = |n: u64| {
        batch
            .lines
            .iter()
            .find(|l| l.n == n)
            .map(|l| one_line(&l.text))
    };
    let answers: BTreeMap<u64, &str> = texts
        .iter()
        .filter(|(n, t)| counts[*n] == 1 && !t.is_empty() && original(**n).is_some())
        .map(|(n, t)| (*n, t.as_str()))
        .collect();
    let swapped = |n: u64, text: &str| {
        answers.iter().any(|(&m, &other)| {
            m != n
                && original(m).as_deref() == Some(text)
                && original(n).as_deref() == Some(other)
                && original(n) != original(m)
        })
    };
    batch
        .lines
        .iter()
        .filter_map(|line| {
            let text = *answers.get(&line.n)?;
            let was = current
                .get(&line.n)
                .map_or_else(|| one_line(&line.text), |t| one_line(t));
            (text != was && !swapped(line.n, text)).then(|| (*line, text.to_string()))
        })
        .collect()
}

/// What helps the model see what a garbled word was.
pub struct Hints<'a> {
    pub topic: Option<&'a str>,
    /// The user's own spellings (the dictionary).
    pub terms: &'a [String],
    /// The other recognizer's text, empty for none.
    pub second: &'a [(Track, Segment)],
}

/// The model's answer could not be read twice in a row.
pub const UNREADABLE: &str = "The model's answer could not be read: try Correct again";

/// Corrects the lines of `source_file` batch by batch and saves what changed
/// as it goes (a stopped pass keeps its finished batches). `complete` sends
/// one request and returns the model's answer; `progress(done, total)` counts batches.
/// Returns how many lines changed.
pub fn pass(
    dir: &Path,
    source_file: &str,
    hints: &Hints<'_>,
    cancelled: &dyn Fn() -> bool,
    complete: &mut dyn FnMut(String) -> Result<String, String>,
    progress: &dyn Fn(usize, usize),
) -> Result<usize, String> {
    // Rows are bound to the raw journal lines; the model sees the voice
    // labels (`Voice 2`, a name) the window shows.
    let raw = journal::read_file(dir, source_file).map_err(|e| e.to_string())?;
    let shown = crate::meeting::voices::read_lines(dir, source_file).map_err(|e| e.to_string())?;
    let current = read(dir, source_file, &raw).map_err(|e| e.to_string())?;
    let all = batches(&shown);
    let mut changed = 0;
    progress(0, all.len());
    for (i, batch) in all.iter().enumerate() {
        if cancelled() {
            return Err("cancelled".into());
        }
        let hint = second_text(hints.second, batch);
        let text = user_text(batch, hints.topic, hints.terms, Some(hint.as_str()));
        let mut answer = parse_answer(&complete(text.clone())?);
        if answer.is_none() {
            // A stopped pass sends nothing more.
            if cancelled() {
                return Err("cancelled".into());
            }
            answer = parse_answer(&complete(text)?);
        }
        let answer = answer.ok_or(UNREADABLE)?;
        // Transcribe may have replaced the text while the model answered: a
        // row is saved only for a line that still says what it was sent.
        let now = journal::read_file(dir, source_file).map_err(|e| e.to_string())?;
        for (line, fixed) in accepted(batch, answer, &current) {
            let Some(source) = raw.iter().find(|l| l.n == line.n) else {
                continue;
            };
            let same = now
                .iter()
                .find(|l| l.n == line.n)
                .is_some_and(|l| fingerprint(l) == fingerprint(source));
            if !same {
                continue;
            }
            append(dir, source_file, source, &fixed).map_err(|e| e.to_string())?;
            changed += 1;
        }
        progress(i + 1, all.len());
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::live::journal;

    fn line(n: u64, track: Track, text: &str) -> Line {
        journal::line(n, track, n * 1000, n * 1000 + 900, text)
    }

    fn many(count: u64) -> Vec<Line> {
        (1..=count)
            .map(|n| line(n, Track::Them, &format!("text {n}")))
            .collect()
    }

    #[test]
    fn corrections_sit_next_to_their_source() {
        assert_eq!(file_for("live.jsonl").as_deref(), Some("live.fix.jsonl"));
        assert_eq!(
            file_for("transcript.jsonl").as_deref(),
            Some("transcript.fix.jsonl")
        );
        assert_eq!(file_for("x"), None);
    }

    #[test]
    fn last_row_wins_and_rows_of_other_words_are_skipped() {
        let d = tempfile::tempdir().expect("dir");
        let mut lines = [line(3, Track::Them, "a"), line(5, Track::Them, "c")];
        append(d.path(), "live.jsonl", &lines[0], "а").expect("append");
        let mut broken = fs::OpenOptions::new()
            .append(true)
            .open(d.path().join("live.fix.jsonl"))
            .expect("open");
        broken.write_all(b"{\n").expect("write");
        append(d.path(), "live.jsonl", &lines[0], "б").expect("append");
        append(d.path(), "live.jsonl", &lines[1], "в").expect("append");
        let got = read(d.path(), "live.jsonl", &lines).expect("read");
        assert_eq!(got, BTreeMap::from([(3, "б".into()), (5, "в".into())]));
        // Transcribe once more: line 5 now holds other words.
        lines[1].text = "other".into();
        let got = read(d.path(), "live.jsonl", &lines).expect("read");
        assert_eq!(got, BTreeMap::from([(3, "б".into())]));
    }

    #[test]
    fn no_file_is_an_empty_map_and_a_missing_folder_fails_to_append() {
        let d = tempfile::tempdir().expect("dir");
        let l = line(1, Track::Me, "a");
        assert!(read(d.path(), "live.jsonl", &[]).expect("read").is_empty());
        let gone = d.path().join("gone");
        assert!(append(&gone, "live.jsonl", &l, "b").is_err());
        assert!(!gone.exists());
        remove_all(d.path(), "live.jsonl").expect("a missing file is fine");
    }

    #[test]
    fn remove_all_deletes_the_file() {
        let d = tempfile::tempdir().expect("dir");
        let l = line(1, Track::Me, "a");
        append(d.path(), "transcript.jsonl", &l, "b").expect("append");
        remove_all(d.path(), "transcript.jsonl").expect("remove");
        assert!(!d.path().join("transcript.fix.jsonl").exists());
    }

    #[test]
    fn batches_hold_forty_shown_lines_with_three_before() {
        let mut lines = many(85);
        lines[9].echo = true; // hidden: in no batch
        let b = batches(&lines);
        assert_eq!(b.len(), 3);
        assert_eq!(b[0].lines.len(), 40);
        assert!(b[0].context.is_empty());
        assert_eq!(b[1].lines.len(), 40);
        let before: Vec<u64> = b[1].context.iter().map(|l| l.n).collect();
        assert_eq!(
            before,
            [b[0].lines[37].n, b[0].lines[38].n, b[0].lines[39].n]
        );
        assert_eq!(b[2].lines.len(), 4, "84 shown lines: 40, 40, 4");
        assert!(b.iter().flat_map(|b| &b.lines).all(|l| l.n != lines[9].n));
        assert!(batches(&[]).is_empty());
    }

    #[test]
    fn request_text_has_every_block_in_order() {
        let lines = [
            line(1, Track::Them, "before"),
            line(2, Track::Me, "so  the\nreal one"),
        ];
        let batch = Batch {
            context: vec![&lines[0]],
            lines: vec![&lines[1]],
        };
        let text = user_text(
            &batch,
            Some(" daily status "),
            &["GitHub".into(), "Odoo".into()],
            Some("Me: so the real one"),
        );
        assert_eq!(
            text,
            "<topic>\ndaily status\n</topic>\n<terms>\nGitHub, Odoo\n</terms>\n\
<second>\nMe: so the real one\n</second>\n<context>\nThem: before\n</context>\n\
<lines>\n2|Me|so the real one\n</lines>"
        );
        let bare = user_text(&batch, None, &[], Some("  "));
        assert_eq!(
            bare,
            "<context>\nThem: before\n</context>\n<lines>\n2|Me|so the real one\n</lines>"
        );
    }

    #[test]
    fn second_text_is_what_was_said_while_the_batch_was() {
        let lines = [line(10, Track::Them, "x"), line(11, Track::Them, "y")];
        let batch = Batch {
            context: vec![],
            lines: lines.iter().collect(),
        };
        let seg = |s: u64, e: u64, t: &str| Segment {
            start_ms: s,
            end_ms: e,
            text: t.into(),
        };
        let rows = vec![
            (Track::Them, seg(1000, 2000, "too early")),
            (Track::Them, seg(9000, 10500, "near start")),
            (Track::Me, seg(11000, 12000, "inside")),
            (Track::Them, seg(14000, 15000, "too late")),
        ];
        assert_eq!(second_text(&rows, &batch), "Them: near start\nMe: inside");
    }

    #[test]
    fn an_answer_is_found_inside_a_fence_or_a_sentence() {
        let plain = r#"[{"n":1,"text":"a"},{"n":2,"text":"b"}]"#;
        let want = vec![(1, "a".to_string()), (2, "b".to_string())];
        assert_eq!(parse_answer(plain), Some(want.clone()));
        assert_eq!(
            parse_answer(&format!("```json\n{plain}\n```")),
            Some(want.clone())
        );
        assert_eq!(
            parse_answer(&format!("Here you go: {plain} Done.")),
            Some(want)
        );
        assert_eq!(parse_answer("no array"), None);
        assert_eq!(parse_answer("[{\"n\":1,"), None);
    }

    #[test]
    fn only_real_changes_of_known_lines_are_accepted() {
        let lines = [
            line(1, Track::Them, "gidhaba"),
            line(2, Track::Them, "same"),
            line(3, Track::Them, "dropped"),
        ];
        let batch = Batch {
            context: vec![],
            lines: lines.iter().collect(),
        };
        let got = accepted(
            &batch,
            vec![
                (1, "GitHub".into()),
                (2, " same ".into()),
                (9, "invented".into()),
                (3, "  ".into()),
            ],
            &BTreeMap::new(),
        );
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].0.n, got[0].1.as_str()), (1, "GitHub"));
    }

    fn none() -> Hints<'static> {
        Hints {
            topic: None,
            terms: &[],
            second: &[],
        }
    }

    fn write_journal(dir: &Path, lines: &[Line]) {
        let mut text = String::new();
        for l in lines {
            text.push_str(&serde_json::to_string(l).expect("json"));
            text.push('\n');
        }
        fs::write(dir.join("live.jsonl"), text).expect("journal");
    }

    /// A model that answers each line of `<lines>` with its text upper-cased.
    fn shout(request: &str) -> String {
        let body = request
            .split("<lines>\n")
            .nth(1)
            .and_then(|b| b.split("\n</lines>").next())
            .unwrap_or_default();
        let items: Vec<String> = body
            .lines()
            .map(|row| {
                let mut p = row.splitn(3, '|');
                let n = p.next().unwrap_or_default();
                let text = p.nth(1).unwrap_or_default().to_uppercase();
                format!("{{\"n\":{n},\"text\":\"{text}\"}}")
            })
            .collect();
        format!("```json\n[{}]\n```", items.join(","))
    }

    #[test]
    fn a_pass_saves_every_batch_and_counts_progress() {
        let d = tempfile::tempdir().expect("dir");
        let lines = many(45);
        write_journal(d.path(), &lines);
        let seen = std::cell::RefCell::new(vec![]);
        let mut requests = 0;
        let changed = pass(
            d.path(),
            "live.jsonl",
            &Hints {
                topic: Some("status"),
                terms: &["Odoo".into()],
                second: &[],
            },
            &|| false,
            &mut |req| {
                requests += 1;
                assert!(req.contains("<topic>\nstatus\n</topic>"));
                assert!(req.contains("<terms>\nOdoo\n</terms>"));
                assert!(!req.contains("<second>"), "no second text: no block");
                Ok(shout(&req))
            },
            &|done, total| seen.borrow_mut().push((done, total)),
        )
        .expect("pass");
        assert_eq!((changed, requests), (45, 2));
        assert_eq!(*seen.borrow(), [(0, 2), (1, 2), (2, 2)]);
        let fixed = read(d.path(), "live.jsonl", &lines).expect("read");
        assert_eq!(fixed.len(), 45);
        assert_eq!(fixed.get(&7).map(String::as_str), Some("TEXT 7"));
    }

    #[test]
    fn an_unreadable_answer_is_asked_once_more_then_fails_keeping_finished_batches() {
        let d = tempfile::tempdir().expect("dir");
        let lines = many(45);
        write_journal(d.path(), &lines);
        let mut calls = 0;
        let result = pass(
            d.path(),
            "live.jsonl",
            &none(),
            &|| false,
            &mut |req| {
                calls += 1;
                if calls <= 1 {
                    Ok(shout(&req)) // batch 1 fine
                } else {
                    Ok("sorry, no".into()) // batch 2: twice
                }
            },
            &|_, _| {},
        );
        assert_eq!(result, Err(UNREADABLE.to_string()));
        assert_eq!(calls, 3, "one request, then the same one twice");
        let fixed = read(d.path(), "live.jsonl", &lines).expect("read");
        assert_eq!(fixed.len(), 40, "the first batch stays saved");
    }

    #[test]
    fn a_request_error_and_a_cancel_stop_the_pass() {
        let d = tempfile::tempdir().expect("dir");
        let lines = many(3);
        write_journal(d.path(), &lines);
        let failed = pass(
            d.path(),
            "live.jsonl",
            &none(),
            &|| false,
            &mut |_| Err("Cannot reach Anthropic".into()),
            &|_, _| {},
        );
        assert_eq!(failed, Err("Cannot reach Anthropic".to_string()));
        let cancelled = pass(
            d.path(),
            "live.jsonl",
            &none(),
            &|| true,
            &mut |_| panic!("no request after a cancel"),
            &|_, _| {},
        );
        assert_eq!(cancelled, Err("cancelled".to_string()));
        assert!(
            read(d.path(), "live.jsonl", &lines)
                .expect("read")
                .is_empty()
        );
    }

    #[test]
    fn the_second_text_goes_into_the_request() {
        let d = tempfile::tempdir().expect("dir");
        let lines = many(2);
        write_journal(d.path(), &lines);
        let second = vec![(
            Track::Them,
            Segment {
                start_ms: 1000,
                end_ms: 2000,
                text: "GitHub".into(),
            },
        )];
        pass(
            d.path(),
            "live.jsonl",
            &Hints {
                topic: None,
                terms: &[],
                second: &second,
            },
            &|| false,
            &mut |req| {
                assert!(req.contains("<second>\nThem: GitHub\n</second>"), "{req}");
                Ok(shout(&req))
            },
            &|_, _| {},
        )
        .expect("pass");
    }

    fn batch_of<'a>(lines: &'a [Line]) -> Batch<'a> {
        Batch {
            context: vec![],
            lines: lines.iter().collect(),
        }
    }

    #[test]
    fn giving_the_original_back_replaces_an_older_correction() {
        let lines = [line(1, Track::Them, "gidhaba")];
        let current = BTreeMap::from([(1, "GitHub".to_string())]);
        let got = accepted(&batch_of(&lines), vec![(1, "gidhaba".into())], &current);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1, "gidhaba");
        // The same correction again is nothing new.
        let same = accepted(&batch_of(&lines), vec![(1, "GitHub".into())], &current);
        assert!(same.is_empty());
    }

    #[test]
    fn a_pass_that_gives_the_original_back_undoes_the_old_correction() {
        let d = tempfile::tempdir().expect("dir");
        let lines = many(2);
        write_journal(d.path(), &lines);
        append(d.path(), "live.jsonl", &lines[0], "B").expect("older correction");
        pass(
            d.path(),
            "live.jsonl",
            &none(),
            &|| false,
            &mut |_| Ok(r#"[{"n":1,"text":"text 1"},{"n":2,"text":"text 2"}]"#.into()),
            &|_, _| {},
        )
        .expect("pass");
        let got = read(d.path(), "live.jsonl", &lines).expect("read");
        assert_eq!(got.get(&1).map(String::as_str), Some("text 1"));
    }

    #[test]
    fn a_number_used_twice_and_swapped_texts_are_ignored() {
        let lines = [
            line(1, Track::Them, "first sentence here"),
            line(2, Track::Them, "second sentence there"),
            line(3, Track::Them, "third"),
        ];
        let got = accepted(
            &batch_of(&lines),
            vec![
                (1, "second sentence there".into()),
                (2, "first sentence here".into()),
                (3, "Third.".into()),
                (3, "Third!".into()),
            ],
            &BTreeMap::new(),
        );
        assert!(got.is_empty(), "swap and duplicate: {got:?}");
        let fine = accepted(
            &batch_of(&lines),
            vec![(1, "First sentence here.".into())],
            &BTreeMap::new(),
        );
        assert_eq!(fine.len(), 1);
    }

    #[test]
    fn a_row_without_a_fingerprint_is_not_shown() {
        let d = tempfile::tempdir().expect("dir");
        let lines = many(1);
        fs::write(
            d.path().join("live.fix.jsonl"),
            "{\"n\":1,\"text\":\"loose\"}\n",
        )
        .expect("write");
        assert!(
            read(d.path(), "live.jsonl", &lines)
                .expect("read")
                .is_empty()
        );
    }

    #[test]
    fn a_corrupt_end_time_does_not_overflow() {
        let mut l = line(1, Track::Them, "x");
        l.end_ms = u64::MAX;
        let batch = Batch {
            context: vec![],
            lines: vec![&l],
        };
        let _ = second_text(&[], &batch);
    }

    #[test]
    fn a_cancelled_pass_does_not_ask_again_for_an_unreadable_answer() {
        let d = tempfile::tempdir().expect("dir");
        write_journal(d.path(), &many(2));
        let stop = std::cell::Cell::new(false);
        let mut calls = 0;
        let result = pass(
            d.path(),
            "live.jsonl",
            &none(),
            &|| stop.get(),
            &mut |_| {
                calls += 1;
                stop.set(true);
                Ok("not json".into())
            },
            &|_, _| {},
        );
        assert_eq!(result, Err("cancelled".to_string()));
        assert_eq!(calls, 1);
    }

    #[test]
    fn text_replaced_while_the_model_answers_gets_no_row() {
        let d = tempfile::tempdir().expect("dir");
        let lines = many(2);
        write_journal(d.path(), &lines);
        let mut replaced = lines.clone();
        replaced[0].text = "brand new words".into();
        let dir = d.path().to_path_buf();
        pass(
            d.path(),
            "live.jsonl",
            &none(),
            &|| false,
            &mut |req| {
                write_journal(&dir, &replaced); // Transcribe finished meanwhile
                Ok(shout(&req))
            },
            &|_, _| {},
        )
        .expect("pass");
        let got = read(d.path(), "live.jsonl", &replaced).expect("read");
        assert_eq!(got.len(), 1, "only the line that did not change");
        assert!(got.contains_key(&2));
    }
}
