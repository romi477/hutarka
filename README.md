# Hutarka

> *Гутарка* (Belarusian): a conversation, a talk.

A **private, local-first voice and translation tool for the Mac** (Apple Silicon). One menu bar app does three things that usually take three separate apps:

1. **Translate what you selected.** Select text in any app, press a hotkey, and a small popup shows the translation, or a dictionary entry for a single word.
2. **Dictate anywhere.** Double-tap a key, speak, and the text, cleaned up or translated by an LLM, is pasted into the app you are in.
3. **Capture meetings without a bot.** Record your microphone and the computer's sound in any call app, read the transcript live, and later let AI tools read it over MCP.

Speech is recognized on the Mac. Only text goes to an LLM, with your own Anthropic API key.

Hutarka is built for one person and one machine: it is not distributed, has no installer, auto-update or telemetry, and is built from source.

## Status

Version 0.7.0. What works today is documented in [docs/](docs/README.md): the [app](docs/app.md) and the [`hutarka` command-line tool](docs/cli.md). Everything below the "Planned" heading is not built yet.

## Scenarios

- **Look up a word or translate a paragraph.** Select text in a browser, a PDF or a chat, press **⌃⌥T**. The popup opens next to the pointer without taking focus and streams the answer: a plain translation for text, meanings with examples and collocations for a word. **Explain** gives a deeper answer to learn from. **Replace** pastes the translation over the selection. With nothing selected, the popup opens with an empty field to type into. Every answer is saved, so looked-up words can be reviewed later.
- **Dictate and translate.** Speak Russian and get English text pasted at the cursor; or Russian with recognition errors and punctuation fixed; or Belarusian. Each mode has its own key, speech model and prompt.
- **Teach it your words.** A plain-text dictionary, `~/Hutarka/dictionary.txt`, maps what the recognizer hears ("шопифай", "межквест") to how you write it ("Shopify", "merge request"). Exact matches are replaced locally in dictation, live transcripts and Transcribe, with no LLM; in dictation, near matches and `?` hints also go to the LLM prompt. **Add to dictionary** in History drafts a rule from a misheard phrase.
- **Dictate during a call.** While a meeting records, dictation works as usual and does not wait behind meeting recognition.
- **Follow a call as text.** A live transcript shows both sides as the call goes on, with translation of the other side's lines next to them.
- **Read a meeting afterwards.** After Stop, the whole audio can be transcribed again more accurately, and the voices on the other side are told apart (`Voice 1`, `Voice 2`, or the names you give them). Copy or export the transcript as Markdown.
- **From the terminal.** `hutarka --to en "текст"` translates, `hutarka --prompt "..."` runs any prompt, `hutarka transcribe <file>` turns an audio file into timed text locally, with `--dictionary FILE` to fix your terms.

## What it is built with

- **Speech recognition, local:** [transcribe.cpp](https://github.com/handy-computer/transcribe.cpp) on the Apple Silicon GPU, in a worker process. GigaAM v3 for Russian, Parakeet Ultra for English and other European languages, Whisper Large v3 Turbo; Sortformer for telling voices apart.
- **LLM:** Anthropic API (Claude Haiku by default) with your own key. All prompts are editable in Settings; none are hidden in the code.
- **Meeting audio:** Core Audio process tap for the computer's sound plus the microphone, two files per meeting, through Yogurt's `yogurt-audio` helper.
- **App:** Tauri 2, Rust for all logic, a small React UI for the windows.
- **Storage:** plain files in `~/Hutarka` (audio, JSONL journals), easy to browse and grep. Settings and the API key stay in the app's data folder, apart from it.

## Planned

- **MCP server** (local, read-only, off by default): list and search meetings, read a transcript, and read the lines of the meeting recording right now as they arrive.
- **After-meeting pass:** LLM correction of the transcript in batches, saved as a separate file.
- **Cloud speech engine** with your own key (ElevenLabs Scribe), mainly for Belarusian, which local models recognize poorly. Local stays the default and the fallback.
- **Transcribe file** in the app (the CLI already does it), **Re-transcribe** of a dictation with another model, search across history.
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
