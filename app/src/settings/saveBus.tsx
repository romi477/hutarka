import { createContext, useContext, useEffect, useRef } from "react";

/**
 * Saves whatever the pane still holds unsaved. Resolves to null when there
 * was nothing to save or it was saved, else to the message to show.
 */
export type Flush = () => Promise<string | null>;

export interface SaveBus {
  register: (flush: Flush) => () => void;
  /** Runs every flush; the first problem, or null. Also before a pane or a
   * mode editor goes away, so unsaved edits are saved, not dropped. */
  flushAll: () => Promise<string | null>;
}

export const SaveBusContext = createContext<SaveBus>({
  register: () => () => {},
  flushAll: async () => null,
});

/** The set of flush functions the Save and Close button runs. */
export function createSaveBus(): { bus: SaveBus; flushAll: () => Promise<string | null> } {
  const all = new Set<Flush>();
  const flushAll = async () => {
    for (const flush of [...all]) {
      const problem = await flush();
      if (problem) return problem;
    }
    return null;
  };
  return {
    bus: {
      register: (flush) => {
        all.add(flush);
        return () => {
          all.delete(flush);
        };
      },
      flushAll,
    },
    flushAll,
  };
}

/** Registers `flush` while the component is shown; the latest one runs. */
export function useFlush(flush: Flush) {
  const bus = useContext(SaveBusContext);
  const latest = useRef(flush);
  latest.current = flush;
  useEffect(() => bus.register(() => latest.current()), [bus]);
}
