# Changelog

Releases of Hutarka, newest first. Each version is a tag `vX.Y.Z` with a GitHub release of the same notes. The current version is shown in the menu bar menu above **Quit Hutarka** and in Settings › General.

## 1.4.0 — 2026-12-26

A dictation with nowhere to go is no longer lost from sight.

### Added

- When a dictation cannot be pasted (no text field has the cursor, the field changed, or there is no Accessibility permission), a small panel at the bottom of the screen shows its text. **Copy** puts it on the clipboard; **Open in Editor** opens it in the translator popup, ready to edit, translate, explain or check.

### Changed

- With a button, a link, a list or a web page with no field chosen in focus, a dictation is no longer sent into nothing and counted as pasted. An app that does not tell macOS what has the focus gets the paste as before.
- Picking another language in the translator popup no longer sends a request by itself: **Run**, Explain or Check does, in the language picked.

### Fixed

- A pinned translator popup that lost the keyboard can be dragged, and its buttons pressed, with the first click; it took two.

## 1.3.3 — 2026-12-24

### Fixed

- Voice labels skip no number. When Find voices merged a minor voice into another, the lines could read Voice 1, 2 and 4 while the icon counted three. A renumbered voice takes its new number's color, and translations of its lines have to be made again.

## 1.3.2 — 2026-12-23

Fixes found by a second review of the whole code, and Replace in more apps.

### Changed

- A meeting whose Transcribe had not finished when Hutarka quit is transcribed at the next start, also when it had failed or was cancelled.

### Fixed

- **Replace** works in apps that report no focused field while the popup holds the keyboard (Claude, for one).
- Correct and other long answers are no longer cut off after 60 seconds; the limit is 240 again.
- Short real words said alone («пять.», «хочу.», «меня.») are no longer dropped from recognized text. In meetings and `hutarka transcribe` only scraps that neither the macOS spell checker nor `dictionary.txt` knows («лин.», «ции.») go; dictation keeps every such word.
- **Play** in the meeting window starts at once, without waiting for the sound strips, which took seconds in a long meeting.
- A translation or correction cut short while being saved no longer spoils the next one.

## 1.3.1 — 2026-12-19

Small fixes in the meeting window and the translator popup.

### Changed

- The translator popup can be resized from its bottom-left corner too: the left edge follows the mouse, the right edge stays.
- Outlines are thinner: one pixel around buttons, and History rows, the popup's folded original under the pointer and text fields being typed in get the light cyan outline of a picked meeting line. **Save and Close** in Settings is a plain bordered button, and the chosen History tab is outlined without cyan text.
- A double click on a meeting line selects a word and no longer plays; Space starts and stops the sound.

### Fixed

- With large text in the meeting window, the list scrolls again as the sound goes on, keeping two lines above the playing one and room for three below.
- A popup shown again no longer lights the × (or another button) that was under the mouse when it was last closed.

## 1.3.0 — 2026-12-18

A hotkey per language.

### Added

- A language in Settings › Translation can have its own **Hotkey**: it translates the selection straight into that language (nothing selected: the empty popup set to it). The Translate hotkey still starts with the default language.

## 1.2.1 — 2026-12-17

Fixes found by a review of the whole code, and pronunciation in word lookups.

### Added

- Pronunciation as an IPA transcription in square brackets: on the second line of a word lookup (one to three words) and of Explain for a word or phrase, and after the verdict of Check for up to three words. Unedited Word lookup, Explain and Check prompts get it by themselves; edited ones keep your text.

### Changed

- The translator popup has a **Run** button (a play triangle) at the right of the original's line, open or folded, and ⌘↵ runs from anywhere in the popup. Turning Explain or Check off now asks again as a plain translation instead of only switching.
- Running **Transcribe** again keeps the meeting's translations and corrections: only lines whose words changed lose theirs.
- Going to another section of Settings, or to another mode in Settings › Speech, saves the edits first; if they cannot be saved you stay, with the message.

### Fixed

- A `meeting.json` that cannot be read (a hand edit with a typo) is no longer overwritten by the next change, which wiped the name, voice names and topic; the change fails instead.
- A bookmark is now kept on a meeting that has nothing else in `meeting.json`.
- Opening another meeting while one plays no longer moves the new meeting's bookmark.
- Settings that are partly invalid (a field or a mode that does not load) are copied to `settings.json.broken-<time>` before defaults are used.
- A line cut short in the dictation or translator journal (a crash) no longer hides that whole day from History, and the next entry is not glued onto it.
- **Cancel** stops a long Parakeet run (English Transcribe, Correct's second opinion) at once.
- A dictation is pasted only if its app is still in front right before the paste; an open translator popup holding the keyboard closes first, so the text goes to the app.
- Closing the meeting window while the sound plays lets the display sleep again, and Auto stops translating that meeting.
- Renaming a meeting keeps the window as it is: the same text, place and sound.
- A line being translated when the meeting folder is renamed is translated again under the new name instead of being dropped.
- A long streamed answer (Explain on a slower model) is no longer cut off after two minutes.
- History and the meeting window no longer freeze the app while reading many meetings, and playing a long meeting no longer redraws every line ten times a second.
- Two meetings started in the same minute are listed newest first.
- A meeting imported from YouTube shows in **Open Meeting** right away.
- **Show older** in History no longer repeats an entry.

## 1.2.0 — 2026-12-17

Check in the translator popup, and dictation modes that can be switched off.

### Added

- **Check** (tick icon in the popup's header, ⌘K): for a sentence you wrote. The answer starts with a verdict (✓ correct, ~ correct but unnatural, ✗ has mistakes), then the translation into the language chosen in the popup, and, when it is not ✓, a better version in the original language (or another sentence with the same meaning) and up to three short notes on what was wrong. Like Explain it is tinted while on and remembered, and the two exclude each other. It has its own prompt in Settings › Translation. There is no Replace for it: the answer is a verdict, not a text to paste.
- A dictation mode can have **No key (inactive)** in Settings › Speech: it stays in the list, dimmed and marked `inactive · no key`, nothing starts it and the Dictate menu skips it.

## 1.1.0 — 2026-12-14

A bookmark in the meeting window, and text size buttons.

### Added

- **Bookmark**: one per meeting, kept in `meeting.json` as the start time of a line (so it fits the live, transcribed and corrected texts of the same sound). A click on a line's time moves it there, outlines the line and puts the sound's cursor on it without playing; while the sound plays, the bookmark follows the line being played, so it stays where you stopped listening. Opening the meeting again puts the cursor on the bookmark and scrolls to it, and Space goes on from there. A small triangle before the line's time marks it: an outline while the sound rests, filled while it plays.
- The footer of a finished meeting shows how far through the meeting the bookmark is: a thin light bar and the percent, with a small filled play mark while the sound plays, also with the sound strips folded.
- **Smaller text** and **Bigger text** (minus and plus) in the bottom row of the meeting window: thirteen sizes, a step of 1 px of the line text. The size is not remembered; every meeting that is opened starts at the usual one.

### Changed

- The Pause button of the player is tinted in the accent color while the sound plays.
- The name column of the lines is as wide as the longest name shown, so the gap before the text stays small at every text size.

### Fixed

- The second row of buttons of the meeting window no longer starts with a stray vertical rule.
- The box for renaming a voice (Them, Voice 1, …) closes without saving on a click outside it or Tab, like Esc; before, only Esc closed it.

## 1.0.1 — 2026-12-13

Fixes.

### Fixed

- Closing a pinned translation popup with the × no longer leaves it on screen, unpinned: the popup is hidden first, then loses its all-Spaces behavior.
- The language menu of the translation popup no longer moves the popup, even in a screen corner; the menu scrolls inside the room it has.
- The target language in the popup header is lowercase.
- The translate icon of a meeting line no longer moves the sound or the view; it outlines its line and shows the translation in a popover when it lands.
- Meeting window: selecting text or double-clicking a line does not scroll the list; a double-click on a line plays from it; the first click after it no longer rewinds the sound; a finished meeting opens at its beginning; the view follows the sound only while it plays and a manual scroll pauses that for 10 seconds; the playback cursor stays on the line still being spoken instead of jumping to a short reply inside it.
- Space always plays and pauses the meeting player: with a button in focus (a line's time, Translate) it no longer presses that button, which rewound the sound, and it works with the sound strips folded too.
- The meeting window's button row no longer ends with a stray vertical rule after Paragraphs when no button or text follows it.
- The display stays awake while a meeting plays.
- The meeting window fills the screen's usable area from top to bottom (its title bar is measured, not assumed).
- Transcribe drops one-word blips recognized on a quiet stretch of a track (echo such as a lone "Угу." from the microphone).

## 1.0.0 — 2026-12-09

The core is done: selection translator, dictation, personal dictionary, meetings and the CLI cover what Hutarka was built for. From here on, fixes.

### Added

- **From YouTube link…** under **Record meeting**: paste a link to one video, pick **Auto** or **Russian**, and its sound becomes an ordinary meeting (`them.m4a` only, the video's title as the name, the link as `source` in `meeting.json`). Transcribe starts by itself; Find voices, voice names, Correct, Translate, the player, Copy and Export work as for a recorded meeting. Progress and **Cancel** in the **Import from YouTube** window. Needs `brew install yt-dlp`; a video without an M4A audio track is converted with FFmpeg, so the import fails without it (`brew install ffmpeg`).

### Fixed

- Quitting Hutarka during an import stops the download and removes its temporary folder.
- The meeting window keeps the second row of buttons (Text, Language, Transcribe, Correct, Paragraphs, Find voices) centered while Transcribe or Correct shows its progress.

## 0.12.0 — 2026-12-09

First published release.

- **Selection translator**: ⌃⌥T on selected text, popup with a translation or a dictionary entry, Explain, Replace, Pin, a prompt per target language, history.
- **Dictation**: double-tap Right ⌘ / Right ⌥ / Fn, local recognition (GigaAM v3, Parakeet Ultra, Whisper Turbo), the mode's prompt on Claude Haiku, paste with a target check, history.
- **Personal dictionary**: `~/Hutarka/dictionary.txt`, local replacements of misheard words, hints for dictation prompts.
- **Meetings**: microphone and system sound to two files, no bot; live transcript with echo cancelling; language chosen at the start; Transcribe after Stop; Find voices (Sortformer); Translate per line or automatically; Correct with Claude Haiku into separate files; Auto-stop, Mute; meeting window with player, Paragraphs, Copy and Markdown export.
- **CLI** `hutarka`: `--to`, `--prompt`, `transcribe <file|meeting folder>` with `--dictionary`.
