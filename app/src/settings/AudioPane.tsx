import { useEffect, useState } from "react";
import {
  meeting,
  settings,
  speech,
  type MeetingLanguage,
  type ModelInfo,
  type SpeechModelId,
  type SpeechPermissions,
} from "@/lib/api";
import { Permission, SectionTitle } from "./SpeechPane";

const muted = { color: "var(--muted)" };

/** The live model each Meeting language uses (Rust `meeting::live_model`). */
const LIVE_MODEL: Record<MeetingLanguage, SpeechModelId> = {
  auto: "parakeet-ultra",
  russian: "gigaam-v3-e2e-ctc",
};

/** Settings › Audio capture: what meeting recording needs. Recording itself
 *  is started from the menu bar, the microphone is chosen in General. */
export function AudioPane() {
  const [systemAudio, setSystemAudio] = useState<boolean | null>(null);
  const [perms, setPerms] = useState<SpeechPermissions | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [language, setLanguage] = useState<MeetingLanguage | null>(null);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [languageError, setLanguageError] = useState<string | null>(null);
  const [stopOnSilence, setStopOnSilence] = useState<boolean | null>(null);

  useEffect(() => {
    const load = () => {
      meeting.status().then((s) => setSystemAudio(s.systemAudio));
      speech.permissions().then(setPerms);
      speech.models().then(setModels);
    };
    settings.get().then((s) => {
      setLanguage(s.meeting_language);
      setStopOnSilence(s.stop_on_silence);
    });
    load();
    // Back from System Settings: show what changed.
    window.addEventListener("focus", load);
    return () => window.removeEventListener("focus", load);
  }, []);

  const openFolder = () => {
    setError(null);
    meeting.openFolder().catch((e) => setError(String(e)));
  };

  const chooseLanguage = (next: MeetingLanguage) => {
    const before = language;
    setLanguage(next);
    setLanguageError(null);
    settings.setMeetingLanguage(next).catch((e) => {
      // Refused (its model is missing while live): the old one stays.
      setLanguage(before);
      setLanguageError(String(e));
    });
  };
  const liveModel = language && models.find((m) => m.id === LIVE_MODEL[language]);

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto">
      <h1 className="m-0 text-xl font-semibold">Audio capture</h1>

      <section className="flex flex-col gap-0.5">
        <SectionTitle>Permissions</SectionTitle>
        <Permission
          label="System audio"
          hint="the other side of the call; macOS asks on the first recording"
          ok={systemAudio !== false}
          okText={systemAudio ? "Allowed" : "Not checked yet"}
          onOpen={() => speech.openPrivacy("system_audio")}
        />
        {perms && (
          <Permission
            label="Microphone"
            hint="your side of the call"
            ok={perms.microphone !== "denied"}
            okText={perms.microphone === "granted" ? "Allowed" : "Asked on the first recording"}
            onOpen={() => speech.openPrivacy("microphone")}
          />
        )}
        <p className="m-0 text-[12px]" style={muted}>
          Without system audio, <code>them.m4a</code> stays silent.
        </p>
      </section>

      {language && (
        <section className="flex flex-col gap-1.5">
          <SectionTitle>Meeting language</SectionTitle>
          <select
            aria-label="Meeting language"
            value={language}
            onChange={(e) => chooseLanguage(e.target.value as MeetingLanguage)}
            className="h-[28px] max-w-[360px] rounded-md border px-2"
            style={{ background: "var(--field)", borderColor: "var(--border)" }}
          >
            <option value="auto">Auto: Parakeet Ultra</option>
            <option value="russian">Russian: GigaAM v3 CTC</option>
          </select>
          {liveModel && liveModel.status.state !== "ready" && (
            <span className="text-[12px]" style={{ color: "var(--warn)" }}>
              {liveModel.name} is not downloaded: Live transcript needs it. Download it in Speech.
            </span>
          )}
          {languageError && (
            <span className="text-[12px]" style={{ color: "var(--warn)" }}>
              {languageError}
            </span>
          )}
          <p className="m-0 text-[12px]" style={muted}>
            The model for live transcripts, both sides. Auto finds the language of each piece (English, Polish and
            more), and now and then mistakes a short Russian phrase for another language. Russian writes Russian
            only: English speech comes out garbled. Also in the Live window; a change applies from the next phrase. Record meeting asks for the language each time and keeps your last choice here, which the hotkeys use.
          </p>
        </section>
      )}

      {stopOnSilence !== null && (
        <section className="flex flex-col gap-1.5">
          <SectionTitle>Auto-stop</SectionTitle>
          <label className="flex items-center gap-1.5">
            <input
              type="checkbox"
              checked={stopOnSilence}
              onChange={(e) => {
                const on = e.target.checked;
                setStopOnSilence(on);
                setError(null);
                settings.setStopOnSilence(on).catch((err) => {
                  setStopOnSilence(!on);
                  setError(String(err));
                });
              }}
            />
            Stop a recording after 5 minutes without sound
          </label>
          <p className="m-0 text-[12px]" style={muted}>
            The starting value for each new meeting; the Auto-stop checkbox in the meeting window decides for that
            meeting. Sound from either side keeps the recording going, yours too, unless the microphone is muted
            there or in the menu. A last-minute countdown shows in the menu and the window; Pause is not silence.
          </p>
        </section>
      )}

      <section className="flex flex-col gap-1.5">
        <SectionTitle>Meetings folder</SectionTitle>
        <div className="flex items-center gap-2.5 py-1">
          <span className="min-w-0 flex-1 truncate">~/Hutarka/meetings</span>
          <button type="button" onClick={openFolder} className="btn h-[26px] rounded-md px-3 text-[12px]">
            Open
          </button>
        </div>
        {error && (
          <span className="text-[12px]" style={{ color: "var(--warn)" }}>
            {error}
          </span>
        )}
        <p className="m-0 text-[12px]" style={muted}>
          One folder per meeting, named by its start time. Rename it freely; it still shows in Open Meeting while
          the name starts with the date.
        </p>
      </section>
    </div>
  );
}
