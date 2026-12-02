import { useState } from "react";
import { history } from "@/lib/api";
import { IconButton } from "@/lib/icons";
import { dayLabel, timeLabel } from "./dates";

export const day = (ts: string) => dayLabel(new Date(ts));
export const time = (ts: string) => timeLabel(new Date(ts));

export function seconds(ms: number): string {
  return `${(ms / 1000).toFixed(ms < 10_000 ? 1 : 0)} s`;
}

export function CopyButton({ text, label }: { text: string; label: string }) {
  const [done, setDone] = useState(false);
  return (
    <IconButton
      icon={done ? "check" : "copy"}
      label={done ? "Copied" : label}
      onClick={() => {
        history.copy(text).then(() => {
          setDone(true);
          setTimeout(() => setDone(false), 1200);
        });
      }}
    />
  );
}
