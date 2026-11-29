import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import {
  transcribe,
  type TranscriptSource,
  live,
  settings,
  speech,
  type LiveLine,
  type LiveStatus,
  type MeetingLanguage,
  type ModelInfo,
} from "@/lib/api";

/** Meeting language choices and their models (Rust `meeting::live_model`). */
/** "Text every": the longest piece of nonstop speech read at once. */
const CUTS = [4, 6, 10, 15];

const LANGUAGES: { value: MeetingLanguage; label: string; model: string }[] = [
  { value: "auto", label: "Auto", model: "parakeet-ultra" },
  { value: "russian", label: "Russian", model: "gigaam-v3-e2e-rnnt" },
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

function Row({ line }: { line: LiveLine }) {
  const me = line.track === "me";
  return (
    <div className="flex gap-2 px-4 py-1.5 leading-snug">
      <div
        className="w-12 shrink-0 pt-px text-right text-[11px] tabular-nums"
        style={{ color: "var(--muted)" }}
      >
        {clock(line.start_ms)}
      </div>
      <div
        className="w-10 shrink-0 pt-px text-[11px] font-semibold"
        style={{ color: me ? "var(--accent)" : "var(--fg-2)" }}
      >
        {line.speaker}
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
        className="w-full rounded border px-2 py-1 text-[13px] font-semibold"
        style={{ background: "var(--field)", borderColor: "var(--border)" }}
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
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [stopping, setStopping] = useState(false);
  const [now, setNow] = useState(Date.now());
  // When the status arrived, so the clock can run on between updates.
  const statusAt = useRef(Date.now());
  const folder = useRef<string | null>(null);
  const liveShown = useRef(false);
  // Lines that came while a snapshot was on its way: merged into it.
  const pending = useRef<LiveLine[] | null>(null);
  const scroller = useRef<HTMLDivElement>(null);

  const load = useCallback((requested?: TranscriptSource) => {
    const id = ++generation.current;
    pending.current = [];
    live
      .snapshot(requested)
      .then((s) => {
        if (id !== generation.current) return;
        setSource(s.source);
        const early = pending.current ?? [];
        pending.current = null;
        folder.current = s.status.folder;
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
      if (s.folder !== folder.current) {
        load();
        return;
      }
      liveShown.current = s.mode === "live" && s.state !== "ended";
      statusAt.current = Date.now();
      setStatus(s);
    });
    const offReload = live.onReload(load);
    const offJob = transcribe.onStatus((job) => {
      if (job.folder !== folder.current) return;
      if (job.state === "done") {
        load("transcript");
        return;
      }
      setStatus((s) => (s && s.folder === job.folder ? { ...s, job } : s));
      if (job.state === "failed") setError(job.error || "Transcription failed");
    });
    let active = true;
    Promise.all([offJob, offLine, offStatus, offReload]).then(() => {
      if (active) load();
    });
    return () => {
      active = false;
      generation.current++;
      offJob.then((f) => f());
      offLine.then((f) => f());
      offStatus.then((f) => f());
      offReload.then((f) => f());
    };
  }, [load]);

  // The language and models can change in Settings: read them again on focus.
  useEffect(() => {
    const read = () => {
      settings.get().then((s) => {
        setLanguage(s.meeting_language);
        setCut(s.live_cut_s);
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
    live
      .copyAll(source)
      .then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1200);
      })
      .catch((e) => setError(String(e)));
  };

  const exportMd = () => {
    live
      .exportMd(source)
      .then((saved) => {
        if (!saved) return;
        setExported(true);
        setTimeout(() => setExported(false), 1200);
      })
      .catch((e) => setError(String(e)));
  };

  const chooseLanguage = (next: MeetingLanguage) => {
    setLanguage(next);
    settings.setMeetingLanguage(next).catch((e) => setError(String(e)));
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
  const date = status?.folder.replace(
    /^(\d{4}-\d{2}-\d{2})_(\d{2})(\d{2}).*$/,
    "$1 $2:$3",
  );
  const details = [
    date,
    duration != null && clock(duration),
    status?.mode === "live" ? "Live transcript" : "Audio only",
    liveNow && (status.state === "paused" ? "Paused" : "Recording"),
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
  const problem = error || status?.error || job?.error;
  const button = "btn h-6 rounded-md px-2 text-[12px]";

  return (
    <div
      className="flex h-screen flex-col"
      style={{ background: "var(--bg-solid)", color: "var(--fg)" }}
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
          <label
            className="flex h-6 items-center gap-1.5 text-[12px]"
            title="Keep above other windows, on every Space"
          >
            <input
              type="checkbox"
              checked={pinned}
              onChange={togglePin}
              className="m-0 h-3.5 w-3.5"
            />
            Pin
          </label>
        </div>
        {status?.folder && (
          <div
            className="truncate text-[11px]"
            style={{ color: "var(--muted)" }}
          >
            {details}
          </div>
        )}
      </div>
      <div
        className="flex flex-wrap items-center gap-2 border-b px-4 py-1.5"
        style={{ borderColor: "var(--line)" }}
      >
        {liveNow && (
          <>
            <button
              type="button"
              onClick={togglePause}
              disabled={stopping}
              className="btn h-6 rounded-md px-2 text-[12px]"
            >
              {status?.state === "paused" ? "Resume" : "Pause"}
            </button>
            <button
              type="button"
              onClick={stop}
              disabled={stopping}
              className="btn h-6 rounded-md px-2 text-[12px]"
            >
              {stopping ? "Stopping…" : "Stop"}
            </button>
          </>
        )}
        {liveNow && (
          <>
            {liveNow && status.mode === "live" && cut != null && (
              <label
                className="flex items-center gap-1.5 text-[12px]"
                title="When people talk without pauses, text still comes at least this often. Shorter: sooner; longer: the model hears more at once and reads it better. Applies at once."
              >
                Text every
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
            {chosen &&
              status?.folder &&
              (!liveNow || status.mode === "live") &&
              !busy && (
                <label
                  className="flex items-center gap-1.5 text-[12px]"
                  title="Speech recognition model for both tracks"
                >
                  {liveNow ? "Language" : "Model"}
                  <select
                    value={chosen}
                    onChange={(e) => {
                      const next = e.target.value as MeetingLanguage;
                      if (liveNow) chooseLanguage(next);
                      else
                        setRunChoice({ folder: status.folder, language: next });
                    }}
                    className="h-6 rounded-md border px-1.5 text-[12px]"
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
          </>
        )}
        <div className="flex-1" />
        {status?.folder && (
          <button
            type="button"
            className={button}
            onClick={() =>
              live.reveal(status.folder).catch((e) => setError(String(e)))
            }
          >
            Show in Finder
          </button>
        )}
      </div>
      <div
        className="flex flex-wrap items-center gap-2 border-b px-4 py-1.5"
        style={{ borderColor: "var(--line)" }}
      >
        {!liveNow && status?.sources.length === 2 && (
          <div
            role="group"
            aria-label="Transcript source"
            className="flex gap-1"
          >
            {status.sources.map((src) => (
              <button
                key={src}
                className={button}
                aria-pressed={source === src}
                style={{ color: source === src ? "var(--accent)" : undefined }}
                onClick={() => load(src)}
              >
                {src === "live" ? "Live" : "From audio"}
              </button>
            ))}
          </div>
        )}
        {!liveNow && (
          <>
            {chosen &&
              status?.folder &&
              (!liveNow || status.mode === "live") &&
              !busy && (
                <label
                  className="flex items-center gap-1.5 text-[12px]"
                  title="Speech recognition model for both tracks"
                >
                  {liveNow ? "Language" : "Model"}
                  <select
                    value={chosen}
                    onChange={(e) => {
                      const next = e.target.value as MeetingLanguage;
                      if (liveNow) chooseLanguage(next);
                      else
                        setRunChoice({ folder: status.folder, language: next });
                    }}
                    className="h-6 rounded-md border px-1.5 text-[12px]"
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
          </>
        )}
        {!liveNow &&
          status?.folder &&
          (busy ? (
            <>
              <span className="text-[12px]" role="status">
                {job.state === "waiting"
                  ? "Waiting for the other transcription"
                  : progress
                    ? `Transcribing ${progress.track}: ${clock(progress.doneMs)} of ${clock(progress.totalMs)}`
                    : "Transcribing…"}
              </span>
              <button
                className={button}
                onClick={() =>
                  transcribe
                    .cancel(status.folder)
                    .catch((e) => setError(String(e)))
                }
              >
                Cancel
              </button>
            </>
          ) : (
            <button
              className={button}
              disabled={
                !LANGUAGES.some((l) => l.value === chosen && ready(l.model))
              }
              onClick={() => {
                setError("");
                if (chosen)
                  transcribe
                    .start(status.folder, chosen)
                    .catch((e) => setError(String(e)));
              }}
            >
              {status.sources.includes("transcript")
                ? "Transcribe again"
                : "Transcribe"}
            </button>
          ))}
        <div className="flex-1" />
        <button
          type="button"
          onClick={copyAll}
          disabled={shown.length === 0}
          className={button}
        >
          {copied ? "Copied" : "Copy all"}
        </button>
        <button
          type="button"
          onClick={exportMd}
          disabled={shown.length === 0}
          className={button}
          title="Save the transcript as a Markdown file"
        >
          {exported ? "Saved" : "Export…"}
        </button>
      </div>
      {problem && (
        <div
          className="border-b px-4 py-1.5 text-[12px]"
          style={{ color: "var(--warn)", borderColor: "var(--line)" }}
        >
          {problem}
        </div>
      )}
      <div className="relative min-h-0 flex-1">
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
                  ? "Audio only: text after Stop, with Transcribe"
                  : "Waiting for speech…"
                : status?.folder
                  ? "No text yet: Transcribe reads the audio"
                  : "Start one from the menu bar: Record meeting."}
            </div>
          )}
          {shown.map((l) => (
            <Row key={l.n} line={l} />
          ))}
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
    </div>
  );
}
