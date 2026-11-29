//! `hutarka transcribe`: recognize an audio file, or a meeting folder with
//! `me.*` and `them.*`, with the same speech code as the app.

mod args;
mod output;

use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::process::ExitCode;
use std::time::Instant;

use clap::Parser;
use hutarka_speech::{LocalEngine, SpeechEngine, SpeechError, catalog};

use args::{TranscribeArgs, pick_model};
use output::{json_line, merge, text_line, tracks};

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

fn run(args: &TranscribeArgs) -> Result<(), String> {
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
        let segments = match result {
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
