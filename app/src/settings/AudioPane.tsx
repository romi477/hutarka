import { useEffect, useState } from "react";
import { meeting, speech, type MeetingMics, type MeetingStatus, type SpeechPermissions } from "@/lib/api";
import { Permission, SectionTitle } from "./SpeechPane";

function clock(ms: number): string {
  const s = Math.floor(ms / 1000);
  const [h, m, sec] = [Math.floor(s / 3600), Math.floor(s / 60) % 60, s % 60];
  const pad = (n: number) => String(n).padStart(2, "0");
  return h > 0 ? `${h}:${pad(m)}:${pad(sec)}` : `${m}:${pad(sec)}`;
}

const muted = { color: "var(--muted)" };

/** Settings › Audio capture: meeting recording (audio only). */
export function AudioPane() {
  const [status, setStatus] = useState<MeetingStatus | null>(null);
  const [perms, setPerms] = useState<SpeechPermissions | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [mics, setMics] = useState<MeetingMics | null>(null);

  useEffect(() => {
    const load = () => meeting.status().then(setStatus);
    const loadMics = () => meeting.mics().then(setMics);
    load();
    loadMics();
    speech.permissions().then(setPerms);
    const timer = setInterval(load, 1000);
    // Devices come and go: a headset plugged in shows up within a few seconds.
    const micTimer = setInterval(loadMics, 3000);
    return () => {
      clearInterval(timer);
      clearInterval(micTimer);
    };
  }, []);

  if (!status) return null;
  const on = status.state !== "idle";
  const run = (p: Promise<unknown>) => {
    setError(null);
    p.catch((e) => setError(String(e)));
  };
  const notice = status.warning ?? status.error ?? error;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto">
      <h1 className="m-0 text-xl font-semibold">Audio capture</h1>

      <section className="flex flex-col gap-1.5">
        <SectionTitle>Meeting recording</SectionTitle>
        <div className="flex items-center gap-2.5 py-1">
          <span
            className="h-2 w-2 shrink-0 rounded-full"
            style={{ background: on ? "rgb(50, 173, 230)" : "var(--line)" }}
            aria-hidden="true"
          />
          <span className="min-w-0 flex-1">
            {status.stopping
              ? "Finishing the recording…"
              : status.state === "recording"
                ? `Recording · ${clock(status.elapsedMs)}`
                : status.state === "paused"
                  ? `Paused · ${clock(status.elapsedMs)}`
                  : "Not recording"}
          </span>
          <button
            type="button"
            disabled={status.stopping}
            onClick={() => run(on ? meeting.stop() : meeting.start())}
            className="btn h-[26px] rounded-md px-3 text-[12px]"
          >
            {on ? "Stop" : "Record meeting"}
          </button>
        </div>
        {notice && (
          <span className="text-[12px]" style={{ color: "var(--warn)" }}>
            {notice}
          </span>
        )}
        <p className="m-0 text-[12px]" style={muted}>
          Records your microphone to <code>me.m4a</code> and the computer's sound to <code>them.m4a</code>, nothing
          else: no transcript while recording. Start, pause and stop it from the menu bar too. Transcribe a meeting
          later with <code>hutarka transcribe &lt;folder&gt;</code>.
        </p>
      </section>

      {mics && (
        <section className="flex flex-col gap-1.5">
          <SectionTitle>Microphone</SectionTitle>
          <select
            aria-label="Meeting microphone"
            value={mics.chosen ?? ""}
            onChange={(e) => {
              const uid = e.target.value || null;
              setMics({ ...mics, chosen: uid });
              run(meeting.setMic(uid));
            }}
            className="h-[28px] max-w-[360px] rounded-md border px-2"
            style={{ background: "var(--field)", borderColor: "var(--border)" }}
          >
            <option value="">
              Mac default{mics.devices.find((d) => d.isDefault) ? ` (${mics.devices.find((d) => d.isDefault)!.name})` : ""}
            </option>
            {mics.devices.map((d) => (
              <option key={d.uid} value={d.uid}>
                {d.name}
              </option>
            ))}
            {mics.chosen && !mics.devices.some((d) => d.uid === mics.chosen) && (
              <option value={mics.chosen}>{mics.chosen} (not connected)</option>
            )}
          </select>
          {mics.muted && (
            <span className="text-[12px]" style={{ color: "var(--warn)" }}>
              Muted in macOS: it records silence. Open Audio MIDI Setup, select the microphone, and uncheck Mute on the
              Input tab.
            </span>
          )}
          {on && status.micName && (
            <span className="text-[12px]" style={muted}>
              Recording from {status.micName}
            </span>
          )}
          <p className="m-0 text-[12px]" style={muted}>
            The microphone meetings record from; also in the menu bar (Microphone). Choose the one you speak into in
            calls (a headset), not necessarily the one Zoom shows: Zoom picks its own. Changing it during a recording
            switches at once. If the chosen one is unplugged, the recording goes on with the Mac's own microphone.
          </p>
        </section>
      )}

      <section className="flex flex-col gap-1.5">
        <SectionTitle>Meetings folder</SectionTitle>
        <div className="flex items-center gap-2.5 py-1">
          <span className="min-w-0 flex-1 truncate">~/Hutarka/meetings</span>
          <button
            type="button"
            onClick={() => run(meeting.openFolder())}
            className="btn h-[26px] rounded-md px-3 text-[12px]"
          >
            Open
          </button>
        </div>
        <p className="m-0 text-[12px]" style={muted}>
          One folder per meeting, named by its start time. Rename it freely; it still shows in Recent meetings while
          the name starts with the date.
        </p>
      </section>

      <section className="flex flex-col gap-0.5">
        <SectionTitle>Permissions</SectionTitle>
        <Permission
          label="System audio"
          hint="the other side of the call; macOS asks on the first recording"
          ok={status.systemAudio !== false}
          okText={status.systemAudio ? "Allowed" : "Not checked yet"}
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
    </div>
  );
}
