import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { live, type LiveLine, type LiveStatus } from "@/lib/api";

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
      <div className="w-12 shrink-0 pt-px text-right text-[11px] tabular-nums" style={{ color: "var(--muted)" }}>
        {clock(line.start_ms)}
      </div>
      <div
        className="w-10 shrink-0 pt-px text-[11px] font-semibold"
        style={{ color: me ? "var(--accent)" : "var(--fg-2)" }}
      >
        {line.speaker}
      </div>
      <div className="selectable min-w-0 flex-1 whitespace-pre-wrap text-[13px]" style={{ color: "var(--fg)" }}>
        {line.text}
      </div>
    </div>
  );
}

export function Live() {
  const [lines, setLines] = useState<LiveLine[]>([]);
  const [status, setStatus] = useState<LiveStatus | null>(null);
  const [error, setError] = useState("");
  const [pinned, setPinned] = useState(false);
  const [copied, setCopied] = useState(false);
  const [exported, setExported] = useState(false);
  const [atEnd, setAtEnd] = useState(true);
  const [now, setNow] = useState(Date.now());
  // When the status arrived, so the clock can run on between updates.
  const statusAt = useRef(Date.now());
  const folder = useRef<string | null>(null);
  const scroller = useRef<HTMLDivElement>(null);

  const load = useCallback(() => {
    live
      .snapshot()
      .then((s) => {
        folder.current = s.status.folder;
        statusAt.current = Date.now();
        setStatus(s.status);
        setLines(s.lines);
        setError("");
      })
      .catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    load();
    const offLine = live.onLine((line) =>
      setLines((prev) => (prev.some((l) => l.n === line.n) ? prev : [...prev, line])),
    );
    const offStatus = live.onStatus((s) => {
      // Another meeting: its own lines.
      if (s.folder !== folder.current) {
        load();
        return;
      }
      statusAt.current = Date.now();
      setStatus(s);
    });
    const offReload = live.onReload(load);
    return () => {
      offLine.then((f) => f());
      offStatus.then((f) => f());
      offReload.then((f) => f());
    };
  }, [load]);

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
    if (el) setAtEnd(el.scrollHeight - el.scrollTop - el.clientHeight < AT_END_PX);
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
      .copyAll()
      .then(() => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1200);
      })
      .catch((e) => setError(String(e)));
  };

  const exportMd = () => {
    live
      .exportMd()
      .then((saved) => {
        if (!saved) return;
        setExported(true);
        setTimeout(() => setExported(false), 1200);
      })
      .catch((e) => setError(String(e)));
  };

  let title = "No live transcript yet";
  if (status?.state === "recording") {
    title = `Recording · ${clock(status.elapsedMs + (now - statusAt.current))}`;
  } else if (status?.state === "paused") {
    title = `Paused · ${clock(status.elapsedMs)}`;
  } else if (status?.folder) {
    title = "Meeting ended";
  }
  const problem = error || status?.error;
  const liveNow = status?.state === "recording" || status?.state === "paused";

  return (
    <div className="flex h-screen flex-col" style={{ background: "var(--bg-solid)", color: "var(--fg)" }}>
      <div className="flex items-center gap-2 border-b px-4 py-2" style={{ borderColor: "var(--line)" }}>
        <div className="min-w-0 flex-1">
          <div className="truncate text-[13px] font-semibold">{title}</div>
          {status?.folder && (
            <div className="truncate text-[11px]" style={{ color: "var(--muted)" }}>
              {status.folder}
            </div>
          )}
        </div>
        <label
          className="flex h-6 items-center gap-1.5 px-1 text-[12px]"
          title="Keep above other windows, on every Space"
        >
          <input type="checkbox" checked={pinned} onChange={togglePin} className="m-0 h-3.5 w-3.5" />
          Pin
        </label>
        <button
          type="button"
          onClick={copyAll}
          disabled={shown.length === 0}
          className="btn h-6 rounded-md px-2 text-[12px]"
        >
          {copied ? "Copied" : "Copy all"}
        </button>
        <button
          type="button"
          onClick={exportMd}
          disabled={shown.length === 0}
          className="btn h-6 rounded-md px-2 text-[12px]"
          title="Save the transcript as a Markdown file"
        >
          {exported ? "Saved" : "Export…"}
        </button>
      </div>
      {problem && (
        <div className="border-b px-4 py-1.5 text-[12px]" style={{ color: "var(--warn)", borderColor: "var(--line)" }}>
          {problem}
        </div>
      )}
      <div className="relative min-h-0 flex-1">
        <div ref={scroller} onScroll={onScroll} className="h-full overflow-y-auto py-2">
          {shown.length === 0 && (
            <div className="px-4 py-10 text-center text-[13px]" style={{ color: "var(--muted)" }}>
              {liveNow
                ? "Waiting for speech…"
                : status?.folder
                  ? "No speech was recognized."
                  : "Start one from the menu bar: Record meeting › Live transcript."}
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
