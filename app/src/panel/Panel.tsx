import { useEffect, useState } from "react";
import { dictationPanel, type PanelState } from "@/lib/api";

/** Room around the card for its shadow (window 380 = card 352 + 2 × 14). */
const MARGIN = 14;

const SETTINGS_LABELS: Record<string, string> = {
  speech: "Open Speech settings",
  general: "Open API key settings",
  microphone: "Open Microphone settings",
  accessibility: "Open Accessibility settings",
};

/** The dictation error panel. Progress is on the menu bar icon; the panel
 *  is shown by Rust only for errors. */
export function Panel() {
  const [state, setState] = useState<PanelState>({ state: "hidden" });

  useEffect(() => {
    dictationPanel.snapshot().then(setState).catch(() => {});
    const off = dictationPanel.onState(setState);
    return () => {
      off.then((f) => f());
    };
  }, []);

  if (state.state !== "error") return null;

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
        <div className="flex items-start gap-2.5">
          <span
            className="mt-1 h-2.5 w-2.5 shrink-0 rounded-full"
            style={{ background: "var(--warn)" }}
            aria-hidden="true"
          />
          <div className="min-w-0 flex-1">
            <div className="text-[13px] font-medium">{state.mode || "Dictation"}</div>
            <div className="line-clamp-2 text-[12px]" style={{ color: "var(--fg-2)" }} title={state.message}>
              {state.message}
            </div>
          </div>
          <button
            className="btn-quiet flex h-6 w-6 shrink-0 items-center justify-center rounded-md"
            onClick={() => dictationPanel.cancel()}
            title="Close (Esc)"
            aria-label="Close"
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
        </div>
        {(state.retry || state.raw || state.settings) && (
          <div className="flex justify-end gap-2">
            {state.retry && (
              <button className="btn-primary h-7 rounded-md px-2.5 text-[12px]" onClick={() => dictationPanel.retry()}>
                Retry recognition
              </button>
            )}
            {state.raw && (
              <>
                <button className="btn h-7 rounded-md px-2.5 text-[12px]" onClick={() => dictationPanel.copyRaw()}>
                  Copy raw
                </button>
                <button className="btn-primary h-7 rounded-md px-2.5 text-[12px]" onClick={() => dictationPanel.pasteRaw()}>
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
      </div>
    </div>
  );
}
