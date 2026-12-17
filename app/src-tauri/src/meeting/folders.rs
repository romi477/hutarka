//! Meeting folders under `~/Hutarka/meetings`: one per recording, named by
//! its local start time (`2026-11-29_1430`).

use std::io;
use std::path::{Path, PathBuf};

/// Creates the folder for a recording that starts at `now`; a taken name
/// (two recordings in one minute) gets `_2`, `_3`.
pub fn new_folder(root: &Path, now: chrono::NaiveDateTime) -> io::Result<PathBuf> {
    std::fs::create_dir_all(root)?;
    let base = now.format("%Y-%m-%d_%H%M").to_string();
    for n in 1.. {
        let name = if n == 1 {
            base.clone()
        } else {
            format!("{base}_{n}")
        };
        let dir = root.join(name);
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!("an endless range ended")
}

/// Meeting folders (names starting with a date and time, so a folder
/// renamed with a title after it still counts), newest first.
pub fn recent(root: &Path, limit: usize) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| starts_with_date(&e.file_name().to_string_lossy()))
        .map(|e| e.path())
        .collect();
    // By start minute, then by when the folder was made: a named meeting's
    // longer name must not sort above a later one of the same minute.
    dirs.sort_by_cached_key(|p| {
        let minute: String = p
            .file_name()
            .map(|n| n.to_string_lossy().chars().take(15).collect())
            .unwrap_or_default();
        let made = std::fs::metadata(p).and_then(|m| m.created()).ok();
        std::cmp::Reverse((minute, made))
    });
    dirs.truncate(limit);
    dirs
}

/// `2026-11-29_1430` at the start.
fn starts_with_date(name: &str) -> bool {
    let b = name.as_bytes();
    b.len() >= 15
        && b[..15].iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'_',
            _ => c.is_ascii_digit(),
        })
}

/// Whether the folder still holds part files (`me.1.m4a`, `them.2.m4a`):
/// the recorder restarted and the parts were never joined.
pub fn has_parts(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    entries.filter_map(Result::ok).any(|e| {
        let name = e.file_name();
        let name = name.to_string_lossy();
        let Some(rest) = name
            .strip_prefix("me.")
            .or_else(|| name.strip_prefix("them."))
        else {
            return false;
        };
        rest.strip_suffix(".m4a")
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|c| c.is_ascii_digit()))
    })
}

/// Removes the folder of a recording that never wrote anything.
pub fn remove_if_empty(dir: &Path) {
    // Fails, as it should, when the folder has files.
    let _ = std::fs::remove_dir(dir);
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn at(h: u32, m: u32) -> chrono::NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 11, 29)
            .unwrap()
            .and_hms_opt(h, m, 7)
            .unwrap()
    }

    #[test]
    fn a_later_meeting_of_the_same_minute_comes_first() {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join("2026-11-29_1430_Sync")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::create_dir(root.path().join("2026-11-29_1430")).unwrap();
        std::fs::create_dir(root.path().join("2026-11-29_1200_Old")).unwrap();
        let names: Vec<String> = recent(root.path(), 10)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            [
                "2026-11-29_1430",
                "2026-11-29_1430_Sync",
                "2026-11-29_1200_Old"
            ]
        );
    }

    #[test]
    fn folder_name_is_local_date_and_minute() {
        let root = tempfile::tempdir().unwrap();
        let dir = new_folder(root.path(), at(14, 30)).unwrap();
        assert_eq!(dir, root.path().join("2026-11-29_1430"));
        assert!(dir.is_dir());
    }

    #[test]
    fn taken_name_gets_a_suffix() {
        let root = tempfile::tempdir().unwrap();
        new_folder(root.path(), at(9, 5)).unwrap();
        let second = new_folder(root.path(), at(9, 5)).unwrap();
        let third = new_folder(root.path(), at(9, 5)).unwrap();
        assert_eq!(second, root.path().join("2026-11-29_0905_2"));
        assert_eq!(third, root.path().join("2026-11-29_0905_3"));
    }

    #[test]
    fn recent_is_newest_first_and_limited() {
        let root = tempfile::tempdir().unwrap();
        for name in [
            "2026-11-27_1000",
            "2026-11-29_0905_2",
            "2026-11-29_0905",
            "2026-11-28_1700 standup",
        ] {
            std::fs::create_dir(root.path().join(name)).unwrap();
            // Distinct birth times: within a minute, the later folder leads.
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        std::fs::create_dir(root.path().join(".hidden")).unwrap();
        std::fs::write(root.path().join("2026-11-30_0000"), "a file").unwrap();
        let got: Vec<String> = recent(root.path(), 3)
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            got,
            [
                "2026-11-29_0905",
                "2026-11-29_0905_2",
                "2026-11-28_1700 standup"
            ]
        );
        assert!(recent(&root.path().join("missing"), 5).is_empty());
    }

    #[test]
    fn parts_detected_only_for_numbered_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("me.m4a"), "").unwrap();
        std::fs::write(dir.path().join("them.m4a"), "").unwrap();
        assert!(!has_parts(dir.path()));
        std::fs::write(dir.path().join("them.1.m4a"), "").unwrap();
        assert!(has_parts(dir.path()));
    }

    #[test]
    fn remove_if_empty_keeps_a_folder_with_audio() {
        let root = tempfile::tempdir().unwrap();
        let empty = root.path().join("a");
        let full = root.path().join("b");
        std::fs::create_dir(&empty).unwrap();
        std::fs::create_dir(&full).unwrap();
        std::fs::write(full.join("me.m4a"), "x").unwrap();
        remove_if_empty(&empty);
        remove_if_empty(&full);
        assert!(!empty.exists());
        assert!(full.join("me.m4a").exists());
    }
}
