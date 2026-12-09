import { useEffect, useState } from "react";
import {
  type ImportStatus,
  type MeetingLanguage,
  settings,
  youtube,
} from "@/lib/api";

const field = { background: "var(--field)", borderColor: "var(--border)" };

/** From YouTube link…: a link and a language in, a meeting out. */
export function Import() {
  const [url, setUrl] = useState("");
  const [language, setLanguage] = useState<MeetingLanguage>("auto");
  const [running, setRunning] = useState<ImportStatus | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    settings
      .get()
      .then((s) => setLanguage(s.meeting_language))
      .catch(() => {});
    youtube
      .status()
      .then((s) => setRunning(s))
      .catch(() => {});
    const off = youtube.onEvent((e) => {
      if (e.kind === "progress") {
        setRunning((r) => ({
          url: r?.url ?? "",
          title: e.title,
          percent: e.percent,
        }));
      } else {
        setRunning(null);
        setError(e.kind === "failed" ? e.error : null);
        if (e.kind === "done") setUrl("");
      }
    });
    return () => {
      off.then((f) => f());
    };
  }, []);

  const start = () => {
    setError(null);
    youtube
      .start(url, language)
      .then(() => setRunning({ url, title: null, percent: 0 }))
      .catch((e) => setError(String(e)));
  };

  return (
    <div className="flex h-screen flex-col gap-3 px-5 py-4 text-[13px]">
      {running ? (
        <>
          <div className="truncate font-medium">
            {running.title ?? "Getting the video…"}
          </div>
          <div
            className="h-[6px] overflow-hidden rounded-full"
            style={{ background: "var(--chip)" }}
          >
            <div
              className="h-full"
              style={{
                width: `${Math.min(100, running.percent)}%`,
                background: "var(--accent)",
              }}
            />
          </div>
          <div className="flex items-center gap-2">
            <span className="flex-1 text-[12px]" style={{ color: "var(--muted)" }}>
              {running.percent.toFixed(0)}%
            </span>
            <button
              className="btn rounded-md px-3 py-1"
              onClick={() => youtube.cancel()}
            >
              Cancel
            </button>
          </div>
        </>
      ) : (
        <form
          className="flex flex-col gap-3"
          onSubmit={(e) => {
            e.preventDefault();
            start();
          }}
        >
          <input
            autoFocus
            aria-label="YouTube link"
            placeholder="https://www.youtube.com/watch?v=…"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            className="h-[28px] rounded-md border px-2"
            style={field}
          />
          <div className="flex items-center gap-2">
            <select
              aria-label="Language"
              value={language}
              onChange={(e) => setLanguage(e.target.value as MeetingLanguage)}
              className="h-[28px] rounded-md border px-2"
              style={field}
            >
              <option value="auto">Auto</option>
              <option value="russian">Russian</option>
            </select>
            <span className="flex-1" />
            <button
              type="submit"
              className="btn-primary rounded-md px-3 py-1"
              disabled={!url.trim()}
            >
              Import
            </button>
          </div>
        </form>
      )}
      {error && (
        <div className="selectable text-[12px]" style={{ color: "var(--warn)" }}>
          {error}
        </div>
      )}
      <p className="m-0 mt-auto text-[12px]" style={{ color: "var(--muted)" }}>
        The audio becomes a meeting and is transcribed in this language. Find
        voices and Correct are in the meeting window.
      </p>
    </div>
  );
}
