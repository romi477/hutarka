import { useEffect, useState } from "react";
import { microphone, type Microphones } from "@/lib/api";

const muted = { color: "var(--muted)" };

/** Settings › General › Microphone: one choice for dictation and meetings. */
export function MicrophoneSection() {
  const [mics, setMics] = useState<Microphones | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const load = () => microphone.list().then(setMics);
    load();
    // Devices come and go: a headset plugged in shows up within a few seconds.
    const timer = setInterval(load, 3000);
    return () => clearInterval(timer);
  }, []);

  if (!mics) return null;
  const fallback = mics.devices.find((d) => d.isDefault);
  return (
    <section className="flex flex-col gap-1.5">
      <label htmlFor="microphone" className="font-medium">
        Microphone
      </label>
      <select
        id="microphone"
        value={mics.chosen ?? ""}
        onChange={(e) => {
          const uid = e.target.value || null;
          setMics({ ...mics, chosen: uid });
          setError(null);
          microphone.set(uid).catch((err) => setError(String(err)));
        }}
        className="h-[28px] max-w-[360px] rounded-md border px-2"
        style={{ background: "var(--field)", borderColor: "var(--border)" }}
      >
        <option value="">Mac default{fallback ? ` (${fallback.name})` : ""}</option>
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
      {error && (
        <span className="text-[12px]" style={{ color: "var(--warn)" }}>
          {error}
        </span>
      )}
      <span className="text-[12px]" style={muted}>
        Dictation and meetings record from it; also in the menu bar (Microphone). Choose the one you speak into, such as
        a headset: Zoom picks its own in its settings. A meeting recording switches at once. Unplugged, it is forgotten:
        the choice goes back to Mac default.
      </span>
    </section>
  );
}
