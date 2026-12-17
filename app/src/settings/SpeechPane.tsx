import { useCallback, useContext, useEffect, useState } from "react";
import {
  LANG_NAMES,
  MODELS,
  TRIGGER_KEYS,
  dictionary,
  settings,
  speech,
  type DictionaryStatus,
  type Effort,
  type Lang,
  type Mode,
  type ModelInfo,
  type SettingsView,
  type SpeechModelId,
  type SpeechPermissions,
} from "@/lib/api";
import { SaveBusContext, useFlush } from "./saveBus";

const selectStyle = { background: "var(--field)", borderColor: "var(--border)" };

function mb(bytes: number): string {
  return `${Math.round(bytes / 1_000_000)} MB`;
}

function keyLabel(key: string): string {
  return TRIGGER_KEYS.find((k) => k.key === key)?.label ?? key;
}

export function SectionTitle({ children }: { children: React.ReactNode }) {
  return (
    <h2 className="m-0 text-[11px] font-semibold tracking-wide uppercase" style={{ color: "var(--muted)" }}>
      {children}
    </h2>
  );
}

export function Permission({
  label,
  hint,
  ok,
  okText = "Allowed",
  onOpen,
}: {
  label: string;
  hint: string;
  ok: boolean;
  okText?: string;
  onOpen: () => void;
}) {
  return (
    <div className="flex items-center gap-2.5 py-1">
      <span
        className="h-2 w-2 shrink-0 rounded-full"
        style={{ background: ok ? "#34c759" : "var(--warn)" }}
        aria-hidden="true"
      />
      <div className="min-w-0 flex-1">
        <span className="font-medium">{label}</span>
        <span className="text-[12px]" style={{ color: "var(--muted)" }}>
          {" "}
          · {hint}
        </span>
      </div>
      <span className="text-[12px]" style={{ color: ok ? "var(--muted)" : "var(--warn)" }}>
        {ok ? okText : "Not allowed"}
      </span>
      {!ok && (
        <button type="button" onClick={onOpen} className="btn h-[26px] rounded-md px-3 text-[12px]">
          Open System Settings
        </button>
      )}
    </div>
  );
}

function ModelRow({ m, onError }: { m: ModelInfo; onError: (e: string) => void }) {
  const status = m.status;
  return (
    <div className="flex items-center gap-2.5 py-1">
      <div className="min-w-0 flex-1">
        <span className="font-medium">{m.name}</span>
        <span className="text-[12px]" style={{ color: "var(--muted)" }}>
          {" "}
          · {mb(m.size)}
        </span>
      </div>
      {status.state === "ready" && (
        <>
          <span className="text-[12px]" style={{ color: "var(--muted)" }}>
            Ready
          </span>
          <button
            type="button"
            onClick={() => speech.deleteModel(m.id).catch((e) => onError(String(e)))}
            className="btn h-[26px] rounded-md px-3 text-[12px]"
          >
            Delete
          </button>
        </>
      )}
      {status.state === "downloading" && (
        <div className="flex w-[180px] items-center gap-2">
          <div className="h-1.5 flex-1 overflow-hidden rounded-full" style={{ background: "var(--chip-strong)" }}>
            <div
              className="h-full rounded-full"
              style={{ width: `${Math.min(100, (status.done / m.size) * 100)}%`, background: "var(--accent)" }}
            />
          </div>
          <span className="w-9 text-right text-[12px] tabular-nums" style={{ color: "var(--muted)" }}>
            {Math.floor((status.done / m.size) * 100)}%
          </span>
        </div>
      )}
      {status.state === "missing" && (
        <button
          type="button"
          onClick={() => speech.download(m.id).catch((e) => onError(String(e)))}
          className="btn-primary h-[26px] rounded-md px-3 text-[12px]"
        >
          Download
        </button>
      )}
    </div>
  );
}

function newMode(view: SettingsView): Mode {
  const used = new Set(view.modes.map((m) => m.key));
  const key = TRIGGER_KEYS.find((k) => !used.has(k.key))?.key ?? "right_shift";
  return {
    id: `mode-${Date.now()}`,
    name: "New mode",
    key,
    language: "ru",
    model: "gigaam-v3-e2e-rnnt",
    prompt: { ...view.mode_template },
  };
}

function ModeEditor({
  mode,
  saved,
  view,
  models,
  onSaved,
  onDeleted,
}: {
  mode: Mode;
  /** The stored version; undefined for a mode not saved yet. */
  saved: Mode | undefined;
  view: SettingsView;
  models: ModelInfo[];
  onSaved: (m: Mode) => void;
  onDeleted: () => void;
}) {
  const [draft, setDraft] = useState<Mode>(mode);
  const [status, setStatus] = useState("");
  const [lastPrompt, setLastPrompt] = useState(
    mode.prompt ?? { ...view.mode_template },
  );

  useEffect(() => {
    setDraft(mode);
    setStatus("");
  }, [mode.id]);

  const changed = !saved || JSON.stringify(saved) !== JSON.stringify(draft);
  const set = (patch: Partial<Mode>) => {
    setStatus("");
    setDraft({ ...draft, ...patch });
  };
  const setPrompt = (patch: Partial<NonNullable<Mode["prompt"]>>) => {
    if (!draft.prompt) return;
    const next = { ...draft.prompt, ...patch };
    setLastPrompt(next);
    set({ prompt: next });
  };
  const languages: Lang[] = ["ru", ...view.languages.filter((l) => l !== "ru")];

  const save = async () => {
    if (!draft.name.trim()) {
      setStatus("Give the mode a name");
      return;
    }
    try {
      await speech.saveMode({ ...draft, name: draft.name.trim() });
      setStatus("Saved");
      onSaved(draft);
    } catch (e) {
      setStatus(String(e));
    }
  };

  // Save and Close: the mode as edited. A new mode nobody touched is not added.
  useFlush(async () => {
    if (!changed) return null;
    if (!saved && JSON.stringify(draft) === JSON.stringify(mode)) return null;
    if (!draft.name.trim()) {
      setStatus("Give the mode a name");
      return "Give the mode a name";
    }
    try {
      await speech.saveMode({ ...draft, name: draft.name.trim() });
      setStatus("Saved");
      onSaved(draft);
      return null;
    } catch (e) {
      setStatus(String(e));
      return String(e);
    }
  });

  const remove = async () => {
    if (!saved) {
      onDeleted();
      return;
    }
    try {
      await speech.deleteMode(draft.id);
      onDeleted();
    } catch (e) {
      setStatus(String(e));
    }
  };

  return (
    <div className="flex min-w-0 flex-1 flex-col gap-2.5">
      <div className="grid grid-cols-[auto_minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-x-2.5 gap-y-2">
        <label htmlFor="mode-name" className="text-[12px]" style={{ color: "var(--muted)" }}>
          Name
        </label>
        <input
          id="mode-name"
          value={draft.name}
          onChange={(e) => set({ name: e.target.value })}
          className="field h-[26px] w-full min-w-0 rounded-md px-2 text-[13px]"
        />
        <label htmlFor="mode-key" className="whitespace-nowrap text-[12px]" style={{ color: "var(--muted)" }}>
          Double-tap
        </label>
        <select
          id="mode-key"
          value={draft.key ?? ""}
          onChange={(e) => set({ key: (e.target.value || null) as Mode["key"] })}
          className="h-[26px] w-full min-w-0 rounded-md border px-1.5 text-[12px]"
          style={selectStyle}
        >
          <option value="">No key (inactive)</option>
          {TRIGGER_KEYS.map((k) => {
            const owner = view.modes.find((m) => m.key === k.key && m.id !== draft.id);
            return (
              <option key={k.key} value={k.key}>
                {k.label}
                {owner ? ` (used by ${owner.name})` : ""}
              </option>
            );
          })}
        </select>
        <label htmlFor="mode-lang" className="text-[12px]" style={{ color: "var(--muted)" }}>
          Spoken
        </label>
        <select
          id="mode-lang"
          value={draft.language}
          onChange={(e) => set({ language: e.target.value as Lang })}
          className="h-[26px] w-full min-w-0 rounded-md border px-1.5 text-[12px]"
          style={selectStyle}
        >
          {languages.map((l) => (
            <option key={l} value={l}>
              {LANG_NAMES[l]}
            </option>
          ))}
        </select>
        <label htmlFor="mode-model" className="whitespace-nowrap text-[12px]" style={{ color: "var(--muted)" }}>
          Speech model
        </label>
        <select
          id="mode-model"
          value={draft.model}
          onChange={(e) => set({ model: e.target.value as SpeechModelId })}
          className="h-[26px] w-full min-w-0 rounded-md border px-1.5 text-[12px]"
          style={selectStyle}
        >
          {models.filter((m) => m.role === "asr").map((m) => (
            <option key={m.id} value={m.id}>
              {m.name}
              {m.status.state === "ready" ? "" : " (not downloaded)"}
            </option>
          ))}
        </select>
      </div>
      {draft.key === null && (
        <p className="m-0 text-[12px]" style={{ color: "var(--muted)" }}>
          Inactive: no key starts this mode. It stays here, and the Dictate menu skips it.
        </p>
      )}
      <div className="tools-clip">
        <div className="tools">
          <label className="tool whitespace-nowrap text-[13px]">
            <input
              type="checkbox"
              checked={draft.prompt !== null}
              onChange={(e) => set({ prompt: e.target.checked ? lastPrompt : null })}
            />
            Run a prompt
          </label>
          {draft.prompt && (
            <>
              <div className="tool">
                <label htmlFor="mode-llm" className="text-[12px]" style={{ color: "var(--muted)" }}>
                  Model
                </label>
                <select
                  id="mode-llm"
                  value={draft.prompt.model}
                  onChange={(e) => setPrompt({ model: e.target.value })}
                  className="h-[26px] rounded-md border px-1.5 text-[12px]"
                  style={selectStyle}
                >
                  {[...new Set([draft.prompt.model, ...MODELS])].map((m) => (
                    <option key={m}>{m}</option>
                  ))}
                </select>
              </div>
              <div className="tool">
                <label htmlFor="mode-effort" className="text-[12px]" style={{ color: "var(--muted)" }}>
                  Effort
                </label>
                <select
                  id="mode-effort"
                  value={draft.prompt.effort}
                  onChange={(e) => setPrompt({ effort: e.target.value as Effort })}
                  className="h-[26px] rounded-md border px-1.5 text-[12px]"
                  style={selectStyle}
                >
                  <option>low</option>
                  <option>medium</option>
                  <option>high</option>
                </select>
              </div>
            </>
          )}
        </div>
      </div>
      {draft.prompt ? (
        <textarea
          aria-label="System prompt"
          value={draft.prompt.system}
          onChange={(e) => setPrompt({ system: e.target.value })}
          className="field min-h-[120px] flex-1 resize-none rounded-lg px-3 py-2.5 font-mono text-[12px] leading-relaxed"
          style={{ userSelect: "text" }}
        />
      ) : (
        <p className="m-0 flex-1 text-[12px]" style={{ color: "var(--muted)" }}>
          The recognized text is pasted as is.
        </p>
      )}
      <div className="flex items-center gap-2">
        <span className="text-[12px]" style={{ color: "var(--muted)" }}>
          {status}
        </span>
        <span className="flex-1" />
        <button type="button" onClick={remove} className="btn h-7 rounded-md px-3 text-[12px]">
          Delete
        </button>
        <button
          type="button"
          onClick={save}
          disabled={!changed}
          className="btn-primary h-7 rounded-md px-3 text-[12px] disabled:opacity-40"
        >
          Save
        </button>
      </div>
    </div>
  );
}

function DictionarySection() {
  const [status, setStatus] = useState<DictionaryStatus | null>(null);
  const [error, setError] = useState("");
  const refresh = useCallback(() => {
    dictionary.status().then(setStatus).catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    refresh();
    window.addEventListener("focus", refresh);
    return () => window.removeEventListener("focus", refresh);
  }, [refresh]);

  return (
    <section className="flex flex-col gap-1">
      <SectionTitle>Dictionary</SectionTitle>
      <div className="flex items-center justify-between gap-2">
        <span className="text-[12px]" style={{ color: "var(--muted)" }}>
          {status && (status.exists
            ? `${status.entries} ${status.entries === 1 ? "entry" : "entries"}`
            : status.errors.length ? "Dictionary unavailable" : "No dictionary yet")}
        </span>
        <button
          type="button"
          className="btn h-[26px] rounded-md px-2.5 text-[12px]"
          onClick={() => {
            setError("");
            dictionary.open().then(refresh).catch((e) => setError(String(e)));
          }}
        >
          Open dictionary
        </button>
      </div>
      {(error || !!status?.errors.length) && (
        <ul className="m-0 list-none p-0 text-[12px]" style={{ color: "var(--warn)" }}>
          {error && <li>{error}</li>}
          {status?.errors.map((message) => <li key={message}>{message}</li>)}
        </ul>
      )}
    </section>
  );
}

export function SpeechPane({
  view,
  onChange,
}: {
  view: SettingsView;
  onChange: () => Promise<unknown>;
}) {
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [perms, setPerms] = useState<SpeechPermissions | null>(null);
  const [selected, setSelected] = useState<string | null>(view.modes[0]?.id ?? null);
  const [added, setAdded] = useState<Mode | null>(null);
  // Another mode replaces the editor: its unsaved edits are saved first (a
  // problem, such as no name, keeps this mode open and shows there).
  const bus = useContext(SaveBusContext);
  const pick = async (id: string) => {
    if (id === selected || !(await bus.flushAll())) setSelected(id);
  };
  const [error, setError] = useState("");

  const loadModels = useCallback(() => {
    speech.models().then(setModels).catch((e) => setError(String(e)));
  }, []);

  useEffect(() => {
    loadModels();
    speech.permissions().then(setPerms);
    const offChanged = speech.onModelsChanged(loadModels);
    const offProgress = speech.onProgress(({ id, done }) =>
      setModels((ms) => ms.map((m) => (m.id === id ? { ...m, status: { state: "downloading", done } } : m))),
    );
    const onFocus = () => speech.permissions().then(setPerms);
    window.addEventListener("focus", onFocus);
    return () => {
      offChanged.then((f) => f());
      offProgress.then((f) => f());
      window.removeEventListener("focus", onFocus);
    };
  }, [loadModels]);

  const modes = added && !view.modes.some((m) => m.id === added.id) ? [...view.modes, added] : view.modes;
  const current = modes.find((m) => m.id === selected) ?? modes[0];

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto">
      <h1 className="m-0 text-xl font-semibold">Speech</h1>

      <section className="flex flex-col gap-0.5">
        <SectionTitle>Permissions</SectionTitle>
        {perms && (
          <>
            <Permission
              label="Microphone"
              hint="records your speech"
              ok={perms.microphone !== "denied"}
              okText={perms.microphone === "granted" ? "Allowed" : "Asked on the first dictation"}
              onOpen={() => speech.openPrivacy("microphone")}
            />
            <Permission
              label="Input Monitoring"
              hint="hears the double-tap; restart Hutarka after allowing"
              ok={perms.input_monitoring}
              onOpen={() => speech.openPrivacy("input_monitoring")}
            />
            <Permission
              label="Accessibility"
              hint="pastes the text; without it the text is only copied"
              ok={perms.accessibility}
              onOpen={() => speech.openPrivacy("accessibility")}
            />
          </>
        )}
      </section>

      <section className="flex flex-col gap-0.5">
        <SectionTitle>Speech models</SectionTitle>
        {models.map((m) => (
          <ModelRow key={m.id} m={m} onError={setError} />
        ))}
        {error && (
          <span className="text-[12px]" style={{ color: "var(--warn)" }}>
            {error}
          </span>
        )}
      </section>

      <DictionarySection />

      <section className="flex flex-col gap-1">
        <SectionTitle>Dictated text</SectionTitle>
        <label className="flex items-center gap-1.5 text-[13px]">
          <input
            type="checkbox"
            checked={view.drop_final_period}
            onChange={(e) => {
              setError("");
              settings.setDropFinalPeriod(e.target.checked).then(onChange).catch((err) => setError(String(err)));
            }}
          />
          Drop the final period
        </label>
        <span className="text-[12px]" style={{ color: "var(--muted)" }}>
          “Yes.” is pasted as “Yes”. Question marks, exclamation marks and “…” stay.
        </span>
        <label className="mt-1 flex items-center gap-1.5 text-[13px]">
          <input
            type="checkbox"
            checked={view.lowercase_single_word}
            onChange={(e) => {
              setError("");
              settings.setLowercaseSingleWord(e.target.checked).then(onChange).catch((err) => setError(String(err)));
            }}
          />
          Lower-case a single word
        </label>
        <span className="text-[12px]" style={{ color: "var(--muted)" }}>
          “Hello” is pasted as “hello”, to fit into a sentence you are editing. Abbreviations (“NATO”), words like “iPhone” and words your dictionary writes with a capital stay. A name the recognizer capitalized is lowered too: put it in the dictionary (“paris → Paris”) to keep it.
        </span>
      </section>

      <section className="flex min-h-[340px] flex-1 flex-col gap-2">
        <SectionTitle>Modes</SectionTitle>
        <div className="flex min-h-0 flex-1 gap-4">
          <div role="listbox" aria-label="Modes" className="flex w-[190px] shrink-0 flex-col gap-0.5">
            {modes.map((m) => (
              <button
                key={m.id}
                type="button"
                role="option"
                aria-selected={current?.id === m.id}
                onClick={() => pick(m.id)}
                className="flex flex-col rounded-md px-2.5 py-1.5 text-left"
                style={current?.id === m.id ? { background: "var(--accent-soft)" } : undefined}
              >
                <span className="font-medium" style={m.key ? undefined : { opacity: 0.55 }}>
                  {m.name}
                </span>
                <span className="text-[11px]" style={{ color: "var(--muted)" }}>
                  {m.key ? `double-tap ${keyLabel(m.key)}` : "inactive · no key"}
                </span>
              </button>
            ))}
            <button
              type="button"
              onClick={async () => {
                if (await bus.flushAll()) return;
                const m = newMode(view);
                setAdded(m);
                setSelected(m.id);
              }}
              className="btn mt-1.5 h-[26px] rounded-md px-2.5 text-[12px]"
            >
              Add mode
            </button>
          </div>
          {current ? (
            <ModeEditor
              key={current.id}
              mode={current}
              saved={view.modes.find((m) => m.id === current.id)}
              view={view}
              models={models}
              onSaved={() => onChange()}
              onDeleted={() => {
                setAdded(null);
                setSelected(view.modes.find((m) => m.id !== current.id)?.id ?? null);
                onChange();
              }}
            />
          ) : (
            <p className="m-0 text-[12px]" style={{ color: "var(--muted)" }}>
              No modes. Add one to dictate.
            </p>
          )}
        </div>
      </section>
    </div>
  );
}
