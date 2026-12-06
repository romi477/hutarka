# Hutarka app

A menu bar app with three features:

- the **selection translator**: select text in any app, press the hotkey, and a small popup under the selection shows the translation, streamed as it arrives;
- **dictation**: double-tap a key, speak, tap it again, and the text is recognized on this Mac, corrected or translated by the mode's prompt, and pasted where the cursor is;
- a **personal dictionary** (`~/Hutarka/dictionary.txt`) that turns what the recognizer heard into the right spelling of names and terms, locally, in dictation and meetings;
- **meeting recording**: Record meeting in the menu bar writes your microphone and the computer's sound to two audio files; **Transcribe** in the meeting window turns them into text afterwards, and with **Live transcript** the speech is also written to a text file as it is said. Each meeting can be given a name.

## Install

Needs Rust, Node.js (`brew install node`) and an Anthropic API key.

Once per Mac, create the local code-signing certificate. macOS ties the Accessibility permission to the app's signature; with this stable identity the permission survives rebuilds:

```bash
scripts/make-signing-cert.sh
```

Build, install to `~/Applications/Hutarka.app` and start it (a running copy is quit first):

```bash
scripts/app.sh install
```

Other commands of the same script:

| Command | What it does |
|---|---|
| `scripts/app.sh build` | build the signed `target/release/bundle/macos/Hutarka.app` only |
| `scripts/app.sh install` | build, quit the running app (SIGTERM: a recording meeting is finished and joined first, up to 60 s; never forced, the installed app stays if it does not quit), replace `~/Applications/Hutarka.app`, start it |
| `scripts/app.sh cli` | install the `hutarka` CLI into `~/.cargo/bin` |
| `scripts/app.sh all` | `install` and `cli` |

`APP_DEST=/path/Hutarka.app` installs elsewhere; `NO_LAUNCH=1` does not start the app after installing.

The app lives in the menu bar. While Settings, History or a meeting window is open, it also has a Dock icon and its own menu bar (Hutarka, Edit, Window), so macOS window commands (Window › Move & Resize, Fn-Ctrl-arrows) act on its windows; the icon goes away when the last of them closes. **⌘Q** closes the window in front (Hutarka menu › Close Window) and leaves Hutarka running; it quits only from the menu bar icon's **Quit**.

## First run

1. **API key.** Menu bar icon › Settings › General: paste the Anthropic key and press Save. Settings then shows only its last six characters, to tell which key is saved. It is stored in the app's settings (`~/Library/Application Support/dev.hutarka.app/settings.json`, readable only by you), never in `~/Hutarka`. If that file is ever damaged, Hutarka starts with defaults and keeps the damaged copy next to it as `settings.json.broken-<date>`.
2. **Accessibility.** The first lookup asks for it: System Settings › Privacy & Security › Accessibility, turn Hutarka on, then press the hotkey again. It is needed to read the selection and to paste.
3. **For dictation**: Settings › Speech. Download the GigaAM v3 model (274 MB), allow **Input Monitoring** (hears the double-tap; restart Hutarka after allowing it) and the **Microphone** (asked on the first dictation). Each permission shows its state there with a button to System Settings.

## Translating a selection

Select text, press **⌃⌥T** (or menu bar › Translate).

**Typing instead of selecting.** Press the hotkey or menu bar › Translate with nothing selected (or only blank or invisible characters, such as zero-width spaces some pages copy): the popup opens with an empty field, already open for typing. Type or paste, then ⌘↵ or the Translate icon. Nothing is sent to the model while the field has no visible text: the Translate icon stays disabled. **Translate** and **Clear** (eraser) are icon buttons; Clear empties the field and the answer and stops a running translation; the chosen language and Explain stay.

**The original** sits above the answer, collapsed to one line. Pointing at it outlines it in cyan, like the buttons. Click it to open it, edit the text or write a new one, and translate again with ⌘↵ into the language shown in the header.

- **Target language.** Every lookup translates into the default language (English unless you change it in Settings › Translation). The model works out the language of the text itself, so any source language works. The button in the popup header (`→ EN`) opens the list of your languages; picking one, or ⌘1 … ⌘9, translates into it, for this lookup only. Hutarka does not check whether the text is already in the target language: pick another one when it is.
- **Word or text.** One to three words (no sentence punctuation) get a short dictionary entry: the translation on the first line, then meanings with part of speech, examples, collocations. Longer text gets a plain translation.
- **For a developer.** The shipped translation prompt assumes the reader is a software developer: IT terms are translated the way developers say them, code, commands and product names stay as they are. The word lookup and Explain list the meanings by how common they are; an IT meaning is one of them, not the focus. Both are told to answer with the entry only, with no remarks on the answer or on the request. Prompts you have not edited switch to new shipped versions by themselves; edited ones are kept.
- **Explain** (lightbulb in the header, ⌘E) gives a deeper answer instead. For a word or phrase: the translation, the meaning, five common sentences with translations, and a note on typical mistakes. For a sentence: its translation, then the idioms, phrasal verbs and grammar worth learning in it, with examples. It stays tinted while on, and the state is remembered. Turning it on asks again as an explanation; turning it off sends nothing, it only takes the switch back for the next lookups and leaves the answer on screen.
- **Copy** (⌘C, the copy icon; it shows a check mark for a moment) copies the answer and closes the popup (a pinned one stays open). If you selected part of the answer in the popup, ⌘C copies only that part and the popup stays open. Select with the mouse, or ⌘A for the whole answer. In the original field ⌘C, ⌘X, ⌘V, ⌘A and ⌘Z work as usual.
- **Replace** (↵, the paste icon) closes the popup and pastes the answer over the original selection, for editable fields. Whatever was on your clipboard (text, images, files) comes back afterwards, unless you copied something new in that moment. It pastes only while the app, window and field the text came from are in front and the same text is still selected in the same place (checked again right before the paste); after switching elsewhere or selecting something else (with a pinned popup) it says so and leaves the answer for Copy. An app that does not report its selection through Accessibility (many browsers, Electron apps, terminals) cannot be checked, so there Replace is refused too. An app that does not tell macOS which window is in front never gets Replace; the popup says so. Not shown for typed text.
- **Move** the popup by dragging its header. It grows with the answer up to the screen's height; then only the answer scrolls, and the header, the original and the buttons stay on screen. Long text (original and answer together over about 1,200 characters) opens a wider popup.
- **Where it opens.** Under the selected text, on the screen where the text is, even when the mouse is on another screen; when the text is near the bottom edge it opens above it. An app that does not report where its selection is (many browsers, Electron apps, terminals) gets the popup at the mouse, or, when that app's window is on another screen than the mouse, in the upper middle of that window. A pinned popup does not move.
- **Spaces.** The popup opens on the Space you are on and stays there. Switching to another Space closes it, like a click outside.
- **Pin** (pin icon at the right end of the header, left of the ×, ⌘P) keeps the popup open: a click elsewhere or another Space does not close it, it shows on every Space, Copy and Settings leave it open, and the hotkey translates in it, without moving it: it stays exactly where it is (where you left it, if you dragged it, on that screen) and only grows or shrinks with the answer. Esc, × or Replace close it and unpin it.
- **Esc**, the × at the right end of the header, or a click outside closes the popup.
- **When the request fails** (network, API error), the popup keeps the original open with the error under it: edit the text if needed and press the **Retry** icon or ⌘↵.
- **History.** Every finished answer is added to `~/Hutarka/lookups/<date>.jsonl`. If that cannot be written (full disk, folder not writable), the popup says "Not saved to history" next to the buttons; the answer can still be copied.

Popup keys:

| Key | Action |
|---|---|
| ⌘↵ | translate the text in the original field |
| ⌘C | copy the answer |
| ↵ | replace the selection with the answer (outside the original field; only for a selection) |
| ⌘E | Explain on: run again as an explanation; off: only take the switch back, nothing is sent |
| ⌘P | pin or unpin the popup |
| ⌘1 … ⌘9 | run again into the first, second, … language of the list in Settings › Translation |
| Esc | close |

The header holds the target language and the Explain icon on the left, and on the right the model with the time the answer took, the Pin icon (both icons tinted while on) and the ×. The footer holds the Copy and Replace icons at its right end; hover an icon for its name and key. Drag the header to move the popup and the grip in the bottom right corner to resize it: the popup keeps that size (the answer scrolls inside it) until it closes, then it goes back to fitting the text.

## Dictation

**Double-tap** a mode's key (press and release it twice quickly, nothing else in between), speak, then **tap it once** to stop. Shipped modes, all for Russian speech:

| Mode | Key | What it pastes |
|---|---|---|
| English | double-tap Right ⌘ | the speech translated into English (IT context) |
| Russian | double-tap Right ⌥ | the speech in Russian with recognition errors and punctuation fixed |
| Belarusian | double-tap Fn | the speech in Belarusian |

Keys are side-specific: Right ⌥ does not react to Left ⌥, and a key used in a combination (⌥←, ⌘C) or pressed while another modifier is held (Shift + Right ⌘) is not a tap. Change keys, prompts and models in Settings › Speech.

What happens:

1. **Recording.** A short sound (Tink); the menu bar icon turns cyan and pulses, with the recording time next to it. macOS shows its orange microphone dot. The microphone is open only while recording. A dictation stops by itself after five minutes.
2. **Stop.** Tap the key once (sound: Pop). While the text is recognized and the prompt runs, the menu bar icon fills with cyan from the bottom, like a jar, over and over. Recognition runs on this Mac with GigaAM v3 (Russian); the model loads while you speak and is unloaded after 15 minutes without dictation.
3. **Paste.** The final text, without the full stop that ends it (`Да.` is pasted as `Да`, `Я пришёл. Всё готово.` as `Я пришёл. Всё готово`; `?`, `!`, `…` and the dot of an abbreviation such as `и т.д.` stay; Settings › Speech › **Dictated text** turns this off), is pasted where the cursor is, but only if the app, the window and the field you were in when recording started are still in front (an app that does not tell macOS which window is in front counts as changed). Pasting borrows the clipboard for a moment: whatever was on it (text, images, files) comes back afterwards, unless you copied something new meanwhile, so the dictation is never left on the clipboard. When it is not pasted (the field changed, or no Accessibility permission), "Not pasted" shows next to the menu bar icon for a moment; menu bar › **Open Dictation** pastes it where the cursor is now.

**Esc** cancels at any moment (recording, recognizing, correcting); nothing is pasted, and the next dictation can start at once (a long recording being recognized stops within its current piece: 10 seconds with GigaAM, up to 30 with the other models). While a dictation runs, Esc goes to Hutarka only, not to the app in front. **When something fails**, a small panel at the bottom of the screen shows the message until Esc or its × (sound: Basso). It is the only time dictation shows a window:

- recognition failed: **Retry recognition** runs it again on the same audio, which is kept in memory until the panel closes (never written to disk);
- the microphone was disconnected mid-recording: the recording stops and nothing is pasted; **Retry recognition** recognizes the part recorded before the disconnect;
- the prompt failed (network, no key, or the model did not mark a single final result): **Paste raw** or **Copy raw** use the recognized text as it is. Hutarka adds an output instruction to each mode prompt and pastes only the text inside the marked result, skipping any comments around it;
- the model is not downloaded, or the microphone is not allowed: a button opens the right settings.

**History.** Every dictation is added to `~/Hutarka/dictations/<date>.jsonl`: the final text, the raw recognition, the mode and the timings. In the menu bar menu:

- **Dictate** › a mode: starts that mode as a double-tap of its key does (the app in front keeps the cursor; tap the key once to stop). While a dictation records, this item is replaced by the line `Dictating · <mode>` and **Stop dictation**, which ends it as the tap does;
- **Open Dictation**: the last five; a click pastes one where the cursor is, the same way (the clipboard comes back afterwards);
- **History**: a window with three tabs (**Meetings**, **Dictations**, **Translations**), centered at the top, the chosen one outlined (the last one used is remembered). **Dictations**: all dictations newest first, grouped by day, the raw recognition dimmed under the final text, with a copy icon; the entry under the pointer is outlined in cyan. It shows the newest 200; **Show older** at the bottom adds the next 200, back to the first dictation. **Meetings**: every meeting folder newest first, grouped by day: the name (or the start time), the length (`recording now` for the one recording) and `Transcribed, N lines`, `Live transcript, N lines`, `Transcribing…` or `Audio only`. Every meeting has icon buttons, named in their tooltips: **Manage** (gear: opens it in the [meeting window](#meeting-window)), **Show in Finder** (folder) and, unless it is recording or being transcribed, **Delete** (trash, orange: asks, then moves the folder to the Trash); one with text also **Copy** and **Export as Markdown** (file with an arrow), for the Transcribe text when there is one, else the live one. Copy and Export turn into a check for a moment when done. **Translations**: every answer of the selection translator newest first, grouped by day, from `~/Hutarka/lookups`: the original dimmed over the answer, then the time, the target language, the kind (word, translation or explanation) and the model, with a copy icon for the answer; the newest 200 with **Show older** as in Dictations.

**The menu.** Three actions, each followed by a rule, in this order: **Record meeting** with **Open Meeting**; **Dictate** (the modes) with **Open Dictation**; **Translate** with **Open Translation**. Then **History** and **Dictionary of misheard words**, then **Microphone**, then **Settings**, then the version and **Quit**. The modes' keys are not listed in the menu: see Settings › Speech.

## Personal dictionary

In the menu bar, **Dictionary of misheard words** (above Settings), or in **Settings › Speech › Dictionary** the **Open dictionary** button, creates or opens `~/Hutarka/dictionary.txt` in your text editor. Settings shows the number of entries and any errors with line numbers. Invalid lines are skipped.

Write one rule per line in UTF-8. Put recognized variants on the left, separated by commas, and the intended spelling on the right. Use `→` or `->`. Blank lines are ignored, and so is everything from a `#` that starts the line or follows a space (`C#` keeps its `#`). A rule with nothing yet after the arrow is an unfinished draft and is skipped without an error.

```text
интернал статус, интернал статуз → internal_status
пропертиз, проперт* → properties
хуторк*, хутарк* → Хутарк*
зенит → Денис ?
```

Matches are case-insensitive and use whole words. A trailing `*` on a variant accepts a Cyrillic ending and needs a word ending in a letter before it. A hyphen or apostrophe between letters (`вай-фай`, `don't`) belongs to the word. Keep the `*` on the right to preserve the ending (`хуторке` → `Хутарке`), or omit it to drop the ending (`пропертями` → `properties`). Longer exact phrases take precedence, and punctuation around the match stays in place. A rule whose written form ends with `?` is a hint: it is never replaced locally. In a dictation mode with a prompt it is passed to the LLM when its variant is found, and the model decides from the context; in live meetings, **Transcribe** and the CLI it does nothing.

**Names in two scripts.** The Russian model writes a foreign name it is unsure about with Latin and Cyrillic letters mixed (`Теlegraм`, `Powэrpoinте`, `TikTokом`). A word with both scripts is compared with its Cyrillic letters turned into the Latin ones they stand for (`а`→`a`, `е`→`e`, `к`→`k`, `м`→`m`, `о`→`o`, `т`→`t`, …), so a rule written in Latin (`telegram → Telegram`, `tiktok* → TikTok*`) matches it, and a Cyrillic ending after the Latin stem still counts as an ending. Words in a single script are compared as before, so `телеграм` and `telegram` stay separate rules. Near matches use the same folding. A rule written in mixed letters (copied from History) matches the same words.

Exact replacements run locally after recognition and speech cleanup in dictation, live meetings and **Transcribe**; in **Transcribe** a phrase may span neighbouring pieces that are less than two seconds apart. Dictation modes with a prompt get the text with exact replacements already made, plus only the near matches and matched `?` hints found in it. Unmatched entries stay local. The next recognition uses your saved edits. To refresh a finished meeting, run **Transcribe** again.

To find misheard words, read **History › Dictations**: it keeps the original recognition under the result. Add the rule in the file (menu bar › **Dictionary of misheard words**).

## Meeting recording

Nothing joins or announces itself in the call. Recording is always started and stopped by hand.

In the menu bar menu, at the top:

- **Record meeting** › **Audio only** records the two audio files; nothing is recognized during the call. **Record meeting** › **Live transcript** records the same files and also writes what is said to `live.jsonl` as it is said, and opens the [meeting window](#meeting-window). While recording the menu starts with **Show meeting**, then shows `Recording · 12:34`, **Pause** (then `Paused · 12:34` and **Resume**), **Mute microphone** (with a flat microphone glyph before it, like the one of Pause; then **Unmute microphone** with the microphone struck through, and `microphone muted` on the time line) and **Stop recording**. After Stop the menu shows `Finishing the recording…` until the files are complete (usually a moment; with a live transcript, until its last lines are written). **Show meeting**, the first line while recording, works in either mode: it opens the window to name the recording or see its controls. A named recording shows its name before the timer. The menu marks start and resume with ▶︎, pause with ⏸︎ and stop with ■. The same two recordings start with hotkeys, **⌃⌘A** (audio only) and **⌃⌘L** (live transcript), changeable in Settings › General; while a meeting records they start nothing new (⌃⌘L still brings up the meeting window).
- The menu bar icon is steady cyan while recording, dim cyan while paused. A dictation during a meeting works as usual (its pulse shows over the cyan); its words are in `me.m4a` too.
- `me.m4a` is recorded from the microphone chosen in **Microphone** (see [Microphone](#microphone)); choosing another during a recording switches at once.
- **Open Meeting**: the last five meetings. Select one to open its meeting window. The meetings folder itself opens from Settings › Audio capture.
- A problem shows as a line in the menu: `No system audio: allow it in System Settings` (the other side is not recorded), `Microphone gone: back to the Mac's own`, `Audio device changed`, `No microphone`, `Not saving your microphone: …` or `Not saving the system audio: …` (that file can't be written, for example the disk is full: the timer goes on, but that side is not being kept), and, even before recording, `Microphone is muted in macOS: Audio MIDI Setup › Input › Mute` (see [Microphone](#microphone)).

Each recording is one folder, named by its start time, with the meeting's name after it once it has one (see [Names](#meeting-window)):

```
~/Hutarka/meetings/2026-11-29_1614/
  me.m4a               your microphone (the one chosen in Microphone)
  them.m4a             the computer's sound: everyone else in the call
  meeting.json         the meeting name, topic and assigned voice names, when set
  voices.jsonl         speaker time spans for them.m4a
  live.jsonl           live transcript (Live transcript recordings with speech)
  transcript.jsonl     the whole audio recognized, after Transcribe
  live.ru.jsonl        translations of live lines (Translate), one file per language
  transcript.ru.jsonl  translations of the Transcribe text, one file per language
```

Both files are on meeting time: a moment when a device was switching is silence in the file, so a line at 12:34 in one file and 12:34 in the other happened together. A **pause** is not part of that time: while paused nothing is recorded, the timer in the menu and the window stands still, and what is said after **Resume** follows what was said before it (a ten-minute break leaves no gap in the files, the lines or the player). A meeting recorded before this change keeps its pauses as silence. The audio is compressed for speech (about 7 MB per hour per file). Rename a folder freely; it stays in Open Meeting while its name starts with the date and time. A name given in the meeting window (kept in `meeting.json`) is what menus and windows show.

Transcribe a meeting in the [meeting window](#meeting-window), or from a terminal (see [cli.md](cli.md#transcribe)):

```bash
hutarka transcribe ~/Hutarka/meetings/2026-11-29_1614 > transcript.md
```

**Permissions.** The first recording asks for **System Audio Recording** (System Settings › Privacy & Security › Screen & System Audio Recording, under System Audio Recording Only). Without it `them.m4a` stays silent and the menu says so. The microphone permission is the one dictation already uses.

**If something breaks mid-call.** The recorder runs as a separate process. If it stops by itself, Hutarka starts it again within a second and the recording goes on in part files (`me.1.m4a`, …), joined into one `me.m4a` and one `them.m4a` on Stop; a few seconds around the restart are lost. After five restarts in one meeting it gives up and says "The recorder kept stopping". Quitting Hutarka while recording, or right after Stop, finishes the files first (at most 40 s). If Hutarka itself was killed, the parts are joined the next time it starts; what was recorded up to the last 5 seconds is kept. If the parts can't be joined, the menu says `Recording <folder> is in parts: …`: `me.m4a` and `them.m4a` then hold only the start, the rest is in `me.1.m4a`, `them.1.m4a`, … in the same folder (their start times are in `part.1.json`, …).

### Meeting window

One window for any meeting, recording or finished, live or audio only. It never gets narrower than a third of the screen's width. A window that was closed opens in the left third of the screen holding the mouse, as high as the usable area (under the menu bar, above the Dock); it is not moved if it is already open, so a place you dragged it to stays until you close it. It opens when a live recording starts; menu bar › **Show meeting** brings it to the meeting recording now (in either mode), **Open Meeting** and History › Meetings › **Manage** (gear) show an older one. Its title is the date, the time and the name.

- **First row**: the name field, which looks like a plain title (**Name this meeting**) until you point at it or type, and on its right the length, `Live transcript` or `Audio only`, and `Recording` or `Paused` (`Stopping…` after Stop, from here or the menu, until the files are final).
- **Button row**, always on its own line and in the same places, whatever the name or the context field holds: icon buttons that stay tinted while on and let go when clicked again, in this order: **Context**, **Sound**, **Auto-stop** (a timer; see [Auto-stop and Mute](#auto-stop-and-mute)), and **Translate** (see below); **Pin** (keeps the window above other windows and on every Space, not over full-screen apps) stands apart at the right end. Auto-stop works while the meeting records and is dimmed otherwise. Context shows the context field under the buttons (**What is it about?**, up to 300 characters, saved when you leave the field, also while recording); a meeting that has a context shows the field at first. Letting go of the button hides the field and frees the room; the context stays saved and shows again when the button is pressed. A field left empty folds away by itself. **Sound** shows the strips and player below.
- **Second row**: the controls, each set off from the next by a thin vertical rule (a row that does not fit wraps without a rule at the start of the line): while a live meeting records, **Chunk every** and **Meeting language** (see [Live transcript](#live-transcript)); after Stop, **Text** (**Live** or **Transcribed**) when the meeting has both texts, **Language** (the Meeting language), **Transcribe** (an icon of a caption box, pressed while it runs; pressing it again cancels), and **Find voices** when voices are not found yet. Nothing in the row moves or disappears while a job runs: **Language** and **Find voices** only grey out, and the progress text comes last, after the controls; 
- **Bottom row**, under the lines, icon buttons named in their tooltips: on the left, after Stop, **Delete** (orange trash), then **Show in Finder** (folder: opens the meeting folder); **Copy** (two sheets: the text as `[1:05] Them: text` lines) and **Export as Markdown** (file with an arrow: the name, or the folder name, as the title, then one `**[1:05] Them:** text` paragraph per line) on the right; each turns into a check for a moment when done. While the meeting records, the microphone (**Mute**; crossed out and orange while muted; see [Auto-stop and Mute](#auto-stop-and-mute)), **Pause** (two bars; then **Resume**, a triangle) and **Stop** (a square), the last two in cyan, sit in the middle of this row, as in the menu; a Pause or Resume from the menu shows here at once, and the other way round. On Pause, the words said just before it are recognized and shown without waiting for Resume. **Delete** asks first, then moves the whole meeting folder (audio, transcripts, translations, voices) to the Trash, where Finder can put it back, and closes the window; it is not shown while Transcribe or Find voices runs on the meeting.

The lines show meeting time, **Me** or **Them**, and the text (selectable), in time order. The window follows the newest line; scrolled up to read, it stays put and **Latest ↓** jumps back.

**Sound and player.** Above the lines sits the meeting's sound: a time ruler and one strip for each track, **Me** (the microphone; faded and marked `muted` while muted) and **Them** (the computer's sound), a bar for every tenth of a second. A flat line is a track that records nothing. A finished meeting shows it whole (hidden when it has no audio files). While recording it shows the last minute, following the newest sound; the sound recorded before the window was opened is read from the saved files. The **×** at the right end of its controls folds it and the **Sound** button in the top row shows it again; the choice is remembered. Without a choice it is shown, except while a Live transcript records, where it starts folded.

- **Cursor**: click or drag on a strip to put the cursor (orange line) there; Left and Right arrows (strip focused) move it by 5 seconds.
- **Scroll and zoom**: the mouse wheel or two fingers scroll along the time, a pinch or the **+** and **−** buttons zoom. **Live** (while recording) goes back to following the newest sound.
- **Play**: the play button or Space (strip focused) plays both tracks together from the cursor; the cursor and the strip follow the sound. Nothing plays while the meeting records (the button is dimmed, and the time before a line is plain text); playing starts after Stop.
- **Me and Them**: click a track's name to switch it off in the player: the name is struck through in red, its strip fades and it is not heard (the other track plays on, still in step); click again to hear it. The choice holds for every meeting until the window closes.
- **Lines**: the time before a line plays from there, and the line being played is highlighted.

An audio-only meeting shows `Recording audio only: the strips above show the sound being saved. Text comes after Stop, with Transcribe.` in place of lines; a finished one without text shows `No text yet: Transcribe reads the audio`.

**Names.** Type a name and press Enter or leave the field. It is saved at once in `meeting.json`; the menu shows it while recording (`Recording · Ales sync · 12:34`), as do Open Meeting and History. The folder is renamed only when the recorder no longer writes into it: after Stop, and at once for a finished meeting. The folder name is the date and time, `_`, then the name with `/` and `:` turned into `-`, at most 60 characters (`2026-11-29_1614_Ales sync`); the full name stays in `meeting.json`. A folder of that name already there gets ` 2`. An empty name removes it, and the folder goes back to the date and time. A meeting can be renamed once its transcription and speaker detection jobs have finished.

**Transcribe** (after Stop) recognizes `me.m4a` and `them.m4a` whole on this Mac (the microphone without the speakers' sound, see Echo below) and writes `transcript.jsonl`, in the same format as `live.jsonl` (without echo marks). **Meeting language** (before Transcribe): **Auto** is Parakeet Ultra, **Russian** is GigaAM v3 CTC; it starts at the Meeting language of Settings and must be downloaded in Settings › Speech. GigaAM loses words on long stretches of audio (it was trained on phrases up to about 25 s), so with it the audio is recognized in pieces of 4 to 10 seconds, cut at the quietest moment, each heard with 2 seconds more on both sides; a word at a cut goes to the piece it mostly falls in (written once if both pieces heard it there), and a sentence a cut split is joined again. Recognized text loses what is not speech, here and in the live transcript, dictation and `hutarka transcribe`: hesitations (э, э-э, ээ, хм, хмм, м, мм, эм, а-а; a lone «а» stays, as do «вот», «ну», «угу», «ага», «мм» after a number and a capital «М.» inside a sentence, an initial), the dash that opens a new speaker's words (a hyphen too: «-а И просто…» is «И просто…»), doubled dots, and lines with no letter or digit (a dot recognized in noise) or with one letter that is not a word of its own («Х.», «У»; «я», «а», «и», «о» stay); drawn-out sounds («аа», «ааа», «уу», «эа»); a lone «А» that trailed off («А...») or lasted under 0.3 s; the scrap of a word a cut left, a lone lowercase Russian word of up to four letters that ends in a dot and is not a common short word («сит.», «лин.», «ции.»; «да.», «вот.», «что.» stay; longer scraps such as «дорово.» cannot be told from the tail of a phrase and stay); and a doubled comma or a comma before the end of a sentence («,,», «не,.»). «гу.» and «кей.» alone are mended to «Угу.» and «Окей.», the recognizer drops their first sound. The whole file is usually recognized better than live pieces, so a live meeting can be transcribed too; the window then shows the new text first, and **Text** switches between **Transcribed** (this text) and **Live** (the one recognized during the call). While it runs the Transcribe icon stays pressed (click it to cancel) and the end of the row shows the progress in short, `them 12:30 / 41:00`, on the same line (the row never wraps for it; the tooltip says `Transcribing them: 12:30 of 41:00`); the window can be closed meanwhile (History shows `Transcribing…`). One meeting is transcribed at a time; another waits with `Waiting for the other transcription`. Transcribing a meeting that already has `transcript.jsonl` replaces it only when it finishes (and deletes its translations, `transcript.ru.jsonl` and the like, whose line numbers no longer match); a cancelled or failed run leaves the old one. It runs in its own process, apart from dictation's, so dictation does not wait for it. Not while the meeting records, nor while its recording parts are not joined (`Recording parts are not joined: Transcribe would read only the start of the meeting`).

**Voices.** Download **Sortformer (speakers)** in Settings › Speech. After Stop, Hutarka finds up to four voices in the system audio locally, for any call app. It takes roughly 10 to 15 seconds per hour of audio on this Mac, plus decoding. A recording longer than about 25 minutes is analysed in 20-minute windows that overlap by 5 minutes, and the voices of each window are matched to the previous ones by who speaks in the overlap, so a voice number stays the same person to the end (one pass over a two-hour podcast lost its second speaker after the first hour). **Finding voices…** shows in the same spot as **Transcribing…**, and the same pressed icon cancels it. Speaker detection and transcription share one queue. For an older meeting or a run that failed or was cancelled, use **Find voices**. When Sortformer is missing, the window tells you where to download it. If a recording is still split into parts, speaker detection becomes available once the parts are joined.

While recording, the two tracks show **Me** and **Them**. Once voices are found, system-audio lines use **Voice 1**, **Voice 2**, and so on, in order of first appearance. Each line uses the voice that overlaps it longest. Each voice has its own muted color (purple, yellow, lavender, green), whether it keeps its number or gets a name; **Me** stays cyan and **Them** uncolored. Click a voice label, type a name and press Enter. Clear the name to restore the numbered label. Over about 25 minutes the voices are found in overlapping 20-minute windows and matched by who speaks in the overlap; a person who says nothing in a whole overlap can come back as a new voice. Give both labels the same name and they read as one person. The labels appear in both **Live** and **Transcribed**, in **Copy** and **Export**, and in the context for new translations. The time spans live in `voices.jsonl` and custom names in the `voices` field of `meeting.json`; both transcript journals keep their original rows.

**Translate** shows a translation next to every line: the window becomes twice as wide as it is (half as wide again when turned off, never narrower than its minimum, and it stays on its screen; Auto and the other choices do not change the width; a window opened with Translate on starts 960 px wide), the original on the left, the translation on the right, row by row. Over the translations: **Translate to** and the language (English, Russian, Belarusian, Polish, German, Spanish, Greek, Italian or French; Russian at first), **Auto**, a choice of **None**, **Essential** or **Full** (None at first). A line without a translation has a small translate icon at the right of its cell (any line, yours too); `…` while it is translated; an error (`No Anthropic API key`, an API error) shows in the cell with a retry icon. Any choice but None makes Auto translate the other side's lines by itself, the lines already there and new live lines as they come: **None** only the lines you click, **Essential** those of four words or more (no "Yeah", "I know"), **Full** every one of theirs; yours never. All four choices are remembered. Each line is one request to Claude Haiku with your API key and the **Meeting lines** prompt (Settings › Translation), with the two lines before it sent as context only, and the meeting's topic (the **What is it about?** field) in front of them when there is one: the prompt asks the model to use it to work out what a misrecognized word, name or term must have been, so a short phrase such as `podcast with Simon Sinek about the Why` helps; a changed topic applies to lines translated afterwards, not to the ones already done; lines go one at a time, a clicked one first. An answer that only repeats the line is asked for once more; the same answer again is kept (the line was already in that language). Turning Auto or Translate off, or changing the language or the selection, drops the lines Auto queued and not yet sent; so does showing another meeting, or switching **Text** (Auto then queues the lines of what the window shows). A line whose translation failed shows the error with **Retry**, and Auto does not queue it again; after a missing or refused key (`No Anthropic API key`, `API error 401`) Auto queues nothing until the key in Settings changes. An answer that arrives after its line was replaced (by Transcribe) is not saved: the cell says `The transcript changed: translate the line again`. Translations are saved next to the text, one file per language: `live.ru.jsonl`, `live.de.jsonl`… for the live lines, `transcript.ru.jsonl`… for Transcribed (one `{"n": 12, "text": "…", "src": …}` object per line, appended; `src` fingerprints the line it was made from, so a translation is shown only against the same words, never against another phrase that took its number after **Transcribe**), so an opened meeting shows them again, and switching the language shows that language's. Copy and Export stay the original only.

### Live transcript

A **Live transcript** recording recognizes both tracks on this Mac while the call goes on, with the model the **Meeting language** picks (in the meeting window, or Settings › Audio capture), for both tracks: **Auto** is Parakeet Ultra (English, Polish, Russian and more in one model, the language found per piece; now and then a short Russian phrase comes out in another language), **Russian** is GigaAM v3 CTC (Russian only; English speech comes out garbled; it drops fewer phrases than GigaAM v3 but misspells more words, a letter or two missing or Latin letters inside a Russian word). A change during a recording applies from the next phrase (the first one after it waits about a second while the model loads). During a live recording a language whose model is not downloaded is refused, with the message below, and the current one stays. The model must be downloaded in Settings › Speech; without it the recording still starts, audio only, and the menu and the meeting window say, for example, `Live transcript needs Parakeet Ultra (English and 24 more): download it in Settings › Speech`. Recognition runs in its own process, apart from dictation's, so neither waits for the other; that process holds the model in memory (the file is 740 MB) only while a live meeting records.

Speech is cut at pauses (1 second of silence), so a line appears a second or two after the speaker pauses. Continuous talk is cut every 6 seconds, or as often as the meeting window's **Chunk every** says (4, 6, 10 or 15 s, remembered, applied at once): shorter shows fast talk sooner, longer lets the model hear more at once. When such a cut falls mid-sentence (the words before it do not end with `.`, `?`, `!` or `…`), those words wait and join the next line, so one sentence is not split in two; that line appears one cut later. Words wait for one cut only: in nonstop talk with no sentence end, the joined line shows at the next cut anyway. Lines are the recognizer's own words, without correction or translation.

**Echo.** Without headphones the microphone hears the other side from the speakers, even with the microphone muted in the call app (muting there only stops sending your voice into the call; Hutarka's microphone stays open). The computer's sound is exactly what the speakers played, so Hutarka subtracts it from the microphone before recognition (echo cancelling, WebRTC's AEC3), both live and in Transcribe; `me.m4a` itself stays as recorded. A live `Me` line can appear up to a second later for this. What still gets through is caught by the words: once Hutarka hears their voice on your microphone, a `Me` line that repeats what `Them` just said is marked as an echo (a `Me` line waits about 2 seconds for this). A one- or two-word scrap (not an «ok»-style reply) is judged by the sound instead: if the microphone over it only followed their track, at the usual level of the leak, while they were speaking, it is an echo whatever word the recognizer made of it (the canceller leaves a faint remnant, and an English model hears «Interesting.» in a Russian «Серьезно»). Echo lines stay in `live.jsonl` with `"echo":true` but are hidden in the window and left out of Copy and Export. With headphones nothing is marked.

**`live.jsonl`** is one JSON object per line, appended as each line is finished and never rewritten, so it can be read while it grows (`tail -f`, an editor, a script):

```json
{"n":12,"start_ms":61840,"end_ms":64210,"track":"them","speaker":"Them","kind":"speech","text":"Can you share the plan?"}
```

- `n`: 1, 2, 3… in the order lines were written. That is not strictly time order (a `Me` line waits for the echo check); sort by `start_ms` for that.
- `start_ms`, `end_ms`: meeting time, the same clock as the audio files.
- `track`: `me` (microphone) or `them` (computer's sound); `speaker`: `Me` or `Them`; `kind`: `speech`.
- `echo`: present (`true`) only on a `Me` line judged to be the other side's voice.

Problems show as a line in the menu and in the window: `Live transcript is falling behind: some speech was skipped` (more than 3 minutes of speech waiting), `Live transcript: recognition failed for some speech` and `Live transcript is not being saved: cannot write live.jsonl` (for example, the disk is full). An audio track that stops being saved (for example `them.m4a`: disk full) shows in the window too, above any live transcript problem. A restart of the recorder mid-call (see above) keeps the same transcript going; Stop waits at most 20 seconds for the last lines, and Quit stops waiting after 40 seconds in all, so the last lines may be missing then (the audio files are complete either way; words already recognized and waiting to join the next line are written).

### Auto-stop and Mute

A recording you walked away from stops by itself when **Auto-stop** is on: after **5 minutes** in which neither side was heard, it is stopped as with **Stop recording** (the files are finished and joined, and the meeting is named and queued as after any Stop).

- **What counts as sound.** The computer's sound (the other side) is digital silence when nobody speaks, so any sound on it counts. Your microphone counts when its level is clearly above room noise (about -39 dB), so you speaking alone keeps the meeting going, and so does a loud room. **Pause** is never silence: the wait does not run while paused and starts over on **Resume**, so a long break (ten minutes, say) never stops the recording. Neither is a recorder that cannot capture: while the system audio is not being recorded (permission missing) or a track cannot be saved, the wait does not run, and it starts over when the recorder is back or restarted.
- **Mute.** The microphone icon in the meeting window's bottom row (crossed out and orange while muted), or **Mute microphone** in the menu, stops recording your microphone: its time is silence in `me.m4a`, nothing of the room reaches the file or the live transcript, and the other side is recorded as before. A muted microphone is not sound for Auto-stop, so only the other side keeps the meeting going. Clicking the icon again, or **Unmute microphone**, brings it back. This is Hutarka's own mute: it does not touch the call app's mute or macOS's. A mute survives a recorder restart; a new recording starts unmuted.
- **Auto-stop is per meeting.** Settings › Audio capture › **Auto-stop** sets the starting value for each new recording (off at first). The **Auto-stop** button (a timer) in the meeting window's top row (also for Audio only) is that meeting's own choice and wins over Settings; turning it on starts the wait over. Without it ticked the recording never stops by itself.
- **The last minute.** The menu line reads `Recording · 12:34 · stops in 0:42 without sound` and the window shows `No sound: stops in 0:42` over the top of the lines. Any sound brings the countdown back to nothing.

## Microphone

One choice for dictation and meetings: menu bar › **Microphone: <name>**, or Settings › General › **Microphone**. The list has **Mac default (<its name>)** and every input device; the chosen one is checked. The menu's title shows the microphone in use (while a meeting records, the one actually recording). A headset plugged in appears within a few seconds.

- Choose the microphone you speak into, such as a headset. Zoom and other call apps pick their own microphone in their settings, so the Mac default may be the built-in one even when you talk into a headset.
- The next dictation uses the new choice; a meeting recording switches at once.
- When the chosen microphone is unplugged (or missing when Hutarka starts), the setting goes back to Mac default by itself, and a meeting recording switches to it at once. Plugged in again, choose it again.
- When macOS has the microphone muted (Audio MIDI Setup › Input › Mute), it gives pure silence; the menu shows `Microphone is muted in macOS: Audio MIDI Setup › Input › Mute` and Settings › General says the same, even before you record.

## Settings

Menu bar › Settings (⌘,).

**Save and Close** at the bottom right saves what is still unsaved on the open pane and closes the window: a typed API key or hotkey, the mode being edited (a new mode you have not touched is not added), the prompt being edited. If something cannot be saved (a hotkey another app holds, a mode with no name), the window stays open and the message shows next to the button. Settings that apply at once (the toggles, the model pickers) need nothing.

- **General**: the **Hotkeys**, each a key combination (for example `Ctrl+Alt+T`, `Cmd+Shift+Y`) saved with its own Save: **Translate** (`Ctrl+Alt+T`), **Record audio only** (`Ctrl+Cmd+A`) and **Record live transcript** (`Ctrl+Cmd+L`). Keys already used by another of the three are refused; one another app holds shows as not active. Then the [Microphone](#microphone) for dictation and meetings, the Anthropic API key, and at the bottom the app's version (`Hutarka 0.10.0`), which the menu bar menu also shows above **Quit Hutarka**.
- **Translation** (also the popup's language menu › Edit prompts): the languages you translate into and every prompt the translator sends.
  - **Translate into** lists your languages (shipped: English, Russian, Polish). **Add language** adds one of English, Russian, Belarusian, Polish, German, Spanish, Greek, Italian, French, with a ready translation prompt. Each language has its own prompt, model and effort. **Make default** (star) makes every lookup start with that language; **Delete** (orange trash) removes a language (not the default one); both are icon buttons named in their tooltips. The order here is the order of the popup menu and of ⌘1 … ⌘9.
  - **Word lookup** and **Explain** are shared by all languages; `{to}` in them is the language chosen in the popup.
  - **Meeting lines** (under Meetings) translates one line of a meeting in the [meeting window](#meeting-window) into the language chosen there (`{to}`); it gets the line inside `<line>` and the two lines before it inside `<context>`, for understanding only, and answers inside `<translation>…</translation>`: only that part is shown, anything the model writes around it is dropped (an edited prompt without the tag shows the whole answer).
  - A prompt is saved when you leave the field; **Reset to default** (the round arrow, under the prompt) brings back the shipped text.
- **Speech**: the permissions dictation needs, the speech models (GigaAM v3 for Russian, 274 MB; GigaAM v3 CTC, the same model with another decoder, 272 MB; Whisper Large v3 Turbo, 886 MB; Parakeet Ultra for English and 24 more European languages, 740 MB; Sortformer (speakers), 139 MB, finds the voices on the other side of a meeting; each with Download with progress and Delete), the **Dictated text** checkboxes **Drop the final period** and **Lower-case a single word** (both on at first; a dictation of exactly one word, `Привет`, is pasted as `привет`, except an abbreviation (`НАТО`), a word with a capital inside (`iPhone`, `Нью-Йорк`), a digit or one letter, and any word your dictionary writes that way (`москва → Москва` keeps it); a name the recognizer capitalized is lowered otherwise), and the modes. A mode has a name, a key to double-tap, the spoken language, the speech model, and optionally a prompt with its model and effort; without a prompt the recognized text is pasted after local dictionary replacements. Save is enabled when something changed; a key already used by another mode is refused. **Add mode** creates one; Delete removes it. A new mode, or a mode given a prompt, starts with the shipped clean-dictation prompt (Russian, recognition fixes, anglicisms). Every shipped mode prompt keeps a word said twice in a row (a slip, or a garbled word and its clear repeat) only once, unless it was repeated for emphasis.
- **Audio capture**: what meeting recording needs: the System audio and Microphone permissions (green when allowed, with a button to System Settings when one is not), the Meeting language of live transcripts (Auto: Parakeet Ultra, or Russian: GigaAM v3 CTC; a warning shows when its model is not downloaded) the **Auto-stop** checkbox (see [Auto-stop and Mute](#auto-stop-and-mute)) and the meetings folder (Open). System audio reads "Not checked yet" until a recording has started capturing the computer's sound (or failed to). Recording is started from the menu bar; the microphone is chosen in General.

When a new version ships different default prompts, a prompt you never edited switches to the new text by itself; an edited prompt is kept as it is. To get the new default for an edited prompt, press Reset to default on it.

Updating from the version with four fixed directions (EN → RU, EN → PL, PL → EN, RU → EN): the key, the hotkey and edited Word lookup and Explain prompts are kept. The four per-direction translation prompts are not carried over, edited or not: you get the shipped cards English (default), Russian and Polish with the shipped translation prompt. An edited Word lookup or Explain prompt from that version may still contain `{from}`; it is filled with "the original language".

## Where things are saved

| What | Where |
|---|---|
| Lookups (one JSON line per finished answer: time, target language `to`, mode, text, result, model, ms) | `~/Hutarka/lookups/YYYY-MM-DD.jsonl` |
| Dictations (one JSON line each: time, status, mode, language, raw and final text, models, recording/recognition/prompt ms, stop-to-paste ms) | `~/Hutarka/dictations/YYYY-MM-DD.jsonl` |
| Meetings (one folder each: `me.m4a`, `them.m4a`; `meeting.json` with the meeting and voice names, `voices.jsonl` with voice spans, `live.jsonl` for a live transcript, `transcript.jsonl` after Transcribe, `live.ru.jsonl`, `transcript.ru.jsonl` and the like with translations) | `~/Hutarka/meetings/YYYY-MM-DD_HHMM[_name]/` |
| Speech models | `~/Library/Application Support/dev.hutarka.app/models/` |
| Settings and API key | `~/Library/Application Support/dev.hutarka.app/settings.json` |
| Log (never contains the key or the selected text) | `~/Library/Logs/dev.hutarka.app/Hutarka.log` (up to 10 MB, then moved aside; the five previous files are kept next to it) |

## Troubleshooting

- **"Accessibility permission needed" although Hutarka is on in System Settings.** The permission belongs to an older signature. Reset it, start the app, grant again:

  ```bash
  tccutil reset Accessibility dev.hutarka.app
  ```

- **"No Anthropic API key" or "Anthropic refused the API key".** Settings › General, save a working key. Nothing else stops: the popup shows the message with an **Open Settings** button; a dictation mode with a prompt keeps the recognized text (Paste raw, Copy raw on the error panel); in a meeting, Translate shows the message on the line and once for the window ("Translation stopped"), Auto waits instead of asking for every line, and a click on a line's retry icon tries again once the key works. Recognition, recording and the transcript are not affected. Rate limits, an unavailable Anthropic and a lost connection get plain messages the same way.
- **A double-tap does nothing.** Settings › Speech: Input Monitoring must be allowed, then restart Hutarka. If it shows allowed but keys are still not heard after a rebuild: `tccutil reset ListenEvent dev.hutarka.app`, restart, allow again.
- **Fn does nothing or opens the emoji picker.** System Settings › Keyboard › "Press 🌐 key to": Do Nothing.
- **Another dictation app reacts to the same key.** Give the mode another key in Settings › Speech.
- **The popup opens empty although text is selected (browser, Electron app).** These often hide the selection from Accessibility; Hutarka then copies it with ⌘C. Make sure the text is really selected and the window is focused, or paste the text into the field.
- **`me.m4a` is silent although the right microphone is chosen.** The microphone is muted in macOS (the menu then says so). Open Audio MIDI Setup (⌘ Space, `Audio MIDI Setup`), select the microphone on the left, and on the **Input** tab uncheck **Mute** in the **Master** row (and in row **1** if checked). System Settings › Sound has no such switch.
- **Your voice is very quiet (in `me.m4a`, or dictation mishears).** The built-in microphone is recording while you talk into a headset. Menu bar › Microphone: choose the headset.
- **`them.m4a` is silent.** Settings › Audio capture › System audio. If it shows allowed but the file is still silent after a rebuild: `tccutil reset AudioCapture dev.hutarka.app`, record again and allow.
- **Something else fails.** Look at the log file above.

## Known limits

- The translator and recording hotkeys are key combinations; double-tap triggers are for dictation only.
- Dictation recognizes speech with GigaAM v3, which knows Russian only; the Belarusian mode recognizes Russian and lets the prompt restore Belarusian. Whisper Large v3 Turbo or Parakeet Ultra can be downloaded and chosen per mode for other languages.
- GigaAM v3 CTC, chosen per mode, drops whole phrases less often than GigaAM v3 but misspells more words (a letter or two missing, Latin letters inside a Russian word), which the mode's prompt usually puts right. Russian meetings use it too.
- Only Anthropic models.
- Meeting transcripts are the local recognizer's own words: no speaker names beyond Me and Them, no correction.
