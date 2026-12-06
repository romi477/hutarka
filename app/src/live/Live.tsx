import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  transcribe,
  translate,
  type TranscriptSource,
  type TranslationEvent,
  type TranslateChoice,
  type Lang,
  LANG_NAMES,
  live,
  settings,
  speech,
  type LiveLine,
  type LiveStatus,
  type MeetingLanguage,
  type ModelInfo,
} from "@/lib/api";
import { Icon, IconButton, ToggleButton } from "@/lib/icons";
import { Player, type PlayerHandle } from "./Player";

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

/** A line's translation as the window knows it. */
type Translation = {
  state: TranslationEvent["state"];
  text?: string | null;
  error?: string | null;
};

function TranslationCell({
  cell,
  onTranslate,
}: {
  cell: Translation | undefined;
  onTranslate: () => void;
}) {
  const failed = cell?.state === "error";
  return (
    <div className="flex items-start gap-2 px-4 py-1.5 leading-snug">
      <div
        className="selectable min-w-0 flex-1 whitespace-pre-wrap text-[13px]"
        role={failed ? "alert" : undefined}
        style={{
          color:
            cell?.state === "done"
              ? "var(--fg)"
              : failed
                ? "var(--warn)"
                : "var(--muted)",
          fontSize: failed ? 12 : undefined,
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
      {(!cell || failed) && (
        <button
          type="button"
          onClick={onTranslate}
          className="flex h-5 w-5 shrink-0 items-center justify-center rounded opacity-60 hover:opacity-100"
          style={{ color: "var(--fg-2)" }}
          title={failed ? "Retry" : "Translate this line"}
          aria-label={failed ? "Retry" : "Translate this line"}
        >
          <Icon name={failed ? "retry" : "translate"} />
        </button>
      )}
    </div>
  );
}

function VoiceLabel({
  folder,
  voice,
  speaker,
}: {
  folder: string;
  voice: number;
  speaker: string;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState("");
  const save = (name: string) => {
    setSaving(true);
    setError("");
    transcribe.setVoiceName(folder, voice, name)
      .then(() => setDraft(null))
      .catch((e) => setError(String(e)))
      .finally(() => setSaving(false));
  };
  if (draft !== null)
    return (
      <form onSubmit={(e) => { e.preventDefault(); save(draft); }}>
        <input
          autoFocus
          aria-label={`Name for Voice ${voice}`}
          title="Enter to save, Esc to cancel"
          placeholder={`Voice ${voice}`}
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
        {error && <span role="alert" style={{ color: "var(--warn)" }}>{error}</span>}
      </form>
    );
  return (
    <button
      type="button"
      title={`Rename ${speaker}`}
      aria-label={`Rename ${speaker}`}
      onClick={() => setDraft(speaker === `Voice ${voice}` ? "" : speaker)}
      className="max-w-full break-words text-left hover:underline"
    >
      {speaker}
    </button>
  );
}

function Row({
  line,
  folder,
  playing,
  onPlay,
}: {
  line: LiveLine;
  folder: string;
  playing: boolean;
  /** Missing while the meeting records: nothing plays then. */
  onPlay?: (ms: number) => void;
}) {
  const me = line.track === "me";
  return (
    <div
      className="flex min-w-0 gap-2 px-4 py-1.5 leading-snug"
      style={playing ? { background: "var(--accent-soft)" } : undefined}
    >
      {onPlay ? (
        <button
          type="button"
          title="Play from here"
          aria-label={`Play from ${clock(line.start_ms)}`}
          onClick={() => onPlay(line.start_ms)}
          className="w-12 shrink-0 self-start pt-px text-right text-[11px] tabular-nums hover:underline"
          style={{ color: playing ? "var(--accent)" : "var(--muted)" }}
        >
          {clock(line.start_ms)}
        </button>
      ) : (
        <span
          className="w-12 shrink-0 self-start pt-px text-right text-[11px] tabular-nums"
          style={{ color: "var(--muted)" }}
        >
          {clock(line.start_ms)}
        </span>
      )}
      <div
        className="w-16 shrink-0 break-words pt-px text-[11px] font-semibold"
        style={{
          color: me
            ? "var(--accent)"
            : line.voice === undefined
              ? "var(--fg-2)"
              : `var(--voice-${((line.voice - 1) % 4) + 1})`,
        }}
      >
        {line.voice === undefined ? line.speaker : (
          <VoiceLabel key={`${folder}:${line.voice}:${line.speaker}`} folder={folder} voice={line.voice} speaker={line.speaker} />
        )}
      </div>
      <div
        className="selectable min-w-0 flex-1 whitespace-pre-wrap text-[13px]"
        style={{ color: "var(--fg)" }}
      >
        {line.text}
      </div>
    </div>
  );
}

function MeetingName({
  folder,
  name,
}: {
  folder: string;
  name: string | null;
}) {
  const [draft, setDraft] = useState(name ?? "");
  const [error, setError] = useState("");
  const save = () => {
    if (draft.trim() === (name ?? "")) {
      setDraft(name ?? "");
      return;
    }
    live
      .setName(folder, draft)
      .then(() => setDraft(draft.trim()))
      .catch((e) => setError(String(e)));
  };
  return (
    <>
      <input
        aria-label="Meeting name"
        placeholder="Name this meeting"
        value={draft}
        className="inline-field w-full rounded px-2 py-1 text-[13px] font-semibold"
        onChange={(e) => {
          setDraft(e.target.value);
          setError("");
        }}
        onBlur={save}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.nativeEvent.isComposing)
            e.currentTarget.blur();
        }}
      />
      {error && (
        <div
          role="alert"
          className="text-[12px]"
          style={{ color: "var(--warn)" }}
        >
          {error}
        </div>
      )}
    </>
  );
}

function MeetingTopic({
  folder,
  topic,
  onEmpty,
}: {
  folder: string;
  topic: string | null;
  /** The field was left with nothing in it: the window folds it away again. */
  onEmpty: () => void;
}) {
  const [draft, setDraft] = useState(topic ?? "");
  const [error, setError] = useState("");
  const save = () => {
    if (draft.trim() === (topic ?? "")) {
      setDraft(topic ?? "");
      if (!draft.trim()) onEmpty();
      return;
    }
    live
      .setTopic(folder, draft)
      .then(() => {
        setDraft(draft.trim());
        if (!draft.trim()) onEmpty();
      })
      .catch((e) => setError(String(e)));
  };
  return (
    <>
      <input
        aria-label="Meeting context"
        placeholder="What is it about? Helps translation with names and terms"
        title="Sent with each line to the translation; lines already translated stay as they are"
        maxLength={300}
        value={draft}
        autoFocus={!topic}
        className="inline-field w-full rounded px-2 py-1 text-[12px]"
        onChange={(e) => {
          setDraft(e.target.value);
          setError("");
        }}
        onBlur={save}
        onKeyDown={(e) => {
          if (e.key === "Enter" && !e.nativeEvent.isComposing)
            e.currentTarget.blur();
        }}
      />
      {error && (
        <div
          role="alert"
          className="text-[12px]"
          style={{ color: "var(--warn)" }}
        >
          {error}
        </div>
      )}
    </>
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
  const [pinned, setPinned] = useState(false);
  const [copied, setCopied] = useState(false);
  const [exported, setExported] = useState(false);
  const [atEnd, setAtEnd] = useState(true);
  const [language, setLanguage] = useState<MeetingLanguage | null>(null);
  const [cut, setCut] = useState<number | null>(null);
  // The meeting's context field: shown while its button is pressed. Without
  // a choice for this meeting it shows when the meeting has a context.
  const [contextPref, setContextPref] = useState<{
    folder: string;
    shown: boolean;
  } | null>(null);
  const player = useRef<PlayerHandle>(null);
  // The line being played, when playing.
  const [playingLine, setPlayingLine] = useState<number | null>(null);
  const shownLines = useRef<LiveLine[]>([]);
  const onCursor = useCallback((ms: number, playing: boolean) => {
    let n: number | null = null;
    if (playing) {
      for (const l of shownLines.current) {
        if (l.start_ms <= ms) n = l.n;
      }
    }
    setPlayingLine(n);
  }, []);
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
        const early = pending.current ?? [];
        pending.current = null;
        folder.current = s.status.folder;
        incomingFolder.current = null;
        liveShown.current =
          s.status.mode === "live" &&
          s.status.state !== "ended" &&
          s.source === "live";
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
    let active = true;
    Promise.all([offJob, offLine, offStatus, offReload, offTranslation, offModels]).then(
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
      offReload.then((f) => f());
      offModels.then((f) => f());
      offTranslation.then((f) => f());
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

  const shown = lines
    .filter((l) => !l.echo)
    .sort((a, b) => a.start_ms - b.start_ms || a.n - b.n);
  shownLines.current = shown;
  const playLine = (ms: number) => player.current?.playFrom(ms);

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

  // New lines keep the view at the end, unless scrolled up to read.
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && atEnd) el.scrollTop = el.scrollHeight;
  }, [shown.length, atEnd]);

  const onScroll = () => {
    const el = scroller.current;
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
      .copyAll(folder.current ?? "", source)
      .then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1200);
      })
      .catch((e) => setError(String(e)));
  };

  const exportMd = () => {
    live
      .exportMd(folder.current ?? "", source)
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

  const liveNow = status?.state === "recording" || status?.state === "paused";
  const duration = liveNow
    ? status.elapsedMs +
      (status.state === "recording" ? Math.max(0, now - statusAt.current) : 0)
    : status?.durationMs;
  // "+ Sound" brings the strips back; the cross on them folds them.
  const contextOpen =
    contextPref && contextPref.folder === status?.folder
      ? contextPref.shown
      : !!status?.topic;
  const setContextOpen = (shown: boolean) =>
    setContextPref(status ? { folder: status.folder, shown } : null);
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
  const job = status?.job;
  const busy = job?.state === "running" || job?.state === "waiting";
  const chosen =
    !liveNow && runChoice?.folder === status?.folder
      ? runChoice?.language
      : language;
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
        <div className="flex items-center gap-3">
          <div className="min-w-0 flex-1">
            {status?.folder ? (
              <MeetingName
                key={JSON.stringify([status.folder, status.name])}
                folder={status.folder}
                name={status.name}
              />
            ) : (
              <div className="text-[13px] font-semibold">No meeting</div>
            )}
          </div>
          {status?.folder && (
            <span
              className="min-w-0 shrink truncate text-right text-[11px] tabular-nums"
              style={{ color: "var(--muted)" }}
            >
              {details}
            </span>
          )}
        </div>
        {status?.folder && (
          <div className="-mx-1.5 flex items-center gap-1">
            <ToggleButton
              icon="context"
              label="Context: say what the meeting is about; names and terms help the translation"
              on={contextOpen}
              onToggle={() => setContextOpen(!contextOpen)}
            />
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
            <ToggleButton
              icon="pin"
              label="Pin: keep above other windows, on every Space"
              on={pinned}
              onToggle={togglePin}
            />
          </div>
        )}
        {status?.folder && contextOpen && (
          <MeetingTopic
            key={JSON.stringify([status.folder, status.topic])}
            folder={status.folder}
            topic={status.topic}
            onEmpty={() => setContextOpen(false)}
          />
        )}
      </div>
      {hasControls && (
      <div
        className="border-b px-4 py-1.5"
        style={{ borderColor: "var(--line)" }}
      >
      <div className="tools-clip">
      <div className="tools">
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
        {liveNow && status.mode === "live" && cut != null && (
          <label
            className="tool text-[12px]"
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
        {chosen && status?.folder && (!liveNow || status.mode === "live") && (
          <label
            className="tool text-[12px]"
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
        {!liveNow && status?.folder && (
          <div className="tool">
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
        {!liveNow && status?.voices === "none" && (
          <div className="tool">
            <button
              className={button}
              disabled={busy}
              onClick={() => {
                setError("");
                transcribe.findVoices(status.folder).catch((e) => setError(String(e)));
              }}
            >
              Find voices
            </button>
          </div>
        )}
        {!liveNow && status?.folder && busy && (
          <div className="tool min-w-0 flex-1 basis-0">
            <span
              className="min-w-0 truncate text-[12px] tabular-nums"
              style={{ color: "var(--muted)" }}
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
          recording={liveNow}
          muted={!!status.muted}
          durationMs={status.durationMs}
          hidden={soundFolded}
          onClose={() => toggleSound(false)}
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
          className="h-full overflow-y-auto py-2"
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
          {shown.map((l) =>
            translateOn ? (
              <div
                key={l.n}
                className="grid grid-cols-2 border-b"
                style={{ borderColor: "var(--line)" }}
              >
                <Row
                  line={l}
                  folder={status?.folder ?? ""}
                  playing={l.n === playingLine}
                  onPlay={liveNow ? undefined : playLine}
                />
                <div
                  className="border-l"
                  style={{ borderColor: "var(--line)" }}
                >
                  <TranslationCell
                    cell={translations[l.n]}
                    onTranslate={() => translateLine(l.n)}
                  />
                </div>
              </div>
            ) : (
              <Row
                key={l.n}
                line={l}
                folder={status?.folder ?? ""}
                playing={l.n === playingLine}
                onPlay={liveNow ? undefined : playLine}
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
              live
                .deleteMeeting(status.folder)
                .catch((e) => setError(String(e)))
            }
          />
        )}
        {status?.folder && (
          <IconButton
            icon="folder"
            label="Show in Finder"
            onClick={() =>
              live.reveal(status.folder).catch((e) => setError(String(e)))
            }
          />
        )}
        <div className="flex-1" />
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
