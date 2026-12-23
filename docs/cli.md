# `hutarka` command-line tool

`hutarka` sends a text to an LLM (Anthropic API) together with a prompt you give it, and prints the answer. Use it to translate or rewrite text from the terminal, in pipes and in scripts.

`hutarka transcribe` turns speech in an audio file, or a recorded meeting, into text with timestamps, on this Mac. See [Transcribe](#transcribe).

It is a standalone program. It does not need the Hutarka app running and does not run in the background. The only app files it reads are the speech models (read-only, for `transcribe`); never the app's settings or key. Each call is one short process: it does its work, prints the result and exits.

## Install

From the repository root:

```bash
cargo install --path crates/hutarka-cli
```

This builds a release binary and copies it to `~/.cargo/bin/hutarka`. Nothing else is registered in the system: no service, no login item. `~/.cargo/bin` must be on your `PATH` (rustup sets this up).

After changing the source, run the same command again: the installed file is a copy and is not updated by itself.

Uninstall:

```bash
cargo uninstall hutarka-cli
```

## API key

`hutarka` reads the key from the `HUTARKA_API_KEY` environment variable. Add it to your shell profile so every new terminal has it: open `~/.zshrc` in an editor and add the line

```
export HUTARKA_API_KEY="sk-ant-..."
```

Type the key in the editor, not in a shell command: a command with the key in it would be saved in shell history.

There is deliberately no `--key` flag: a key on the command line would end up in shell history and in the process list. Leading and trailing whitespace in the variable is ignored.

`HUTARKA_BASE_URL` (optional) sends requests to another Anthropic-compatible endpoint instead of `https://api.anthropic.com`; the key and the text go there. Leave it unset unless you mean it. The tests use it to point the CLI at a local mock server.

## Usage

```
hutarka (--prompt <PROMPT> | --to <LANG>) [--model <MODEL>] [--effort <EFFORT>] [TEXT]
```

The input text is the `TEXT` argument or, when it is omitted, everything read from stdin. The answer is printed to stdout and nothing else is: no labels, no formatting.

Exactly one of `--prompt` and `--to` is required.

### `--prompt <PROMPT>`

The system prompt, sent exactly as you wrote it. `hutarka` adds nothing to it.

```bash
hutarka --prompt "Translate to English. IT context. Output only the translation." "Нужно поднять версию зависимости"
pbpaste | hutarka --prompt "Correct spelling errors in this Russian text. Output only the text."
hutarka --prompt "Summarize in three bullet points." < notes.txt
```

### `--to <LANG>`

A plain, literal translation. `LANG` is a short code (`en`, `ru`, `be`, `pl`) or any language name (`German`, `Ukrainian`, ...). This is the only built-in prompt in `hutarka`, and it is sent verbatim:

```
Translate the text to <LANG>. Output only the translation.
```

The codes expand to `English`, `Russian`, `Belarusian`, `Polish`; any other value is used as written.

```bash
hutarka --to en "Добры дзень, як справы?"     # Good day, how are you?
hutarka --to be "Good morning"                 # Добрай раніцы
pbpaste | hutarka --to ru | pbcopy             # translate the clipboard in place
```

For anything beyond a literal translation (domain, tone, terms to keep), write your own `--prompt`.

### `--model <MODEL>`

Model id. Default: `claude-haiku-5-5` (fast and cheap, good for translation and cleanup). Any Anthropic model id works, for example `claude-sonnet-5-5` or `claude-opus-5-5`.

### `--effort <low|medium|high>`

How much the model thinks before answering. Default: `low`, which is the fastest. Raise it for harder tasks; it costs more time and tokens.

## Output

- Only the model's text goes to stdout. Errors go to stderr, prefixed with `hutarka:`.
- A trailing newline is added only when stdout is a terminal. In a pipe the text is passed on exactly, so `| pbcopy` does not add an empty line.
- Input is sent unchanged: line breaks, Cyrillic and emoji are preserved.

## Exit codes

| Code | Meaning |
|---|---|
| `0` | Success, the answer was printed. |
| `1` | The request failed: missing key, network error, API error, the model declined, or the answer stopped before it was finished. Nothing is printed to stdout. |
| `2` | Usage or input error: wrong flags, no input, or input that is only whitespace. No request is sent. |

A partial answer is never printed as success: if the model stops for any reason other than finishing normally, `hutarka` exits `1`.

## Errors

| Message | What to do |
|---|---|
| `HUTARKA_API_KEY is not set` | Set the variable (see [API key](#api-key)); open a new terminal if you added it to `~/.zshrc`. |
| `no input: pass text as an argument or pipe it on stdin` | You ran `hutarka` with no text in an interactive terminal. Pass text or pipe it. |
| `input is empty` | The text was empty or only whitespace. |
| `API error 401: ...` | The key is wrong or revoked. |
| `API error 429: ...` / `API error 529: ...` | Rate limit or the API is overloaded; retry later. |
| `network error: ...` | No connection, DNS failure or timeout; the message names the cause. |
| `the model declined the request` | The model refused to answer this input. |
| `the answer was cut off (max_tokens)` | The answer hit the output limit (16000 tokens). Split the input. |
| `the answer stopped early (...)` | The model stopped for another reason, named in brackets (for example the input was too large). |

## Timing and cost

With the defaults (Haiku 5.5, effort `low`) a short translation takes about 0.7–0.9 s including process start. Each call is billed by Anthropic per token; a typical dictation-sized translation costs a small fraction of a cent.

## Transcribe

```
hutarka transcribe <PATH> [--lang <CODE>] [--model <gigaam|gigaam-ctc|parakeet|whisper-turbo>] [--json] [--dictionary <FILE>]
```

Recognizes speech locally with the same code and models as dictation in the app. No network, no key. `transcribe` is a subcommand only as the first argument and only without `--to`/`--prompt`: `hutarka transcribe --to ru` still translates the word.

- `PATH`: an audio or video file (WAV, M4A/AAC, MP3, AIFF, ALAC, or the sound of an MP4/MOV; not Opus/OGG), or a meeting folder with `me.*` (your microphone) and/or `them.*` (the other side). A folder's tracks are recognized separately and merged by time. A folder that still holds recording parts (`me.1.m4a`, `them.2.m4a`: the recorder restarted and the parts were not joined) is refused, since its main files hold only the start of the meeting.
- `--lang <CODE>`: the spoken language, passed to the model as a hint. `--lang ru` picks GigaAM.
- `--model`: overrides the choice. `gigaam`: GigaAM v3 RNN-T, Russian only, fastest (what `--lang ru` picks). `gigaam-ctc`: GigaAM v3 CTC, Russian only, the model of the app's Russian meetings: loses whole phrases less often, but more often a letter inside a word. `parakeet`: Parakeet Ultra, English and 24 more European languages, detects the language itself; the default when `--lang` is not `ru`. `whisper-turbo`: Whisper Large v3 Turbo, many languages, slower.
- `--json`: one JSON object per line instead of text.
- `--dictionary <FILE>`: apply exact replacements from a UTF-8 [personal dictionary](app.md#personal-dictionary). The file is read only when you pass this flag. An unreadable file stops the command. Invalid entries are skipped and reported on stderr.

The models are the ones downloaded in **Hutarka › Settings › Speech**, read from `~/Library/Application Support/dev.hutarka.app/models/`. `transcribe` does not download them. `HUTARKA_MODELS_DIR` (optional) points it at another folder; the tests use it.

Output, one line per segment (a sentence, or speech up to a pause of 1.5 s):

```
[00:01:23] Me: Как продвигается задача?
[00:01:25] Them: Всё хорошо, сегодня закончу тесты.
```

A single file has no `Me:`/`Them:` label. With `--json`:

```
{"start_ms":83000,"end_ms":84900,"track":"me","text":"Как продвигается задача?"}
```

(`track` is left out for a single file.) Save it next to a task with a redirect:

```bash
hutarka transcribe ~/Hutarka/meetings/2026-11-21_1430_sync \
  --dictionary ~/Hutarka/dictionary.txt > transcript.md
```

With GigaAM the audio is recognized in pieces of 4 to 10 seconds cut at the quietest moment (as in the app's Transcribe), since it loses words on long stretches. With every model the text loses hesitations (э-э, хмм, а-а…), a dash or hyphen opening a new speaker's words, doubled dots, lines without a letter or digit and lines of one letter that is not a word («Х.», «У»), drawn-out sounds («аа», «уу»), a lone «А...» or one under 0.3 s, doubled commas; «гу.» becomes «Угу.». A line that is only a scrap of a Russian word («лин.»: up to four lowercase letters and a full stop, unknown to the macOS spell checker and to the `--dictionary` file) is dropped.

For a meeting folder with both tracks, the speakers' sound (`them.*`) is subtracted from the microphone (`me.*`) before recognition, as in the app: without headphones the mic hears the call, and its words would show twice. The files are not changed.

Progress and timing go to stderr (`hutarka: me: 12:30 of audio in 41.0 s (18x)`), so the redirect gets only the transcript. A silent track gives no lines.

Exit codes: `0` printed; `1` failed: the model is not downloaded (the message names it and points to Settings › Speech), the file or folder is missing, the format is unsupported or broken (a damaged packet, or a file shorter than its header says, such as a recording cut off mid-copy: no partial transcript is printed), a folder has no `me.*`/`them.*` (or two `me.*` files, or unjoined parts), or nothing was recognized; `2` wrong flags or no `PATH`.

## Shell aliases

`hutarka` stores no prompts. Keep the ones you reuse as aliases or functions in `~/.zshrc`:

```bash
alias ten='hutarka --to en'
alias tru='hutarka --to ru'
fixru() { hutarka --prompt "Correct spelling errors in this Russian text. Output only the text." "$@"; }
```
