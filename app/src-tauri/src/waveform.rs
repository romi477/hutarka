//! The sound of a meeting for the window's timeline: how loud each track is
//! in every tenth of a second, read from the saved `me.m4a` and `them.m4a`,
//! on the same scale the recorder reports while it records (0 to 1 for
//! -60 dB to 0 dB), so what was drawn live and what is read back agree.

use std::path::Path;

use serde::Serialize;
use tauri::{AppHandle, Manager};

use crate::meeting::Meetings;

/// Samples (at the decoder's 16 kHz) in one tenth of a second.
const BUCKET: usize = 1600;

/// A tenth of a second of sound as one byte (0 to 255 for 0 to 1).
fn level_of(bucket: &[f32]) -> u8 {
    if bucket.is_empty() {
        return 0;
    }
    let mean = bucket.iter().map(|s| f64::from(*s).powi(2)).sum::<f64>() / bucket.len() as f64;
    let db = 20.0 * (mean.sqrt() + 1e-9).log10();
    ((db + 60.0) / 60.0)
        .clamp(0.0, 1.0)
        .mul_add(255.0, 0.0)
        .round() as u8
}

/// One byte per tenth of a second of `samples`.
pub fn levels_of(samples: &[f32]) -> Vec<u8> {
    samples.chunks(BUCKET).map(level_of).collect()
}

/// The levels of `dir/<track>.m4a`; empty when the file is missing or cannot
/// be read yet (a recording in progress may not be readable).
fn track_levels(dir: &Path, track: &str) -> Vec<u8> {
    let path = dir.join(format!("{track}.m4a"));
    if !path.is_file() {
        return Vec::new();
    }
    match hutarka_speech::decode(&path) {
        Ok(samples) => levels_of(&samples),
        Err(e) => {
            log::info!("no waveform for {}: {e}", path.display());
            Vec::new()
        }
    }
}

#[derive(Serialize)]
pub struct Waveform {
    /// Tenth-of-a-second levels from the start of the meeting.
    pub me: Vec<u8>,
    pub them: Vec<u8>,
}

/// Where a meeting's sound is and which tracks have a file: what playing
/// needs, known at once, while the levels take seconds for a long meeting.
#[derive(Serialize)]
pub struct Sound {
    /// The meeting folder's full path.
    pub dir: String,
    pub me: bool,
    pub them: bool,
}

#[tauri::command]
pub fn meeting_sound(app: AppHandle, folder: String) -> Result<Sound, String> {
    let dir = crate::meeting_history::folder_in(app.state::<Meetings>().root(), &folder)?;
    Ok(Sound {
        me: dir.join("me.m4a").is_file(),
        them: dir.join("them.m4a").is_file(),
        dir: dir.display().to_string(),
    })
}

#[tauri::command]
pub async fn meeting_waveform(app: AppHandle, folder: String) -> Result<Waveform, String> {
    let dir = crate::meeting_history::folder_in(app.state::<Meetings>().root(), &folder)?;
    tauri::async_runtime::spawn_blocking(move || Waveform {
        me: track_levels(&dir, "me"),
        them: track_levels(&dir, "them"),
    })
    .await
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_zero_and_full_scale_is_the_top() {
        assert_eq!(levels_of(&vec![0.0; BUCKET]), vec![0]);
        let loud = vec![1.0_f32; BUCKET];
        assert_eq!(levels_of(&loud), vec![255]);
    }

    #[test]
    fn minus_thirty_decibels_is_the_middle() {
        // 20 * log10(0.0316) = -30 dB
        let level = levels_of(&vec![0.031_622_776; BUCKET])[0];
        assert!((126..=129).contains(&level), "{level}");
    }

    #[test]
    fn a_tenth_of_a_second_gives_one_level() {
        let samples = vec![0.1_f32; BUCKET * 25 + 10];
        assert_eq!(levels_of(&samples).len(), 26);
        assert!(levels_of(&[]).is_empty());
    }

    #[test]
    fn a_missing_file_has_no_levels() {
        let dir = tempfile::tempdir().unwrap();
        assert!(track_levels(dir.path(), "me").is_empty());
    }
}
