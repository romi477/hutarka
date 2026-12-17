import { history, LANG_NAMES, type LookupEntry } from "@/lib/api";
import { CopyButton, DayList, seconds, time } from "./shared";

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
  return (
    <DayList
      fetch={history.lookups}
      empty="No translations yet. Select text and press the translator hotkey, or choose Translate in the menu bar."
      entry={(r) => <Entry r={r} />}
    />
  );
}
