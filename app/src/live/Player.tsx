import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from "react";
import { live } from "@/lib/api";
import { Icon } from "@/lib/icons";

/** `1:05`, or `1:02:05` past an hour. */
function clock(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor(s / 60) % 60;
  const sec = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
}

const RULER = 14;
const ROW = 20;
const HEIGHT = RULER + ROW * 2;
/** A bar is this wide, then this much space, in pixels. */
const BAR = 2;
const GAP = 1;
/** One level is a tenth of a second. */
const STEP_MS = 100;
const MIN_SPAN_MS = 5_000;
const LIVE_SPAN_MS = 60_000;
/** Seconds between ruler labels: the first with room for a label. */
const TICKS_S = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600];

export type PlayerHandle = {
  /** Puts the cursor at `ms` (the strip shows it), without playing. */
  seekTo: (ms: number) => void;
};

type Track = "me" | "them";

/**
 * What a meeting sounds like: a strip for each track (you, then the other
 * side), a bar for every tenth of a second, a time ruler above, and a player.
 * Click or drag to put the cursor somewhere, the wheel or two fingers to
 * scroll, pinch (or the + and − buttons) to zoom; Space plays and pauses.
 *
 * While recording the newest sound comes in live (the recorder's levels) and
 * the strip follows it; what was recorded before the window opened is read
 * from the saved files. Playing reads the saved files too, so it reaches as
 * far as they have been written (a few seconds behind the live edge).
 */
export const Player = forwardRef<
  PlayerHandle,
  {
    folder: string;
    /** The folder this meeting had before a rename: on a change from it the
     * sound goes on from the new folder instead of a new meeting starting. */
    renamedFrom?: string | null;
    recording: boolean;
    muted: boolean;
    /** Length of a finished meeting, when known. */
    durationMs: number | null;
    /** Folded: levels are still kept, nothing is drawn and no controls show. */
    hidden: boolean;
    /** Called as the cursor moves (about ten times a second while playing);
     * `jump` when the user moved it or started playing, not as the sound runs. */
    onCursor: (ms: number, playing: boolean, jump: boolean) => void;
  }
>(function Player(
  { folder, renamedFrom, recording, muted, durationMs, hidden, onCursor },
  ref,
) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const levels = useRef<Record<Track, number[]>>({ me: [], them: [] });
  /** Meeting time of the newest live level. */
  const edge = useRef(0);
  const view = useRef({ start: 0, span: LIVE_SPAN_MS, follow: true });
  const cursor = useRef(0);
  const audio = useRef<Record<Track, HTMLAudioElement> | null>(null);
  const dir = useRef("");
  const loaded = useRef(false);
  /** A play asked for before this meeting's files were known: started once they are. */
  const pendingFrom = useRef<number | null>(null);
  const [playing, setPlaying] = useState(false);
  const [time, setTime] = useState(0);
  const [following, setFollowing] = useState(true);
  const [available, setAvailable] = useState(false);
  /** Tracks switched off by a click on their name: still clocked, not heard. */
  const [off, setOff] = useState<Record<Track, boolean>>({ me: false, them: false });
  const offRef = useRef(off);
  offRef.current = off;
  const props = useRef({ muted, hidden, recording, durationMs, onCursor, renamedFrom });
  props.current = { muted, hidden, recording, durationMs, onCursor, renamedFrom };
  const playingRef = useRef(false);
  /** The meeting shown, for results that arrive later. */
  const folderRef = useRef(folder);
  folderRef.current = folder;
  /** Which tracks have sound files; a missing one is neither played nor waited for. */
  const present = useRef<Record<Track, boolean>>({ me: true, them: true });
  /** Bumped by every Pause, seek-less restart and new meeting: a Play still waiting for a file to load gives up. */
  const playToken = useRef(0);
  const readToken = useRef(0);

  /** Length of what is known, in milliseconds. */
  const total = useCallback(() => {
    const l = levels.current;
    const known = Math.max(l.me.length, l.them.length) * STEP_MS;
    return Math.max(known, props.current.durationMs ?? 0, edge.current);
  }, []);

  const clampView = useCallback(() => {
    const v = view.current;
    const all = Math.max(total(), MIN_SPAN_MS);
    v.span = Math.min(Math.max(v.span, MIN_SPAN_MS), all);
    v.start = Math.min(Math.max(v.start, 0), Math.max(0, all - v.span));
  }, [total]);

  const draw = useCallback(() => {
    const c = canvas.current;
    const ctx = c?.getContext("2d");
    if (!c || !ctx || props.current.hidden) return;
    const ratio = window.devicePixelRatio || 1;
    const w = c.clientWidth;
    if (w === 0) return;
    if (c.width !== Math.round(w * ratio) || c.height !== Math.round(HEIGHT * ratio)) {
      c.width = Math.round(w * ratio);
      c.height = Math.round(HEIGHT * ratio);
    }
    ctx.setTransform(ratio, 0, 0, ratio, 0, 0);
    ctx.clearRect(0, 0, w, HEIGHT);
    clampView();
    const v = view.current;
    const css = getComputedStyle(document.documentElement);
    const color = (name: string) => css.getPropertyValue(name).trim();
    const x_of = (ms: number) => ((ms - v.start) / v.span) * w;

    // Ruler.
    const tick = TICKS_S.find((s) => (s * 1000 * w) / v.span >= 64) ?? 3600;
    ctx.font = "10px -apple-system, system-ui, sans-serif";
    ctx.textBaseline = "top";
    ctx.fillStyle = color("--muted");
    ctx.strokeStyle = color("--border");
    ctx.lineWidth = 1;
    for (let s = Math.ceil(v.start / 1000 / tick) * tick; s * 1000 <= v.start + v.span; s += tick) {
      const x = Math.round(x_of(s * 1000)) + 0.5;
      ctx.beginPath();
      ctx.moveTo(x, RULER - 4);
      ctx.lineTo(x, HEIGHT);
      ctx.stroke();
      ctx.fillText(clock(s * 1000), x + 3, 1);
    }

    // Strips.
    const cols = Math.max(1, Math.floor(w / (BAR + GAP)));
    const tracks: { key: Track; color: string; dim: boolean }[] = [
      {
        key: "me",
        color: color("--accent"),
        dim: (props.current.muted && props.current.recording) || offRef.current.me,
      },
      { key: "them", color: color("--fg-2"), dim: offRef.current.them },
    ];
    tracks.forEach(({ key, color: fill, dim }, row) => {
      const mid = RULER + row * ROW + ROW / 2;
      const data = levels.current[key];
      ctx.fillStyle = color("--border");
      ctx.fillRect(0, mid - 0.5, w, 1);
      ctx.fillStyle = fill;
      ctx.globalAlpha = dim ? 0.3 : 1;
      for (let k = 0; k < cols; k++) {
        const t0 = v.start + (k / cols) * v.span;
        const t1 = v.start + ((k + 1) / cols) * v.span;
        const from = Math.floor(t0 / STEP_MS);
        const to = Math.max(from + 1, Math.ceil(t1 / STEP_MS));
        let peak = 0;
        for (let i = from; i < to && i < data.length; i++) {
          const level = data[i];
          if (level > peak) peak = level;
        }
        if (from >= data.length) continue;
        // Speech sits around the middle of the 0 to 1 scale: stretch it.
        const bar = Math.max(1, Math.min(1, (peak / 255) * 1.5) * (ROW - 2));
        ctx.fillRect(k * (BAR + GAP), mid - bar / 2, BAR, bar);
      }
      ctx.globalAlpha = 1;
    });

    // Cursor.
    const x = x_of(cursor.current);
    if (x >= 0 && x <= w) {
      ctx.fillStyle = color("--warn");
      ctx.fillRect(Math.round(x) - 1, 0, 2, HEIGHT);
    }
  }, [clampView]);

  const setCursor = useCallback(
    (ms: number, jump = false) => {
      cursor.current = Math.max(0, ms);
      setTime(cursor.current);
      props.current.onCursor(cursor.current, playingRef.current, jump);
      draw();
    },
    [draw],
  );

  /** The two files, made on first use. */
  const tracks = () => {
    if (!audio.current) {
      const make = () => {
        const a = new Audio();
        a.preload = "auto";
        return a;
      };
      audio.current = { me: make(), them: make() };
      audio.current.me.muted = offRef.current.me;
      audio.current.them.muted = offRef.current.them;
    }
    return audio.current;
  };

  /** Points both players at the finished files, once. */
  const load = useCallback(() => {
    if (!dir.current || loaded.current) return;
    const a = tracks();
    for (const key of ["me", "them"] as const) {
      const src = live.audioUrl(`${dir.current}/${key}.m4a`);
      a[key].src = src;
      a[key].load();
    }
    loaded.current = true;
  }, []);

  const pause = useCallback(() => {
    playToken.current += 1;
    const a = audio.current;
    a?.me.pause();
    a?.them.pause();
    playingRef.current = false;
    setPlaying(false);
    props.current.onCursor(cursor.current, false, false);
  }, []);

  const seekAudio = useCallback((ms: number) => {
    const a = audio.current;
    if (!a || !loaded.current) return;
    a.me.currentTime = ms / 1000;
    a.them.currentTime = ms / 1000;
  }, []);

  const play = useCallback(
    (from?: number) => {
      // Nothing plays while the meeting records: its files are still growing.
      if (props.current.recording) return;
      if (from !== undefined) cursor.current = Math.max(0, from);
      // A cursor at the very end (when it is known) starts over.
      const end = total();
      if (end > 0 && cursor.current >= end - 200) cursor.current = 0;
      load();
      // The files of the shown meeting are not known yet (the sources may
      // still be the previous meeting's): wait for them, never play those.
      if (!loaded.current) {
        pendingFrom.current = cursor.current;
        return;
      }
      const a = tracks();
      const token = ++playToken.current;
      for (const key of ["me", "them"] as const) {
        if (!present.current[key]) continue;
        const el = a[key];
        const go = () => {
          // Paused, or the meeting changed, while the file was loading.
          if (token !== playToken.current) return;
          el.currentTime = cursor.current / 1000;
          void el.play().catch(() => {
            /* a track with no file stays silent */
          });
        };
        if (el.readyState >= 1) go();
        else el.addEventListener("loadedmetadata", go, { once: true });
      }
      playingRef.current = true;
      setPlaying(true);
      props.current.onCursor(cursor.current, true, true);
    },
    [load, total],
  );

  const seekRef = useRef((_ms: number) => {});
  useImperativeHandle(
    ref,
    () => ({
      seekTo: (ms) => {
        const v = view.current;
        if (ms < v.start || ms > v.start + v.span)
          v.start = Math.max(0, ms - v.span * 0.1);
        seekRef.current(ms);
      },
    }),
    [play],
  );

  // Space plays and pauses wherever the window's focus is, whether the strips
  // show or are folded (the sound is there either way). Only a field where Space is typed or chosen keeps it
  // (a text field, a select, a menu, a checkbox, the strip's own Space).
  // A button in focus (a line's time, Translate, Play itself) does not get
  // it: the key would press that button, which rewinds or jumps.
  useEffect(() => {
    if (!available || recording) return;
    const keepsSpace = (t: EventTarget | null) =>
      t instanceof HTMLElement &&
      (t.isContentEditable ||
        t.closest(
          "input, textarea, select, [role=slider], [role=menu], [role=listbox]",
        ));
    const own = (e: KeyboardEvent) =>
      e.key === " " &&
      !e.isComposing &&
      !e.ctrlKey &&
      !e.metaKey &&
      !e.altKey &&
      !e.shiftKey &&
      !keepsSpace(e.target);
    const onKey = (e: KeyboardEvent) => {
      if (!own(e) || e.repeat || e.defaultPrevented) return;
      e.preventDefault();
      if (playingRef.current) pause();
      else play();
    };
    // A button is pressed when Space is let go: that must not happen either.
    const onKeyUp = (e: KeyboardEvent) => {
      if (own(e)) e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    window.addEventListener("keyup", onKeyUp);
    return () => {
      window.removeEventListener("keydown", onKey);
      window.removeEventListener("keyup", onKeyUp);
    };
  }, [available, recording, play, pause]);

  // While playing: the cursor follows the audio, the strip follows the cursor.
  useEffect(() => {
    if (!playing) return;
    let last = 0;
    let frame = 0;
    const tick = (now: number) => {
      const a = audio.current;
      if (a && now - last >= 100) {
        last = now;
        // The tracks are one recording, clocked by the longest one that
        // has a file; the others are pulled back in line while they play.
        const keys = (["me", "them"] as const).filter(
          (k) => present.current[k] && !a[k].error,
        );
        if (keys.length === 0) {
          pause();
          return;
        }
        // The first play after opening a meeting: the files are still
        // loading and read 0:00. Wait for them, or the cursor is pulled to
        // the start before the play from the cursor begins.
        if (keys.some((k) => a[k].readyState < 1)) {
          frame = requestAnimationFrame(tick);
          return;
        }
        const lead = keys.reduce(
          (best, k) => ((a[k].duration || 0) > (a[best].duration || 0) ? k : best),
          keys[0],
        );
        const leader = a[lead];
        const ms = leader.currentTime * 1000;
        for (const k of keys) {
          const f = a[k];
          if (
            k !== lead &&
            !f.ended &&
            f.readyState >= 1 &&
            leader.currentTime < (f.duration || Infinity) &&
            Math.abs(f.currentTime - leader.currentTime) > 0.15
          ) {
            f.currentTime = leader.currentTime;
          }
        }
        const v = view.current;
        if (ms < v.start || ms > v.start + v.span) {
          v.start = Math.max(0, ms - v.span * 0.1);
          v.follow = false;
          setFollowing(false);
        }
        setCursor(ms);
        if (keys.every((k) => a[k].ended)) {
          pause();
          return;
        }
      }
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [playing, pause, setCursor]);

  /** Finds the saved files, so they can play at once, then reads their
   * levels; `fresh` (a recording just ended) lets them replace the live ones. */
  const readSaved = useCallback(
    async (fresh: boolean) => {
      const token = ++readToken.current;
      const stale = () => token !== readToken.current;
      const folder = folderRef.current;
      try {
        const s = await live.sound(folder);
        if (stale()) return;
        dir.current = s.dir;
        const recording = props.current.recording;
        if (!recording) {
          present.current = { me: s.me, them: s.them };
          view.current = { start: 0, span: Math.max(total(), MIN_SPAN_MS), follow: false };
          setFollowing(false);
        }
        setAvailable(s.me || s.them || recording);
        draw();
        const pending = pendingFrom.current;
        pendingFrom.current = null;
        if (pending !== null && !recording) play(pending);
      } catch {
        if (!stale()) dir.current = "";
        return;
      }
      // Without levels the strips stay flat; the sound plays all the same.
      const w = await live.waveform(folder).catch(() => null);
      if (!w || stale()) return;
      const whole = view.current.span >= Math.max(total(), MIN_SPAN_MS);
      for (const key of ["me", "them"] as const) {
        const data = levels.current[key];
        // What came in live while this was read stays, unless the
        // recording has ended and the file is the whole truth.
        w[key].forEach((level, i) => {
          if (fresh || data[i] === undefined) data[i] = level;
        });
      }
      // The length may be known only now: a strip that showed all still does.
      if (whole && !props.current.recording) view.current.span = Math.max(total(), MIN_SPAN_MS);
      draw();
    },
    [draw, total, play],
  );

  // A new meeting: forget the old sound, read the saved files.
  const shownFolder = useRef(folder);
  useEffect(() => {
    const before = shownFolder.current;
    shownFolder.current = folder;
    // The same meeting renamed: its files moved, so read them at the new
    // path and play on from where the sound was.
    if (before && folder && before !== folder && props.current.renamedFrom === before) {
      const resume = playingRef.current ? cursor.current : null;
      pause();
      loaded.current = false;
      dir.current = "";
      pendingFrom.current = resume;
      readSaved(false);
      return () => {
        readToken.current += 1;
      };
    }
    levels.current = { me: [], them: [] };
    edge.current = 0;
    loaded.current = false;
    dir.current = "";
    pendingFrom.current = null;
    // Let go of the previous meeting's files, so nothing can play them.
    for (const key of ["me", "them"] as const) {
      const el = audio.current?.[key];
      if (!el) continue;
      el.pause();
      el.removeAttribute("src");
      el.load();
    }
    present.current = { me: true, them: true };
    pause();
    cursor.current = 0;
    setTime(0);
    setAvailable(false);
    props.current.onCursor(0, false, true);
    view.current = { start: 0, span: LIVE_SPAN_MS, follow: true };
    setFollowing(true);
    readToken.current += 1;
    if (!folder) {
      draw();
      return;
    }
    readSaved(false);
    return () => {
      readToken.current += 1;
    };
    // The folder is the only thing that starts a new meeting.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [folder]);

  // The recording ended: what was played or drawn so far came from files
  // that were still growing (and the folder may keep its name), so read them
  // again whole.
  const wasRecording = useRef(recording);
  useEffect(() => {
    if (wasRecording.current && !recording && folderRef.current) {
      pause();
      loaded.current = false;
      readSaved(true);
    }
    wasRecording.current = recording;
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [recording]);

  // Live levels.
  useEffect(() => {
    const off = live.onLevel(({ me, them, at, folder: from }) => {
      // Only the recording's own sound, and only into the recording's strips.
      if (!props.current.recording || from !== folderRef.current) return;
      const i = Math.floor(at / STEP_MS);
      for (const [key, value] of [["me", me], ["them", them]] as const) {
        const data = levels.current[key];
        // A gap stays empty: the saved file may fill it in.
        data[i] = Math.round(value * 255);
      }
      edge.current = at;
      setAvailable(true);
      const v = view.current;
      if (v.follow) v.start = Math.max(0, at - v.span);
      draw();
    });
    return () => {
      off.then((f) => f());
    };
  }, [draw]);

  // Size and look changes.
  useEffect(() => {
    const observer = new ResizeObserver(draw);
    if (canvas.current) observer.observe(canvas.current);
    const colors = window.matchMedia("(prefers-color-scheme: dark)");
    colors.addEventListener("change", draw);
    return () => {
      observer.disconnect();
      colors.removeEventListener("change", draw);
    };
  }, [draw]);
  useEffect(draw, [muted, hidden, durationMs, off, draw]);
  // A track switched off keeps playing in step, silently.
  useEffect(() => {
    const a = audio.current;
    if (a) {
      a.me.muted = off.me;
      a.them.muted = off.them;
    }
  }, [off]);
  useEffect(
    () => () => {
      const a = audio.current;
      for (const el of a ? [a.me, a.them] : []) {
        el.pause();
        el.removeAttribute("src");
        el.load();
      }
    },
    [],
  );

  const timeAt = (clientX: number) => {
    const c = canvas.current;
    if (!c) return 0;
    const rect = c.getBoundingClientRect();
    const v = view.current;
    return v.start + ((clientX - rect.left) / rect.width) * v.span;
  };

  const seek = (ms: number) => {
    const to = Math.min(Math.max(ms, 0), Math.max(0, total()));
    seekAudio(to);
    setCursor(to, true);
  };
  seekRef.current = seek;

  const zoom = useCallback(
    (factor: number, anchorMs?: number) => {
      const v = view.current;
      const anchor = anchorMs ?? v.start + v.span / 2;
      const ratio = (anchor - v.start) / v.span;
      v.span /= factor;
      clampView();
      v.start = anchor - ratio * v.span;
      clampView();
      v.follow = false;
      setFollowing(false);
      draw();
    },
    [clampView, draw],
  );

  // Wheel: scroll, or zoom with a pinch (ctrl) — it needs to be non-passive.
  useEffect(() => {
    const c = canvas.current;
    if (!c) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const v = view.current;
      if (e.ctrlKey) {
        zoom(Math.exp(-e.deltaY * 0.01), timeAt(e.clientX));
        return;
      }
      const delta = Math.abs(e.deltaX) > Math.abs(e.deltaY) ? e.deltaX : e.deltaY;
      v.start += (delta / c.clientWidth) * v.span;
      clampView();
      const atEdge = props.current.recording && v.start + v.span >= total() - 1000;
      v.follow = atEdge;
      setFollowing(atEdge);
      draw();
    };
    c.addEventListener("wheel", onWheel, { passive: false });
    return () => c.removeEventListener("wheel", onWheel);
  });

  const dragging = useRef(false);

  const visible = !hidden && available;
  const end = total();

  return (
    <div
      className="shrink-0"
      style={{
        background: "var(--chrome)",
        borderTop: "1px solid var(--chrome-line)",
        borderBottom: "1px solid var(--chrome-line)",
        display: visible ? undefined : "none",
      }}
      aria-label="Sound of the meeting"
    >
      <div className="px-4 py-1.5">
      <div className="grid grid-cols-[auto_minmax(0,1fr)] gap-x-2">
        <div
          className="flex shrink-0 flex-col text-[11px]"
          style={{ color: "var(--muted)", height: HEIGHT, paddingTop: RULER }}
        >
          {(["me", "them"] as const).map((key) => (
            <button
              key={key}
              type="button"
              className="flex items-center rounded px-0.5 text-left hover:opacity-80"
              style={{
                height: ROW,
                color: off[key] ? "var(--off)" : undefined,
                textDecoration: off[key] ? "line-through" : undefined,
                textDecorationColor: "var(--off)",
                textDecorationThickness: "2px",
              }}
              title={
                off[key]
                  ? `Play the ${key === "me" ? "microphone" : "computer's sound"} again`
                  : `Switch off the ${key === "me" ? "microphone" : "computer's sound"} in the player`
              }
              aria-label={key === "me" ? "Me" : "Them"}
              aria-pressed={off[key]}
              onClick={() => setOff((o) => ({ ...o, [key]: !o[key] }))}
            >
              {key === "me" ? (muted && recording ? "Me · muted" : "Me") : "Them"}
            </button>
          ))}
        </div>
        <canvas
          ref={canvas}
          tabIndex={0}
          role="slider"
          aria-label="Position in the meeting"
          aria-valuemin={0}
          aria-valuemax={Math.round(end / 1000)}
          aria-valuenow={Math.round(time / 1000)}
          aria-valuetext={clock(time)}
          className="block w-full min-w-0 cursor-pointer outline-none"
          style={{ height: HEIGHT, touchAction: "none" }}
          onPointerDown={(e) => {
            dragging.current = true;
            e.currentTarget.setPointerCapture(e.pointerId);
            e.currentTarget.focus();
            seek(timeAt(e.clientX));
          }}
          onPointerMove={(e) => {
            if (dragging.current) seek(timeAt(e.clientX));
          }}
          onPointerUp={() => {
            dragging.current = false;
          }}
          onPointerCancel={() => {
            dragging.current = false;
          }}
          onKeyDown={(e) => {
            if (e.key === " ") {
              e.preventDefault();
              if (playing) pause();
              else play();
            } else if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
              e.preventDefault();
              seek(cursor.current + (e.key === "ArrowRight" ? 5000 : -5000));
            }
          }}
        />
      </div>
      </div>
      <div
        className="grid grid-cols-[1fr_auto_1fr] items-center gap-2 border-t px-4 py-1 text-[11px]"
        style={{ color: "var(--muted)", borderColor: "var(--line)" }}
        role="toolbar"
        aria-label="Player controls"
      >
        <button
          type="button"
          className="btn flex h-6 w-7 items-center justify-center rounded-md"
          title={
            recording
              ? "Playback is available after the recording stops"
              : playing
                ? "Pause playback (Space)"
                : "Play from the cursor (Space)"
          }
          aria-label={playing ? "Pause playback" : "Play"}
          disabled={recording}
          style={playing ? { background: "var(--accent-soft)", color: "var(--accent)" } : undefined}
          onClick={() => (playing ? pause() : play())}
        >
          <Icon name={playing ? "pause" : "play"} />
        </button>
        <span className="text-center tabular-nums" style={{ color: "var(--fg-2)" }}>
          {clock(time)} / {clock(end)}
        </span>
        <div className="flex items-center justify-end gap-2">
          {recording && !following && (
            <button
              type="button"
              className="btn-quiet h-5 rounded px-1.5"
              title="Follow the sound being recorded"
              onClick={() => {
                const v = view.current;
                v.follow = true;
                v.start = Math.max(0, edge.current - v.span);
                setFollowing(true);
                draw();
              }}
            >
              Live
            </button>
          )}
          {(
            [
              ["Zoom out", "−", 0.5],
              ["Zoom in", "+", 2],
            ] as const
          ).map(([label, glyph, factor]) => (
            <button
              key={label}
              type="button"
              className="btn-quiet h-5 w-5 rounded"
              title={label}
              aria-label={label}
              onClick={() => zoom(factor)}
            >
              {glyph}
            </button>
          ))}
        </div>
      </div>
    </div>
  );
});
