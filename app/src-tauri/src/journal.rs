//! Append-only JSONL journals in `~/Hutarka`: translator lookups in
//! `lookups/`, dictations in `dictations/`.

use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::translator::{Kind, Lang};

#[derive(Debug, Clone, Serialize)]
pub struct LookupRecord {
    /// RFC 3339, local time.
    pub ts: String,
    /// Always "lookup".
    pub kind: &'static str,
    pub mode: Kind,
    /// The target language.
    pub to: Lang,
    pub text: String,
    pub result: String,
    pub model: String,
    pub ms: u64,
}

/// `$HOME/Hutarka`.
pub fn journal_root() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("Hutarka")
}

/// Appends one line to `root/lookups/YYYY-MM-DD.jsonl`; returns its path.
pub fn append_lookup(
    root: &Path,
    rec: &LookupRecord,
    date: chrono::NaiveDate,
) -> std::io::Result<PathBuf> {
    append_line(&root.join("lookups"), rec, date)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DictationStatus {
    Ok,
    Error,
}

/// One dictation: the recognized text, the final text after the mode's
/// prompt, and the timings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DictationRecord {
    /// RFC 3339, local time.
    pub ts: String,
    /// Always "dictation".
    pub kind: String,
    pub status: DictationStatus,
    /// The mode's name.
    pub mode: String,
    /// The spoken language.
    pub language: Lang,
    /// What speech recognition heard.
    pub raw: String,
    /// The final text (equal to `raw` without a prompt or after an error).
    pub text: String,
    /// The speech model id.
    pub model: String,
    pub llm_model: Option<String>,
    pub rec_ms: u64,
    pub asr_ms: u64,
    pub llm_ms: Option<u64>,
    pub stop_to_paste_ms: u64,
    pub model_was_loaded: bool,
    pub error: Option<String>,
}

/// Appends one line to `root/dictations/YYYY-MM-DD.jsonl`; returns its path.
pub fn append_dictation(
    root: &Path,
    rec: &DictationRecord,
    date: chrono::NaiveDate,
) -> std::io::Result<PathBuf> {
    append_line(&root.join("dictations"), rec, date)
}

/// One lookup as the journal has it (what the History window shows).
/// Early lines have `"direction": "en-ru"` where later ones have
/// `"to": "ru"`; both read.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "LookupWire")]
pub struct LookupEntry {
    /// RFC 3339, local time.
    pub ts: String,
    pub mode: Kind,
    /// The target language.
    pub to: Lang,
    pub text: String,
    pub result: String,
    pub model: String,
    pub ms: u64,
}

#[derive(Deserialize)]
struct LookupWire {
    ts: String,
    mode: Kind,
    to: Option<Lang>,
    /// The first journal format: `source-target`, such as `en-ru`.
    direction: Option<String>,
    text: String,
    result: String,
    model: String,
    ms: u64,
}

impl TryFrom<LookupWire> for LookupEntry {
    type Error = String;

    fn try_from(w: LookupWire) -> Result<Self, String> {
        let to = match (w.to, &w.direction) {
            (Some(to), _) => to,
            (None, Some(direction)) => direction
                .rsplit('-')
                .next()
                .and_then(|code| serde_json::from_value(serde_json::Value::from(code)).ok())
                .ok_or_else(|| format!("unknown direction {direction:?}"))?,
            (None, None) => return Err("a lookup with no target language".into()),
        };
        Ok(LookupEntry {
            ts: w.ts,
            mode: w.mode,
            to,
            text: w.text,
            result: w.result,
            model: w.model,
            ms: w.ms,
        })
    }
}

/// Lookups newest first, from every day file: `skip` newest left out, then
/// up to `limit`.
pub fn recent_lookups(root: &Path, skip: usize, limit: usize) -> Vec<LookupEntry> {
    recent_records(&root.join("lookups"), skip, limit)
}

/// Dictations newest first, from every day file: `skip` newest left out,
/// then up to `limit`. Lines that do not parse are skipped.
pub fn recent_dictations(root: &Path, skip: usize, limit: usize) -> Vec<DictationRecord> {
    recent_records(&root.join("dictations"), skip, limit)
}

/// The records of the day files in `dir`, newest first.
fn recent_records<T: serde::de::DeserializeOwned>(dir: &Path, skip: usize, limit: usize) -> Vec<T> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    // Day files are named YYYY-MM-DD.jsonl: by name is by date.
    let mut days: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.extension().is_some_and(|x| x == "jsonl")
                && p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok())
        })
        .collect();
    days.sort_unstable_by(|a, b| b.cmp(a));
    let mut out = Vec::new();
    let mut skipped = 0;
    for path in days {
        if out.len() >= limit {
            break;
        }
        // Bytes, not text: a line cut in the middle of a letter (a crash)
        // loses that line only, not the whole day.
        let Ok(content) = std::fs::read(&path) else {
            continue;
        };
        for record in content
            .split(|&b| b == b'\n')
            .rev()
            .filter_map(|line| serde_json::from_slice::<T>(line).ok())
        {
            if skipped < skip {
                skipped += 1;
            } else if out.len() < limit {
                out.push(record);
            } else {
                break;
            }
        }
    }
    out
}

fn append_line(
    dir: &Path,
    rec: &impl Serialize,
    date: chrono::NaiveDate,
) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.jsonl", date.format("%Y-%m-%d")));
    let mut line = serde_json::to_string(rec)?;
    line.push('\n');
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .read(true)
        .open(&path)?;
    // A last line cut short (a crash) must not swallow this one.
    if ends_unfinished(&mut file)? {
        line.insert(0, '\n');
    }
    // One write per line, so lines from two writers never interleave.
    file.write_all(line.as_bytes())?;
    Ok(path)
}

/// Whether the file is not empty and its last byte is not a newline.
pub fn ends_unfinished(file: &mut std::fs::File) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    if file.metadata()?.len() == 0 {
        return Ok(false);
    }
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0u8];
    file.read_exact(&mut last)?;
    Ok(last[0] != b'\n')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translator::{Kind, Lang};

    fn record(text: &str) -> LookupRecord {
        LookupRecord {
            ts: "2026-11-27T14:30:00+01:00".into(),
            kind: "lookup",
            mode: Kind::Word,
            to: Lang::Ru,
            text: text.into(),
            result: "рычаг".into(),
            model: "claude-haiku-5-5".into(),
            ms: 812,
        }
    }

    fn date() -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 11, 27).unwrap()
    }

    #[test]
    fn recent_lookups_come_newest_first_across_days() {
        let root = tempfile::tempdir().unwrap();
        let day = |d| chrono::NaiveDate::from_ymd_opt(2026, 11, d).unwrap();
        append_lookup(root.path(), &record("old"), day(26)).unwrap();
        append_lookup(root.path(), &record("first"), day(27)).unwrap();
        append_lookup(root.path(), &record("second"), day(27)).unwrap();
        let texts = |skip, limit| -> Vec<String> {
            recent_lookups(root.path(), skip, limit)
                .into_iter()
                .map(|e| e.text)
                .collect()
        };
        assert_eq!(texts(0, 10), ["second", "first", "old"]);
        assert_eq!(texts(1, 1), ["first"]);
        assert!(recent_lookups(&root.path().join("none"), 0, 5).is_empty());
    }

    #[test]
    fn lookups_of_the_first_journal_format_still_read() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("lookups");
        std::fs::create_dir_all(&dir).unwrap();
        let old = r#"{"ts":"2026-11-27T21:33:29+01:00","kind":"lookup","mode":"word","direction":"en-pl","text":"connect","result":"łączyć","model":"m","ms":5}"#;
        let new = r#"{"ts":"2026-11-27T21:40:00+01:00","kind":"lookup","mode":"text","to":"ru","text":"hi","result":"привет","model":"m","ms":7}"#;
        let junk = r#"{"ts":"x","mode":"word","direction":"zz-qq","text":"a","result":"b","model":"m","ms":1}"#;
        std::fs::write(
            dir.join("2026-11-27.jsonl"),
            format!("{old}\n{junk}\n{new}\n"),
        )
        .unwrap();
        let got = recent_lookups(root.path(), 0, 10);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].text.as_str(), got[0].to), ("hi", Lang::Ru));
        assert_eq!((got[1].text.as_str(), got[1].to), ("connect", Lang::Pl));
    }

    #[test]
    fn creates_dir_and_appends_line() {
        let root = tempfile::tempdir().unwrap();
        let path = append_lookup(root.path(), &record("leverage"), date()).unwrap();
        append_lookup(root.path(), &record("gain"), date()).unwrap();
        assert_eq!(path, root.path().join("lookups/2026-11-27.jsonl"));
        let content = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<serde_json::Value> = content
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0]["kind"], "lookup");
        assert_eq!(lines[0]["mode"], "word");
        assert_eq!(lines[0]["to"], "ru");
        assert_eq!(lines[1]["text"], "gain");
        assert_eq!(lines[1]["ms"], 812);
    }

    fn dictation(text: &str, status: DictationStatus) -> DictationRecord {
        DictationRecord {
            ts: "2026-11-27T14:30:00+01:00".into(),
            kind: "dictation".into(),
            status,
            mode: "Russian".into(),
            language: Lang::Ru,
            raw: text.into(),
            text: text.into(),
            model: "gigaam-v3-e2e-rnnt".into(),
            llm_model: Some("claude-haiku-5-5".into()),
            rec_ms: 3000,
            asr_ms: 200,
            llm_ms: Some(600),
            stop_to_paste_ms: 850,
            model_was_loaded: true,
            error: None,
        }
    }

    fn day(d: u32) -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
    }

    #[test]
    fn append_then_recent_returns_newest_first() {
        let root = tempfile::tempdir().unwrap();
        let ok = DictationStatus::Ok;
        let path = append_dictation(root.path(), &dictation("a", ok), day(26)).unwrap();
        append_dictation(root.path(), &dictation("b", ok), day(26)).unwrap();
        append_dictation(root.path(), &dictation("c", ok), day(27)).unwrap();
        assert_eq!(path, root.path().join("dictations/2026-11-26.jsonl"));
        let texts: Vec<String> = recent_dictations(root.path(), 0, 10)
            .into_iter()
            .map(|r| r.text)
            .collect();
        assert_eq!(texts, ["c", "b", "a"]);
    }

    #[test]
    fn recent_skips_a_broken_line() {
        let root = tempfile::tempdir().unwrap();
        let ok = DictationStatus::Ok;
        let path = append_dictation(root.path(), &dictation("a", ok), day(27)).unwrap();
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        f.write_all(b"{not json\n").unwrap();
        append_dictation(root.path(), &dictation("b", ok), day(27)).unwrap();
        let texts: Vec<String> = recent_dictations(root.path(), 0, 10)
            .into_iter()
            .map(|r| r.text)
            .collect();
        assert_eq!(texts, ["b", "a"]);
    }

    #[test]
    fn a_line_cut_inside_a_letter_loses_only_itself() {
        let root = tempfile::tempdir().unwrap();
        let ok = DictationStatus::Ok;
        let path = append_dictation(root.path(), &dictation("а", ok), day(27)).unwrap();
        let mut f = OpenOptions::new().append(true).open(&path).unwrap();
        // Half of "ж" and no newline: what a crash mid-write leaves.
        f.write_all(&"{\"text\":\"ж".as_bytes()[..10]).unwrap();
        append_dictation(root.path(), &dictation("б", ok), day(27)).unwrap();
        let texts: Vec<String> = recent_dictations(root.path(), 0, 10)
            .into_iter()
            .map(|r| r.text)
            .collect();
        assert_eq!(texts, ["б", "а"]);
    }

    #[test]
    fn recent_respects_the_limit() {
        let root = tempfile::tempdir().unwrap();
        for t in ["a", "b", "c"] {
            append_dictation(root.path(), &dictation(t, DictationStatus::Ok), day(27)).unwrap();
        }
        let texts: Vec<String> = recent_dictations(root.path(), 0, 2)
            .into_iter()
            .map(|r| r.text)
            .collect();
        assert_eq!(texts, ["c", "b"]);
    }

    #[test]
    fn recent_reaches_days_older_than_30() {
        let root = tempfile::tempdir().unwrap();
        append_dictation(root.path(), &dictation("old", DictationStatus::Ok), day(1)).unwrap();
        let older = chrono::NaiveDate::from_ymd_opt(2025, 1, 2).unwrap();
        append_dictation(root.path(), &dictation("older", DictationStatus::Ok), older).unwrap();
        let texts: Vec<String> = recent_dictations(root.path(), 0, 10)
            .into_iter()
            .map(|r| r.text)
            .collect();
        assert_eq!(texts, ["old", "older"]);
    }

    #[test]
    fn the_201st_dictation_is_on_the_next_page() {
        let root = tempfile::tempdir().unwrap();
        for i in 0..201 {
            let date = day(1 + (i / 70) as u32);
            append_dictation(
                root.path(),
                &dictation(&i.to_string(), DictationStatus::Ok),
                date,
            )
            .unwrap();
        }
        let first = recent_dictations(root.path(), 0, 200);
        assert_eq!(first.len(), 200);
        assert_eq!(first[0].text, "200");
        let next = recent_dictations(root.path(), 200, 200);
        assert_eq!(
            next.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
            ["0"]
        );
    }

    #[test]
    fn multiline_text_stays_one_line() {
        let root = tempfile::tempdir().unwrap();
        let path = append_lookup(root.path(), &record("one\ntwo\n"), date()).unwrap();
        let content = std::fs::read_to_string(path).unwrap();
        assert_eq!(content.lines().count(), 1);
        assert!(content.ends_with('\n'));
    }
}
