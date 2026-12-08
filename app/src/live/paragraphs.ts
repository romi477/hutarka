import type { LiveLine } from "@/lib/api";

/** A pause longer than this ends a paragraph. */
export const MAX_GAP_MS = 6000;
/** A paragraph does not grow past this many characters. */
export const MAX_CHARS = 500;

/** Lines run together as one: the first line's number and start, the last
 * one's end, and the number of every line in it. */
export type Paragraph = LiveLine & {
  members: number[];
  /** Where each line starts in the joined text: the character and the time. */
  parts: { at: number; ms: number }[];
};

/**
 * The lines (in time order) with consecutive lines of one speaker joined into
 * paragraphs. A paragraph breaks at another speaker's line, at a pause of
 * [`MAX_GAP_MS`] or more, and before it passes [`MAX_CHARS`]. Only for
 * showing: the saved lines are not changed.
 */
export function paragraphs(lines: LiveLine[]): Paragraph[] {
  const out: Paragraph[] = [];
  for (const l of lines) {
    const last = out[out.length - 1];
    const text = l.text.trim();
    if (
      last &&
      last.track === l.track &&
      last.speaker === l.speaker &&
      last.voice === l.voice &&
      l.start_ms - last.end_ms < MAX_GAP_MS &&
      last.text.length + 1 + text.length <= MAX_CHARS &&
      text !== ""
    ) {
      last.parts.push({ at: last.text.length + 1, ms: l.start_ms });
      last.text += ` ${text}`;
      last.end_ms = Math.max(last.end_ms, l.end_ms);
      last.members.push(l.n);
    } else {
      out.push({ ...l, text, members: [l.n], parts: [{ at: 0, ms: l.start_ms }] });
    }
  }
  return out;
}
