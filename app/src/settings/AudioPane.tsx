import { useEffect, useState } from "react";
import { meeting, speech, type SpeechPermissions } from "@/lib/api";
import { Permission, SectionTitle } from "./SpeechPane";

const muted = { color: "var(--muted)" };

/** Settings › Audio capture: what meeting recording needs. Recording itself
 *  is started from the menu bar, the microphone is chosen in General. */
export function AudioPane() {
  const [systemAudio, setSystemAudio] = useState<boolean | null>(null);
  const [perms, setPerms] = useState<SpeechPermissions | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const load = () => {
      meeting.status().then((s) => setSystemAudio(s.systemAudio));
      speech.permissions().then(setPerms);
    };
    load();
    // Back from System Settings: show what changed.
    window.addEventListener("focus", load);
    return () => window.removeEventListener("focus", load);
  }, []);

  const openFolder = () => {
    setError(null);
    meeting.openFolder().catch((e) => setError(String(e)));
  };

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
          One folder per meeting, named by its start time. Rename it freely; it still shows in Recent meetings while
          the name starts with the date.
        </p>
      </section>
    </div>
  );
}
