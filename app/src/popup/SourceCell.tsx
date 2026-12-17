import { useEffect, useRef } from "react";
import { IconButton } from "@/lib/icons";
import { isBlank } from "./blank";

const MAX_FIELD_HEIGHT = 180;

interface Props {
  text: string;
  open: boolean;
  /** Put the caret in the field (an empty popup waiting for typing). */
  focus: boolean;
  error: string;
  /** A lookup is running: the Run icon takes the accent colour. */
  busy: boolean;
  onToggle: () => void;
  onChange: (text: string) => void;
  /** Runs the text again: translation, Explain or Check, as switched. */
  onTranslate: () => void;
  /** Empties the original and the answer. */
  onClear: () => void;
}

function Chevron({ open }: { open: boolean }) {
  return (
    <svg
      width="10"
      height="10"
      viewBox="0 0 10 10"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.4"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      style={{ transform: open ? "rotate(90deg)" : undefined, transition: "transform 120ms" }}
    >
      <path d="M3.5 2l3 3-3 3" />
    </svg>
  );
}

/**
 * The text being translated. Collapsed: one dimmed line. Open: an editable
 * field; ⌘↵ or Run sends what is in it, Clear empties it and the answer. Run
 * sits at the right of the top line in both, so a lookup can be asked again
 * without opening the field.
 * No length limit here: the whole draft is kept, and text over the limit
 * gets the backend's error when it is sent.
 */
export function SourceCell({
  text,
  open,
  focus,
  error,
  busy,
  onToggle,
  onChange,
  onTranslate,
  onClear,
}: Props) {
  const field = useRef<HTMLTextAreaElement>(null);
  const run = (
    <IconButton
      icon="play"
      label="Run (⌘↵): translate, explain or check, as switched above"
      disabled={isBlank(text)}
      onClick={onTranslate}
      style={busy ? { color: "var(--accent)" } : undefined}
    />
  );

  // The field grows with its text, up to a limit, then scrolls.
  useEffect(() => {
    const el = field.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${Math.min(el.scrollHeight, MAX_FIELD_HEIGHT)}px`;
  }, [text, open]);

  useEffect(() => {
    if (open && focus) field.current?.focus();
  }, [open, focus]);

  return (
    <div
      className={`mx-3 mt-2 shrink-0 rounded-lg border ${open ? "" : "hover-outline"}`}
      style={{ borderColor: "var(--line)" }}
    >
      <div className="flex items-center pr-1">
        <button
          type="button"
          aria-expanded={open}
          onClick={onToggle}
          className="flex min-w-0 flex-1 items-center gap-1.5 rounded-lg px-2.5 py-1.5 text-left text-[12px] outline-none"
          style={{ color: "var(--muted)" }}
        >
          <Chevron open={open} />
          {open ? (
            <span>Original</span>
          ) : (
            <span className="truncate" style={{ color: text ? "var(--fg-2)" : "var(--muted)" }}>
              {text || "Type text to translate"}
            </span>
          )}
        </button>
        {run}
      </div>
      {open && (
        <div className="flex flex-col gap-1.5 px-2.5 pb-2">
          <textarea
            ref={field}
            value={text}
            rows={2}
            placeholder="Type or paste text to translate"
            onChange={(e) => onChange(e.target.value)}
            className="selectable field w-full resize-none rounded-md px-2 py-1.5 text-[13px] leading-normal"
          />
          <div className="flex items-center gap-2">
            {error && (
              <span className="min-w-0 truncate text-[11px]" style={{ color: "var(--warn)" }}>
                {error}
              </span>
            )}
            <span className="flex-1" />
            <IconButton
              icon="eraser"
              label="Clear: empty the original and the answer"
              onClick={onClear}
            />
          </div>
        </div>
      )}
    </div>
  );
}
