import { useCallback, useEffect, useRef, useState } from "react";
import { history, LANG_NAMES, type LookupEntry } from "@/lib/api";
import { CopyButton, day, seconds, time } from "./shared";

/** Lookups per page. */
const PAGE = 200;

const KIND: Record<LookupEntry["mode"], string> = {
  text: "translation",
  word: "word",
  explain: "explanation",
  check: "check",
};

function Entry({ r }: { r: LookupEntry }) {
  const facts = [
    time(r.ts),
    `into ${LANG_NAMES[r.to] ?? r.to}`,
    KIND[r.mode] ?? r.mode,
    `${r.model}, ${seconds(r.ms)}`,
  ];
  return (
    <div
      className="flex flex-col gap-1.5 border-b px-5 py-3 hover:shadow-[inset_0_0_0_1px_var(--accent)]"
      style={{ borderColor: "var(--line)" }}
    >
      <div
        className="selectable whitespace-pre-wrap text-[12px] leading-snug"
        style={{ color: "var(--muted)" }}
      >
        {r.text}
      </div>
      <div
        className="selectable whitespace-pre-wrap text-[13px] leading-snug"
        style={{ color: "var(--fg)" }}
      >
        {r.result || <span style={{ color: "var(--muted)" }}>(empty)</span>}
      </div>
      <div className="flex items-center gap-2">
        <div className="min-w-0 flex-1 truncate text-[11px]" style={{ color: "var(--muted)" }}>
          {facts.join(" · ")}
        </div>
        <CopyButton text={r.result} label="Copy translation" />
      </div>
    </div>
  );
}

/** History › Translations: what the selection translator answered, newest first, by day. */
export function Translations() {
  const [records, setRecords] = useState<LookupEntry[] | null>(null);
  const [more, setMore] = useState(false);
  const [error, setError] = useState("");
  // How many are shown, so a reload keeps the older pages already opened.
  const shown = useRef(PAGE);

  const load = useCallback(() => {
    const want = shown.current;
    history
      .lookups(0, want + 1)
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
      .lookups(have, PAGE + 1)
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

  const groups: { day: string; items: LookupEntry[] }[] = [];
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
            No translations yet. Select text and press the translator hotkey, or choose Translate in the menu bar.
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
