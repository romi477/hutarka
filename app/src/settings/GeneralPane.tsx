import { useEffect, useState } from "react";
import { settings, type HotkeyId, type SettingsView } from "@/lib/api";
import { ApiKeySection } from "./ApiKeySection";
import { MicrophoneSection } from "./MicrophoneSection";
import { useFlush } from "./saveBus";

export function HotkeyField({
  id,
  label,
  saved,
  active,
  optional = false,
  onChange,
}: {
  id: HotkeyId;
  label: string;
  saved: string;
  active: boolean;
  /** May be emptied (a language card's): saving it empty removes it. */
  optional?: boolean;
  onChange: () => void;
}) {
  const fieldId = `hotkey-${typeof id === "string" ? id : id.translate_into}`;
  const [hotkey, setHotkey] = useState(saved);
  const [error, setError] = useState("");

  useEffect(() => setHotkey(saved), [saved]);

  // Like the API key's Save: only when there is something to save. The same
  // hotkey can be saved again while it is not active, to register it.
  const typed = hotkey.trim();
  const canSave = (typed !== "" || optional) && (typed !== saved || (!active && typed !== ""));

  // Save and Close: a hotkey typed but not saved yet. Unlike Save, an
  // unchanged hotkey that is not active is left alone: it must not keep the
  // window from closing.
  useFlush(async () => {
    if ((typed === "" && !optional) || typed === saved) return null;
    try {
      await settings.setHotkey(id, hotkey);
      onChange();
      return null;
    } catch (e) {
      setError(String(e));
      return String(e);
    }
  });

  const save = async () => {
    if (!canSave) return;
    setError("");
    try {
      await settings.setHotkey(id, hotkey);
      onChange();
    } catch (e) {
      setError(String(e));
    }
  };

  return (
    <div className="flex flex-col gap-1">
      <div className="flex items-center gap-2">
        <label htmlFor={fieldId} className={optional ? "shrink-0" : "w-44 shrink-0"}>
          {label}
        </label>
        <input
          id={fieldId}
          value={hotkey}
          placeholder={optional ? "None" : undefined}
          onChange={(e) => {
            setError("");
            setHotkey(e.target.value);
          }}
          onKeyDown={(e) => e.key === "Enter" && save()}
          className="field h-7 w-44 rounded-md px-2"
          style={{ userSelect: "text" }}
        />
        <button
          type="button"
          onClick={save}
          disabled={!canSave}
          className="btn-primary h-7 rounded-md px-3 text-[12px]"
        >
          Save
        </button>
      </div>
      {error ? (
        <span style={{ color: "var(--warn)" }}>{error}</span>
      ) : (
        !active &&
        saved && (
          <span style={{ color: "var(--warn)" }}>
            {saved} is not active: another app may be using it. Free it and press Save, or choose
            another.
          </span>
        )
      )}
    </div>
  );
}

export function GeneralPane({ view, onChange }: { view: SettingsView; onChange: () => void }) {
  return (
    <>
      <h1 className="m-0 text-xl font-semibold">General</h1>
      <section className="flex flex-col gap-2">
        <div className="font-medium">Hotkeys</div>
        <HotkeyField
          id="translate"
          label="Translate"
          saved={view.hotkey}
          active={view.hotkey_active}
          onChange={onChange}
        />
        <HotkeyField
          id="record_audio"
          label="Record audio only"
          saved={view.record_audio_hotkey}
          active={view.record_audio_hotkey_active}
          onChange={onChange}
        />
        <HotkeyField
          id="record_live"
          label="Record live transcript"
          saved={view.record_live_hotkey}
          active={view.record_live_hotkey_active}
          onChange={onChange}
        />
        <span className="text-[12px]" style={{ color: "var(--muted)" }}>
          A key combination such as Ctrl+Alt+T, Cmd+Shift+D or Alt+Space. While a meeting records, a
          recording hotkey starts nothing new.
        </span>
      </section>
      <MicrophoneSection />
      <ApiKeySection view={view} onChange={onChange} />
      <div className="mt-auto pt-4 text-[12px]" style={{ color: "var(--muted)" }}>
        Hutarka {view.version}
      </div>
    </>
  );
}
