import { useEffect, useMemo, useState } from "react";
import { settings, type SettingsView } from "@/lib/api";
import { GeneralPane } from "./GeneralPane";
import { AudioPane } from "./AudioPane";
import { SpeechPane } from "./SpeechPane";
import { TranslatorPane } from "./TranslatorPane";
import { SaveBusContext, createSaveBus } from "./saveBus";

const SECTIONS = [
  { id: "general", label: "General" },
  { id: "translator", label: "Translation" },
  { id: "speech", label: "Speech" },
  { id: "audio", label: "Audio capture" },
] as const;

type Section = (typeof SECTIONS)[number]["id"];

function sectionFrom(value: string): Section {
  // Unknown ids (the old "llm" pane) open General, where the key lives now.
  return SECTIONS.find((s) => s.id === value)?.id ?? "general";
}

export function Settings() {
  const [section, setSection] = useState<Section>(sectionFrom(location.hash.slice(1)));
  const [view, setView] = useState<SettingsView | null>(null);

  const reload = () => settings.get().then(setView);

  // Every pane registers what it holds unsaved; Save and Close saves it all.
  const saver = useMemo(createSaveBus, []);
  const [closing, setClosing] = useState(false);
  const [problem, setProblem] = useState("");
  const saveAndClose = async () => {
    setClosing(true);
    setProblem("");
    const failed = await saver.flushAll();
    setClosing(false);
    if (failed) setProblem(failed);
    else settings.close();
  };

  useEffect(() => {
    reload();
    const off = settings.onSection((s) => {
      setSection(sectionFrom(s));
      reload();
    });
    // The window is reused: refresh when it comes back into view.
    const onFocus = () => reload();
    window.addEventListener("focus", onFocus);
    return () => {
      off.then((f) => f());
      window.removeEventListener("focus", onFocus);
    };
  }, []);

  return (
    <SaveBusContext.Provider value={saver.bus}>
      <div className="no-scrollbars flex h-screen" style={{ background: "var(--bg-solid)" }}>
        <nav
          aria-label="Settings sections"
          className="flex w-[200px] shrink-0 flex-col gap-0.5 border-r px-2.5 py-3"
          style={{ background: "var(--sidebar)", borderColor: "var(--line)" }}
        >
          {SECTIONS.map((s) => (
            <button
              key={s.id}
              type="button"
              aria-current={section === s.id ? "page" : undefined}
              onClick={async () => {
                // The pane goes away: save what it holds first.
                const failed = await saver.flushAll();
                setProblem(failed ?? "");
                if (!failed) setSection(s.id);
              }}
              className="rounded-md px-2.5 py-1.5 text-left"
              style={section === s.id ? { background: "var(--chip-strong)", fontWeight: 500 } : undefined}
            >
              {s.label}
            </button>
          ))}
        </nav>
        <div className="flex min-w-0 flex-1 flex-col">
          <main className="flex min-h-0 min-w-0 flex-1 flex-col gap-4 px-7 py-5">
            {view &&
              (section === "general" ? (
                <GeneralPane view={view} onChange={reload} />
              ) : section === "audio" ? (
                <AudioPane />
              ) : section === "speech" ? (
                <SpeechPane view={view} onChange={reload} />
              ) : (
                <TranslatorPane view={view} onChange={reload} />
              ))}
          </main>
          <footer
            className="flex shrink-0 items-center gap-3 border-t px-7 py-2.5"
            style={{ borderColor: "var(--line)" }}
          >
            <span className="min-w-0 flex-1 text-[12px]" role="alert" style={{ color: "var(--warn)" }}>
              {problem}
            </span>
            <button
              type="button"
              onClick={saveAndClose}
              disabled={closing}
              className="btn-primary h-7 shrink-0 rounded-md px-3 text-[12px]"
            >
              Save and Close
            </button>
          </footer>
        </div>
      </div>
    </SaveBusContext.Provider>
  );
}
