<p align="center"><img src="app/src-tauri/icons/icon.svg" alt="Hutarka" width="128" height="128"></p>

# Hutarka

> *Гутарка* (Belarusian): a conversation, a talk.

A **private, local-first voice and translation tool for the Mac** (Apple Silicon). One menu bar app does three things that usually take three separate apps:

1. **Translate what you selected.** Select text in any app, press a hotkey, and a small popup shows the translation, or a dictionary entry for a single word.
2. **Dictate anywhere.** Double-tap a key, speak, and the text, cleaned up or translated by an LLM, is pasted into the app you are in.
3. **Capture meetings without a bot.** Record your microphone and the computer's sound in any call app, read the transcript live or after the call, tell the voices apart, translate and correct the text.

Speech is recognized on the Mac. Only text goes to an LLM, with your own Anthropic API key.

Hutarka is built for one person and one machine: it is not distributed, has no installer, auto-update or telemetry, and is built from source.

## Status

Everything in this README above the "Planned" heading works today; the full user documentation is in [docs/](docs/README.md): the [app](docs/app.md) and the [`hutarka` command-line tool](docs/cli.md). Releases and what changed in each: [CHANGELOG.md](CHANGELOG.md).

## What works

### Selection translator

- Select text in a browser, a PDF or a chat, press **⌃⌥T**. The popup opens under the selection without taking focus and streams the answer: a plain translation for text, meanings with examples and collocations for a word of one to three words.
- **Explain** (⌘E) gives a deeper answer to learn from: example sentences, idioms, grammar, typical mistakes.
- Pick another target language for one lookup from the header or with ⌘1 … ⌘9; the languages, each with its own prompt, are set in Settings › Translation.
- **Copy** (⌘C), **Replace** (↵: pastes over the selection, only if the same field and selection are still there), **Pin** (⌘P) to keep the popup open while you work.
- With nothing selected, the popup opens with an empty field to type into.
- Every answer is saved to `~/Hutarka/lookups/`, browsable in History › Translations.

### Dictation

- Double-tap a mode's key, speak, tap once to stop. Shipped modes, for Russian speech: **English** (Right ⌘, translated into English for an IT context), **Russian** (Right ⌥, recognition errors and punctuation fixed), **Belarusian** (Fn).
- Keys are side-specific and ignore combinations (⌘C is not a tap of ⌘).
- Recognition is local (GigaAM v3 by default; GigaAM CTC, Parakeet Ultra or Whisper per mode); then the mode's prompt runs on Claude Haiku. A mode without a prompt pastes the recognized text as is.
- The text is pasted only if the app, window and field you started in are still in front; the clipboard is restored afterwards. Otherwise menu bar › **Open Dictation** pastes it later.
- Esc cancels at any moment. Failures show a small panel with **Retry recognition**, **Paste raw** or **Copy raw**.
- Every dictation is saved to `~/Hutarka/dictations/` with the raw recognition next to the final text (History › Dictations).

### Personal dictionary

`~/Hutarka/dictionary.txt` maps what the recognizer hears to how you write it:

```text
интернал статус, интернал статуз → internal_status
пропертиз, проперт* → properties
зенит → Денис ?
```

Exact matches are replaced locally, with no LLM, in dictation, live transcripts, Transcribe and `hutarka transcribe --dictionary`. In dictation, near matches and `?` hints go to the LLM prompt, only those found in the text. **Correct** sends the dictionary's spellings with every batch.

### Meetings

- **Record meeting › Audio only** or **› Live transcript**, then the language (**Auto**: Parakeet Ultra, or **Russian**: GigaAM v3 CTC). Hotkeys ⌃⌘A and ⌃⌘L. Nothing joins or announces itself in the call.
- Two files per meeting, `me.m4a` (your microphone) and `them.m4a` (the computer's sound), in `~/Hutarka/meetings/<date>_<time>_<name>/`. Pause, Resume, Mute microphone and Stop from the menu or the meeting window. A recorder crash restarts within a second and the parts are joined on Stop.
- **Live transcript**: both sides recognized on the Mac while the call goes on, written to `live.jsonl` as lines are finished. Echo of the other side is cancelled (WebRTC AEC3) and what still leaks is marked and hidden.
- **Auto-stop** (per meeting, off by default) stops a recording after five minutes in which neither side was heard.
- After Stop, **Transcribe** starts by itself: the whole audio is recognized again, more accurately, into `transcript.jsonl`.
- **Find voices** (Sortformer, local) tells up to four voices apart on the other side; name them, **Merge into…** or **Split off…**; minor voices are merged by themselves.
- **Translate** shows a translation next to every line, line by line or automatically for the other side's lines, with the meeting's topic as context.
- **Correct** (by hand only) asks Claude Haiku to fix misheard words, English terms written in Cyrillic, endings and punctuation, in batches, with the topic, the dictionary and a second recognizer's opinion as hints. The recognized text is never overwritten; corrections go to `*.fix.jsonl` and **Corrected** switches between the two.
- The meeting window has a sound strip per track with a player (Space plays, the text follows the sound), **Paragraphs**, **Copy** and **Export as Markdown** as a dialogue with a colored circle per speaker.
- **From YouTube link…** turns one video's sound into a finished meeting with a single track, `them.m4a`. Transcribe starts automatically. You can then identify speakers, correct or translate the transcript, play the audio, copy the text, and export it. Needs `brew install yt-dlp`; a video without an M4A audio track is converted with FFmpeg (`brew install ffmpeg`).
- History › Meetings lists every meeting with its state, Copy, Export, Show in Finder and Delete (to the Trash).

### Command line

```bash
hutarka --to en "текст"                                 # plain translation
pbpaste | hutarka --prompt "Correct spelling errors."   # any prompt
hutarka transcribe call.m4a > call.md                   # local speech to timed text
hutarka transcribe ~/Hutarka/meetings/2026-11-29_1614   # a meeting folder, Me and Them
```

The CLI never talks to the app and never reads its settings; the key comes from `HUTARKA_API_KEY`. See [docs/cli.md](docs/cli.md).

## Install

Needs macOS 14.4+ on Apple Silicon, Rust, Node.js, CMake, the Command Line Tools and an Anthropic API key. Details in [docs/README.md](docs/README.md#requirements).

```bash
git clone git@github.com:romi477/hutarka.git && cd hutarka
scripts/make-signing-cert.sh   # once per Mac: a stable local signing identity, so permissions survive rebuilds
scripts/app.sh install         # build, install ~/Applications/Hutarka.app, start it
scripts/app.sh cli             # install the hutarka CLI into ~/.cargo/bin
```

Then menu bar icon › Settings: paste the API key (General) and download the speech models (Speech). First run and permissions: [docs/app.md](docs/app.md#first-run).

## What it is built with

- **Speech recognition, local:** [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) on the Apple Silicon GPU, in worker processes (dictation, live transcript and finished meetings each have their own, so none waits for another). GigaAM v3 for Russian, Parakeet Ultra for English and other European languages, Whisper Large v3 Turbo; Sortformer for telling voices apart.
- **LLM:** Anthropic API (Claude Haiku 5.5 by default) with your own key. All prompts are editable in Settings; none are hidden in the code.
- **Meeting audio:** Core Audio process tap for the computer's sound plus the microphone, two files per meeting, through Yogurt's `yogurt-audio` helper.
- **App:** Tauri 2, Rust for all logic, a small React UI for the windows.
- **Storage:** plain files in `~/Hutarka` (audio, JSONL journals), easy to browse and grep. Settings and the API key stay in the app's data folder, apart from it.

## Planned

- **MCP server** (local, read-only, off by default): list and search meetings, read a transcript, and read the lines of the meeting recording right now as they arrive.
- **Cloud speech engine** with your own key (ElevenLabs Scribe), mainly for Belarusian, which local models recognize poorly. Local stays the default and the fallback.
- **Transcribe file** in the app (the CLI already does it), **Re-transcribe** of a dictation with another model, search across history.
- Switching a recording from audio only to live mid-call.
- Dictated speech marked as dictation in the meeting transcript.
- OpenAI-compatible LLM endpoints (Ollama and others) for fully offline use.

Not planned: automatic meeting detection, calendar integration, automatic summaries (ask an AI client over MCP instead), anything visible to other call participants, Windows or Linux.

## Platform

macOS 14.4 or later (Core Audio process taps), Apple Silicon only.

## Credits

Hutarka reuses code from two MIT-licensed open-source projects; their notices are in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md):

- [Handy](https://github.com/cjpais/Handy): offline push-to-talk dictation, speech recognition engine, paste and LLM post-processing.
- [Yogurt](https://github.com/FrigadeHQ/yogurt): private meeting notes with native audio capture and a local MCP server.

## License

MIT, see [LICENSE](LICENSE).
