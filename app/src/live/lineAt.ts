import type { LiveLine } from "@/lib/api";

/**
 * The number of the line said at `ms`, from lines in time order; null before
 * the first one. Lines of the two sides overlap ("Okay." said over the end of
 * a long phrase): the first line still running wins, so a short reply does
 * not take the cursor for the rest of that phrase. Between lines it is the
 * last one started.
 */
export function lineAt(
  lines: Pick<LiveLine, "n" | "start_ms" | "end_ms">[],
  ms: number,
): number | null {
  let last: number | null = null;
  for (const l of lines) {
    if (l.start_ms > ms) continue;
    if (ms < l.end_ms) return l.n;
    last = l.n;
  }
  return last;
}
