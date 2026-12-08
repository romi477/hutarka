import { Fragment, useCallback, useEffect, useState } from "react";
import { meetings, transcribe, type MeetingRow } from "@/lib/api";
import { IconButton, type IconName } from "@/lib/icons";
import { dayLabel, timeLabel } from "./dates";

/** Shown in the brand color while a meeting is being transcribed. */
const TRANSCRIBING = "Transcribing…";

/** A folder's start time from its name (`2026-11-29_1430…`, local time). */
function started(folder: string): Date | null {
  const m = /^(\d{4})-(\d{2})-(\d{2})_(\d{2})(\d{2})/.exec(folder);
  return m ? new Date(+m[1], +m[2] - 1, +m[3], +m[4], +m[5]) : null;
}

/** `1:05`, or `1:02:05` past an hour. */
function length(ms: number): string {
  const s = Math.round(ms / 1000);
  const h = Math.floor(s / 3600);
  const m = Math.floor(s / 60) % 60;
  const sec = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
}

/** An icon button whose icon turns into a check and whose name says `done`
 * for a moment after `run` succeeds. */
function ActionButton({
  label,
  done,
  run,
  onError,
  icon,
  warn,
}: {
  label: string;
  done?: string;
  icon: IconName;
  /** Orange, for Delete. */
  warn?: boolean;
  run: () => Promise<unknown>;
  onError: (e: string) => void;
}) {
  const [shown, setShown] = useState(false);
  const onClick = () =>
    run()
      .then((ok) => {
        if (!done || ok === false) return;
        setShown(true);
        setTimeout(() => setShown(false), 1200);
      })
      .catch((e) => onError(String(e)));
  return (
    <IconButton
      icon={shown ? "check" : icon}
      label={shown && done ? done : label}
      warn={warn}
      onClick={onClick}
    />
  );
}

function Row({ m, onError }: { m: MeetingRow; onError: (e: string) => void }) {
  const at = started(m.folder);
  const count = m.transcribed ? m.transcriptLines : m.lines;
  const detail = m.transcribed ? "Transcribed" : "Live transcript";
  const facts = [
    m.name && at ? timeLabel(at) : null,
    m.recording
      ? "recording now"
      : m.durationMs != null
        ? length(m.durationMs)
        : null,
    m.transcribing
      ? TRANSCRIBING
      : m.transcribed || m.live
        ? `${detail}, ${count} ${count === 1 ? "line" : "lines"}`
        : "Audio only",
  ].filter(Boolean);
  const hasText = m.lines > 0 || m.transcriptLines > 0;
  return (
    <div
      className="flex flex-col gap-1.5 border-b px-5 py-3 hover:shadow-[inset_0_0_0_1px_var(--accent)]"
      style={{ borderColor: "var(--line)" }}
    >
      <div className="selectable truncate text-[13px] font-medium">
        {m.name || (at ? timeLabel(at) : m.folder)}
      </div>
      <div className="flex items-center gap-2">
        <div
          className="min-w-0 flex-1 truncate text-[11px]"
          style={{ color: "var(--muted)" }}
        >
          {facts.map((fact, i) => (
            <Fragment key={i}>
              {i > 0 && " · "}
              {fact === TRANSCRIBING ? (
                <span style={{ color: "var(--accent)" }}>{fact}</span>
              ) : (
                fact
              )}
            </Fragment>
          ))}
        </div>
        <ActionButton
          label="Manage"
          icon="settings"
          run={() => meetings.open(m.folder)}
          onError={onError}
        />
        {hasText && (
          <ActionButton
            label="Copy"
            icon="copy"
            done="Copied"
            run={() => meetings.copy(m.folder)}
            onError={onError}
          />
        )}
        {hasText && (
          <ActionButton
            label="Export as Markdown"
            icon="export"
            done="Saved"
            run={() => meetings.exportMd(m.folder)}
            onError={onError}
          />
        )}
        <ActionButton
          label="Show in Finder"
          icon="folder"
          run={() => meetings.reveal(m.folder)}
          onError={onError}
        />
        {!m.recording && !m.transcribing && (
          <ActionButton
            label="Delete: move this meeting to the Trash"
            icon="trash"
            warn
            run={() => meetings.remove(m.folder)}
            onError={onError}
          />
        )}
      </div>
    </div>
  );
}

/** History › Meetings: every meeting folder, newest first, by day. */
export function Meetings() {
  const [rows, setRows] = useState<MeetingRow[] | null>(null);
  const [error, setError] = useState("");

  const load = useCallback(() => {
    meetings
      .list()
      .then((r) => {
        setRows(r);
        setError("");
      })
      .catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    const off = transcribe.onStatus((job) => {
      if (job.kind !== "transcribe") return;
      if (job.state === "running" || job.state === "waiting") {
        setRows(
          (prev) =>
            prev?.map((m) =>
              m.folder === job.folder && !m.transcribing
                ? { ...m, transcribing: true }
                : m,
            ) ?? null,
        );
      } else load();
    });
    const renamed = meetings.onRenamed(load);
    Promise.all([off, renamed]).then(load);
    window.addEventListener("focus", load);
    return () => {
      off.then((f) => f());
      renamed.then((f) => f());
      window.removeEventListener("focus", load);
    };
  }, [load]);

  const groups: { day: string; items: MeetingRow[] }[] = [];
  for (const m of rows ?? []) {
    const at = started(m.folder);
    const d = at ? dayLabel(at) : "";
    const last = groups[groups.length - 1];
    if (last && last.day === d) last.items.push(m);
    else groups.push({ day: d, items: [m] });
  }

  return (
    <div className="min-h-0 flex-1 overflow-y-auto">
      {error && (
        <div className="px-5 py-3 text-[13px]" style={{ color: "var(--warn)" }}>
          {error}
        </div>
      )}
      {rows && rows.length === 0 && (
        <div
          className="px-5 py-10 text-center text-[13px]"
          style={{ color: "var(--muted)" }}
        >
          No meetings yet. Start one from the menu bar: Record meeting.
        </div>
      )}
      {groups.map((g) => (
        <section key={g.day}>
          <h2
            className="sticky top-0 px-5 py-1.5 text-[11px] font-semibold uppercase tracking-wide"
            style={{ background: "var(--sidebar)", color: "var(--muted)" }}
          >
            {g.day}
          </h2>
          {g.items.map((m) => (
            <Row key={m.folder} m={m} onError={setError} />
          ))}
        </section>
      ))}
    </div>
  );
}
