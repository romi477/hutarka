import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { popup, type Lang, type Snapshot, type Style } from "@/lib/api";
import { Icon, IconButton, ToggleButton } from "@/lib/icons";
import { TargetMenu } from "./TargetMenu";
import { SourceCell } from "./SourceCell";
import { handleEditKey } from "./editKeys";
import { isBlank } from "./blank";

/** Room around the card for its shadow (window 560 = card 520 + 2 × 20). */
const MARGIN = 20;
/** Window widths: normal, and for long text so it needs less scrolling. */
const WIDTH = 560;
const WIDE_WIDTH = 820;
/** Original plus answer longer than this opens the wide window. */
const WIDE_FROM_CHARS = 1200;
const MENU_HEIGHT = 170;

const ERROR_TITLES: Record<string, string> = {
  no_key: "No Anthropic API key",
  key_refused: "Anthropic refused the API key",
  not_trusted: "Accessibility permission needed",
  too_long: "Text too long",
  api: "The translation failed",
};

const ERROR_HINTS: Record<string, string> = {
  no_key:
    "Add your key in Settings › General to translate. It is stored in app settings, not in ~/Hutarka.",
  key_refused:
    "Check the key in Settings › General: it may be mistyped, revoked or out of credit.",
  not_trusted:
    "Allow Hutarka in System Settings › Privacy & Security › Accessibility, then try again.",
};

function Arrow() {
  return (
    <svg
      width="12"
      height="12"
      viewBox="0 0 12 12"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.4"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M2 6h8M7 3l3 3-3 3" />
    </svg>
  );
}

export function Popup() {
  const [snap, setSnap] = useState<Snapshot | null>(null);
  const [menu, setMenu] = useState(false);
  // The menu takes the window's height from its button down: the window does
  // not move for it (in a corner there may be little), so it scrolls.
  const menuAnchor = useRef<HTMLDivElement>(null);
  const [viewHeight, setViewHeight] = useState(window.innerHeight);
  useEffect(() => {
    const read = () => setViewHeight(window.innerHeight);
    window.addEventListener("resize", read);
    return () => window.removeEventListener("resize", read);
  }, []);
  const menuRoom = Math.max(
    96,
    viewHeight - (menuAnchor.current?.getBoundingClientRect().top ?? 0) - 28 - 8,
  );
  /** The source text as edited in the popup. */
  const [draft, setDraft] = useState("");
  const [open, setOpen] = useState(false);
  const [inputError, setInputError] = useState("");
  /** Why Replace did not paste (the source app or window changed). */
  const [notice, setNotice] = useState("");
  /** The next lookup comes from our own Translate: keep the source cell as it is. */
  const ownRun = useRef(false);
  const wrapper = useRef<HTMLDivElement>(null);
  const answer = useRef<HTMLDivElement>(null);

  // A new lookup: show its text in the source cell, collapsed for a selection,
  // open (to type) for an empty popup.
  const lookupId = snap?.id;
  useEffect(() => {
    if (!snap) return;
    setDraft(snap.text);
    setInputError("");
    setNotice("");
    setMenu(false);
    if (ownRun.current) ownRun.current = false;
    else setOpen(!snap.from_selection);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [lookupId]);

  // A failed request: show the original, to edit and translate again.
  const failedRequest =
    snap?.status === "error" && snap.error_kind === "api" && snap.text !== "";
  useEffect(() => {
    if (failedRequest) setOpen(true);
  }, [failedRequest, lookupId]);

  // Pinned: the popup stays open when it loses focus and follows across Spaces.
  const [pinned, setPinned] = useState(false);
  // The user gave the window a size: the card fills it and the answer scrolls.
  // A popup that opens keeps no button lit: when the window gets the
  // keyboard, whatever button the webview focused (the ×, usually) is let go,
  // and the hover it kept from before it was hidden waits for the mouse.
  useEffect(() => {
    const root = document.documentElement;
    const unfocus = () => {
      if (document.activeElement instanceof HTMLButtonElement)
        document.activeElement.blur();
      root.classList.add("stale-hover");
    };
    const moved = () => root.classList.remove("stale-hover");
    window.addEventListener("focus", unfocus);
    window.addEventListener("pointermove", moved);
    return () => {
      window.removeEventListener("focus", unfocus);
      window.removeEventListener("pointermove", moved);
    };
  }, []);
  const [fixed, setFixed] = useState(false);
  useEffect(() => {
    const off = popup.onFixed(setFixed);
    return () => {
      off.then((f) => f());
    };
  }, []);
  useEffect(() => {
    popup.pinned().then(setPinned);
    const off = popup.onPinned(setPinned);
    return () => {
      off.then((f) => f());
    };
  }, []);

  useEffect(() => {
    popup.snapshot().then((s) => s && setSnap(s));
    // The menu stays open while the answer streams; a new lookup closes it.
    const off = popup.onSnapshot(setSnap);
    return () => {
      off.then((f) => f());
    };
  }, []);

  const width =
    snap && snap.text.length + snap.result.length > WIDE_FROM_CHARS
      ? WIDE_WIDTH
      : WIDTH;

  // The window follows the card's height. The card exists only once the first
  // snapshot arrived, so the observer is attached then (not on mount).
  const hasSnap = snap !== null;
  useLayoutEffect(() => {
    const el = wrapper.current;
    if (!el) return;
    const send = () =>
      popup.resize(
        Math.ceil(el.offsetHeight + (menu ? MENU_HEIGHT : 0)),
        width,
        menu,
      );
    send();
    const observer = new ResizeObserver(send);
    observer.observe(el);
    return () => observer.disconnect();
  }, [menu, hasSnap, width]);

  // The check mark on Copy for a moment, once the answer is copied.
  const [copied, setCopied] = useState(false);
  useEffect(() => setCopied(false), [lookupId]);
  useEffect(() => {
    if (!copied) return;
    const t = setTimeout(() => setCopied(false), 1500);
    return () => clearTimeout(t);
  }, [copied]);
  const copy = useCallback(() => {
    popup.copy();
    setCopied(true);
  }, []);

  const replace = useCallback(() => {
    setNotice("");
    popup.replace().catch((e) => setNotice(String(e)));
  }, []);

  /**
   * Runs the lookup again into `to`: the edited source text if it changed,
   * otherwise the same text; with no text yet, only remembers the choice.
   */
  const run = useCallback(
    (to: Lang, style: Style) => {
      if (!snap) return;
      setMenu(false);
      const edited = !isBlank(draft) && draft !== snap.text;
      if (edited) {
        ownRun.current = true;
        popup.translate(draft, to, style, snap.from_selection).catch((e) => {
          ownRun.current = false;
          setInputError(String(e));
        });
      } else if (snap.text) {
        popup.rerun(to, style);
      } else {
        // Nothing to translate yet: keep the choice for the first translation.
        popup.choose(to, style);
      }
    },
    [snap, draft],
  );

  /** A language, Explain or Check picked: asks again, but text that came with
   *  Open in Editor and was not sent yet waits for Run. */
  const pick = useCallback(
    (to: Lang, style: Style) => {
      if (snap?.status === "idle" && snap.text) {
        setMenu(false);
        popup.choose(to, style);
      } else run(to, style);
    },
    [snap, run],
  );

  // Explain or Check on asks again in that style; off asks again as a plain
  // translation. Explain and Check exclude each other.
  const toggleStyle = useCallback(
    (style: "explain" | "check") => {
      if (!snap) return;
      pick(snap.to, snap.style === style ? "plain" : style);
    },
    [snap, pick],
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!snap) return;
      if (handleEditKey(e, answer.current)) return;
      const typing = (e.target as HTMLElement | null)?.tagName === "TEXTAREA";
      // Run, from anywhere in the popup.
      if (e.key === "Enter" && e.metaKey) {
        e.preventDefault();
        run(snap.to, snap.style);
        return;
      }
      // Inside the source field, plain keys and ⌘C / ⌘V edit text.
      if (
        typing &&
        e.key !== "Escape" &&
        !(e.metaKey && "epk123456789".includes(e.key.toLowerCase()))
      )
        return;
      if (e.key === "Escape") {
        e.preventDefault();
        if (menu) setMenu(false);
        else popup.close();
      } else if (
        e.metaKey &&
        e.key.toLowerCase() === "c" &&
        snap.status === "done"
      ) {
        // Nothing selected (handleEditKey copies a selection): the whole answer.
        e.preventDefault();
        copy();
      } else if (
        e.key === "Enter" &&
        snap.status === "done" &&
        snap.from_selection &&
        snap.kind !== "check"
      ) {
        e.preventDefault();
        replace();
      } else if (e.metaKey && e.key.toLowerCase() === "p") {
        e.preventDefault();
        popup.pin(!pinned);
      } else if (e.metaKey && e.key.toLowerCase() === "e") {
        e.preventDefault();
        toggleStyle("explain");
      } else if (e.metaKey && e.key.toLowerCase() === "k") {
        e.preventDefault();
        toggleStyle("check");
      } else if (e.metaKey && /^[1-9]$/.test(e.key)) {
        e.preventDefault();
        const target = snap.targets[Number(e.key) - 1];
        if (target) pick(target, snap.style);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [snap, menu, run, pick, draft, pinned, replace, copy, toggleStyle]);

  if (!snap) return null;

  const streaming = snap.status === "streaming";
  const done = snap.status === "done";
  const hasAnswer = snap.result !== "" || streaming || done;

  return (
    <div ref={wrapper} style={{ padding: MARGIN }}>
      <div
        className="relative flex flex-col rounded-xl border"
        style={{
          // Never taller than the screen: only the answer scrolls, so the
          // header, the original and the buttons stay reachable.
          maxHeight: window.screen.availHeight - 2 * MARGIN,
          ...(fixed ? { height: `calc(100vh - ${2 * MARGIN}px)` } : {}),
          background: "var(--bg)",
          borderColor: "var(--border)",
          boxShadow: "0 12px 32px rgba(0,0,0,0.22), 0 2px 6px rgba(0,0,0,0.10)",
          backdropFilter: "blur(20px)",
        }}
      >
        {snap.status === "error" && !failedRequest ? (
          <ErrorBody snap={snap} />
        ) : (
          <>
            {/* Drag the header to move the popup: only elements marked data-drag
                (the bar itself and its gaps) start a drag; the window follows the
                mouse from the Rust side. */}
            <div
              data-drag
              onPointerDown={(e) => {
                if (
                  e.button !== 0 ||
                  !(e.target as HTMLElement).hasAttribute("data-drag")
                )
                  return;
                e.preventDefault();
                e.currentTarget.setPointerCapture(e.pointerId);
                popup.dragStart();
              }}
              onPointerMove={(e) => {
                if (e.currentTarget.hasPointerCapture(e.pointerId))
                  popup.dragTo();
              }}
              onPointerUp={(e) => {
                if (e.currentTarget.hasPointerCapture(e.pointerId)) {
                  e.currentTarget.releasePointerCapture(e.pointerId);
                  popup.dragEnd();
                }
              }}
              onPointerCancel={() => popup.dragEnd()}
              className="flex shrink-0 cursor-grab items-center gap-2 pt-2.5 pr-2.5 pl-3.5"
            >
              <div className="relative" ref={menuAnchor}>
                <button
                  type="button"
                  aria-label="Change target language"
                  aria-expanded={menu}
                  onClick={() => setMenu(!menu)}
                  className="flex h-6 items-center gap-1 rounded-md px-2 text-[12px] font-medium"
                  style={{
                    background: menu ? "var(--chip-strong)" : "var(--chip)",
                    color: "var(--fg-2)",
                  }}
                >
                  <Arrow />
                  {snap.to.toLowerCase()}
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
                  >
                    <path d="M2.5 4l2.5 2.5L7.5 4" />
                  </svg>
                </button>
                {menu && (
                  <TargetMenu
                    current={snap.to}
                    targets={snap.targets}
                    onPick={(d) => pick(d, snap.style)}
                    onEditPrompts={() => popup.openSettings("translator")}
                    maxHeight={menuRoom}
                  />
                )}
              </div>
              <span data-drag className="pipe" aria-hidden="true" />
              <ToggleButton
                icon="explain"
                label="Explain: a deep explanation instead of a plain translation (⌘E)"
                on={snap.style === "explain"}
                onToggle={() => toggleStyle("explain")}
              />
              <ToggleButton
                icon="check"
                label="Check: is the text correct? A better version if not (⌘K)"
                on={snap.style === "check"}
                onToggle={() => toggleStyle("check")}
              />
              <span data-drag className="flex-1 self-stretch" />
              <span
                data-drag
                className="flex items-center gap-1.5 text-[11px]"
                style={{ color: streaming ? "var(--accent)" : "var(--muted)" }}
              >
                {streaming ? (
                  <>
                    <svg
                      className="animate-spin"
                      width="12"
                      height="12"
                      viewBox="0 0 12 12"
                      fill="none"
                      stroke="currentColor"
                      strokeWidth="1.5"
                      strokeLinecap="round"
                      aria-hidden="true"
                    >
                      <path d="M6 1.5a4.5 4.5 0 1 1-4.5 4.5" />
                    </svg>
                    {snap.kind === "explain"
                      ? "Explaining…"
                      : snap.kind === "check"
                        ? "Checking…"
                        : "Translating…"}
                  </>
                ) : (
                  done &&
                  `${modelName(snap.model)} · ${(snap.ms / 1000).toFixed(1)} s`
                )}
              </span>
              <div className="flex shrink-0 items-center gap-1">
                <ToggleButton
                  icon="pin"
                  label="Pin: keep open when it loses focus, on every Space (⌘P)"
                  on={pinned}
                  onToggle={() => popup.pin(!pinned)}
                />
                <CloseButton />
              </div>
            </div>
            <SourceCell
              key={snap.id}
              text={draft}
              open={open}
              focus={open && !snap.from_selection}
              error={inputError}
              busy={streaming}
              onToggle={() => setOpen(!open)}
              onChange={(t) => {
                setInputError("");
                setDraft(t);
              }}
              onTranslate={() => run(snap.to, snap.style)}
              onClear={() => {
                setDraft("");
                setInputError("");
                popup.clear();
              }}
            />
            {failedRequest && (
              <div className="flex items-start gap-2 px-4 pt-2 pb-3">
                <span
                  className="selectable min-w-0 flex-1 leading-snug"
                  style={{ color: "var(--warn)" }}
                >
                  {ERROR_TITLES.api}: {snap.error}
                </span>
                <IconButton
                  icon="retry"
                  label="Retry"
                  onClick={() => run(snap.to, snap.style)}
                  style={{ color: "var(--accent)" }}
                />
              </div>
            )}
            {hasAnswer && (
              <div
                ref={answer}
                className={`selectable min-h-0 overflow-y-auto px-4 pt-2 pb-3.5 text-[14px] leading-normal whitespace-pre-wrap ${fixed ? "flex-1" : ""}`}
              >
                <Formatted text={snap.result} />
                {streaming && (
                  <span
                    className="ml-0.5 inline-block h-4 w-0.5 animate-pulse align-[-3px]"
                    style={{ background: "var(--accent)" }}
                  />
                )}
              </div>
            )}
            <div
              className="flex shrink-0 items-center gap-1.5 rounded-b-xl border-t py-2 pr-5 pl-5"
              style={{
                borderColor: "var(--line)",
                background: "var(--footer)",
              }}
            >
              {(notice || snap.journal_error) && (
                <span
                  className="min-w-0 truncate text-[11px]"
                  style={{ color: "var(--warn)" }}
                  title={notice || snap.journal_error}
                >
                  {notice || snap.journal_error}
                </span>
              )}
              <span className="flex-1" />
              <IconButton
                icon={copied ? "check" : "copy"}
                label={copied ? "Copied" : "Copy the answer (⌘C)"}
                disabled={!done}
                onClick={copy}
              />
              {snap.from_selection && snap.kind !== "check" && (
                <IconButton
                  icon="replace"
                  label="Replace: paste the answer over the selection (↵)"
                  disabled={!done}
                  onClick={replace}
                />
              )}
            </div>
            <ResizeGrip left />
            <ResizeGrip />
          </>
        )}
      </div>
    </div>
  );
}

/** A bottom corner that resizes the window (`left`: the bottom-left one, which
 * moves the left edge); the size then stays until the popup closes. */
function ResizeGrip({ left = false }: { left?: boolean }) {
  return (
    <div
      title="Resize"
      onPointerDown={(e) => {
        if (e.button !== 0) return;
        e.preventDefault();
        e.currentTarget.setPointerCapture(e.pointerId);
        popup.resizeStart(left);
      }}
      onPointerMove={(e) => {
        if (e.currentTarget.hasPointerCapture(e.pointerId)) popup.resizeTo();
      }}
      onPointerUp={(e) => {
        if (e.currentTarget.hasPointerCapture(e.pointerId)) {
          e.currentTarget.releasePointerCapture(e.pointerId);
          popup.resizeEnd();
        }
      }}
      onPointerCancel={() => popup.resizeEnd()}
      className={`absolute bottom-0 flex h-4 w-4 items-end ${left ? "left-0 justify-start" : "right-0 justify-end"}`}
      style={{ cursor: left ? "nesw-resize" : "nwse-resize", color: "var(--muted)" }}
    >
      <svg
        width="10"
        height="10"
        viewBox="0 0 10 10"
        fill="none"
        stroke="currentColor"
        strokeWidth="1.2"
        strokeLinecap="round"
        aria-hidden="true"
        className={`pointer-events-none mb-1 ${left ? "ml-1 -scale-x-100" : "mr-1"}`}
      >
        <path d="M9 3L3 9M9 6.5L6.5 9" />
      </svg>
    </div>
  );
}

/** The ×, always in the header: the one way to close besides Esc. */
function CloseButton() {
  return (
    <button
      type="button"
      title="Close (Esc)"
      aria-label="Close"
      tabIndex={-1}
      onClick={() => {
        document.documentElement.classList.add("stale-hover");
        popup.close();
      }}
      className="btn-quiet flex h-6 w-7 shrink-0 items-center justify-center rounded-md"
    >
      <Icon name="close" />
    </button>
  );
}

function ErrorBody({ snap }: { snap: Snapshot }) {
  const kind = snap.error_kind ?? "api";
  const action =
    kind === "no_key" || kind === "key_refused"
      ? { label: "Open Settings", run: () => popup.openSettings("general") }
      : kind === "not_trusted"
        ? {
            label: "Open Accessibility Settings",
            run: () => popup.openAccessibility(),
          }
        : null;
  return (
    <>
      <div className="flex items-start gap-2.5 pt-3.5 pr-2.5 pb-3 pl-4">
        <svg
          width="18"
          height="18"
          viewBox="0 0 18 18"
          fill="none"
          stroke="var(--warn)"
          strokeWidth="1.5"
          strokeLinecap="round"
          strokeLinejoin="round"
          role="img"
          aria-label="Warning"
          className="mt-px shrink-0"
        >
          <path d="M9 2.5l7 12.5H2z" />
          <path d="M9 7.5v3.5M9 13.2v.1" />
        </svg>
        <div className="flex flex-1 flex-col gap-1">
          <span className="font-semibold">{ERROR_TITLES[kind]}</span>
          <span
            className="selectable leading-snug"
            style={{ color: "var(--fg-2)" }}
          >
            {ERROR_HINTS[kind] ?? snap.error}
          </span>
        </div>
        <CloseButton />
      </div>
      <div
        className="flex items-center gap-1.5 rounded-b-xl border-t px-2.5 py-2"
        style={{ borderColor: "var(--line)", background: "var(--footer)" }}
      >
        {action && (
          <IconButton
            icon="settings"
            label={action.label}
            onClick={action.run}
            style={{ color: "var(--accent)" }}
          />
        )}
        <span className="flex-1" />
        <span className="text-[11px]" style={{ color: "var(--muted)" }}>
          Esc to close
        </span>
      </div>
    </>
  );
}

/**
 * The answer as plain text, except the bits of Markdown models add anyway:
 * `**bold**` is shown bold, leading `#` of a heading line is dropped.
 */
function Formatted({ text }: { text: string }) {
  const cleaned = text.replace(/^#{1,6}\s+/gm, "");
  const parts = cleaned.split(/\*\*(.+?)\*\*/g);
  return (
    <>
      {parts.map((part, i) =>
        i % 2 === 1 ? (
          <b key={i} className="font-semibold">
            {part}
          </b>
        ) : (
          part
        ),
      )}
    </>
  );
}

/** "claude-haiku-5-5" → "Haiku". */
function modelName(model: string): string {
  const m = model.match(/claude-([a-z]+)/);
  return m ? m[1][0].toUpperCase() + m[1].slice(1) : model;
}
