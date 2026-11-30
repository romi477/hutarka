import { useCallback, useEffect, useRef, useState } from "react";
import { history, type DictationRecord } from "@/lib/api";
import { IconButton } from "@/lib/icons";
import { dayLabel, timeLabel } from "./dates";
import { Meetings } from "./Meetings";

type Tab = "dictations" | "meetings";
const TAB_KEY = "history.tab";

function savedTab(): Tab {
  try {
    return localStorage.getItem(TAB_KEY) === "meetings" ? "meetings" : "dictations";
  } catch {
    return "dictations";
  }
}

export function History() {
  const [tab, setTab] = useState<Tab>(savedTab);
  const choose = (next: Tab) => {
    setTab(next);
    try {
      localStorage.setItem(TAB_KEY, next);
    } catch {
      // Remembering the tab is a convenience.
    }
  };
  const tabs: { id: Tab; label: string }[] = [
    { id: "dictations", label: "Dictations" },
    { id: "meetings", label: "Meetings" },
  ];
  return (
    <div className="flex h-screen flex-col" style={{ background: "var(--bg-solid)", color: "var(--fg)" }}>
      <div className="flex gap-1 border-b px-4 py-2" style={{ borderColor: "var(--line)" }}>
        {tabs.map((t) => (
          <button
            key={t.id}
            type="button"
            onClick={() => choose(t.id)}
            className="h-6 rounded-md px-3 text-[12px] font-medium"
            style={
              tab === t.id
                ? { background: "var(--accent)", color: "var(--bg-solid)" }
                : { background: "transparent", color: "var(--fg-2)" }
            }
          >
            {t.label}
          </button>
        ))}
      </div>
      {tab === "dictations" ? <Dictations /> : <Meetings />}
    </div>
  );
}

/** Dictations per page. */
const PAGE = 200;

const day = (ts: string) => dayLabel(new Date(ts));
const time = (ts: string) => timeLabel(new Date(ts));

function seconds(ms: number): string {
  return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
}

function CopyButton({ text, label, word }: { text: string; label: string; word?: string }) {
  const [done, setDone] = useState(false);
  return (
    <IconButton
      icon={done ? "check" : "copy"}
      label={done ? "Copied" : label}
      text={word}
      onClick={() => {
        history.copy(text).then(() => {
          setDone(true);
          setTimeout(() => setDone(false), 1200);
        });
      }}
    />
  );
}

function Entry({ r }: { r: DictationRecord }) {
  const showRaw = r.raw.trim() !== r.text.trim();
  const facts = [
    time(r.ts),
    r.mode,
    `recorded ${seconds(r.rec_ms)}`,
    `ready ${seconds(r.stop_to_paste_ms)} after stop${r.model_was_loaded ? "" : " (model loading)"}`,
  ];
  return (
    <div
      className="flex flex-col gap-1.5 border-b px-5 py-3 hover:shadow-[inset_0_0_0_1px_var(--accent)]"
      style={{ borderColor: "var(--line)" }}
    >
      <div className="whitespace-pre-wrap text-[13px] leading-snug" style={{ color: "var(--fg)" }}>
        {r.text || <span style={{ color: "var(--muted)" }}>(empty)</span>}
      </div>
      {showRaw && (
        <div className="whitespace-pre-wrap text-[12px] leading-snug" style={{ color: "var(--muted)" }}>
          {r.raw}
        </div>
      )}
      {r.status === "error" && r.error && (
        <div className="text-[12px]" style={{ color: "var(--warn)" }}>
          {r.error}
        </div>
      )}
      <div className="flex items-center gap-2">
        <div className="min-w-0 flex-1 truncate text-[11px]" style={{ color: "var(--muted)" }}>
          {facts.join(" · ")}
        </div>
        <CopyButton text={r.text} label="Copy" />
        {showRaw && <CopyButton text={r.raw} label="Copy raw: the recognition before the prompt" word="Raw" />}
      </div>
    </div>
  );
}

function Dictations() {
  const [records, setRecords] = useState<DictationRecord[] | null>(null);
  const [more, setMore] = useState(false);
  const [error, setError] = useState("");
  // How many are shown, so a reload keeps the older pages already opened.
  const shown = useRef(PAGE);

  const load = useCallback(() => {
    const want = shown.current;
    history
      .list(0, want + 1)
      .then((r) => {
        setRecords(r.slice(0, want));
        setMore(r.length > want);
        setError("");
      })
      .catch((e) => setError(String(e)));
  }, []);

  const loadOlder = () => {
    const have = records?.length ?? 0;
    history
      .list(have, PAGE + 1)
      .then((r) => {
        setRecords((prev) => [...(prev ?? []), ...r.slice(0, PAGE)]);
        setMore(r.length > PAGE);
        shown.current = have + Math.min(r.length, PAGE);
      })
      .catch((e) => setError(String(e)));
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

  const groups: { day: string; items: DictationRecord[] }[] = [];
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
            No dictations yet. Double-tap a mode's key to dictate.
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
              <Entry key={`${r.ts}-${i}`} r={r} />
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
