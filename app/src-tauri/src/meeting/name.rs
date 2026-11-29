use serde::{Deserialize, Serialize};
use std::{
    fs, io,
    path::{Path, PathBuf},
};

pub const FILE: &str = "meeting.json";

#[derive(Serialize, Deserialize)]
struct Metadata {
    name: String,
}

pub fn read(dir: &Path) -> Option<String> {
    let data = fs::read(dir.join(FILE)).ok()?;
    let meta: Metadata = serde_json::from_slice(&data).ok()?;
    Some(meta.name).filter(|s| !s.trim().is_empty())
}

pub fn write(dir: &Path, name: &str) -> io::Result<()> {
    let name = name.trim();
    if name.is_empty() {
        return match fs::remove_file(dir.join(FILE)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        };
    }
    let tmp = dir.join("meeting.json.tmp");
    fs::write(&tmp, serde_json::to_vec(&Metadata { name: name.into() })?)?;
    fs::rename(tmp, dir.join(FILE))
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
}
