import { useState } from "react";
import { history, type DictationRecord } from "@/lib/api";
import { Meetings } from "./Meetings";
import { CopyButton, DayList, seconds, time } from "./shared";
import { Translations } from "./Translations";

type Tab = "meetings" | "dictations" | "translations";
const TAB_KEY = "history.tab";

function savedTab(): Tab {
  try {
    const saved = localStorage.getItem(TAB_KEY);
    return saved === "meetings" || saved === "translations" ? saved : "dictations";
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
    { id: "meetings", label: "Meetings" },
    { id: "dictations", label: "Dictations" },
    { id: "translations", label: "Translations" },
  ];
  return (
    <div className="flex h-screen flex-col" style={{ background: "var(--bg-solid)", color: "var(--fg)" }}>
      <div className="flex justify-center gap-1 border-b px-4 py-2" style={{ borderColor: "var(--line)" }}>
        {tabs.map((t) => (
          <button
            key={t.id}
            type="button"
            onClick={() => choose(t.id)}
            className="h-6 rounded-md border px-3 text-[12px] font-medium"
            style={
              tab === t.id
                ? { borderColor: "var(--accent)", color: "var(--accent)" }
                : { borderColor: "transparent", color: "var(--fg-2)" }
            }
          >
            {t.label}
          </button>
        ))}
      </div>
      {tab === "dictations" ? (
        <Dictations />
      ) : tab === "translations" ? (
        <Translations />
      ) : (
        <Meetings />
      )}
    </div>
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
      <div
        className="selectable whitespace-pre-wrap text-[13px] leading-snug"
        style={{ color: "var(--fg)" }}
      >
        {r.text || <span style={{ color: "var(--muted)" }}>(empty)</span>}
      </div>
      {showRaw && (
        <div
          className="selectable whitespace-pre-wrap text-[12px] leading-snug"
          style={{ color: "var(--muted)" }}
        >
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
      </div>
    </div>
  );
}

function Dictations() {
  return (
    <DayList
      fetch={history.list}
      empty="No dictations yet. Double-tap a mode's key to dictate."
      entry={(r) => <Entry r={r} />}
    />
  );
}
