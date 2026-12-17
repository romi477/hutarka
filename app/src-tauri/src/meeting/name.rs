use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
};

use crate::settings::MeetingLanguage;

pub const FILE: &str = "meeting.json";

#[derive(Default, Serialize, Deserialize)]
struct Metadata {
    #[serde(default)]
    name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    voices: BTreeMap<u8, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    topic: String,
    /// Voices joined into another by hand: `{"4": 1}` is Voice 4 being Voice
    /// 1. Flat: a target is never itself merged into another.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    merged: BTreeMap<u8, u8>,
    /// `auto` or `russian`; kept as text so a value this version does not
    /// know loses the language only, not the name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    language: String,
    /// Where the audio came from: the link of an imported video.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    source: String,
    /// Where the reader left off: the start of a line, in meeting time. One
    /// per meeting; a time, not a line number, so it fits every text
    /// (live, transcribed, corrected) of the same sound.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bookmark_ms: Option<u64>,
}

/// The number the voice-keyed fields (`voices`, `merged`) give the other
/// side's lines that belong to no found voice: `Them`, which can be named
/// and merged like a voice.
pub const THEM: u8 = 0;

/// The longest topic kept, in characters.
pub const TOPIC_MAX: usize = 300;

/// Every change reads the file, edits and writes it back; one at a time, so
/// two of them (a topic typed while the language changes) keep both edits.
/// `rename` takes it too: the folder must not move under a change.
static CHANGE: Mutex<()> = Mutex::new(());

fn update(dir: &Path, change: impl FnOnce(&mut Metadata) -> io::Result<()>) -> io::Result<()> {
    let _one_at_a_time = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    // Unlike the readers, a change never starts from defaults over a file it
    // cannot read: saving would wipe the name, voices and the rest.
    let mut meta = match fs::read(dir.join(FILE)) {
        Ok(data) => serde_json::from_slice(&data).map_err(|e| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{FILE} cannot be read ({e}); fix or delete it"),
            )
        })?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => Metadata::default(),
        Err(e) => return Err(e),
    };
    change(&mut meta)?;
    save(dir, &meta)
}

fn metadata(dir: &Path) -> Metadata {
    fs::read(dir.join(FILE))
        .ok()
        .and_then(|data| serde_json::from_slice(&data).ok())
        .unwrap_or_default()
}

pub fn read(dir: &Path) -> Option<String> {
    let name = metadata(dir).name;
    Some(name).filter(|s| !s.trim().is_empty())
}

/// What the meeting is about, in the user's words: translation gets it as context.
pub fn topic(dir: &Path) -> Option<String> {
    Some(metadata(dir).topic).filter(|s| !s.trim().is_empty())
}

/// The language chosen for the meeting (when it started, or in the window
/// since), if any.
pub fn language(dir: &Path) -> Option<MeetingLanguage> {
    serde_json::from_value(serde_json::Value::String(metadata(dir).language)).ok()
}

pub fn set_language(dir: &Path, language: MeetingLanguage) -> io::Result<()> {
    update(dir, |meta| {
        meta.language = language.id().to_owned();
        Ok(())
    })
}

/// The link the audio was imported from, if any. Only the tests read it
/// so far; the meeting window does not show it yet.
#[cfg(test)]
pub fn source(dir: &Path) -> Option<String> {
    Some(metadata(dir).source).filter(|s| !s.trim().is_empty())
}

pub fn set_source(dir: &Path, url: &str) -> io::Result<()> {
    update(dir, |meta| {
        meta.source = url.trim().to_owned();
        Ok(())
    })
}

pub fn bookmark(dir: &Path) -> Option<u64> {
    metadata(dir).bookmark_ms
}

pub fn set_bookmark(dir: &Path, ms: u64) -> io::Result<()> {
    update(dir, |meta| {
        meta.bookmark_ms = Some(ms);
        Ok(())
    })
}

pub fn set_topic(dir: &Path, topic: &str) -> io::Result<()> {
    update(dir, |meta| {
        let spaced: String = topic
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        meta.topic = spaced.trim().chars().take(TOPIC_MAX).collect();
        Ok(())
    })
}

/// Voices joined by hand: each merged voice and the one it became.
pub fn voice_merges(dir: &Path) -> BTreeMap<u8, u8> {
    metadata(dir).merged
}

/// Makes `voice` the same person as `into` (what was merged into `voice`
/// goes along). Not a voice into itself, and not a voice into one that is
/// merged into it.
pub fn merge_voice(dir: &Path, voice: u8, into: u8) -> io::Result<()> {
    let bad = |message| Err(io::Error::new(io::ErrorKind::InvalidInput, message));
    if !(THEM..=4).contains(&voice) || !(1..=4).contains(&into) {
        return bad("Unknown voice");
    }
    update(dir, |meta| {
        let target = meta.merged.get(&into).copied().unwrap_or(into);
        if target == voice {
            return bad("A voice cannot be merged into itself");
        }
        for to in meta.merged.values_mut() {
            if *to == voice {
                *to = target;
            }
        }
        meta.merged.insert(voice, target);
        Ok(())
    })
}

/// Gives a merged voice its own label again.
pub fn split_voice(dir: &Path, voice: u8) -> io::Result<()> {
    update(dir, |meta| {
        meta.merged.remove(&voice);
        Ok(())
    })
}

pub fn voice_names(dir: &Path) -> BTreeMap<u8, String> {
    metadata(dir).voices
}

pub fn write(dir: &Path, name: &str) -> io::Result<()> {
    update(dir, |meta| {
        meta.name = name.trim().to_owned();
        Ok(())
    })
}

pub fn set_voice_name(dir: &Path, voice: u8, name: &str) -> io::Result<()> {
    if !(THEM..=4).contains(&voice) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Unknown voice"));
    }
    update(dir, |meta| {
        let name = name.trim();
        if name.is_empty() {
            meta.voices.remove(&voice);
        } else {
            meta.voices.insert(voice, name.to_owned());
        }
        Ok(())
    })
}

fn save(dir: &Path, meta: &Metadata) -> io::Result<()> {
    if meta.name.is_empty()
        && meta.voices.is_empty()
        && meta.topic.is_empty()
        && meta.merged.is_empty()
        && meta.language.is_empty()
        && meta.source.is_empty()
        && meta.bookmark_ms.is_none()
    {
        return match fs::remove_file(dir.join(FILE)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        };
    }
    let tmp = dir.join("meeting.json.tmp");
    let result =
        fs::write(&tmp, serde_json::to_vec(meta)?).and_then(|()| fs::rename(&tmp, dir.join(FILE)));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub fn suffix(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| if matches!(c, '/' | ':') { '-' } else { c })
        .collect();
    let edge = |c: char| c.is_whitespace() || c == '.';
    cleaned
        .trim_matches(edge)
        .chars()
        .take(60)
        .collect::<String>()
        .trim_end_matches(edge)
        .to_owned()
}

fn basename(dir: &Path) -> String {
    dir.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}
pub fn target(dir: &Path, name: Option<&str>) -> PathBuf {
    let prefix: String = basename(dir).chars().take(15).collect();
    let suffix = suffix(name.unwrap_or_default());
    dir.with_file_name(if suffix.is_empty() {
        prefix
    } else {
        format!("{prefix}_{suffix}")
    })
}

pub fn rename(dir: &Path) -> io::Result<PathBuf> {
    let _one_at_a_time = CHANGE.lock().unwrap_or_else(|e| e.into_inner());
    let base = target(dir, read(dir).as_deref());
    for n in 1u64.. {
        let candidate = if n == 1 {
            base.clone()
        } else {
            base.with_file_name(format!("{} {n}", basename(&base)))
        };
        if dir == candidate {
            return Ok(candidate);
        }
        // macOS renamex_np with RENAME_EXCL protects even an empty destination
        // created by Finder between choosing the name and moving the folder.
        use std::{ffi::CString, os::unix::ffi::OsStrExt};
        let old = CString::new(dir.as_os_str().as_bytes())?;
        let new = CString::new(candidate.as_os_str().as_bytes())?;
        if unsafe { libc::renamex_np(old.as_ptr(), new.as_ptr(), libc::RENAME_EXCL) } == 0 {
            return Ok(candidate);
        }
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    Err(io::Error::other("no available meeting folder name"))
}

pub fn label(dir: &Path) -> String {
    let base = basename(dir);
    let time = base
        .get(..15)
        .and_then(|s| chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d_%H%M").ok())
        .map(|t| t.format("%Y-%m-%d %H:%M").to_string())
        .unwrap_or(base);
    read(dir).map_or_else(|| time.clone(), |name| format!("{time} · {name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_is_kept_with_the_name() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        assert_eq!(source(dir), None);
        write(dir, "Lecture").unwrap();
        set_source(dir, "https://youtu.be/x").unwrap();
        assert_eq!(source(dir).as_deref(), Some("https://youtu.be/x"));
        assert_eq!(read(dir).as_deref(), Some("Lecture"));
    }

    #[test]
    fn bookmark_is_kept_beside_the_name() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        assert_eq!(bookmark(dir), None);
        write(dir, "Lecture").unwrap();
        set_bookmark(dir, 576_000).unwrap();
        set_bookmark(dir, 1_812_300).unwrap();
        assert_eq!(bookmark(dir), Some(1_812_300));
        assert_eq!(read(dir).as_deref(), Some("Lecture"));
    }

    #[test]
    fn source_alone_keeps_the_file() {
        let d = tempfile::tempdir().unwrap();
        set_source(d.path(), "https://youtu.be/x").unwrap();
        assert!(d.path().join(FILE).is_file());
    }

    #[test]
    fn meeting_name_and_voice_names_share_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        fs::write(dir.join(FILE), br#"{"name":"Sync"}"#).unwrap();
        assert_eq!(read(dir).as_deref(), Some("Sync"));
        assert!(voice_names(dir).is_empty());
        set_voice_name(dir, 2, " Аня ").unwrap();
        assert_eq!(read(dir).as_deref(), Some("Sync"));
        write(dir, "Review").unwrap();
        assert_eq!(voice_names(dir).get(&2).map(String::as_str), Some("Аня"));
        write(dir, "").unwrap();
        assert!(dir.join(FILE).is_file());
        set_voice_name(dir, 2, "").unwrap();
        assert!(!dir.join(FILE).exists());
    }

    #[test]
    fn the_language_is_kept_with_the_name_and_an_unknown_one_is_ignored() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        assert_eq!(language(dir), None);
        set_language(dir, MeetingLanguage::Russian).unwrap();
        assert_eq!(language(dir), Some(MeetingLanguage::Russian));
        write(dir, "Sync").unwrap();
        assert_eq!(language(dir), Some(MeetingLanguage::Russian));
        assert_eq!(read(dir).as_deref(), Some("Sync"));
        fs::write(dir.join(FILE), br#"{"name":"Sync","language":"klingon"}"#).unwrap();
        assert_eq!(language(dir), None);
        assert_eq!(read(dir).as_deref(), Some("Sync"));
        set_language(dir, MeetingLanguage::Auto).unwrap();
        write(dir, "").unwrap();
        assert!(
            dir.join(FILE).is_file(),
            "the language alone keeps the file"
        );
    }

    #[test]
    fn merged_voices_stay_flat_and_can_be_split_again() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        assert!(voice_merges(dir).is_empty());
        merge_voice(dir, 4, 3).unwrap();
        merge_voice(dir, 3, 1).unwrap();
        // 4 went along with 3.
        assert_eq!(voice_merges(dir), BTreeMap::from([(3, 1), (4, 1)]));
        // Into a voice that is merged: into where that one went.
        merge_voice(dir, 2, 4).unwrap();
        assert_eq!(voice_merges(dir).get(&2), Some(&1));
        // Them (0) can be merged like a voice.
        merge_voice(dir, THEM, 2).unwrap();
        // 2 is merged into 1, so Them goes there.
        assert_eq!(voice_merges(dir).get(&THEM), Some(&1));
        split_voice(dir, THEM).unwrap();
        // Not into itself, directly or through a merge.
        assert!(merge_voice(dir, 1, 1).is_err());
        assert!(merge_voice(dir, 1, 3).is_err());
        assert!(merge_voice(dir, 5, 1).is_err() && merge_voice(dir, 1, 0).is_err());
        split_voice(dir, 3).unwrap();
        assert_eq!(voice_merges(dir), BTreeMap::from([(2, 1), (4, 1)]));
        split_voice(dir, 2).unwrap();
        split_voice(dir, 4).unwrap();
        assert!(!dir.join(FILE).exists());
    }

    #[test]
    fn changes_made_at_once_all_stay() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        std::thread::scope(|scope| {
            for i in 0..40 {
                scope.spawn(move || {
                    set_language(dir, MeetingLanguage::Russian).unwrap();
                    set_topic(dir, "Sinek").unwrap();
                    set_voice_name(dir, 1 + (i % 4) as u8, &format!("V{i}")).unwrap();
                    write(dir, "Sync").unwrap();
                });
            }
        });
        assert_eq!(language(dir), Some(MeetingLanguage::Russian));
        assert_eq!(topic(dir).as_deref(), Some("Sinek"));
        assert_eq!(read(dir).as_deref(), Some("Sync"));
        assert_eq!(voice_names(dir).len(), 4);
    }

    #[test]
    fn folder_suffix_removes_controls_and_trims_edges() {
        assert_eq!(suffix(" .Ales. "), "Ales");
        assert_eq!(suffix("///"), "---");
        assert_eq!(suffix(" . "), "");
        assert_eq!(suffix("x\ny:z"), "xy-z");
    }

    #[test]
    fn malformed_metadata_falls_back_to_start_time() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("2026-11-29_1430_2");
        fs::create_dir(&dir).unwrap();
        fs::write(dir.join(FILE), "{").unwrap();
        assert_eq!(read(&dir), None);
        assert_eq!(label(&dir), "2026-11-29 14:30");
        assert_eq!(
            target(&dir, Some("Sync")),
            root.path().join("2026-11-29_1430_Sync")
        );
    }

    #[test]
    fn a_broken_file_is_not_overwritten_by_a_change() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        let broken = br#"{"name":"Sync","voices":{"1":"Ann"},}"#;
        fs::write(dir.join(FILE), broken).unwrap();
        assert!(set_bookmark(dir, 1000).is_err());
        assert!(write(dir, "Other").is_err());
        assert_eq!(fs::read(dir.join(FILE)).unwrap(), broken);
    }

    #[test]
    fn a_bookmark_alone_keeps_the_file() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        set_bookmark(dir, 42_000).unwrap();
        assert_eq!(bookmark(dir), Some(42_000));
        write(dir, "Sync").unwrap();
        write(dir, "").unwrap();
        assert_eq!(bookmark(dir), Some(42_000));
    }

    #[test]
    fn collision_and_unicode() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("2026-11-29_1430");
        fs::create_dir(&dir).unwrap();
        fs::create_dir(dir.with_file_name("2026-11-29_1430_A-B")).unwrap();
        write(&dir, " A/B ").unwrap();
        assert_eq!(label(&dir), "2026-11-29 14:30 · A/B");
        let moved = rename(&dir).unwrap();
        assert!(moved.ends_with("2026-11-29_1430_A-B 2"));
        assert_eq!(rename(&moved).unwrap(), moved);
        assert_eq!(suffix(&"Ж".repeat(70)), "Ж".repeat(60));
        write(&moved, "").unwrap();
        assert_eq!(rename(&moved).unwrap(), dir);
    }

    #[test]
    fn topic_is_trimmed_capped_and_kept_with_the_name() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path();
        assert_eq!(topic(dir), None);
        set_topic(dir, "  Sinek\non the Why \t").unwrap();
        assert_eq!(topic(dir).as_deref(), Some("Sinek on the Why"));
        write(dir, "Pod").unwrap();
        assert_eq!(topic(dir).as_deref(), Some("Sinek on the Why"));
        assert_eq!(read(dir).as_deref(), Some("Pod"));
        set_topic(dir, &"я".repeat(TOPIC_MAX + 50)).unwrap();
        assert_eq!(topic(dir).unwrap().chars().count(), TOPIC_MAX);
        write(dir, "").unwrap();
        set_topic(dir, "").unwrap();
        assert!(!dir.join(FILE).exists());
    }
}
