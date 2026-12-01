//! `hutarka transcribe`: recognize an audio file, or a meeting folder with
//! `me.*` and `them.*`, with the same speech code as the app.

mod args;
mod output;

use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;
use hutarka_speech::{Dictionary, LocalEngine, SpeechEngine, SpeechError, catalog};

use args::{TranscribeArgs, pick_model};
use output::{Speaker, Track, json_line, merge, text_line, tracks};

/// A meeting folder: the mic without the call heard from the speakers
/// (their track is what the speakers played, on the same meeting time).
fn without_echo(tracks: &[Track], audio: &mut [Vec<f32>]) -> Result<(), String> {
    let speakers: Vec<_> = tracks.iter().map(|t| t.speaker).collect();
    if let ([Some(Speaker::Me), Some(Speaker::Them)], [me, them]) = (speakers.as_slice(), audio) {
        hutarka_speech::cancel_echo(them, me, &|| false)?;
    }
    Ok(())
}

/// `argv` starts with "transcribe".
pub fn main(argv: &[OsString]) -> ExitCode {
    let args = match TranscribeArgs::try_parse_from(argv) {
        Ok(args) => args,
        Err(e) => e.exit(),
    };
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("hutarka: {e}");
            ExitCode::from(1)
        }
    }
}

fn dictionary_from(path: Option<&Path>) -> Result<Dictionary, String> {
    let Some(path) = path else {
        return Ok(Dictionary::default());
    };
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("cannot read dictionary {}: {e}", path.display()))?;
    let (dictionary, errors) = Dictionary::parse(&text);
    for error in errors {
        eprintln!("dictionary: {error}");
    }
    Ok(dictionary)
}

fn run(args: &TranscribeArgs) -> Result<(), String> {
    let dictionary = dictionary_from(args.dictionary.as_deref())?;
    let tracks = tracks(&args.path)?;
    let model = pick_model(args.model, args.lang.as_deref());
    let entry = catalog::entry(model);
    let models_dir = hutarka_speech::default_models_dir()
        .ok_or("HOME is not set, so the models folder is unknown")?;
    if !catalog::path_of(&models_dir, model).is_file() {
        return Err(format!(
            "{} is not downloaded: download it in Hutarka › Settings › Speech",
            entry.name
        ));
    }
    // Decode everything first, so a bad file fails before the model loads.
    let mut audio = Vec::with_capacity(tracks.len());
    for track in &tracks {
        audio.push(hutarka_speech::decode(&track.path).map_err(|e| e.to_string())?);
    }

    without_echo(&tracks, &mut audio)?;

    let engine = LocalEngine::new(models_dir);
    let started = Instant::now();
    engine.preload(model);
    if engine.is_loaded(model) {
        eprintln!(
            "hutarka: {} loaded in {:.1} s",
            entry.name,
            started.elapsed().as_secs_f64()
        );
    }
    let language = args.lang.as_deref().map(str::to_ascii_lowercase);
    let progress = std::io::stderr().is_terminal();
    let mut recognized = Vec::with_capacity(tracks.len());
    for (track, pcm) in tracks.iter().zip(audio) {
        let name = track
            .speaker
            .map(|s| format!("{s:?}").to_lowercase())
            .unwrap_or_else(|| "audio".into());
        let seconds = pcm.len() as u64 / 16_000;
        let started = Instant::now();
        let on_piece = |done: usize, total: usize| {
            if progress && total > 1 {
                eprint!("\rhutarka: {name}: {done} of {total} pieces");
            }
        };
        let result =
            engine.transcribe_with_progress(model, pcm, language.as_deref(), &|| false, &on_piece);
        if progress {
            eprint!("\r\x1b[K");
        }
        let mut segments = match result {
            Ok(segments) => segments,
            // A silent meeting track is normal.
            Err(SpeechError::Empty) => Vec::new(),
            Err(e) => return Err(e.to_string()),
        };
        let took = started.elapsed().as_secs_f64();
        eprintln!(
            "hutarka: {name}: {}:{:02} of audio in {took:.1} s ({:.0}x)",
            seconds / 60,
            seconds % 60,
            seconds as f64 / took.max(0.001)
        );
        if !dictionary.is_empty() {
            for segment in &mut segments {
                segment.text = dictionary.apply(&segment.text);
            }
        }
        recognized.push((track.speaker, segments));
    }

    let lines = merge(recognized);
    if lines.is_empty() {
        return Err("no speech recognized".into());
    }
    let mut out = std::io::stdout().lock();
    for line in &lines {
        let text = if args.json {
            json_line(line)
        } else {
            text_line(line)
        };
        if let Err(e) = writeln!(out, "{text}") {
            // A closed pipe (`| head`) is normal.
            if e.kind() == std::io::ErrorKind::BrokenPipe {
                return Ok(());
            }
            return Err(format!("cannot write the transcript: {e}"));
        }
    }
    out.flush()
        .map_err(|e| format!("cannot write the transcript: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn track(speaker: Option<Speaker>) -> Track {
        Track {
            speaker,
            path: PathBuf::new(),
        }
    }

    fn db(s: &[f32]) -> f32 {
        let e = s.iter().map(|x| x * x).sum::<f32>() / s.len().max(1) as f32;
        10.0 * (e + 1e-12).log10()
    }

    #[test]
    fn the_dictionary_is_explicit_and_unreadable_files_are_errors() {
        assert!(dictionary_from(None).unwrap().is_empty());
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing-dictionary.txt");
        assert!(
            dictionary_from(Some(&path))
                .unwrap_err()
                .contains("missing-dictionary.txt")
        );
        std::fs::write(&path, "пропертиз → properties\nbad\n").unwrap();
        assert_eq!(
            dictionary_from(Some(&path)).unwrap().apply("пропертиз"),
            "properties"
        );
    }

    #[test]
    fn the_mic_of_a_meeting_loses_the_speakers_sound() {
        let mut x = 5u32;
        let them: Vec<f32> = (0..16_000 * 15)
            .map(|_| {
                x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                ((x >> 8) as f32 / (1u32 << 24) as f32 - 0.5) * 0.4
            })
            .collect();
        let leak: Vec<f32> = (0..them.len())
            .map(|i| if i >= 640 { them[i - 640] * 0.3 } else { 0.0 })
            .collect();
        let meeting = [track(Some(Speaker::Me)), track(Some(Speaker::Them))];
        let mut audio = vec![leak.clone(), them.clone()];
        without_echo(&meeting, &mut audio).unwrap();
        let tail = 16_000 * 8..;
        assert!(db(&audio[0][tail.clone()]) < db(&leak[tail]) - 20.0);
        assert_eq!(audio[1], them);
        // One file, or a folder with only the mic: as it is.
        let mut one = vec![leak.clone()];
        without_echo(&[track(None)], &mut one).unwrap();
        without_echo(&[track(Some(Speaker::Me))], &mut one).unwrap();
        assert_eq!(one[0], leak);
    }
}
