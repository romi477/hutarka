import { useEffect, useState } from "react";
import { dictationPanel, type PanelState } from "@/lib/api";

/** Room around the card for its shadow (window 380 = card 352 + 2 × 14). */
const MARGIN = 14;

const SETTINGS_LABELS: Record<string, string> = {
  speech: "Open Speech settings",
  microphone: "Open Microphone settings",
  accessibility: "Open Accessibility settings",
};

function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
}

function Close({ onClick }: { onClick: () => void }) {
  return (
    <button
      className="btn-quiet flex h-6 w-6 shrink-0 items-center justify-center rounded-md"
      onClick={onClick}
      title="Cancel (Esc)"
      aria-label="Cancel"
    >
      <svg
        width="10"
        height="10"
        viewBox="0 0 10 10"
        stroke="currentColor"
        strokeWidth="1.4"
        strokeLinecap="round"
        aria-hidden="true"
      >
        <path d="M2 2l6 6M8 2l-6 6" />
      </svg>
    </button>
  );
}

function Spinner() {
  return (
    <span
      className="inline-block h-3.5 w-3.5 shrink-0 animate-spin rounded-full border-2"
      style={{
        borderColor: "var(--chip-strong)",
        borderTopColor: "var(--accent)",
      }}
      aria-hidden="true"
    />
  );
}

function Dot() {
  return (
    <span className="relative flex h-3 w-3 shrink-0" aria-hidden="true">
      <span
        className="absolute inline-flex h-full w-full animate-ping rounded-full opacity-60"
        style={{ background: "#ff3b30" }}
      />
      <span
        className="relative inline-flex h-3 w-3 rounded-full"
        style={{ background: "#ff3b30" }}
      />
    </span>
  );
}

function Check() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 14 14"
      fill="none"
      stroke="var(--accent)"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M3 7.5l2.5 2.5L11 4.5" />
    </svg>
  );
}

export function Panel() {
  const [state, setState] = useState<PanelState>({ state: "hidden" });
  const [now, setNow] = useState(Date.now());

  useEffect(() => {
    dictationPanel
      .snapshot()
      .then(setState)
      .catch(() => {});
    const off = dictationPanel.onState(setState);
    return () => {
      off.then((f) => f());
    };
  }, []);

  useEffect(() => {
    if (state.state !== "recording") return;
    const t = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(t);
  }, [state.state]);

  if (state.state === "hidden") return null;

  let icon = <Spinner />;
  let label = "";
  let right: React.ReactNode = (
    <Close onClick={() => dictationPanel.cancel()} />
  );
  switch (state.state) {
    case "recording":
      icon = <Dot />;
      label = "Recording";
      right = (
        <>
          <span
            className="text-[12px] tabular-nums"
            style={{ color: "var(--muted)" }}
          >
            {clock(now - state.started_ms)}
          </span>
          <Close onClick={() => dictationPanel.cancel()} />
        </>
      );
      break;
    case "transcribing":
      label = "Transcribing…";
      break;
    case "correcting":
      label = "Applying the prompt…";
      break;
    case "pasted":
      icon = <Check />;
      label = "Pasted";
      right = null;
      break;
    case "copied":
      icon = <Check />;
      label = "Copied — press ⌘V to paste";
      right = null;
      break;
  }

  return (
    <div style={{ padding: MARGIN }} className="select-none">
      <div
        className="flex flex-col gap-2 rounded-xl border px-3 py-2.5"
        style={{
          background: "var(--bg)",
          borderColor: "var(--border)",
          color: "var(--fg)",
          boxShadow: "0 8px 24px rgba(0,0,0,0.22), 0 2px 6px rgba(0,0,0,0.10)",
          backdropFilter: "blur(20px)",
        }}
      >
        {state.state === "error" ? (
          <>
            <div className="flex items-start gap-2.5">
              <span
                className="mt-1 h-2.5 w-2.5 shrink-0 rounded-full"
                style={{ background: "var(--warn)" }}
                aria-hidden="true"
              />
              <div className="min-w-0 flex-1">
                <div className="text-[13px] font-medium">
                  {state.mode || "Dictation"}
                </div>
                <div
                  className="line-clamp-2 text-[12px]"
                  style={{ color: "var(--fg-2)" }}
                  title={state.message}
                >
                  {state.message}
                </div>
              </div>
              <Close onClick={() => dictationPanel.cancel()} />
            </div>
            {(state.retry || state.raw || state.settings) && (
              <div className="flex justify-end gap-2">
                {state.retry && (
                  <button
                    className="btn-primary h-7 rounded-md px-2.5 text-[12px]"
                    onClick={() => dictationPanel.retry()}
                  >
                    Retry recognition
                  </button>
                )}
                {state.raw && (
                  <>
                    <button
                      className="btn h-7 rounded-md px-2.5 text-[12px]"
                      onClick={() => dictationPanel.copyRaw()}
                    >
                      Copy raw
                    </button>
                    <button
                      className="btn-primary h-7 rounded-md px-2.5 text-[12px]"
                      onClick={() => dictationPanel.pasteRaw()}
                    >
                      Paste raw
                    </button>
                  </>
                )}
                {state.settings && (
                  <button
                    className="btn-primary h-7 rounded-md px-2.5 text-[12px]"
                    onClick={() => dictationPanel.settings(state.settings!)}
                  >
                    {SETTINGS_LABELS[state.settings] ?? "Open settings"}
                  </button>
                )}
              </div>
            )}
          </>
        ) : (
          <div className="flex h-7 items-center gap-2.5">
            {icon}
            <div className="min-w-0 flex-1 truncate text-[13px]">
              {state.mode && <span className="font-medium">{state.mode}</span>}
              {state.mode && <span style={{ color: "var(--muted)" }}> · </span>}
              <span
                style={{
                  color:
                    state.state === "recording" ? "var(--fg)" : "var(--fg-2)",
                }}
              >
                {label}
              </span>
            </div>
            {right}
          </div>
        )}
      </div>
    </div>
  );
}
