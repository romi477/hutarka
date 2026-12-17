import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { history } from "@/lib/api";
import { IconButton } from "@/lib/icons";
import { dayLabel, timeLabel } from "./dates";

export const day = (ts: string) => dayLabel(new Date(ts));
export const time = (ts: string) => timeLabel(new Date(ts));

export function seconds(ms: number): string {
  return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
}

export function CopyButton({ text, label }: { text: string; label: string }) {
  const [done, setDone] = useState(false);
  return (
    <IconButton
      icon={done ? "check" : "copy"}
      label={done ? "Copied" : label}
      onClick={() => {
        history.copy(text).then(() => {
          setDone(true);
          setTimeout(() => setDone(false), 1200);
        });
      }}
    />
  );
}

/** Rows per page of a day list. */
const PAGE = 200;

/** A journal (dictations, lookups) newest first, by day, a page at a time. */
export function DayList<T extends { ts: string }>({
  fetch,
  empty,
  entry,
}: {
  /** Must not change between renders (a module function). */
  fetch: (skip: number, limit: number) => Promise<T[]>;
  empty: string;
  entry: (r: T) => ReactNode;
}) {
  const [records, setRecords] = useState<T[] | null>(null);
  const [more, setMore] = useState(false);
  const [error, setError] = useState("");
  // How many are shown. Show older reads from the newest again too: rows
  // added meanwhile would shift a skip and show one twice.
  const shown = useRef(PAGE);

  const load = useCallback(() => {
    const want = shown.current;
    fetch(0, want + 1)
      .then((r) => {
        setRecords(r.slice(0, want));
        setMore(r.length > want);
        setError("");
      })
      .catch((e) => setError(String(e)));
  }, [fetch]);

  const loadOlder = () => {
    shown.current += PAGE;
    load();
  };

  useEffect(() => {
    load();
    const off = history.onReload(load);
    window.addEventListener("focus", load);
    return () => {
      off.then((f) => f());
      window.removeEventListener("focus", load);
    };
  }, [load]);

  const groups: { day: string; items: T[] }[] = [];
  for (const r of records ?? []) {
    const d = day(r.ts);
    const last = groups[groups.length - 1];
    if (last && last.day === d) last.items.push(r);
    else groups.push({ day: d, items: [r] });
  }

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="flex-1 overflow-y-auto">
        {error && (
          <div className="px-5 py-4 text-[13px]" style={{ color: "var(--warn)" }}>
            {error}
          </div>
        )}
        {records && records.length === 0 && (
          <div className="px-5 py-10 text-center text-[13px]" style={{ color: "var(--muted)" }}>
            {empty}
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
            {g.items.map((r, i) => (
              <div key={`${r.ts}-${i}`}>{entry(r)}</div>
            ))}
          </section>
        ))}
        {more && (
          <div className="flex justify-center py-4">
            <button type="button" onClick={loadOlder} className="btn h-7 rounded-md px-3 text-[12px]">
              Show older
            </button>
          </div>
        )}
      </div>
    </div>
  );
}
