import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  correct,
  type CorrectionStatus,
  transcribe,
  translate,
  type TranscriptSource,
  type TranslationEvent,
  type TranslateChoice,
  type Lang,
  LANG_NAMES,
  live,
  meetings,
  settings,
  speech,
  type LiveLine,
  type LiveStatus,
  type MeetingLanguage,
  type ModelInfo,
} from "@/lib/api";
import { Icon, IconButton, ToggleButton } from "@/lib/icons";
import { Player, type PlayerHandle } from "./Player";
import { paragraphs } from "./paragraphs";

/** Meeting language choices and their models (Rust `meeting::live_model`). */
/** "Chunk every": the longest piece of nonstop speech read at once. */
const CUTS = [4, 6, 10, 15];

const LANGUAGES: { value: MeetingLanguage; label: string; model: string }[] = [
  { value: "auto", label: "Auto", model: "parakeet-ultra" },
  { value: "russian", label: "Russian", model: "gigaam-v3-e2e-ctc" },
];

/** `1:05`, or `1:02:05` past an hour (as the menu shows meeting time). */
function clock(ms: number): string {
  const s = Math.floor(ms / 1000);
  const h = Math.floor(s / 3600);
  const m = Math.floor(s / 60) % 60;
  const sec = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
}

/** Scrolled to within this many pixels of the end: new lines keep it there. */
const AT_END_PX = 24;
/** How long the list leaves the cursor alone after the user scrolled it. */
const FOLLOW_IDLE_MS = 10_000;
/** The list follows the cursor when fewer rows than this are below it... */
const FOLLOW_BELOW = 3;
/** ...and puts it this many rows below the top of the window. */
const FOLLOW_ABOVE = 2;

/** A line's translation as the window knows it. */
type Translation = {
  state: TranslationEvent["state"];
  text?: string | null;
  error?: string | null;
};

/** The text sizes of the list, as a share of the usual one: the lines' text
 * (13 px) from 10 to 22 px, a step of 1 px (about 8%). Not saved: every
 * opened meeting starts at the usual size (index `TEXT_USUAL`). */
const TEXT_SCALES = Array.from({ length: 13 }, (_, i) => (10 + i) / 13);
const TEXT_USUAL = 3;
/** A size in px that follows the list's text size (`--text-scale`). */
const scaled = (px: number) => `calc(${px}px * var(--text-scale, 1))`;

function TranslationCell({ cell }: { cell: Translation | undefined }) {
  const failed = cell?.state === "error";
  return (
    <div className="px-4 py-1.5 leading-snug">
      <div
        className="selectable min-w-0 whitespace-pre-wrap"
        role={failed ? "alert" : undefined}
        style={{
          color:
            cell?.state === "done"
              ? "var(--fg)"
              : failed
                ? "var(--warn)"
                : cell?.state === "queued"
                  ? "var(--accent)"
                  : "var(--muted)",
          fontSize: scaled(failed ? 12 : 13),
        }}
      >
        {cell?.state === "done"
          ? cell.text
          : cell?.state === "queued"
            ? "…"
            : failed
              ? cell.error
              : ""}
      </div>
    </div>
  );
}

/** One translation for a row that may hold several lines (a paragraph): done
 * when every line is, else queued, failed or what is there so far. */
function combine(cells: (Translation | undefined)[]): Translation | undefined {
  // One line: its own cell, the same object while it does not change (rows
  // redraw only when their props change).
  if (cells.length === 1) return cells[0];
  const done = cells.filter((c) => c?.state === "done");
  if (done.length === cells.length)
    return {
      state: "done",
      text: done.map((c) => c?.text ?? "").join(" "),
    };
  if (cells.some((c) => c?.state === "queued")) return { state: "queued" };
  const failed = cells.find((c) => c?.state === "error");
  if (failed) return failed;
  return done.length > 0
    ? { state: "done", text: done.map((c) => c?.text ?? "").join(" ") }
    : undefined;
}

/**
 * The translate button of a line, in its own cell: it works with the
 * translation column hidden too. In the brand color once the line has a
 * translation; without the column, hovering it shows that translation.
 */
function TranslateButton({
  cell,
  onTranslate,
  tip,
}: {
  cell: Translation | undefined;
  onTranslate: () => void;
  /** Show the translation in a popover on hover (the column is hidden). */
  tip: boolean;
}) {
  const button = useRef<HTMLButtonElement>(null);
  const [hover, setHover] = useState(false);
  const [at, setAt] = useState<{ right: number; top: number; up: boolean } | null>(
    null,
  );
  const failed = cell?.state === "error";
  const done = cell?.state === "done";
  const queued = cell?.state === "queued";
  const label = failed
    ? "Retry"
    : done
      ? "Translate again"
      : queued
        ? "Translating…"
        : "Translate this line";
  const shows = tip && (done || failed);
  const text = done ? cell.text : failed ? cell.error : null;
  // The pointer may already rest on the button when the translation lands
  // (the click started it): the popover then appears at that moment.
  useLayoutEffect(() => {
    const r = button.current?.getBoundingClientRect();
    if (!hover || !shows || !r) {
      setAt(null);
      return;
    }
    setAt({
      right: Math.max(8, window.innerWidth - r.right),
      top: r.bottom + 4,
      up: r.bottom > window.innerHeight * 0.6,
    });
  }, [hover, shows, text]);
  return (
    <>
      <button
        ref={button}
        type="button"
        onClick={onTranslate}
        onMouseEnter={() => setHover(true)}
        onMouseLeave={() => setHover(false)}
        className={`flex h-5 w-5 shrink-0 items-center justify-center self-start rounded hover:opacity-100 ${
          done || queued || failed ? "" : "opacity-60"
        } ${queued ? "animate-pulse" : ""}`}
        style={{
          color: failed
            ? "var(--warn)"
            : done || queued
              ? "var(--accent)"
              : "var(--fg-2)",
        }}
        title={shows ? undefined : label}
        aria-label={label}
      >
        <Icon name={failed ? "retry" : "translate"} />
      </button>
      {shows && at && text && (
        <div
          role="tooltip"
          className="selectable pointer-events-none fixed z-30 max-w-[22rem] whitespace-pre-wrap rounded-md border px-3 py-2 text-[13px] leading-snug shadow-lg"
          style={{
            right: at.right,
            ...(at.up
              ? { bottom: window.innerHeight - at.top + 28 }
              : { top: at.top }),
            background: "var(--bg-solid)",
            borderColor: "var(--line)",
            color: failed ? "var(--warn)" : "var(--fg)",
            fontSize: failed ? 12 : undefined,
          }}
        >
          {text}
        </div>
      )}
    </>
  );
}

/** A voice the lines show, with the label they give it. */
type VoiceChoice = { voice: number; speaker: string };

function VoiceLabel({
  folder,
  voice,
  speaker,
  others,
  joined,
  editable,
}: {
  folder: string;
  voice: number;
  speaker: string;
  /** False while the meeting records: names and merges are saved after Stop. */
  editable: boolean;
  /** The other voices of the meeting: this one can be merged into them. */
  others: VoiceChoice[];
  /** Voices merged into this one by hand: they can be split off again. */
  joined: number[];
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  // Voice 0 is Them: the other side's lines no found voice claims.
  const plain = voice === 0 ? "Them" : `Voice ${voice}`;
  const save = (name: string) => {
    setSaving(true);
    setError("");
    transcribe.setVoiceName(folder, voice, name)
      .then(() => setDraft(null))
      .catch((e) => setError(String(e)))
      .finally(() => setSaving(false));
  };
  const merge = (into?: number, from = voice) => {
    setSaving(true);
    setError("");
    transcribe
      .mergeVoice(folder, from, into)
      .then(() => setDraft(null))
      .catch((e) => setError(String(e)))
      .finally(() => setSaving(false));
  };
  const pick = "w-full rounded border px-1 font-normal";
  const pickStyle = { background: "var(--field)", borderColor: "var(--border)" };
  if (draft !== null)
    return (
      <form
        onSubmit={(e) => { e.preventDefault(); save(draft); }}
        // A click (or Tab) outside lets the edit go, like Esc; not the move
        // between the field and the two lists, nor the window losing focus.
        onBlur={(e) => {
          if (saving || !document.hasFocus()) return;
          if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
          setDraft(null);
          setError("");
        }}
      >
        <input
          autoFocus
          aria-label={`Name for ${plain}`}
          title="Enter to save, Esc or a click outside to cancel"
          placeholder={plain}
          className="w-full rounded border px-1 font-normal"
          style={{ background: "var(--field)", borderColor: "var(--border)" }}
          value={draft}
          readOnly={saving}
          onChange={(e) => setDraft(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Escape" && !saving) {
              e.stopPropagation();
              setDraft(null);
              setError("");
            }
          }}
        />
        {others.length > 0 && (
          <select
            aria-label={`Merge ${speaker} into another voice`}
            title="Same person as another voice: its lines move there"
            className={`${pick} mt-1`}
            style={pickStyle}
            disabled={saving}
            value=""
            onChange={(e) => e.target.value && merge(Number(e.target.value))}
          >
            <option value="">Merge into…</option>
            {others.map((o) => (
              <option key={o.voice} value={o.voice}>
                {o.speaker}
              </option>
            ))}
          </select>
        )}
        {joined.length > 0 && (
          <select
            aria-label={`Split a voice off ${speaker}`}
            title="Give a merged voice its own label again"
            className={`${pick} mt-1`}
            style={pickStyle}
            disabled={saving}
            value=""
            onChange={(e) => e.target.value && merge(undefined, Number(e.target.value))}
          >
            <option value="">Split off…</option>
            {joined.map((v) => (
              <option key={v} value={v}>
                {v === 0 ? "Them" : `Voice ${v}`}
              </option>
            ))}
          </select>
        )}
        {error && <span role="alert" style={{ color: "var(--warn)" }}>{error}</span>}
      </form>
    );
  if (!editable) return <span>{speaker}</span>;
  return (
    <button
      type="button"
      title={`Rename ${speaker}`}
      aria-label={`Rename ${speaker}`}
      onClick={() => setDraft(speaker === plain ? "" : speaker)}
      className="max-w-full break-words text-left hover:underline"
    >
      {speaker}
    </button>
  );
}

/** The light outline of the line the user clicked: its cell, or with a
 * translation one box around both cells, so the divider is not outlined. */
const PICKED = {
  outline: "1px solid color-mix(in srgb, var(--accent) 50%, transparent)",
  outlineOffset: -1,
} as const;

/** The bookmark: a small filled triangle pointing at the line's time, centered
 * in the empty space between the row's left edge and the time (the negative
 * margin takes in the row's 16 px padding). */
function BookmarkSlot({ playing }: { playing: boolean }) {
  return (
    <span className="-ml-4 flex flex-1 items-center justify-center">
      <BookmarkMark playing={playing} />
    </span>
  );
}

function BookmarkMark({ playing }: { playing: boolean }) {
  // Filled while the sound plays, an outline while it rests.
  return (
    <svg
      width="7"
      height="9"
      viewBox="0 0 7 9"
      fill={playing ? "var(--accent)" : "none"}
      stroke="var(--accent)"
      strokeWidth="1.2"
      strokeLinejoin="round"
      role="img"
      aria-label="Bookmark: where you left off"
      className="shrink-0"
    >
      <title>Bookmark: where you left off</title>
      <path d="M0.9 0.9 6 4.5 0.9 8.1z" />
    </svg>
  );
}

const NO_MERGES: Record<string, number> = {};
const NO_VOICES: VoiceChoice[] = [];

/** A row redraws only when its props change: the cursor moves ten times a
 * second while the sound plays, and a long meeting has thousands of rows. */
const Row = memo(RowView);

function RowView({
  line,
  folder,
  voices,
  merged,
  editable,
  mark,
  picked,
  bookmarked,
  translation,
  onTranslate,
  tip,
  onMark,
}: {
  line: LiveLine;
  folder: string;
  /** Every voice the lines show. */
  voices: VoiceChoice[];
  /** Voices merged by hand: the voice (as text) and the one it became. */
  merged: Record<string, number>;
  /** Voices can be renamed and merged: not while the meeting records. */
  editable: boolean;
  /** The sound's cursor is on this line: playing, or resting there. */
  mark: "playing" | "cursor" | null;
  /** The user clicked this line: a light outline. */
  picked: boolean;
  /** The reader's bookmark is on this line. */
  bookmarked: boolean;
  /** The line's translation as the window knows it. */
  translation: Translation | undefined;
  /** Called with this row's line; one function for every row. */
  onTranslate: (line: LiveLine) => void;
  /** Hovering the translate button shows the translation (column hidden). */
  tip: boolean;
  /** Missing while the meeting records: no bookmark and no sound then. */
  onMark?: (ms: number, n: number) => void;
}) {
  const me = line.track === "me";
  const playing = mark === "playing";
  return (
    <div
      data-row={line.n}
      className="flex min-w-0 gap-2 px-4 py-1.5 leading-snug"
      style={{
        ...(mark
          ? {
              background: playing
                ? "var(--accent-soft)"
                : "color-mix(in srgb, var(--accent-soft) 45%, transparent)",
            }
          : {}),
        ...(picked ? PICKED : {}),
      }}
    >
      {onMark ? (
        <button
          type="button"
          title="Bookmark here (double-click the text to play from here)"
          aria-label={`Bookmark ${clock(line.start_ms)}`}
          onClick={() => onMark(line.start_ms, line.n)}
          className="flex shrink-0 items-center justify-end self-start pt-px tabular-nums hover:underline"
          style={{
            color: playing ? "var(--accent)" : "var(--muted)",
            width: scaled(48),
            fontSize: scaled(11),
          }}
        >
          {bookmarked && <BookmarkSlot playing={playing} />}
          {clock(line.start_ms)}
        </button>
      ) : (
        <span
          className="flex shrink-0 items-center justify-end self-start pt-px tabular-nums"
          style={{ color: "var(--muted)", width: scaled(48), fontSize: scaled(11) }}
        >
          {bookmarked && <BookmarkSlot playing={playing} />}
          {clock(line.start_ms)}
        </span>
      )}
      <div
        className="shrink-0 break-words pt-px font-semibold"
        style={{
          // As wide as the longest name shown (`--name-chars`, in this
          // column's own `ch`), wider only while a name is edited.
          minWidth: "calc(var(--name-chars, 6) * 1ch)",
          maxWidth: "max(calc(var(--name-chars, 6) * 1ch), 10rem)",
          fontSize: scaled(11),
          color: me
            ? "var(--accent)"
            : line.voice === undefined
              ? "var(--fg-2)"
              : `var(--voice-${((line.voice - 1) % 4) + 1})`,
        }}
      >
        {me ? line.speaker : (
          <VoiceLabel
            key={`${folder}:${line.voice ?? 0}:${line.speaker}`}
            folder={folder}
            voice={line.voice ?? 0}
            speaker={line.speaker}
            editable={editable}
            others={voices.filter((v) => v.voice !== line.voice)}
            joined={Object.entries(merged)
              .filter(([, into]) => into === line.voice)
              .map(([from]) => Number(from))}
          />
        )}
      </div>
      <div
        className="selectable min-w-0 flex-1 whitespace-pre-wrap"
        style={{ color: "var(--fg)", fontSize: scaled(13) }}
      >
        {line.text}
      </div>
      <TranslateButton cell={translation} onTranslate={() => onTranslate(line)} tip={tip} />
    </div>
  );
}

/**
 * A row of `.tool`s that wraps and is centered: the rule at the left edge of a
 * tool must show only between two tools of one line, so the first tool of
 * every line is marked (`line-start`) and its rule hidden. Measured again
 * when the row or a tool changes size, or tools come and go.
 */
function useLineStarts() {
  const cleanup = useRef<(() => void) | null>(null);
  return useCallback((root: HTMLElement | null) => {
    cleanup.current?.();
    cleanup.current = null;
    if (!root) return;
    const tools = () =>
      Array.from(root.querySelectorAll<HTMLElement>(":scope > .tool"));
    const mark = () => {
      let top: number | null = null;
      for (const el of tools()) {
        // The first tool of every line, the row's first too, has no rule:
        // nothing stands before it on its line.
        el.classList.toggle("line-start", top === null || el.offsetTop !== top);
        top = el.offsetTop;
      }
    };
    const sizes = new ResizeObserver(mark);
    const watch = () => {
      sizes.disconnect();
      sizes.observe(root);
      for (const el of tools()) sizes.observe(el);
    };
    const members = new MutationObserver(watch);
    members.observe(root, { childList: true });
    watch();
    mark();
    cleanup.current = () => {
      sizes.disconnect();
      members.disconnect();
    };
  }, []);
}

/**
 * The meeting's own fields in one panel under the pencil: its name and its
 * context (typed here) and whatever settings the window passes as children
 * (language, Chunk every). `commit` is filled with "save what was typed, and
 * close the panel when the saving worked": what Enter, the pencil and a click
 * outside do; a refused value stays in its field with the reason.
 */
function MeetingPanel({
  folder,
  name,
  topic,
  commit,
  onClose,
  children,
}: {
  folder: string;
  name: string | null;
  topic: string | null;
  commit: React.MutableRefObject<(() => void) | null>;
  onClose: () => void;
  children: React.ReactNode;
}) {
  const [nameDraft, setNameDraft] = useState(name ?? "");
  const [topicDraft, setTopicDraft] = useState(topic ?? "");
  const [error, setError] = useState("");
  // Saved here, or changed elsewhere: the fields say so.
  useEffect(() => setNameDraft(name ?? ""), [name]);
  useEffect(() => setTopicDraft(topic ?? ""), [topic]);
  const save = async (): Promise<boolean> => {
    try {
      // The context first: a new name moves the meeting's folder.
      if (topicDraft.trim() !== (topic ?? ""))
        await live.setTopic(folder, topicDraft);
      if (nameDraft.trim() !== (name ?? ""))
        await live.setName(folder, nameDraft);
      setError("");
      return true;
    } catch (e) {
      setError(String(e));
      return false;
    }
  };
  useEffect(() => {
    commit.current = () => {
      void save().then((ok) => ok && onClose());
    };
    return () => {
      commit.current = null;
    };
  });
  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === "Enter" && !e.nativeEvent.isComposing) commit.current?.();
  };
  const field =
    "inline-field w-full rounded px-2 py-1 text-[12px] disabled:opacity-50";
  return (
    <div className="flex flex-col gap-2 text-[12px]">
      <label className="flex flex-col gap-0.5">
        Name
        <input
          aria-label="Meeting name"
          placeholder="Name this meeting"
          title="Also the window's title and the meeting's folder"
          value={nameDraft}
          autoFocus
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          className={field}
          onChange={(e) => {
            setNameDraft(e.target.value);
            setError("");
          }}
          onKeyDown={onKeyDown}
        />
      </label>
      <label className="flex flex-col gap-0.5">
        Context
        <input
          aria-label="Meeting context"
          placeholder="What is it about? Helps translation with names and terms"
          title="Sent with each line to the translation; lines already translated stay as they are"
          maxLength={300}
          value={topicDraft}
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          className={field}
          onChange={(e) => {
            setTopicDraft(e.target.value);
            setError("");
          }}
          onKeyDown={onKeyDown}
        />
      </label>
      {children}
      {error && (
        <div
          role="alert"
          className="text-[12px]"
          style={{ color: "var(--warn)" }}
        >
          {error}
        </div>
      )}
    </div>
  );
}

export function Live() {
  const [source, setSource] = useState<TranscriptSource>("live");
  const [runChoice, setRunChoice] = useState<{
    folder: string;
    language: MeetingLanguage;
  } | null>(null);
  const generation = useRef(0);
  const [lines, setLines] = useState<LiveLine[]>([]);
  const [status, setStatus] = useState<LiveStatus | null>(null);
  const [error, setError] = useState("");
  // The corrections of the shown text, the pass running now, and whether the
  // lines show the corrected text.
  const [corrections, setCorrections] = useState<Record<number, string>>({});
  const [correction, setCorrection] = useState<CorrectionStatus | null>(null);
  const [showFixed, setShowFixed] = useState(true);
  // Whether one speaker's consecutive lines are shown as paragraphs. Unless
  // the user chose, they are while the corrected text shows.
  const [joinPref, setJoinPref] = useState<boolean | null>(null);
  // Batches of the running pass already shown.
  const fixedBatches = useRef(0);
  const [pinned, setPinned] = useState(false);
  const [copied, setCopied] = useState(false);
  const [exported, setExported] = useState(false);
  const [atEnd, setAtEnd] = useState(true);
  // Counts the meetings opened for reading: each starts at its beginning.
  const [opened, setOpened] = useState(0);
  const [language, setLanguage] = useState<MeetingLanguage | null>(null);
  const [cut, setCut] = useState<number | null>(null);
  // The line the user clicked (meeting, text and line number), outlined in
  // its cell and in the translation's.
  const [pickedKey, setPickedKey] = useState<string | null>(null);
  // The pencil's panel (name, context, language, Chunk every): it floats over
  // the window, so nothing moves. A click outside it saves and puts it away
  // (it stays, with the reason, when a value is refused); Esc puts it away
  // without saving.
  const [panelOpen, setPanelOpen] = useState(false);
  const panelBox = useRef<HTMLDivElement>(null);
  const commitPanel = useRef<(() => void) | null>(null);
  useEffect(() => {
    if (!panelOpen) return;
    const away = (e: MouseEvent) => {
      if (panelBox.current?.contains(e.target as Node)) return;
      if (commitPanel.current) commitPanel.current();
      else setPanelOpen(false);
    };
    const esc = (e: KeyboardEvent) => {
      if (e.key === "Escape") setPanelOpen(false);
    };
    window.addEventListener("mousedown", away);
    window.addEventListener("keydown", esc);
    return () => {
      window.removeEventListener("mousedown", away);
      window.removeEventListener("keydown", esc);
    };
  }, [panelOpen]);
  const lineStarts = useLineStarts();
  const player = useRef<PlayerHandle>(null);
  // The sound's cursor: where it is (the line is found in the text shown, so
  // another source or a regrouping cannot leave a stale one), whether the
  // sound plays (else it just rests there), and how many times the user moved
  // it or pressed play.
  const [cursor, setCursor] = useState({ ms: 0, playing: false, jumps: 0 });
  // The bookmark (the start of a line, in meeting time): follows the line that
  // plays, is saved a moment after it moves, and is where an opened meeting
  // puts the cursor.
  const [bookmark, setBookmark] = useState<number | null>(null);
  // The text size of the list: only for as long as the meeting is open.
  const [textSize, setTextSize] = useState(TEXT_USUAL);
  const savedBookmark = useRef<{ folder: string; ms: number | null }>({
    folder: "",
    ms: null,
  });
  const restoreAt = useRef<number | null>(null);
  // Follow the cursor by scrolling, except while the user scrolls by hand and
  // for FOLLOW_IDLE_MS after the last time; a seek or a play brings it back at
  // once.
  const userAt = useRef(0);
  // Until when a scroll is the window's own (the following), not the user's.
  const ownScroll = useRef(0);
  // Until when a move of the cursor must not scroll: the user just selected
  // text, and the text stays where it is.
  const stayUntil = useRef(0);
  // Where the selection that last moved the sound started: a click on that
  // selected text ends on mouseup with it still there, and is not a new one.
  const seekedAt = useRef<{ node: Node; offset: number } | null>(null);
  const onCursor = useCallback((ms: number, playing: boolean, jump: boolean) => {
    if (jump) userAt.current = 0;
    setCursor((c) => ({ ms, playing, jumps: c.jumps + (jump ? 1 : 0) }));
  }, []);
  // Playing the sound keeps the display awake: nobody touches the trackpad
  // while listening. Let go on pause, and when the window goes.
  const playingNow = cursor.playing;
  useEffect(() => {
    if (!playingNow) return;
    live.keepAwake(true).catch(() => {});
    return () => {
      live.keepAwake(false).catch(() => {});
    };
  }, [playingNow]);
    // Whether the sound strips show. Unless the user chose, they are folded
  // while a live transcript records and shown everywhere else.
  const [soundPref, setSoundPref] = useState<boolean | null>(() => {
    try {
      const v = localStorage.getItem("live-sound");
      return v === "1" ? true : v === "0" ? false : null;
    } catch {
      return null;
    }
  });
  const toggleSound = (next: boolean) => {
    setSoundPref(next);
    try {
      localStorage.setItem("live-sound", next ? "1" : "0");
    } catch {
      /* the choice just is not remembered */
    }
  };
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [stopping, setStopping] = useState(false);
  const [now, setNow] = useState(Date.now());
  const [choice, setChoice] = useState<TranslateChoice>({
    on: false,
    auto: false,
    to: "ru",
    selection: "essential",
  });
  const translateOn = choice.on;
  const autoOn = choice.auto;
  // The language shown, for events that arrive between renders.
  const shownTo = useRef<Lang>("ru");
  const [translations, setTranslations] = useState<Record<number, Translation>>(
    {},
  );
  // The source shown, for events that arrive between renders.
  const shownSource = useRef<TranscriptSource>("live");
  // When the status arrived, so the clock can run on between updates.
  const statusAt = useRef(Date.now());
  const folder = useRef<string | null>(null);
  const incomingFolder = useRef<string | null>(null);
  // The folder the shown meeting had before its last rename: the player
  // goes on with the same sound under the new name.
  const movedFrom = useRef<string | null>(null);
  // Preserve a source switch that is still loading when a job event arrives.
  const requested = useRef<TranscriptSource | undefined>(undefined);
  const liveShown = useRef(false);
  // Lines that came while a snapshot was on its way: merged into it.
  const pending = useRef<LiveLine[] | null>(null);
  const scroller = useRef<HTMLDivElement>(null);

  const load = useCallback((source?: TranscriptSource) => {
    requested.current = source;
    const id = ++generation.current;
    pending.current = [];
    live
      .snapshot(source)
      .then((s) => {
        if (id !== generation.current) return;
        setSource(s.source);
        shownSource.current = s.source;
        requested.current = s.source;
        const known: Record<number, Translation> = {};
        for (const [n, text] of Object.entries(s.translations))
          known[Number(n)] = { state: "done", text };
        for (const n of s.translating) known[n] = { state: "queued" };
        setTranslations(known);
        setCorrections(s.corrections);
        // A pass that failed keeps its message through the reload that shows
        // what it did save.
        setCorrection((prev) =>
          s.correcting ??
          (prev?.state === "failed" && prev.folder === s.status.folder
            ? prev
            : null),
        );
        const early = pending.current ?? [];
        pending.current = null;
        const another = folder.current !== s.status.folder;
        folder.current = s.status.folder;
        incomingFolder.current = null;
        liveShown.current =
          s.status.mode === "live" &&
          s.status.state !== "ended" &&
          s.source === "live";
        // A meeting that is over is read from its beginning; one that is
        // recording follows its end.
        if (another && !liveShown.current) {
          setAtEnd(false);
          setOpened((n) => n + 1);
        }
        if (another) {
          // The cursor still holds the previous meeting's sound until the
          // player resets: its playing line must not become this bookmark.
          setCursor((c) => ({ ms: 0, playing: false, jumps: c.jumps }));
          movedFrom.current = null;
          setTextSize(TEXT_USUAL);
          const at = s.status.bookmarkMs ?? null;
          savedBookmark.current = { folder: s.status.folder, ms: at };
          restoreAt.current = liveShown.current ? null : at;
          setBookmark(at);
        }
        statusAt.current = Date.now();
        setStatus(s.status);
        // Live lines are those of the live meeting: kept only when it is shown.
        const more = liveShown.current
          ? early.filter((l) => !s.lines.some((k) => k.n === l.n))
          : [];
        setLines([...s.lines, ...more]);
        setError("");
      })
      .catch((e) => {
        if (id !== generation.current) return;
        pending.current = null;
        setError(String(e));
      });
  }, []);

  useEffect(() => {
    // Lines of the live meeting only: not while an older one is open.
    const offLine = live.onLine((line) => {
      if (pending.current) {
        pending.current.push(line);
        return;
      }
      if (!liveShown.current) return;
      setLines((prev) =>
        prev.some((l) => l.n === line.n) ? prev : [...prev, line],
      );
    });
    // Listening first, so no line falls between the snapshot and the listener.

    const offStatus = live.onStatus((s) => {
      // Another meeting: its own lines.
      if (s.folder !== folder.current || incomingFolder.current !== null) {
        if (s.folder !== incomingFolder.current) {
          incomingFolder.current = s.folder;
          load();
        }
        return;
      }
      liveShown.current = s.mode === "live" && s.state !== "ended";
      statusAt.current = Date.now();
      setStatus(s);
    });
    const offMoved = live.onMoved((from, to) => {
      if (from !== folder.current || incomingFolder.current !== null) return;
      movedFrom.current = from;
      folder.current = to;
      if (savedBookmark.current.folder === from)
        savedBookmark.current = { ...savedBookmark.current, folder: to };
    });
    const offReload = live.onReload((renamedVoiceIn) => {
      if (!renamedVoiceIn) load();
      else if (renamedVoiceIn === (incomingFolder.current ?? folder.current)) load(requested.current);
    });
    const offModels = speech.onModelsChanged(() => {
      speech.models().then(setModels).catch((e) => setError(String(e)));
      load(requested.current);
    });
    const offJob = transcribe.onStatus((job) => {
      if (job.folder !== (incomingFolder.current ?? folder.current)) return;
      if (job.state === "done") {
        load(job.kind === "transcribe" ? "transcript" : requested.current);
        return;
      }
      if (job.state === "failed" || job.state === "cancelled" || job.state === "waiting") {
        if (job.kind === "voices" || job.state !== "failed") {
          load(requested.current);
          return;
        }
        setError(job.error || "Transcription failed");
      }
      if (pending.current && job.state === "running") {
        load(requested.current);
      } else {
        setStatus((s) => (s && s.folder === job.folder ? { ...s, job } : s));
      }
    });
    const offTranslation = translate.onEvent((e) => {
      if (
        e.folder !== folder.current ||
        e.source !== shownSource.current ||
        e.to !== shownTo.current
      )
        return;
      setTranslations((prev) => ({
        ...prev,
        [e.n]: { state: e.state, text: e.text, error: e.error },
      }));
      // A key that is missing or refused stops every line, and Auto with
      // them: say so once for the window, not only on one line.
      if (e.state === "error" && e.error?.includes("API key"))
        setError(`Translation stopped. ${e.error}`);
      else if (e.state === "done")
        setError((m) => (m.startsWith("Translation stopped.") ? "" : m));
    });
    const offCorrection = correct.onEvent((c) => {
      if (c.folder !== (incomingFolder.current ?? folder.current)) return;
      setCorrection(c);
      // What was corrected, also by a pass that failed or was cancelled; and
      // after every batch, so the window says what Copy and Export will.
      const batchDone = c.state === "running" && c.done > fixedBatches.current;
      fixedBatches.current = c.state === "running" ? c.done : 0;
      if (
        c.state === "done" ||
        c.state === "failed" ||
        c.state === "cancelled" ||
        (batchDone && c.source === shownSource.current)
      )
        load(requested.current);
    });
    let active = true;
    Promise.all([
      offJob,
      offLine,
      offStatus,
      offMoved,
      offReload,
      offTranslation,
      offModels,
      offCorrection,
    ]).then(
      () => {
        if (active) load();
      },
    );
    return () => {
      active = false;
      generation.current++;
      offJob.then((f) => f());
      offLine.then((f) => f());
      offStatus.then((f) => f());
      offMoved.then((f) => f());
      offReload.then((f) => f());
      offModels.then((f) => f());
      offTranslation.then((f) => f());
      offCorrection.then((f) => f());
    };
  }, [load]);

  // The language and models can change in Settings: read them again on focus.
  useEffect(() => {
    const read = () => {
      settings.get().then((s) => {
        setLanguage(s.meeting_language);
        setCut(s.live_cut_s);
        shownTo.current = s.meeting_translate_to;
        setChoice({
          on: s.meeting_translate,
          auto: s.meeting_translate_auto,
          to: s.meeting_translate_to,
          selection: s.meeting_translate_selection,
        });
      });
      speech.models().then(setModels);
    };
    read();
    window.addEventListener("focus", read);
    return () => window.removeEventListener("focus", read);
  }, []);

  useEffect(() => {
    if (status?.state !== "recording" && status?.state !== "paused")
      setStopping(false);
  }, [status?.state]);

  useEffect(() => {
    if (status?.state !== "recording") return;
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, [status?.state]);

  // Kept between renders: the sound's cursor re-renders ten times a second.
  const shown = useMemo(
    () =>
      lines
        .filter((l) => !l.echo)
        .sort((a, b) => a.start_ms - b.start_ms || a.n - b.n),
    [lines],
  );
  const liveNow = status?.state === "recording" || status?.state === "paused";
  const hasFixes = Object.keys(corrections).length > 0;
  // What the lines say: corrected where there is a correction and it is on.
  const view = useMemo(
    () =>
      showFixed && hasFixes
        ? shown.map((l) =>
            corrections[l.n] === undefined ? l : { ...l, text: corrections[l.n] },
          )
        : shown,
    [shown, corrections, showFixed, hasFixes],
  );
  // Every voice of the meeting, whichever text is shown, for Merge into.
  const voiceChoices: VoiceChoice[] = status?.foundVoices ?? NO_VOICES;
  // Paragraphs read better: one speaker's consecutive lines run together
  // (not with translation, which goes line by line).
  const joined = joinPref ?? (showFixed && hasFixes);
  const asParagraphs = joined && !translateOn && !liveNow;
  const rows: (LiveLine & {
    members?: number[];
    parts?: { at: number; ms: number }[];
  })[] = useMemo(
    () => (asParagraphs ? paragraphs(view) : view),
    [asParagraphs, view],
  );
  // The line at the cursor: none at the very start of a meeting.
  // Lines of the two sides overlap ("Okay." said over the end of a long
  // phrase): the cursor stays on the first line still running, so a short
  // reply does not take it for the rest of that phrase. Between lines it is
  // on the last one started.
  let cursorLine: number | null = null;
  if (cursor.playing || cursor.ms > 0) {
    let running: number | null = null;
    for (const l of shown) {
      if (l.start_ms > cursor.ms) continue;
      cursorLine = l.n;
      if (running === null && cursor.ms < l.end_ms) running = l.n;
    }
    cursorLine = running ?? cursorLine;
  }
  const markOf = (l: { n: number; members?: number[] }) =>
    cursorLine !== null && (l.members ?? [l.n]).includes(cursorLine)
      ? cursor.playing
        ? "playing"
        : "cursor"
      : null;
  // A click on a line's time: the bookmark and the cursor go there, the sound
  // does not start (and one already playing goes on from there).
  const markLine = (ms: number, n: number) => {
    // The line is the one in focus now: outlined, as after a click on it.
    setPickedKey(pickKey(n));
    stayUntil.current = Date.now() + 500;
    player.current?.seekTo(ms);
    setBookmark(ms);
  };

  // The bookmark is the line that plays: set by a click on its time or by
  // reaching it while the sound runs; resting after a pause, it stays.
  const playingLine = cursor.playing && !liveNow
    ? shown.find((l) => l.n === cursorLine)
    : undefined;
  useEffect(() => {
    if (playingLine) setBookmark(playingLine.start_ms);
  }, [playingLine?.n, playingLine?.start_ms]);
  const bookmarkFolder = status?.folder;
  useEffect(() => {
    const kept = savedBookmark.current;
    if (
      bookmark === null ||
      !bookmarkFolder ||
      (kept.folder === bookmarkFolder && kept.ms === bookmark)
    )
      return;
    const t = setTimeout(() => {
      live
        .setBookmark(bookmarkFolder, bookmark)
        .then(() => {
          savedBookmark.current = { folder: bookmarkFolder, ms: bookmark };
        })
        .catch((e) => setError(String(e)));
    }, 400);
    return () => clearTimeout(t);
  }, [bookmark, bookmarkFolder]);
  // An opened meeting puts the cursor on the bookmark: the list scrolls there,
  // and Space goes on from it.
  useEffect(() => {
    const at = restoreAt.current;
    if (at === null || liveNow || shown.length === 0) return;
    restoreAt.current = null;
    player.current?.seekTo(at);
  }, [shown.length, liveNow, bookmarkFolder]);
  // The line the bookmark is on: the last one started by then (the bookmark
  // was a line of this or of another text of the same sound).
  let bookmarkLine: number | null = null;
  if (bookmark !== null && !liveNow)
    for (const l of shown) if (l.start_ms <= bookmark) bookmarkLine = l.n;
  // The width of the name column, in characters: the longest name shown, and a
  // character of room (names longer than 14 characters wrap).
  const nameChars =
    Math.min(14, Math.max(4, ...rows.map((l) => l.speaker.length))) + 1;
  // How far through the meeting the bookmark is, in whole percent.
  const bookmarkPct =
    bookmark !== null && status?.durationMs
      ? Math.min(100, Math.round((bookmark / status.durationMs) * 100))
      : null;
  const bookmarkedOf = (l: { n: number; members?: number[] }) =>
    bookmarkLine !== null && (l.members ?? [l.n]).includes(bookmarkLine);

  // Auto: Rust picks the lines; asked again as lines come (debounced).
  const meetingFolder = status?.folder;
  useEffect(() => {
    if (!translateOn || !autoOn || !meetingFolder || shown.length === 0) return;
    const t = setTimeout(() => {
      translate
        .auto(meetingFolder, source, choice.to, choice.selection)
        .catch((e) => setError(String(e)));
    }, 300);
    return () => clearTimeout(t);
  }, [
    translateOn,
    autoOn,
    meetingFolder,
    source,
    shown.length,
    choice.to,
    choice.selection,
  ]);

  const chooseTranslate = (patch: Partial<TranslateChoice>) => {
    const next = { ...choice, ...patch };
    setChoice(next);
    const languageChanged = next.to !== shownTo.current;
    shownTo.current = next.to;
    if (languageChanged) setTranslations({});
    live
      .setTranslate(next)
      // Another language: its own saved translations.
      .then(() => languageChanged && load(source))
      .catch((e) => setError(String(e)));
  };

  const translateLine = (n: number) => {
    if (!meetingFolder) return;
    translate.line(meetingFolder, source, choice.to, n).catch((e) =>
      setTranslations((prev) => ({
        ...prev,
        [n]: { state: "error", error: String(e) },
      })),
    );
  };

  // A paragraph holds several lines: its translation is theirs together.
  const translationOf = (l: { n: number; members?: number[] }) =>
    combine((l.members ?? [l.n]).map((n) => translations[n]));
  const translateRow = (l: { n: number; members?: number[] }) => {
    // The line is the one in focus now: outlined, as after a click on it.
    setPickedKey(pickKey(l.n));
    (l.members ?? [l.n]).forEach(translateLine);
  };
  // The same functions on every render, so rows that did not change skip it.
  const latest = useRef({ translateRow, markLine });
  latest.current = { translateRow, markLine };
  const onTranslateRow = useCallback(
    (l: { n: number; members?: number[] }) => latest.current.translateRow(l),
    [],
  );
  const onMarkLine = useCallback(
    (ms: number, n: number) => latest.current.markLine(ms, n),
    [],
  );

  // New lines keep the view at the end, unless scrolled up to read.
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && atEnd) {
      ownScroll.current = Date.now() + 200;
      el.scrollTop = el.scrollHeight;
    }
  }, [shown.length, atEnd]);

  // An opened meeting starts at its beginning ("Latest" only when it is longer
  // than the window).
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el || opened === 0) return;
    ownScroll.current = Date.now() + 200;
    el.scrollTop = 0;
    setAtEnd(el.scrollHeight - el.clientHeight < AT_END_PX);
  }, [opened]);

  // The line at the cursor stays in view while the sound plays: when it
  // reaches the last FOLLOW_BELOW rows of the window (or is out of it), the
  // list scrolls so that it becomes the FOLLOW_ABOVE + 1st row from the top,
  // or higher when large text leaves no room for FOLLOW_BELOW whole rows
  // under it there (else the scroll would not move it at all).
  // Not while the user is scrolling by hand.
  useEffect(() => {
    const el = scroller.current;
    if (!el || cursorLine === null) return;
    if (Date.now() - userAt.current < FOLLOW_IDLE_MS) return;
    if (Date.now() < stayUntil.current) return;
    const row = rows.find((r) => (r.members ?? [r.n]).includes(cursorLine));
    const found = row && el.querySelector<HTMLElement>(`[data-row="${row.n}"]`);
    if (!found) return;
    // With the translation column the unit of the list is the grid around it.
    const unit = found.parentElement === el ? found : (found.parentElement ?? found);
    const box = el.getBoundingClientRect();
    const at = unit.getBoundingClientRect();
    let below = 0;
    for (
      let next = unit.nextElementSibling;
      next && next.getBoundingClientRect().bottom <= box.bottom;
      next = next.nextElementSibling
    )
      below += 1;
    const more = unit.nextElementSibling !== null;
    const outside =
      at.top < box.top ||
      at.bottom > box.bottom ||
      (below < FOLLOW_BELOW && more && !atEnd);
    if (!outside) return;
    let above = 0;
    for (
      let prev = unit.previousElementSibling, i = 0;
      prev && i < FOLLOW_ABOVE;
      prev = prev.previousElementSibling, i += 1
    )
      above += prev.getBoundingClientRect().height;
    // The bottom of the last row that must fit whole under the line.
    let last: Element = unit;
    for (
      let next = unit.nextElementSibling, i = 0;
      next && i < FOLLOW_BELOW;
      next = next.nextElementSibling, i += 1
    )
      last = next;
    const pad = parseFloat(getComputedStyle(el).paddingBottom) || 0;
    const room = last.getBoundingClientRect().bottom + pad - box.bottom;
    const top = at.top - box.top;
    ownScroll.current = Date.now() + 1500;
    // The line itself never goes above the window's top.
    el.scrollBy({ top: Math.min(top, Math.max(top - above, room)), behavior: "smooth" });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cursorLine, cursor.jumps]);

  // Where in the sound the selection starts: the line, or the part of the
  // paragraph, its first word was said in. Null without a selection in a line.
  const selectionAt = () => {
    const sel = window.getSelection();
    if (!sel || sel.isCollapsed || sel.rangeCount === 0) return null;
    const { startContainer, startOffset } = sel.getRangeAt(0);
    const node =
      startContainer instanceof Element ? startContainer : startContainer.parentElement;
    const text = node?.closest(".selectable");
    const holder = text?.closest<HTMLElement>("[data-row]");
    const row = rows.find((r) => String(r.n) === holder?.dataset.row);
    if (!text || !row) return null;
    // The offset is within a text node, which holds the whole line's text.
    const at = startContainer.nodeType === Node.TEXT_NODE ? startOffset : 0;
    const part = (row.parts ?? []).filter((p) => p.at <= at).pop();
    return {
      ms: part?.ms ?? row.start_ms,
      node: startContainer,
      offset: startOffset,
    };
  };
  const onControl = (e: React.MouseEvent) =>
    e.target instanceof Element &&
    e.target.closest("button, input, select, textarea, a, [role=menu]") !== null;

  // Select words in the text and the sound's cursor moves to where they were
  // said, without playing. A click on a control is not a selection: an old
  // one must not move the sound, and the view with it.
  const selectToCursor = (e: React.MouseEvent) => {
    if (liveNow || onControl(e)) return;
    const at = selectionAt();
    if (!at) {
      seekedAt.current = null;
      return;
    }
    const last = seekedAt.current;
    if (last && last.node === at.node && last.offset === at.offset) return;
    seekedAt.current = { node: at.node, offset: at.offset };
    stayUntil.current = Date.now() + 500;
    player.current?.seekTo(at.ms);
  };

  const pickKey = (n: number) => `${status?.folder}|${source}|${n}`;
  // A click on a line (or its translation) outlines it, whatever the number of
  // clicks; a click on the empty space, or Esc, lets go. Not a click that ends
  // a selection, or one meant for a control.
  const pickLine = (e: React.MouseEvent) => {
    if (!(e.target instanceof Element)) return;
    if (e.target.closest("button, input, select, textarea, a, [role=menu]"))
      return;
    const sel = window.getSelection();
    if (sel && !sel.isCollapsed) return;
    const n = e.target.closest<HTMLElement>("[data-row], [data-cell]");
    const line = Number(n?.dataset.row ?? n?.dataset.cell);
    setPickedKey(n && !Number.isNaN(line) ? pickKey(line) : null);
  };
  useEffect(() => {
    if (pickedKey === null) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      const t = e.target;
      if (t instanceof Element && t.closest("input, textarea, select")) return;
      setPickedKey(null);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [pickedKey]);

  const leaveFollow = () => {
    userAt.current = Date.now();
  };

  const onScroll = () => {
    const el = scroller.current;
    if (Date.now() > ownScroll.current) leaveFollow();
    if (el)
      setAtEnd(el.scrollHeight - el.scrollTop - el.clientHeight < AT_END_PX);
  };

  const togglePin = () => {
    const next = !pinned;
    live
      .setPinned(next)
      .then(() => setPinned(next))
      .catch((e) => setError(String(e)));
  };

  const copyAll = () => {
    // The folder of the lines on screen, not of a meeting still loading.
    live
      .copyAll(folder.current ?? "", source, showFixed && hasFixes)
      .then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1200);
      })
      .catch((e) => setError(String(e)));
  };

  const exportMd = () => {
    live
      .exportMd(folder.current ?? "", source, showFixed && hasFixes)
      .then((saved) => {
        if (!saved) return;
        setExported(true);
        setTimeout(() => setExported(false), 1200);
      })
      .catch((e) => setError(String(e)));
  };

  const chooseLanguage = (next: MeetingLanguage) => {
    const before = language;
    setLanguage(next);
    settings.setMeetingLanguage(next).catch((e) => {
      // Refused (its model is missing while live): the old one stays.
      setLanguage(before);
      setError(String(e));
    });
  };

  const chooseCut = (seconds: number) => {
    setCut(seconds);
    settings.setLiveCut(seconds).catch((e) => setError(String(e)));
  };

  const togglePause = () => {
    live.pause(status?.state !== "paused").catch((e) => setError(String(e)));
  };

  const stop = () => {
    setStopping(true);
    live.stop().catch((e) => {
      setStopping(false);
      setError(String(e));
    });
  };

  const ready = (model: string) =>
    models.find((m) => m.id === model)?.status.state === "ready";

  const duration = liveNow
    ? status.elapsedMs +
      (status.state === "recording" ? Math.max(0, now - statusAt.current) : 0)
    : status?.durationMs;
  const soundFolded = !(
    soundPref ?? !(liveNow && status?.mode === "live")
  );
  // The start time is in the window's title already.
  const details = [
    duration != null && clock(duration),
    status?.mode === "live" ? "Live transcript" : "Audio only",
    liveNow &&
      (stopping || status.stopping
        ? "Stopping…"
        : status.state === "paused"
          ? "Paused"
          : "Recording"),
  ]
    .filter(Boolean)
    .join(" · ");
  // A pass runs on one text: its button and its Cancel are that text's.
  const passRuns =
    correction?.state === "running" || correction?.state === "waiting";
  const correcting = passRuns && correction?.source === source;
  const correctionText =
    correction?.state === "waiting"
      ? "Waiting…"
      : correction && correction.total > 0
        ? `Correcting ${correction.source === "live" ? "Live" : "Transcribed"} ${correction.done} / ${correction.total}`
        : "Correcting…";
  const job = status?.job;
  const busy = job?.state === "running" || job?.state === "waiting";
  // A finished meeting starts with the language chosen for it, not the
  // Meeting language of the day.
  const chosen = liveNow
    ? language
    : runChoice?.folder === status?.folder
      ? runChoice?.language
      : (status?.language ?? language);
  const progress = job?.progress;
  // Short in the row, which must not wrap; the tooltip says it in full.
  const progressText =
    job?.state === "waiting"
      ? job.kind === "voices" ? "Waiting to find voices" : "Waiting for the other transcription"
      : job?.kind === "voices" ? "Finding voices…"
      : progress
        ? `Transcribing ${progress.track}: ${clock(progress.doneMs)} of ${clock(progress.totalMs)}`
        : "Transcribing…";
  const progressShort =
    job?.state === "running" && job.kind !== "voices" && progress
      ? `${progress.track} ${clock(progress.doneMs)} / ${clock(progress.totalMs)}`
      : job?.state === "waiting"
        ? "Waiting…"
        : progressText;
  const problem = [
    error || job?.error || status?.error,
    status?.voiceError,
    correction?.state === "failed" ? correction.error : null,
  ].filter((message, index, all) => message && all.indexOf(message) === index).join("\n");
  const button = "btn h-6 rounded-md px-2 text-[12px]";
  // Audio only has no controls of its own while it records.
  const hasControls = !!status?.folder && (!liveNow || status.mode === "live");
  return (
    <div
      className="flex h-screen flex-col"
      style={{ background: "var(--bg-solid)", color: "var(--fg)" }}
    >
      <header
        className="shrink-0 [&>*:last-child]:border-b-0"
        style={{
          background: "var(--chrome)",
          borderBottom: "1px solid var(--chrome-line)",
        }}
      >
      <div
        className="flex flex-col gap-1 border-b px-4 py-2"
        style={{ borderColor: "var(--line)" }}
      >
        {!status?.folder && (
          <div className="text-[13px] font-semibold">No meeting</div>
        )}
        {status?.folder && (
          <div className="-mx-1.5 flex items-start gap-1">
            <div className="relative" ref={panelBox}>
              <ToggleButton
                icon="name"
                label="Name, context and language of this meeting"
                on={panelOpen}
                // Keep the focus where it is: the click saves what was typed.
                onMouseDown={(e) => e.preventDefault()}
                onToggle={() =>
                  panelOpen && commitPanel.current
                    ? commitPanel.current()
                    : setPanelOpen(!panelOpen)
                }
              />
              {panelOpen && (
                <div
                  className="absolute left-0 top-full z-20 mt-1 w-[22rem] max-w-[calc(100vw-2rem)] rounded-md border p-3 shadow-lg"
                  style={{
                    background: "var(--bg-solid)",
                    borderColor: "var(--border)",
                  }}
                >
                  <MeetingPanel
                    key={status.folder}
                    folder={status.folder}
                    name={status.name}
                    topic={status.topic}
                    commit={commitPanel}
                    onClose={() => setPanelOpen(false)}
                  >
        {chosen && status?.folder && (!liveNow || status.mode === "live") && (
          <label
            className="flex items-center justify-between gap-3 text-[12px]"
            title="Meeting language: the speech recognition model for both tracks"
          >
            Language
            <select
              value={chosen}
              disabled={busy}
              onChange={(e) => {
                const next = e.target.value as MeetingLanguage;
                if (liveNow) chooseLanguage(next);
                else setRunChoice({ folder: status.folder, language: next });
              }}
              className="h-6 rounded-md border px-1.5 text-[12px] disabled:opacity-50"
              style={{
                background: "var(--field)",
                borderColor: "var(--border)",
              }}
            >
              {LANGUAGES.map((l) => (
                <option
                  key={l.value}
                  value={l.value}
                  disabled={!ready(l.model)}
                >
                  {l.label}
                  {models.length > 0 && !ready(l.model)
                    ? " (model not downloaded)"
                    : ""}
                </option>
              ))}
            </select>
          </label>
        )}
        {liveNow && status.mode === "live" && cut != null && (
          <label
            className="flex items-center justify-between gap-3 text-[12px]"
            title="When people talk without pauses, text still comes at least this often. Shorter: sooner; longer: the model hears more at once and reads it better. Applies at once."
          >
            Chunk every
            <select
              value={cut}
              onChange={(e) => chooseCut(Number(e.target.value))}
              className="h-6 rounded-md border px-1.5 text-[12px]"
              style={{
                background: "var(--field)",
                borderColor: "var(--border)",
              }}
            >
              {(CUTS.includes(cut)
                ? CUTS
                : [...CUTS, cut].sort((a, b) => a - b)
              ).map((c) => (
                <option key={c} value={c}>
                  {c} s
                </option>
              ))}
            </select>
          </label>
        )}
                  </MeetingPanel>
                </div>
              )}
            </div>
            <ToggleButton
              icon="sound"
              label="Sound: one strip for you and one for the other side, with a player"
              on={!soundFolded}
              onToggle={() => toggleSound(soundFolded)}
            />
            <ToggleButton
              icon="timer"
              label="Auto-stop: stop the recording after 5 minutes without sound from either side. Your microphone counts unless it is muted. This meeting's own choice, over Settings › Audio capture."
              on={liveNow && status.autostop}
              disabled={!liveNow}
              onToggle={() =>
                live
                  .setAutostop(!status.autostop)
                  .catch((err) => setError(String(err)))
              }
            />
            <ToggleButton
              icon="translate"
              label="Translate: show a translation next to every line"
              on={translateOn}
              onToggle={() => chooseTranslate({ on: !translateOn })}
            />
            <span className="flex-1" />
            <span
              className="mt-1 max-w-[30%] shrink-0 truncate text-right text-[11px] tabular-nums"
              style={{ color: "var(--muted)" }}
              title={details}
            >
              {details}
            </span>
            <ToggleButton
              icon="pin"
              label="Pin: keep above other windows, on every Space"
              on={pinned}
              onToggle={togglePin}
            />
          </div>
        )}
        {hasControls && !liveNow && (
          <div className="-mx-1.5">
              <div className="tools-clip tools-centered min-w-0">
              <div className="tools" ref={lineStarts}>
        {/* As wide as the progress text at the end, so the buttons stay
            centered while it shows. */}
        {!liveNow && status?.folder && (busy || passRuns) && (
          <div className="min-w-0 flex-1 basis-0" aria-hidden />
        )}
        {!liveNow && status?.sources.length === 2 && (
          <label
            className="tool text-[12px]"
            title="Which text to show. Live: recognized piece by piece during the call. Transcribed: recognized from the whole recording by Transcribe, usually better."
          >
            Text
            <select
              value={source}
              onChange={(e) => load(e.target.value as TranscriptSource)}
              className="h-6 rounded-md border px-1.5 text-[12px]"
              style={{
                background: "var(--field)",
                borderColor: "var(--border)",
              }}
            >
              {status.sources.map((src) => (
                <option key={src} value={src}>
                  {src === "live" ? "Live" : "Transcribed"}
                </option>
              ))}
            </select>
          </label>
        )}
        {!liveNow && status?.folder && (
          <div className="tool tool-bare">
            <ToggleButton
              icon="transcribe"
              label={
                busy
                  ? job.kind === "voices"
                    ? "Finding voices: click to cancel"
                    : "Transcribing: click to cancel"
                  : "Transcribe: recognize the whole recording with the chosen language; usually better than the live text"
              }
              on={busy}
              disabled={
                !busy &&
                !LANGUAGES.some((l) => l.value === chosen && ready(l.model))
              }
              onToggle={() => {
                setError("");
                if (busy)
                  transcribe
                    .cancel(status.folder)
                    .catch((e) => setError(String(e)));
                else if (chosen)
                  transcribe
                    .start(status.folder, chosen)
                    .catch((e) => setError(String(e)));
              }}
            />
          </div>
        )}
        {!liveNow && status?.folder && status.sources.length > 0 && (
          <div className="tool">
            <ToggleButton
              icon="correct"
              label={
                correcting
                  ? "Correcting: click to cancel"
                  : "Correct: an AI model fixes misheard words and terms in the shown text; the original stays"
              }
              on={correcting}
              disabled={!correcting && (busy || shown.length === 0)}
              onToggle={() => {
                setError("");
                setCorrection(null);
                if (correcting) {
                  correct
                    .cancel(status.folder)
                    .catch((e) => setError(String(e)));
                } else {
                  correct
                    .start(status.folder, source)
                    .catch((e) => setError(String(e)));
                }
              }}
            />
            {hasFixes && (
              <ToggleButton
                icon="corrected"
                label="Corrected: show the corrected text (off: the recognized text)"
                on={showFixed}
                onToggle={() => setShowFixed(!showFixed)}
              />
            )}
          </div>
        )}
        {!liveNow && status?.folder && shown.length > 0 && (
          <div className="tool tool-end">
            <ToggleButton
              icon="paragraphs"
              label={
                translateOn
                  ? "Paragraphs: not with translation, which goes line by line"
                  : "Paragraphs: run one speaker's consecutive lines together (only how the window shows them)"
              }
              on={joined && !translateOn}
              disabled={translateOn}
              onToggle={() => setJoinPref(!joined)}
            />
          </div>
        )}
        {!liveNow && status?.voices === "none" && (
          <div className="tool">
            <IconButton
              icon="voices"
              label="Find voices: tell the speakers apart (a local model; it takes a minute or two)"
              disabled={busy}
              onClick={() => {
                setError("");
                transcribe.findVoices(status.folder).catch((e) => setError(String(e)));
              }}
            />
          </div>
        )}
        {!liveNow && status?.voices === "found" && (
          <div className="tool">
            <span
              className="flex h-6 items-center gap-1 px-2 text-[12px] tabular-nums"
              style={{ color: "var(--muted)" }}
              title={`${voiceChoices.length} ${voiceChoices.length === 1 ? "voice" : "voices"} found (Find voices is done)`}
            >
              <Icon name="voices" />
              {voiceChoices.length}
            </span>
          </div>
        )}
        {!liveNow && status?.folder && passRuns && !busy && (
          <div className="tool min-w-0 flex-1 basis-0">
            <span
              className="min-w-0 truncate text-[12px] tabular-nums"
              style={{ color: "var(--accent)" }}
              role="status"
            >
              {correctionText}
            </span>
          </div>
        )}
        {!liveNow && status?.folder && busy && (
          <div className="tool min-w-0 flex-1 basis-0">
            <span
              className="min-w-0 truncate text-[12px] tabular-nums"
              style={{ color: "var(--accent)" }}
              role="status"
              title={progressText}
            >
              {progressShort}
            </span>
          </div>
        )}
              </div>
              </div>
          </div>
        )}
      </div>
      {!busy && status?.voices === "parts" && (
        <div className="border-b px-4 py-1.5 text-[12px]" style={{ color: "var(--muted)", borderColor: "var(--line)" }}>
          Voices are unavailable while recording parts remain unjoined
        </div>
      )}
      {!liveNow && !busy && status?.voices === "no_model" && (
        <div className="border-b px-4 py-1.5 text-[12px]" style={{ color: "var(--muted)", borderColor: "var(--line)" }}>
          Voices need Sortformer (speakers): download it in Settings › Speech
        </div>
      )}
      {problem && (
        <div
          className="whitespace-pre-line border-b px-4 py-1.5 text-[12px]"
          style={{ color: "var(--warn)", borderColor: "var(--line)" }}
        >
          {problem}
        </div>
      )}
      {translateOn && status?.folder && (
        <div
          className="grid grid-cols-2 border-b text-[11px]"
          style={{ borderColor: "var(--line)", color: "var(--muted)" }}
        >
          <div className="px-4 py-1">Original</div>
          <div
            className="border-l px-4 py-1"
            style={{ borderColor: "var(--line)" }}
          >
            <div className="tools-clip">
            <div className="tools">
            <div className="tool">
            <label
              htmlFor="translate-to"
              className="text-[12px]"
              style={{ color: "var(--fg)" }}
            >
              Translate to
            </label>
            <select
              id="translate-to"
              value={choice.to}
              onChange={(e) => chooseTranslate({ to: e.target.value as Lang })}
              className="h-6 rounded-md border px-1.5 text-[12px]"
              style={{
                background: "var(--field)",
                borderColor: "var(--border)",
                color: "var(--fg)",
              }}
            >
              {(Object.keys(LANG_NAMES) as Lang[]).map((l) => (
                <option key={l} value={l}>
                  {LANG_NAMES[l]}
                </option>
              ))}
            </select>
            </div>
            <div className="tool">
            <label
              htmlFor="translate-auto"
              className="text-[12px]"
              style={{ color: "var(--fg)" }}
              title="Translate the other side's lines without asking"
            >
              Auto
            </label>
            <select
              id="translate-auto"
              title="None: only the lines you click. Essential: their lines of four words or more. Full: all their lines. Yours are never translated by Auto."
              value={autoOn ? choice.selection : "none"}
              onChange={(e) =>
                chooseTranslate(
                  e.target.value === "none"
                    ? { auto: false }
                    : {
                        auto: true,
                        selection: e.target.value as TranslateChoice["selection"],
                      },
                )
              }
              className="h-6 rounded-md border px-1.5 text-[12px]"
              style={{
                background: "var(--field)",
                borderColor: "var(--border)",
                color: "var(--fg)",
              }}
            >
              <option value="none">None</option>
              <option value="essential">Essential</option>
              <option value="full">Full</option>
            </select>
            </div>
            </div>
            </div>
          </div>
        </div>
      )}
      </header>
      {status?.folder && (
        <Player
          ref={player}
          folder={status.folder}
          renamedFrom={movedFrom.current}
          recording={liveNow}
          muted={!!status.muted}
          durationMs={status.durationMs}
          hidden={soundFolded}
          onCursor={onCursor}
        />
      )}
      <div className="relative min-h-0 flex-1">
        {liveNow && status.stopsInMs != null && (
          <div
            className="pointer-events-none absolute inset-x-0 top-1 z-10 flex justify-center"
            role="status"
          >
            <span
              className="rounded-full border px-2.5 py-0.5 text-[11px]"
              style={{
                background: "var(--bg-solid)",
                borderColor: "var(--warn)",
                color: "var(--warn)",
              }}
            >
              No sound: stops in {clock(status.stopsInMs)}
            </span>
          </div>
        )}
        <div
          ref={scroller}
          onScroll={onScroll}
          onMouseUp={selectToCursor}
          onClick={pickLine}
          onWheel={leaveFollow}
          onTouchMove={leaveFollow}
          className="h-full overflow-y-auto py-2"
          style={
            {
              "--text-scale": TEXT_SCALES[textSize],
              "--name-chars": nameChars,
            } as React.CSSProperties
          }
        >
          {shown.length === 0 && (
            <div
              className="px-4 py-10 text-center text-[13px]"
              style={{ color: "var(--muted)" }}
            >
              {liveNow
                ? status.mode === "audio"
                  ? "Recording audio only: the strips above show the sound being saved. Text comes after Stop, with Transcribe."
                  : "Waiting for speech…"
                : status?.folder
                  ? "No text yet: Transcribe reads the audio"
                  : "Start one from the menu bar: Record meeting."}
            </div>
          )}
          {rows.map((l) =>
            translateOn ? (
              <div
                key={l.n}
                className="grid grid-cols-2 border-b"
                style={{
                  borderColor: "var(--line)",
                  ...(pickedKey === pickKey(l.n) ? PICKED : {}),
                }}
              >
                <Row
                  line={l}
                  folder={status?.folder ?? ""}
                  voices={voiceChoices}
                  merged={status?.merged ?? NO_MERGES}
                  editable={!liveNow}
                  mark={markOf(l)}
                  picked={false}
                  bookmarked={bookmarkedOf(l)}
                  translation={translationOf(l)}
                  onTranslate={onTranslateRow}
                  tip={false}
                  onMark={liveNow ? undefined : onMarkLine}
                />
                <div
                  data-cell={l.n}
                  className="border-l"
                  style={{ borderColor: "var(--line)" }}
                >
                  <TranslationCell cell={translationOf(l)} />
                </div>
              </div>
            ) : (
              <Row
                key={l.n}
                line={l}
                folder={status?.folder ?? ""}
                voices={voiceChoices}
                merged={status?.merged ?? NO_MERGES}
                editable={!liveNow}
                mark={markOf(l)}
                picked={pickedKey === pickKey(l.n)}
                bookmarked={bookmarkedOf(l)}
                translation={translationOf(l)}
                onTranslate={onTranslateRow}
                tip
                onMark={liveNow ? undefined : onMarkLine}
              />
            ),
          )}
        </div>
        {!atEnd && (
          <button
            type="button"
            onClick={() => setAtEnd(true)}
            className="btn absolute bottom-3 left-1/2 h-6 -translate-x-1/2 rounded-full px-3 text-[12px]"
            style={{ background: "var(--bg-solid)" }}
          >
            Latest ↓
          </button>
        )}
      </div>
      <footer
        className="shrink-0"
        style={{
          background: "var(--chrome)",
          borderTop: "1px solid var(--chrome-line)",
        }}
      >
      <div className="flex flex-wrap items-center gap-2 px-4 py-2">
        {!liveNow && status?.folder && !busy && !stopping && (
          <IconButton
            icon="trash"
            label="Delete: move this meeting to the Trash"
            warn
            onClick={() =>
              meetings
                .remove(status.folder)
                .catch((e) => setError(String(e)))
            }
          />
        )}
        {status?.folder && (
          <IconButton
            icon="folder"
            label="Show in Finder"
            onClick={() =>
              meetings.reveal(status.folder).catch((e) => setError(String(e)))
            }
          />
        )}
        <div className="flex min-w-0 flex-1 items-center justify-center">
          {!liveNow && bookmarkPct !== null && (
            <div
              className="flex items-center gap-2 text-[11px] tabular-nums"
              style={{ color: "var(--muted)" }}
              title={`Bookmark at ${bookmarkPct}% of the meeting: ${clock(bookmark ?? 0)} of ${clock(status?.durationMs ?? 0)}${cursor.playing ? " (playing)" : ""}`}
            >
              <span
                className="flex w-3 justify-center"
                style={{ color: "var(--accent)", opacity: cursor.playing ? 0.8 : 0 }}
                aria-hidden={!cursor.playing}
              >
                <svg width="9" height="10" viewBox="0 0 9 10" fill="currentColor" aria-hidden="true">
                  <path d="M0 0 9 5 0 10z" />
                </svg>
              </span>
              <span
                className="h-[2px] w-24 overflow-hidden rounded-full"
                style={{ background: "var(--line)" }}
              >
                <span
                  className="block h-full"
                  style={{
                    width: `${bookmarkPct}%`,
                    background: "var(--accent)",
                    opacity: 0.55,
                  }}
                />
              </span>
              <span className="w-8">{bookmarkPct}%</span>
            </div>
          )}
        </div>
        {liveNow && (
          <>
            <IconButton
              icon={status?.muted ? "micOff" : "mic"}
              label={
                status?.muted
                  ? "Unmute your microphone (it records nothing now; the other side is still recorded)"
                  : "Mute your microphone: nothing of it is recorded; the other side still is"
              }
              warn={status?.muted}
              aria-pressed={status?.muted}
              style={
                status?.muted
                  ? {
                      borderColor: "var(--warn)",
                      background: "color-mix(in srgb, var(--warn) 16%, transparent)",
                    }
                  : undefined
              }
              onClick={() =>
                live.setMuted(!status?.muted).catch((e) => setError(String(e)))
              }
            />
            <IconButton
              icon={status?.state === "paused" ? "play" : "pause"}
              label={status?.state === "paused" ? "Resume" : "Pause"}
              onClick={togglePause}
              disabled={stopping || status?.stopping}
              style={{ color: "var(--accent)" }}
            />
            <IconButton
              icon="stop"
              label={stopping ? "Stopping…" : "Stop"}
              onClick={stop}
              disabled={stopping || status?.stopping}
              style={{ color: "var(--accent)" }}
            />
            <div className="flex-1" />
          </>
        )}
        <IconButton
          icon="minus"
          label="Smaller text (not remembered)"
          onClick={() => setTextSize((i) => Math.max(0, i - 1))}
          disabled={textSize === 0}
        />
        <IconButton
          icon="plus"
          label="Bigger text (not remembered)"
          onClick={() =>
            setTextSize((i) => Math.min(TEXT_SCALES.length - 1, i + 1))
          }
          disabled={textSize === TEXT_SCALES.length - 1}
        />
        <IconButton
          icon={copied ? "check" : "copy"}
          label={copied ? "Copied" : "Copy"}
          onClick={copyAll}
          disabled={shown.length === 0}
        />
        <IconButton
          icon={exported ? "check" : "export"}
          label={exported ? "Saved" : "Export as Markdown"}
          onClick={exportMd}
          disabled={shown.length === 0}
        />
      </div>
      </footer>
    </div>
  );
}
