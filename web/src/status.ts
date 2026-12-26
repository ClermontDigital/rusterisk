import { useCallback, useEffect, useRef, useState } from "react";

import { ApiError, api, type Platform, type Status } from "./api.ts";
import { goneForAMoment, isUnderstood, usesAllChanges } from "./engine.ts";
import { isBusy, waitAfter } from "./errors.ts";
import { mobilePlatforms } from "./notices.ts";
import { type Removal, stillWaiting } from "./removals.ts";
import { keepLooking, whileSeen } from "./seen.ts";

/** While something is wrong or waiting, people look at the page until it is over. */
const SOON = 3_000;
const USUAL = 15_000;
/** What was known longer ago than between two looks says nothing about now. */
const TOO_OLD = USUAL + SOON;
/** How often the page asks itself whether that is so. */
const CHECK = 1_000;
/** An answer that takes longer is late. Nobody is to see an alarm because a server is slow. */
const LATE = 3_000;
/** Once can be a hiccup. */
const NO_ANSWER = 2;

export interface Watch {
  /** What the server said last. It says something about now only while `answers` is true. */
  status: Status | null;
  answers: boolean;
  removals: Removal[];
  paired: ReadonlySet<Platform>;
  /** Asks at once, because something was changed. */
  refresh: () => void;
  watchRemoval: (what: string) => void;
}

/** Keeps asking how the phone system is. */
export function useStatus(): Watch {
  const [status, setStatus] = useState<Status | null>(null);
  const [answers, setAnswers] = useState(true);
  const [removals, setRemovals] = useState<Removal[]>([]);
  const [paired, setPaired] = useState<ReadonlySet<Platform>>(new Set());
  const ask = useRef<() => void>(() => {});

  useEffect(() => {
    const isMoment = goneForAMoment();
    // By the clock on the wall, because the other one can stop while a laptop sleeps. Someone can
    // set this one back, and what is old does not become new by that.
    const ago = (at: number) => Math.abs(Date.now() - at);
    let known = Date.now();
    const isOld = () => ago(known) >= TOO_OLD;
    let asked = 0;
    let isWaiting = false;
    /** When the page asks again after a look that got no answer. */
    let again = 0;
    let failures = 0;
    /** Whether the page knows which kinds of phone are paired. */
    let isListed = false;

    const looking = keepLooking(async (signal) => {
      const began = Date.now();
      const at = performance.now();
      asked = began;
      isWaiting = true;
      again = 0;
      let next = SOON;
      try {
        const now = await api.status(true, signal);
        if (signal.aborted) return next;
        failures = 0;
        setAnswers(true);
        if (!isMoment(now)) {
          known = began;
          setStatus(now);
          setRemovals((removals) => stillWaiting(removals, now, at));
          if (!isListed && Object.values(now.push).includes("not_configured")) {
            // Only then does it matter which phones there are.
            const extensions = await api.extensionsUnseen(signal);
            if (signal.aborted) return next;
            setPaired(mobilePlatforms(extensions));
            isListed = true;
          }
          if (usesAllChanges(now)) next = USUAL;
        } else if (isOld()) {
          // Otherwise the page shows until the next look what it knew.
          known = began;
          setStatus(null);
        }
      } catch (error) {
        if (signal.aborted) return next;
        next = Math.max(next, waitAfter(error));
        if (!isBusy(error)) failures += 1;
        if (failures >= NO_ANSWER || isOld()) setAnswers(false);
        again = Date.now() + next;
      }
      isWaiting = false;
      return next;
    });
    const stopChecking = whileSeen(() => {
      const timer = setInterval(() => {
        if (!isOld()) return;
        // After a lost answer the next look may be about to tell that it was only a hiccup.
        if (isWaiting ? ago(asked) >= LATE : again > Date.now() + CHECK) setAnswers(false);
        // The timer for the next look stops as well while a laptop sleeps.
        if (!isWaiting && ago(asked) >= USUAL) looking.now();
      }, CHECK);
      return () => clearInterval(timer);
    });
    ask.current = () => {
      isListed = false;
      looking.now();
    };
    return () => {
      // A change may be answered after the page has gone, and would start the asking again.
      ask.current = () => {};
      stopChecking();
      looking.stop();
    };
  }, []);

  const refresh = useCallback(() => ask.current(), []);
  const watchRemoval = useCallback((what: string) => {
    const at = performance.now();
    setRemovals((removals) => [...removals, { what, at }]);
  }, []);
  return { status, answers, removals, paired, refresh, watchRemoval };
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
    const isMoment = goneForAMoment();
    const looking = keepLooking(async (signal) => {
      try {
        const now = await api.status(true, signal);
        if (!signal.aborted && !isMoment(now)) setStatus(isUnderstood(now) ? now : null);
      } catch (error) {
        if (signal.aborted) return LOOK_AGAIN;
        setStatus(null);
        // Nobody is signed in any more.
        if (error instanceof ApiError && error.status === 401) return null;
      }
      return LOOK_AGAIN;
    });
    return looking.stop;
  }, []);
  return status;
}
