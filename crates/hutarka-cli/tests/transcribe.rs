use assert_cmd::Command;
use predicates::prelude::*;

fn write_wav(path: &std::path::Path) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).unwrap();
    for i in 0..16_000 {
        w.write_sample(((i as f32 * 0.17).sin() * 8000.0) as i16)
            .unwrap();
    }
    w.finalize().unwrap();
}

/// `hutarka` with an empty models folder.
fn hutarka(models: &std::path::Path) -> Command {
    let mut cmd = Command::cargo_bin("hutarka").unwrap();
    cmd.env("HUTARKA_MODELS_DIR", models);
    cmd
}

#[test]
fn transcribe_missing_model_exits_1() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("a.wav");
    write_wav(&wav);
    hutarka(dir.path())
        .arg("transcribe")
        .arg(&wav)
        .assert()
        .code(1)
        .stdout("")
        .stderr(
            predicate::str::contains("Parakeet Ultra")
                .and(predicate::str::contains("is not downloaded"))
                .and(predicate::str::contains("Settings › Speech")),
        );
}

#[test]
fn transcribe_lang_ru_asks_for_gigaam() {
    let dir = tempfile::tempdir().unwrap();
    let wav = dir.path().join("a.wav");
    write_wav(&wav);
    hutarka(dir.path())
        .args(["transcribe", "--lang", "ru"])
        .arg(&wav)
        .assert()
        .code(1)
        .stderr(predicate::str::contains(
            "GigaAM v3 (Russian) is not downloaded",
        ));
}

#[test]
fn transcribe_unsupported_file_exits_1() {
    let dir = tempfile::tempdir().unwrap();
    let txt = dir.path().join("notes.txt");
    std::fs::write(&txt, "not audio").unwrap();
    // The model check comes first, so give it a file where the model goes.
    std::fs::write(dir.path().join("parakeet-ultra-Q8_0.gguf"), b"x").unwrap();
    hutarka(dir.path())
        .arg("transcribe")
        .arg(&txt)
        .assert()
        .code(1)
        .stderr(predicate::str::contains("unsupported audio format"));
}

#[test]
fn transcribe_missing_path_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    hutarka(dir.path())
        .args(["transcribe", "/nonexistent/call.m4a"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("/nonexistent/call.m4a"));
}

#[test]
fn transcribe_without_path_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    hutarka(dir.path()).arg("transcribe").assert().code(2);
}

#[test]
fn worker_flag_is_not_parsed_by_clap() {
    let dir = tempfile::tempdir().unwrap();
    hutarka(dir.path())
        .arg("--transcribe-worker")
        .write_stdin("")
        .assert()
        .stderr(predicate::str::contains("Usage").not());
}

#[test]
fn llm_flags_still_work_without_a_subcommand() {
    let dir = tempfile::tempdir().unwrap();
    hutarka(dir.path())
        .env_remove("HUTARKA_API_KEY")
        .args(["--to", "en", "текст"])
        .assert()
        .code(1)
        .stderr(predicate::str::contains("HUTARKA_API_KEY is not set"));
}
