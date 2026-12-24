import { useCallback, useEffect, useRef, useState } from "react";

import { api, type Platform, type Status } from "./api.ts";
import { goneForAMoment, usesAllChanges } from "./engine.ts";
import { mobilePlatforms } from "./notices.ts";
import { type Removal, stillWaiting } from "./removals.ts";

/** While something is wrong or waiting, people look at the page until it is over. */
const SOON = 3_000;
const USUAL = 15_000;
/** What was known longer ago than between two looks says nothing about now. */
const TOO_OLD = USUAL + SOON;
/** Once can be a hiccup. */
const NO_ANSWER = 2;

export interface Watch {
  status: Status | null;
  answers: boolean;
  removals: Removal[];
  paired: ReadonlySet<Platform>;
  refresh: () => void;
  watchRemoval: (what: string) => void;
}

/** Keeps asking how the phone system is. */
export function useStatus(): Watch {
  const [status, setStatus] = useState<Status | null>(null);
  const [failures, setFailures] = useState(0);
  const [removals, setRemovals] = useState<Removal[]>([]);
  const [paired, setPaired] = useState<ReadonlySet<Platform>>(new Set());
  const ask = useRef<() => void>(() => {});

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let abort = new AbortController();
    const isMoment = goneForAMoment();
    let known = 0;
    const poll = async () => {
      clearTimeout(timer);
      abort.abort();
      abort = new AbortController();
      const { signal } = abort;
      const asked = performance.now();
      let next = SOON;
      try {
        const now = await api.status(true, signal);
        if (signal.aborted) return;
        setFailures(0);
        if (isMoment(now)) {
          // Until the next look, the page shows what it knew.
          if (asked - known > TOO_OLD) setStatus(null);
        } else {
          known = asked;
          setStatus(now);
          setRemovals((removals) => stillWaiting(removals, now, asked));
          if (Object.values(now.push).includes("not_configured")) {
            // Only then does it matter which phones there are.
            const extensions = await api.extensionsUnseen(signal);
            if (signal.aborted) return;
            setPaired(mobilePlatforms(extensions));
          }
          if (usesAllChanges(now)) next = USUAL;
        }
      } catch {
        if (signal.aborted) return;
        setFailures((failures) => failures + 1);
      }
      timer = setTimeout(poll, next);
    };
    const look = () => {
      if (document.visibilityState === "visible") void poll();
    };
    ask.current = () => void poll();
    void poll();
    document.addEventListener("visibilitychange", look);
    return () => {
      // A change may be answered after the page has gone, and would start the asking again.
      ask.current = () => {};
      clearTimeout(timer);
      abort.abort();
      document.removeEventListener("visibilitychange", look);
    };
  }, []);

  const refresh = useCallback(() => ask.current(), []);
  const watchRemoval = useCallback((what: string) => {
    const at = performance.now();
    setRemovals((removals) => [...removals, { what, at }]);
  }, []);
  return { status, answers: failures < NO_ANSWER, removals, paired, refresh, watchRemoval };
}
