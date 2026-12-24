import { useCallback, useEffect, useRef, useState } from "react";

import { ApiError, api, type Platform, type Status } from "./api.ts";
import { goneForAMoment, isUnderstood, usesAllChanges } from "./engine.ts";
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

/** Someone is holding a phone, and waits for what this page says about it. */
export const LOOK_AGAIN = 2_500;

/**
 * How the phone system is, for as long as someone waits for that. Null while nobody knows, also
 * when it was known before, and when this page cannot read what the server says. It is used beside
 * a password that is shown once, and a fault would take that away.
 */
export function useStatusNow(): Status | null {
  const [status, setStatus] = useState<Status | null>(null);
  useEffect(() => {
    const abort = new AbortController();
    const isMoment = goneForAMoment();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const look = async () => {
      let isSignedOut = false;
      try {
        const now = await api.status(true, abort.signal);
        if (abort.signal.aborted) return;
        if (!isMoment(now)) setStatus(isUnderstood(now) ? now : null);
      } catch (error) {
        if (abort.signal.aborted) return;
        setStatus(null);
        isSignedOut = error instanceof ApiError && error.status === 401;
      }
      if (!isSignedOut) timer = setTimeout(look, LOOK_AGAIN);
    };
    void look();
    return () => {
      clearTimeout(timer);
      abort.abort();
    };
  }, []);
  return status;
}
