import { convertFileSrc, invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type Kind = "text" | "word" | "explain" | "check";
/** The popup's remembered switch: plain, Explain or Check. */
export type Style = "plain" | "explain" | "check";
export type Status = "idle" | "streaming" | "done" | "error";
export type ErrorKind =
  | "no_key"
  | "key_refused"
  | "not_trusted"
  | "too_long"
  | "api";
export type Lang = "en" | "ru" | "be" | "pl" | "de" | "es" | "el" | "it" | "fr";
export type Effort = "low" | "medium" | "high";

export const LANG_NAMES: Record<Lang, string> = {
  en: "English",
  ru: "Russian",
  be: "Belarusian",
  pl: "Polish",
  de: "German",
  es: "Spanish",
  el: "Greek",
  it: "Italian",
  fr: "French",
};

export interface Snapshot {
  id: number;
  status: Status;
  text: string;
  /** The language this lookup translates into. */
  to: Lang;
  /** Every target card in Settings order: the menu and ⌘1…⌘9. */
  targets: Lang[];
  kind: Kind;
  style: Style;
  result: string;
  model: string;
  ms: number;
  error_kind: ErrorKind | null;
  error: string;
  from_selection: boolean;
  /** Set when the answer could not be written to the history journal. */
  journal_error: string;
}

export const popup = {
  snapshot: () => invoke<Snapshot | null>("popup_snapshot"),
  onSnapshot: (cb: (s: Snapshot) => void): Promise<UnlistenFn> =>
    listen<Snapshot>("popup:snapshot", (e) => cb(e.payload)),
  rerun: (to: Lang, style: Style) => invoke("rerun", { to, style }),
  choose: (to: Lang, style: Style) => invoke("choose_target", { to, style }),
  translate: (
    text: string,
    to: Lang,
    style: Style,
    fromSelection: boolean,
  ) => invoke("translate_text", { text, to, style, fromSelection }),
  copy: () => invoke("copy_result"),
  clear: () => invoke("clear_popup"),
  pin: (pinned: boolean) => invoke("pin_popup", { pinned }),
  pinned: () => invoke<boolean>("popup_pinned"),
  onPinned: (cb: (pinned: boolean) => void): Promise<UnlistenFn> =>
    listen<boolean>("popup:pinned", (e) => cb(e.payload)),
  onFixed: (cb: (fixed: boolean) => void): Promise<UnlistenFn> =>
    listen<boolean>("popup:fixed", (e) => cb(e.payload)),
  resizeStart: (left = false) => invoke("popup_resize_start", { left }),
  resizeTo: () => invoke("popup_resize_to"),
  resizeEnd: () => invoke("popup_resize_end"),
  copyText: (text: string) => invoke("copy_text", { text }),
  clipboardText: () => invoke<string>("clipboard_text"),
  replace: () => invoke("replace_result"),
  close: () => invoke("close_popup"),
  resize: (height: number, width: number, menu = false) =>
    invoke("resize_popup", { height, width, menu }),
  dragStart: () => invoke("popup_drag_start"),
  dragTo: () => invoke("popup_drag_to"),
  dragEnd: () => invoke("popup_drag_end"),
  openSettings: (section?: string) =>
    invoke("open_settings", { section: section ?? null }),
  openAccessibility: () => invoke("open_accessibility"),
};

export type PromptId =
  | `translate:${Lang}`
  | "word"
  | "explain"
  | "check"
  | "meeting"
  | "correction";

export interface PromptSpec {
  system: string;
  model: string;
  effort: Effort;
}

export interface Target {
  lang: Lang;
  default: boolean;
  prompt: PromptSpec;
  /** Translates straight into this language; empty for none. */
  hotkey: string;
}

/** Global hotkeys: the fixed ones in Settings › General, a language card's
 * own in Settings › Translation. */
export type HotkeyId =
  | "translate"
  | "record_audio"
  | "record_live"
  | { translate_into: Lang };

export interface SettingsView {
  /** The app's version. */
  version: string;
  has_api_key: boolean;
  /** Last six characters of the saved key. */
  api_key_end: string | null;
  hotkey: string;
  /** False when the hotkey could not be registered (taken by another app). */
  hotkey_active: boolean;
  record_audio_hotkey: string;
  record_audio_hotkey_active: boolean;
  record_live_hotkey: string;
  record_live_hotkey_active: boolean;
  /** Cards whose hotkey is set but not active (taken by another app). */
  inactive_target_hotkeys: Lang[];
  explain: boolean;
  check: boolean;
  targets: Target[];
  prompts: {
    word: PromptSpec;
    explain: PromptSpec;
    check: PromptSpec;
    meeting: PromptSpec;
    correction: PromptSpec;
  };
  /** Every language a card can have, in list order. */
  languages: Lang[];
  modes: Mode[];
  /** The prompt a new mode, or a mode given a prompt, starts with. */
  mode_template: PromptSpec;
  /** What live meetings are spoken in: picks the live model. */
  meeting_language: MeetingLanguage;
  /** Longest piece of continuous speech the live transcript reads, 4-15 s. */
  live_cut_s: number;
  /** The meeting window shows a translation next to every line. */
  meeting_translate: boolean;
  /** The other side's lines are translated without asking. */
  meeting_translate_auto: boolean;
  /** What meeting lines are translated into. */
  meeting_translate_to: Lang;
  /** Which of the other side's lines Auto translates. */
  meeting_translate_selection: Selection;
  /** A dictated text is pasted without the full stop that ends it. */
  drop_final_period: boolean;
  lowercase_single_word: boolean;
  /** New meeting recordings start with Auto-stop on. */
  stop_on_silence: boolean;
}

/** Essential: their lines of four words or more; Full: all their lines. */
export type Selection = "essential" | "full";

/** Auto: Parakeet Ultra, language found per piece. Russian: GigaAM v3 CTC. */
export type MeetingLanguage = "auto" | "russian";

export type TriggerKey =
  | "right_command"
  | "left_command"
  | "right_option"
  | "left_option"
  | "right_control"
  | "right_shift"
  | "fn";

export const TRIGGER_KEYS: { key: TriggerKey; label: string }[] = [
  { key: "right_command", label: "Right ⌘" },
  { key: "left_command", label: "Left ⌘" },
  { key: "right_option", label: "Right ⌥" },
  { key: "left_option", label: "Left ⌥" },
  { key: "right_control", label: "Right ⌃" },
  { key: "right_shift", label: "Right ⇧" },
  { key: "fn", label: "Fn" },
];

export type SpeechModelId =
  | "gigaam-v3-e2e-rnnt"
  | "gigaam-v3-e2e-ctc"
  | "whisper-large-v3-turbo"
  | "parakeet-ultra";

/** A dictation mode: double-tap `key`, speak `language`, run `prompt`. No key: inactive. */
export interface Mode {
  id: string;
  name: string;
  key: TriggerKey | null;
  language: Lang;
  model: SpeechModelId;
  prompt: PromptSpec | null;
}

export type ModelStatus =
  | { state: "missing" }
  | { state: "downloading"; done: number }
  | { state: "ready" };

export type CatalogModelId = SpeechModelId | "sortformer-speakers";

export interface ModelInfo {
  id: CatalogModelId;
  role: "asr" | "diarize";
  name: string;
  size: number;
  status: ModelStatus;
}

export interface SpeechPermissions {
  microphone: "granted" | "denied" | "not_determined";
  input_monitoring: boolean;
  accessibility: boolean;
}

export const speech = {
  saveMode: (mode: Mode) => invoke("save_mode", { mode }),
  deleteMode: (id: string) => invoke("delete_mode", { id }),
  models: () => invoke<ModelInfo[]>("list_models"),
  download: (id: CatalogModelId) => invoke("download_model", { id }),
  deleteModel: (id: CatalogModelId) => invoke("delete_model", { id }),
  onModelsChanged: (cb: () => void): Promise<UnlistenFn> =>
    listen("models:changed", () => cb()),
  onProgress: (
    cb: (p: { id: CatalogModelId; done: number; size: number }) => void,
  ): Promise<UnlistenFn> =>
    listen<{ id: CatalogModelId; done: number; size: number }>(
      "models:progress",
      (e) => cb(e.payload),
    ),
  permissions: () => invoke<SpeechPermissions>("speech_permissions"),
  openPrivacy: (
    kind: "microphone" | "system_audio" | "input_monitoring" | "accessibility",
  ) => invoke("open_privacy", { kind }),
};

export interface DictionaryStatus {
  exists: boolean;
  entries: number;
  errors: string[];
}

export const dictionary = {
  status: () => invoke<DictionaryStatus>("dictionary_status"),
  open: () => invoke<void>("dictionary_open"),
};

/** A meeting recording, started from the menu bar. */
export type MeetingStatus = {
  state: "idle" | "recording" | "paused";
  stopping: boolean;
  dir: string | null;
  elapsedMs: number;
  warning: string | null;
  error: string | null;
  /** From the latest recording; null until one has run a few seconds. */
  systemAudio: boolean | null;
  /** The microphone recording now (while recording). */
  micName: string | null;
  /** The recording writes a live transcript. */
  live: boolean;
  /** Why a live transcript was asked for but is not written. */
  liveError: string | null;
  liveWarning: string | null;
  /** The folder of the latest recording (now or before). */
  lastDir: string | null;
  lastLive: boolean;
  name: string | null;
};

export type Microphone = { uid: string; name: string; isDefault: boolean };
export type Microphones = {
  chosen: string | null;
  devices: Microphone[];
  /** The chosen microphone (or the Mac default) is muted in macOS: it records silence. */
  muted: boolean;
};

export const meeting = {
  status: () => invoke<MeetingStatus>("meeting_status"),
  openFolder: () => invoke("open_meetings_folder"),
};

/** The microphone dictation and meetings record from (Settings › General). */
export const microphone = {
  list: () => invoke<Microphones>("microphones"),
  set: (uid: string | null) => invoke("set_microphone", { uid }),
};

export const MODELS = ["claude-haiku-5-5", "claude-sonnet-5-5"];

export const settings = {
  close: () => invoke("close_settings"),
  get: () => invoke<SettingsView>("get_settings"),
  setPrompt: (id: PromptId, spec: PromptSpec) =>
    invoke("set_prompt", { id, spec }),
  resetPrompt: (id: PromptId) => invoke<PromptSpec>("reset_prompt", { id }),
  setApiKey: (key: string) => invoke("set_api_key", { key }),
  setDropFinalPeriod: (on: boolean) => invoke("set_drop_final_period", { on }),
  setLowercaseSingleWord: (on: boolean) => invoke("set_lowercase_single_word", { on }),
  setStopOnSilence: (on: boolean) => invoke("set_stop_on_silence", { on }),
  addTarget: (lang: Lang) => invoke("add_target", { lang }),
  removeTarget: (lang: Lang) => invoke("remove_target", { lang }),
  setDefaultTarget: (lang: Lang) => invoke("set_default_target", { lang }),
  setHotkey: (id: HotkeyId, hotkey: string) =>
    invoke("set_hotkey", { id, hotkey }),
  setMeetingLanguage: (language: MeetingLanguage) =>
    invoke("set_meeting_language", { language }),
  setLiveCut: (seconds: number) => invoke("set_live_cut", { seconds }),
  onSection: (cb: (section: string) => void): Promise<UnlistenFn> =>
    listen<string>("settings:section", (e) => cb(e.payload)),
};

/** What the dictation panel shows (Rust `PanelState`). */
export type PanelState =
  | { state: "hidden" }
  | { state: "recording"; mode: string; started_ms: number }
  | { state: "transcribing"; mode: string }
  | { state: "correcting"; mode: string }
  | { state: "pasted"; mode: string }
  | { state: "not_pasted"; mode: string; text: string }
  | {
      state: "error";
      mode: string;
      message: string;
      retry: boolean;
      raw: boolean;
      settings: string | null;
    };

export const dictationPanel = {
  snapshot: () => invoke<PanelState>("panel_snapshot"),
  onState: (cb: (s: PanelState) => void): Promise<UnlistenFn> =>
    listen<PanelState>("panel:state", (e) => cb(e.payload)),
  cancel: () => invoke("cancel_dictation"),
  retry: () => invoke("retry_dictation"),
  pasteRaw: () => invoke("paste_raw"),
  copyRaw: () => invoke("copy_raw"),
  copyNotPasted: () => invoke("copy_not_pasted"),
  editNotPasted: () => invoke("edit_not_pasted"),
  settings: (section: string) => invoke("panel_settings", { section }),
};

/** One line of ~/Hutarka/dictations (Rust `DictationRecord`). */
export interface DictationRecord {
  ts: string;
  kind: string;
  status: "ok" | "error";
  mode: string;
  language: Lang;
  raw: string;
  text: string;
  model: string;
  llm_model: string | null;
  rec_ms: number;
  asr_ms: number;
  llm_ms: number | null;
  stop_to_paste_ms: number;
  model_was_loaded: boolean;
  error: string | null;
}

/** One line of ~/Hutarka/lookups (Rust `LookupEntry`). */
export interface LookupEntry {
  ts: string;
  mode: "text" | "word" | "explain" | "check";
  to: Lang;
  text: string;
  result: string;
  model: string;
  ms: number;
}

export const history = {
  /** Newest first: `skip` newest left out, then up to `limit`. */
  list: (skip: number, limit: number) =>
    invoke<DictationRecord[]>("history_list", { skip, limit }),
  /** Translator lookups, newest first. */
  lookups: (skip: number, limit: number) =>
    invoke<LookupEntry[]>("history_lookups", { skip, limit }),
  copy: (text: string) => invoke("history_copy", { text }),
  onReload: (cb: () => void): Promise<UnlistenFn> =>
    listen("history:reload", () => cb()),
};

/** One meeting folder in History › Meetings (Rust `MeetingRow`). */
export interface MeetingRow {
  name: string | null;
  transcribed: boolean;
  transcriptLines: number;
  transcribing: boolean;
  folder: string;
  /** The longer audio file; null while recording or unreadable. */
  durationMs: number | null;
  /** It has a live transcript. */
  live: boolean;
  /** Lines a reader sees (echo left out). */
  lines: number;
  recording: boolean;
}

export const meetings = {
  /** Every meeting, newest first. */
  list: () => invoke<MeetingRow[]>("meeting_list"),
  onRenamed: (cb: () => void) => listen("meeting:renamed", cb),
  copy: (folder: string) => invoke("meeting_copy", { folder }),
  /** Save panel, then a Markdown file; false when cancelled. */
  exportMd: (folder: string) => invoke<boolean>("meeting_export", { folder }),
  /** Shows the meeting in the Live window. */
  open: (folder: string) => invoke("meeting_open", { folder }),
  reveal: (folder: string) => invoke("meeting_reveal", { folder }),
  /** Asks, then moves the meeting to the Trash. */
  remove: (folder: string) => invoke<void>("meeting_delete", { folder }),
};

/** One row of a meeting's live.jsonl. */
export type LiveLine = {
  n: number;
  start_ms: number;
  end_ms: number;
  track: "me" | "them";
  speaker: string;
  voice?: number;
  kind: string;
  text: string;
  /** The other side's voice picked up by the mic: hidden. */
  echo?: boolean;
};

export type TranscriptSource = "transcript" | "live";

export interface JobStatus {
  folder: string;
  kind: "transcribe" | "voices";
  state: "waiting" | "running" | "done" | "failed" | "cancelled";
  progress: { track: "me" | "them"; doneMs: number; totalMs: number } | null;
  error: string | null;
}

export const transcribe = {
  start: (folder: string, language: MeetingLanguage) =>
    invoke<void>("meeting_transcribe", { folder, language }),
  cancel: (folder: string) =>
    invoke<void>("meeting_transcribe_cancel", { folder }),
  findVoices: (folder: string) => invoke<void>("meeting_find_voices", { folder }),
  setVoiceName: (folder: string, voice: number, name: string) =>
    invoke<void>("meeting_set_voice_name", { folder, voice, name }),
  /** Joins a voice into another; without `into`, splits it off again. */
  mergeVoice: (folder: string, voice: number, into?: number) =>
    invoke<void>("meeting_merge_voice", { folder, voice, into: into ?? null }),
  onStatus: (cb: (job: JobStatus) => void) =>
    listen<JobStatus>("meeting:transcribe", (e) => cb(e.payload)),
};

export type LiveStatus = {
  name: string | null;
  /** What the meeting is about; sent to translation as context. */
  topic: string | null;
  /** Where the reader left off: the start of a line, in meeting time. */
  bookmarkMs: number | null;
  /** The language chosen when the meeting started, or changed since. */
  language: MeetingLanguage | null;
  mode: "audio" | "live";
  sources: TranscriptSource[];
  durationMs: number | null;
  job: JobStatus | null;
  voices: "found" | "none" | "no_model" | "parts" | "n/a";
  voiceError: string | null;
  /** Voices joined by hand: the voice (as text) and the one it became. */
  merged: Record<string, number>;
  /** Every voice of the meeting, whichever text is shown: what a voice can be merged into. */
  foundVoices: { voice: number; speaker: string }[];
  state: "recording" | "paused" | "ended";
  elapsedMs: number;
  /** Stop asked (from the window or the menu), the files not final yet. */
  stopping: boolean;
  /** The meeting folder's name; empty when there is none. */
  folder: string;
  error: string | null;
  /** While recording: the microphone is muted. */
  muted: boolean;
  /** While recording: the meeting stops by itself after five minutes of silence. */
  autostop: boolean;
  /** Auto-stop is in its last minute: milliseconds left. */
  stopsInMs: number | null;
};

export type LiveSnapshot = {
  lines: LiveLine[];
  status: LiveStatus;
  source: TranscriptSource;
  /** Saved translations of the shown source, by line number. */
  translations: Record<number, string>;
  /** Lines waiting or being translated. */
  translating: number[];
  /** Saved corrections of the shown source, by line number. */
  corrections: Record<number, string>;
  /** The meeting's correction, while one waits or runs. */
  correcting: CorrectionStatus | null;
};

export interface CorrectionStatus {
  folder: string;
  source: TranscriptSource;
  state: "waiting" | "running" | "done" | "failed" | "cancelled";
  /** Batches done of the total; the total is 0 until the lines are counted. */
  done: number;
  total: number;
  changed: number | null;
  error: string | null;
}

/** The LLM correction of a finished meeting's text. */
export const correct = {
  start: (folder: string, source: TranscriptSource) =>
    invoke<void>("meeting_correct", { folder, source }),
  cancel: (folder: string) => invoke<void>("meeting_correct_cancel", { folder }),
  onEvent: (f: (s: CorrectionStatus) => void): Promise<UnlistenFn> =>
    listen<CorrectionStatus>("meeting:correction", (e) => f(e.payload)),
};

export interface TranslationEvent {
  folder: string;
  source: TranscriptSource;
  to: Lang;
  n: number;
  state: "queued" | "done" | "error";
  text: string | null;
  error: string | null;
}

/** The meeting window's translation choices, as saved in settings. */
export type TranslateChoice = {
  on: boolean;
  auto: boolean;
  to: Lang;
  selection: Selection;
};

/** Translations of meeting lines. */
export const translate = {
  /** One line, before the lines Auto queued. */
  line: (folder: string, source: TranscriptSource, to: Lang, n: number) =>
    invoke<void>("meeting_translate", { folder, source, to, n }),
  /** Every line Auto translates that has no translation yet. */
  auto: (
    folder: string,
    source: TranscriptSource,
    to: Lang,
    selection: Selection,
  ) =>
    invoke<void>("meeting_translate_auto", { folder, source, to, selection }),
  onEvent: (f: (e: TranslationEvent) => void): Promise<UnlistenFn> =>
    listen<TranslationEvent>("meeting:translation", (e) => f(e.payload)),
};

/** The Live window. */
export const live = {
  snapshot: (source?: TranscriptSource) =>
    invoke<LiveSnapshot>("live_snapshot", { source }),
  /** Saves the Translate choices; Translate makes the window twice as wide. */
  setTranslate: (t: TranslateChoice) => invoke<void>("live_set_translate", t),
  /** Keeps the display awake while the meeting's sound plays. */
  keepAwake: (on: boolean) => invoke<void>("keep_awake", { on }),
  setName: (folder: string, name: string) =>
    invoke<void>("live_set_name", { folder, name }),
  setTopic: (folder: string, topic: string) =>
    invoke<void>("live_set_topic", { folder, topic }),
  setBookmark: (folder: string, ms: number) =>
    invoke<void>("live_set_bookmark", { folder, ms }),
  setPinned: (pinned: boolean) => invoke("live_set_pinned", { pinned }),
  copyAll: (folder: string, source: TranscriptSource, corrected: boolean) =>
    invoke("live_copy_all", { folder, source, corrected }),
  /** Save panel, then a Markdown file; false when cancelled. */
  exportMd: (folder: string, source: TranscriptSource, corrected: boolean) =>
    invoke<boolean>("live_export", { folder, source, corrected }),
  /** Pause or Resume the meeting, as in the menu. */
  pause: (paused: boolean) => invoke("live_pause", { paused }),
  /** Mute or unmute the microphone alone. */
  setMuted: (muted: boolean) => invoke("live_set_muted", { muted }),
  /** This meeting's Auto-stop, over the one in Settings. */
  setAutostop: (on: boolean) => invoke("live_set_autostop", { on }),
  /** Stop the meeting; the window hears `ended` once its files are done. */
  stop: () => invoke("live_stop"),
  onLine: (f: (line: LiveLine) => void): Promise<UnlistenFn> =>
    listen<LiveLine>("live:line", (e) => f(e.payload)),
  /** How loud each track is (0 to 1), 10 times a second while recording;
   * `at` is the meeting time in milliseconds. */
  onLevel: (
    f: (level: { me: number; them: number; at: number; folder: string }) => void,
  ): Promise<UnlistenFn> =>
    listen<{ me: number; them: number; at: number; folder: string }>(
      "live:level",
      (e) => f(e.payload),
    ),
  /** The meeting folder's full path and which tracks have a sound file. */
  sound: (folder: string) =>
    invoke<{ dir: string; me: boolean; them: boolean }>("meeting_sound", {
      folder,
    }),
  /** How loud each track was in every tenth of a second (0 to 255), read
   * from the saved audio: seconds for a long meeting. */
  waveform: (folder: string) =>
    invoke<{ me: number[]; them: number[] }>("meeting_waveform", { folder }),
  /** The address the window can play a file of a meeting from. */
  audioUrl: (path: string) => convertFileSrc(path),
  onStatus: (f: (status: LiveStatus) => void): Promise<UnlistenFn> =>
    listen<LiveStatus>("live:status", (e) => f(e.payload)),
  onReload: (f: (folder: string | null) => void): Promise<UnlistenFn> =>
    listen<string | null>("live:reload", (e) => f(e.payload)),
  /** The shown meeting's folder was renamed: same meeting, new folder name. */
  onMoved: (f: (from: string, to: string) => void): Promise<UnlistenFn> =>
    listen<[string, string]>("live:moved", (e) => f(...e.payload)),
};

/** For Settings, History and the meeting window (never the popup): a click
 * makes Hutarka the active app, so macOS window shortcuts (Fn-Ctrl-arrows)
 * act on this window and not on the app behind it. */
export function activateOnClick() {
  window.addEventListener(
    "mousedown",
    () => void invoke("window_clicked").catch(() => {}),
    { capture: true },
  );
}

/** From YouTube link… (Rust `youtube::ImportEvent`). */
export type ImportEvent =
  | { kind: "progress"; percent: number; title: string | null }
  | { kind: "done"; folder: string }
  | { kind: "failed"; error: string }
  | { kind: "cancelled" };

/** The import running now (Rust `youtube::ImportStatus`). */
export interface ImportStatus {
  url: string;
  title: string | null;
  percent: number;
}

export const youtube = {
  start: (url: string, language: MeetingLanguage) =>
    invoke("youtube_import", { url, language }),
  cancel: () => invoke("youtube_cancel"),
  status: () => invoke<ImportStatus | null>("youtube_status"),
  onEvent: (cb: (e: ImportEvent) => void): Promise<UnlistenFn> =>
    listen<ImportEvent>("import:event", (e) => cb(e.payload)),
};
