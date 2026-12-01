use std::path::PathBuf;

use clap::{Parser, ValueEnum};
use hutarka_speech::ModelId;

/// Transcribe an audio file, or a meeting folder with me.* and them.*, on
/// this Mac with the models downloaded in Hutarka › Settings › Speech.
///
/// Prints one line per segment: "[HH:MM:SS] text", or "[HH:MM:SS] Me: text"
/// and "Them:" for a meeting folder, merged by time. Progress goes to stderr.
#[derive(Debug, Parser)]
#[command(name = "hutarka transcribe", bin_name = "hutarka transcribe")]
pub struct TranscribeArgs {
    /// Audio or video file (WAV, M4A, MP3, AIFF, MP4, MOV), or a folder with
    /// me.* and/or them.*.
    pub path: PathBuf,

    /// Spoken language, passed to the model as a hint. "ru" picks GigaAM;
    /// without it Parakeet Ultra detects the language itself.
    #[arg(long, value_name = "CODE")]
    pub lang: Option<String>,

    /// Speech model, instead of the one --lang picks.
    #[arg(long, value_enum)]
    pub model: Option<ModelArg>,

    /// One JSON object per line: start_ms, end_ms, track (me/them), text.
    #[arg(long)]
    pub json: bool,

    /// Apply exact replacements from this personal dictionary file.
    #[arg(long, value_name = "FILE")]
    pub dictionary: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ModelArg {
    /// GigaAM v3 RNN-T, Russian only.
    Gigaam,
    /// GigaAM v3 CTC, Russian only: what the app's Russian meetings use.
    GigaamCtc,
    /// Parakeet Ultra, English and 24 more European languages.
    Parakeet,
    /// Whisper Large v3 Turbo, many languages, slower.
    WhisperTurbo,
}

/// `--model` wins; otherwise Russian gets GigaAM and anything else Parakeet.
pub fn pick_model(model: Option<ModelArg>, lang: Option<&str>) -> ModelId {
    match model {
        Some(ModelArg::Gigaam) => ModelId::GigaamV3E2eRnnt,
        Some(ModelArg::GigaamCtc) => ModelId::GigaamV3E2eCtc,
        Some(ModelArg::Parakeet) => ModelId::ParakeetUltra,
        Some(ModelArg::WhisperTurbo) => ModelId::WhisperLargeV3Turbo,
        None if lang.is_some_and(|l| l.eq_ignore_ascii_case("ru")) => ModelId::GigaamV3E2eRnnt,
        None => ModelId::ParakeetUltra,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pick_model_follows_model_then_lang() {
        assert_eq!(pick_model(None, None), ModelId::ParakeetUltra);
        assert_eq!(pick_model(None, Some("ru")), ModelId::GigaamV3E2eRnnt);
        assert_eq!(pick_model(None, Some("RU")), ModelId::GigaamV3E2eRnnt);
        assert_eq!(pick_model(None, Some("en")), ModelId::ParakeetUltra);
        assert_eq!(
            pick_model(Some(ModelArg::WhisperTurbo), Some("ru")),
            ModelId::WhisperLargeV3Turbo
        );
        assert_eq!(
            pick_model(Some(ModelArg::Gigaam), None),
            ModelId::GigaamV3E2eRnnt
        );
        assert_eq!(
            pick_model(Some(ModelArg::GigaamCtc), Some("ru")),
            ModelId::GigaamV3E2eCtc
        );
    }

    #[test]
    fn gigaam_ctc_parses() {
        let a = TranscribeArgs::try_parse_from([
            "hutarka transcribe",
            "a.m4a",
            "--model",
            "gigaam-ctc",
        ])
        .unwrap();
        assert_eq!(a.model, Some(ModelArg::GigaamCtc));
    }

    #[test]
    fn all_flags_parse() {
        let a = TranscribeArgs::try_parse_from([
            "hutarka transcribe",
            "a.m4a",
            "--lang",
            "en",
            "--model",
            "parakeet",
            "--json",
        ])
        .unwrap();
        assert_eq!(a.path, PathBuf::from("a.m4a"));
        assert_eq!(a.lang.as_deref(), Some("en"));
        assert_eq!(a.model, Some(ModelArg::Parakeet));
        assert!(a.json);
    }

    #[test]
    fn dictionary_accepts_a_file_path() {
        let args = TranscribeArgs::try_parse_from([
            "hutarka transcribe",
            "audio.wav",
            "--dictionary",
            "d.txt",
        ])
        .unwrap();
        assert_eq!(args.dictionary, Some(PathBuf::from("d.txt")));
    }

    #[test]
    fn path_is_required() {
        assert!(TranscribeArgs::try_parse_from(["hutarka transcribe"]).is_err());
    }
}
