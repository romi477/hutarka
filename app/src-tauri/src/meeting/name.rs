use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    fs, io,
    path::{Path, PathBuf},
};

pub const FILE: &str = "meeting.json";

#[derive(Default, Serialize, Deserialize)]
struct Metadata {
    #[serde(default)]
    name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    voices: BTreeMap<u8, String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    topic: String,
}

/// The longest topic kept, in characters.
pub const TOPIC_MAX: usize = 300;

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

pub fn set_topic(dir: &Path, topic: &str) -> io::Result<()> {
    let mut meta = metadata(dir);
    let spaced: String = topic
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    meta.topic = spaced.trim().chars().take(TOPIC_MAX).collect();
    save(dir, &meta)
}

pub fn voice_names(dir: &Path) -> BTreeMap<u8, String> {
    metadata(dir).voices
}

pub fn write(dir: &Path, name: &str) -> io::Result<()> {
    let mut meta = metadata(dir);
    meta.name = name.trim().to_owned();
    save(dir, &meta)
}

pub fn set_voice_name(dir: &Path, voice: u8, name: &str) -> io::Result<()> {
    if !(1..=4).contains(&voice) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "Unknown voice"));
    }
    let mut meta = metadata(dir);
    let name = name.trim();
    if name.is_empty() {
        meta.voices.remove(&voice);
    } else {
        meta.voices.insert(voice, name.to_owned());
    }
    save(dir, &meta)
}

fn save(dir: &Path, meta: &Metadata) -> io::Result<()> {
    if meta.name.is_empty() && meta.voices.is_empty() && meta.topic.is_empty() {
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
