use std::path::{Path, PathBuf};

use hutarka_speech::Segment;

/// Whose voice a meeting track holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Speaker {
    Me,
    Them,
}

impl Speaker {
    fn label(self) -> &'static str {
        match self {
            Speaker::Me => "Me",
            Speaker::Them => "Them",
        }
    }

    fn track(self) -> &'static str {
        match self {
            Speaker::Me => "me",
            Speaker::Them => "them",
        }
    }
}

/// One audio file to recognize; `speaker` is None for a plain file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub speaker: Option<Speaker>,
    pub path: PathBuf,
}

/// A file is one track; a folder gives its `me.*` and `them.*`, in that order.
pub fn tracks(path: &Path) -> Result<Vec<Track>, String> {
    if path.is_file() {
        return Ok(vec![Track {
            speaker: None,
            path: path.to_path_buf(),
        }]);
    }
    if !path.is_dir() {
        return Err(format!("{}: no such file or folder", path.display()));
    }
    let names: Vec<PathBuf> = std::fs::read_dir(path)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    // `me.1.m4a`, `them.2.m4a`: the recorder restarted and the parts were
    // never joined; the main files hold only the start of the meeting.
    if let Some(part) = names.iter().find_map(|p| {
        let name = p.file_name()?.to_str()?;
        let (stem, _ext) = name.rsplit_once('.')?;
        let (track, n) = stem.split_once('.')?;
        ((track == "me" || track == "them")
            && !n.is_empty()
            && n.bytes().all(|c| c.is_ascii_digit()))
        .then(|| name.to_string())
    }) {
        return Err(format!(
            "{}: recording parts are not joined ({part}): the main files hold only the start of the meeting",
            path.display()
        ));
    }
    let mut out = Vec::new();
    for speaker in [Speaker::Me, Speaker::Them] {
        let found: Vec<&PathBuf> = names
            .iter()
            .filter(|p| p.file_stem().and_then(|s| s.to_str()) == Some(speaker.track()))
            .collect();
        match found.as_slice() {
            [] => {}
            [one] => out.push(Track {
                speaker: Some(speaker),
                path: (*one).clone(),
            }),
            _ => {
                return Err(format!(
                    "{} has more than one {}.* file",
                    path.display(),
                    speaker.track()
                ));
            }
        }
    }
    if out.is_empty() {
        return Err(format!(
            "{} has no me.* or them.* audio file",
            path.display()
        ));
    }
    Ok(out)
}

/// One transcript line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub start_ms: u64,
    pub end_ms: u64,
    pub speaker: Option<Speaker>,
    pub text: String,
}

/// All tracks' segments as one list ordered by start time; on equal starts
/// Me comes before Them.
pub fn merge(tracks: Vec<(Option<Speaker>, Vec<Segment>)>) -> Vec<Line> {
    let mut lines: Vec<Line> = tracks
        .into_iter()
        .flat_map(|(speaker, segments)| {
            segments.into_iter().map(move |s| Line {
                start_ms: s.start_ms,
                end_ms: s.end_ms,
                speaker,
                text: s.text,
            })
        })
        .collect();
    lines.sort_by_key(|l| (l.start_ms, l.speaker));
    lines
}

/// `[HH:MM:SS] Me: text`, or `[HH:MM:SS] text` without a speaker.
pub fn text_line(line: &Line) -> String {
    let s = line.start_ms / 1000;
    let time = format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60);
    match line.speaker {
        Some(speaker) => format!("[{time}] {}: {}", speaker.label(), line.text),
        None => format!("[{time}] {}", line.text),
    }
}

/// `{"start_ms":…,"end_ms":…,"track":"me","text":"…"}`; no `track` without a
/// speaker.
pub fn json_line(line: &Line) -> String {
    #[derive(serde::Serialize)]
    struct Json<'a> {
        start_ms: u64,
        end_ms: u64,
        #[serde(skip_serializing_if = "Option::is_none")]
        track: Option<&'a str>,
        text: &'a str,
    }
    serde_json::to_string(&Json {
        start_ms: line.start_ms,
        end_ms: line.end_ms,
        track: line.speaker.map(Speaker::track),
        text: &line.text,
    })
    // Serializing numbers and strings cannot fail.
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(start_ms: u64, end_ms: u64, text: &str) -> Segment {
        Segment {
            start_ms,
            end_ms,
            text: text.into(),
        }
    }

    fn touch(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), b"").unwrap();
    }

    #[test]
    fn a_file_is_one_unlabeled_track() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "call.m4a");
        let t = tracks(&dir.path().join("call.m4a")).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].speaker, None);
    }

    #[test]
    fn a_meeting_folder_is_me_then_them() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "them.m4a");
        touch(dir.path(), "me.m4a");
        touch(dir.path(), "live.jsonl");
        let t = tracks(dir.path()).unwrap();
        assert_eq!(
            t.iter().map(|t| t.speaker).collect::<Vec<_>>(),
            vec![Some(Speaker::Me), Some(Speaker::Them)]
        );
        assert_eq!(t[0].path, dir.path().join("me.m4a"));
    }

    #[test]
    fn a_folder_with_only_them_is_one_track() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "them.wav");
        let t = tracks(dir.path()).unwrap();
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].speaker, Some(Speaker::Them));
    }

    #[test]
    fn an_empty_folder_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let err = tracks(dir.path()).unwrap_err();
        assert!(err.contains("me.*") && err.contains("them.*"), "{err}");
    }

    #[test]
    fn a_folder_with_unjoined_parts_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "me.m4a");
        touch(dir.path(), "them.m4a");
        touch(dir.path(), "them.1.m4a");
        let err = tracks(dir.path()).unwrap_err();
        assert!(
            err.contains("them.1.m4a") && err.contains("not joined"),
            "{err}"
        );
    }

    #[test]
    fn two_me_files_are_ambiguous() {
        let dir = tempfile::tempdir().unwrap();
        touch(dir.path(), "me.m4a");
        touch(dir.path(), "me.wav");
        assert!(tracks(dir.path()).unwrap_err().contains("me."));
    }

    #[test]
    fn merge_orders_by_start_and_me_first_on_ties() {
        let lines = merge(vec![
            (
                Some(Speaker::Me),
                vec![seg(0, 1000, "a"), seg(2000, 2500, "c")],
            ),
            (
                Some(Speaker::Them),
                vec![seg(500, 900, "b"), seg(2000, 2100, "d")],
            ),
        ]);
        let got: Vec<_> = lines
            .iter()
            .map(|l| (l.start_ms, l.text.as_str()))
            .collect();
        assert_eq!(got, vec![(0, "a"), (500, "b"), (2000, "c"), (2000, "d")]);
    }

    fn line(start_ms: u64, end_ms: u64, speaker: Option<Speaker>, text: &str) -> Line {
        Line {
            start_ms,
            end_ms,
            speaker,
            text: text.into(),
        }
    }

    #[test]
    fn text_line_has_the_time_and_speaker() {
        assert_eq!(
            text_line(&line(83_000, 84_000, Some(Speaker::Me), "hi")),
            "[00:01:23] Me: hi"
        );
        assert_eq!(
            text_line(&line(3_725_000, 3_726_000, Some(Speaker::Them), "yo")),
            "[01:02:05] Them: yo"
        );
        assert_eq!(
            text_line(&line(3_725_000, 3_726_000, None, "hi")),
            "[01:02:05] hi"
        );
    }

    #[test]
    fn json_line_matches_the_journal_shape() {
        assert_eq!(
            json_line(&line(83_000, 84_000, Some(Speaker::Me), "hi")),
            r#"{"start_ms":83000,"end_ms":84000,"track":"me","text":"hi"}"#
        );
        assert_eq!(
            json_line(&line(0, 10, None, "\"q\"")),
            r#"{"start_ms":0,"end_ms":10,"text":"\"q\""}"#
        );
    }
}
