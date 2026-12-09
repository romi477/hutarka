# Hutarka documentation

Hutarka is a private, local-first voice and translation tool for the Mac (Apple Silicon). See the [project README](../README.md) for an overview and what is planned, and [CHANGELOG.md](../CHANGELOG.md) for the releases.

This folder documents what exists and works today. Plans and design notes are not here.

## What works today

| Component | State | Docs |
|---|---|---|
| `hutarka` CLI: send text to an LLM with an explicit prompt, or translate it | available | [cli.md](cli.md) |
| `hutarka transcribe`: speech in an audio file or a meeting folder to timed text, locally, optionally with a dictionary | available | [cli.md](cli.md#transcribe) |
| Hutarka app: selection translator (menu bar, popup, editable prompts) | available | [app.md](app.md) |
| Hutarka app: dictation (double-tap a key, local speech recognition, prompt, paste; history) | available | [app.md](app.md#dictation) |
| Hutarka app: personal dictionary (replacements after recognition, hints for the dictation LLM) | available | [app.md](app.md#personal-dictionary) |
| Hutarka app: meeting recording (microphone and system sound to two files, menu bar, names) | available | [app.md](app.md#meeting-recording) |
| Hutarka app: meeting window and Transcribe (any meeting's text, local recognition of the whole audio) | available | [app.md](app.md#meeting-window) |
| Hutarka app: live transcript (text while the call goes on) | available | [app.md](app.md#live-transcript) |
| Hutarka app: translation of meeting lines (Translate, Auto) | available | [app.md](app.md#meeting-window) |
| Hutarka app: voices of the other side after Stop (Sortformer, voice names) | available | [app.md](app.md#meeting-window) |
| Hutarka app: Correct (LLM correction of a finished meeting's text, saved apart from it) | available | [app.md](app.md#meeting-window) |
| Hutarka app: Auto-stop and Mute of a meeting recording | available | [app.md](app.md#auto-stop-and-mute) |
| Hutarka app: a YouTube video's sound as a meeting (From YouTube link…, needs yt-dlp) | available | [app.md](app.md#meeting-recording) |

## Requirements

- macOS on Apple Silicon.
- Rust toolchain (stable) to build from source: [rustup.rs](https://rustup.rs).
- Command Line Tools (`xcode-select --install`), for `swiftc`: the meeting recorder is built from Swift.
- CMake, to build the speech recognition engine (transcribe-cpp) for both the app and the CLI (`brew install cmake`).
- Node.js, to build the app's UI (`brew install node`).
- An Anthropic API key, for anything that calls an LLM (translation, dictation prompts, `hutarka --prompt`/`--to`). `hutarka transcribe` needs no key.
- Speech models, for dictation, meeting transcripts and `hutarka transcribe`: downloaded in the app, Settings › Speech (GigaAM v3 and GigaAM v3 CTC for Russian, Parakeet Ultra for English, Whisper Large v3 Turbo, Sortformer for voices). The CLI reads them from the app's models folder.

## Building from source

```bash
git clone git@github.com:romi477/hutarka.git
cd hutarka
cargo test --workspace
```

Install:

```bash
scripts/app.sh install    # the app, into ~/Applications (see app.md for the one-time signing certificate)
scripts/app.sh cli        # the CLI, into ~/.cargo/bin/hutarka
```

The repository is a Cargo workspace:

| Crate | What it is |
|---|---|
| `crates/hutarka-llm` | Library: sends a prompt and a text to the Anthropic Messages API and returns the answer. Contains no prompts of its own. |
| `crates/hutarka-speech` | Library: local speech recognition (transcribe-cpp in a worker process, model catalog, audio file decoding). Used by the app and the CLI. |
| `crates/hutarka-cli` | The `hutarka` command-line tool, built on `hutarka-llm` and `hutarka-speech`. |
| `app/` | The menu bar app (Tauri 2: Rust in `app/src-tauri`, React UI in `app/src`). Build and install with `scripts/app.sh install`, see [app.md](app.md). |
