import { type FormEvent, useCallback, useEffect, useRef, useState } from "react";

import { onFailedChange } from "../api.ts";
import { serverNow } from "../clock.ts";
import { loadAgainAfter, waitAfter } from "../errors.ts";
import { keepLooking } from "../seen.ts";

/** The server's time, again and again, for something that counts down. */
export function useServerNow(every: number): number {
  const [now, setNow] = useState(serverNow);
  useEffect(() => {
    const timer = setInterval(() => setNow(serverNow()), every);
    return () => clearInterval(timer);
  }, [every]);
  return now;
}

/** Does something when the person comes back to this tab. It must stay the same function. */
export function useWhenVisible(act: () => unknown): void {
  useEffect(() => {
    const look = () => {
      if (document.visibilityState === "visible") act();
    };
    document.addEventListener("visibilitychange", look);
    return () => document.removeEventListener("visibilitychange", look);
  }, [act]);
}

/** The same, and also when they come from a window that was beside this one all the time. */
export function useWhenBack(act: () => unknown): void {
  useWhenVisible(act);
  useEffect(() => {
    const look = () => void act();
    addEventListener("focus", look);
    return () => removeEventListener("focus", look);
  }, [act]);
}

export interface Loaded<T> {
  data: T | null;
  error: unknown;
  /** After a change, or when someone wants to try again. */
  reload: () => void;
}

/**
 * Loads something when the page opens, and tries again by itself while the server does not answer
 * or is busy. Others change things too, so it also loads when the person comes back to this tab,
 * and when a change failed. `isLive` turns that off. With `every`, it loads again after so many
 * milliseconds as well, for what changes with the clock. `load` must stay the same function
 * between renders.
 */
export function useLoad<T>(
  load: (background: boolean, signal: AbortSignal) => Promise<T>,
  isLive = true,
  every: number | null = null,
): Loaded<T> {
  const [state, setState] = useState<{ data: T | null; error: unknown }>({
    data: null,
    error: null,
  });
  // Each object is a new round, even when it says the same.
  const [round, setRound] = useState({ background: false });
  useEffect(() => {
    // Only the first time can it be that someone has asked for it.
    let { background } = round;
    const looking = keepLooking(async (signal) => {
      const isBackground = background;
      background = true;
      try {
        const data = await load(isBackground, signal);
        if (!signal.aborted) setState({ data, error: null });
      } catch (error) {
        if (signal.aborted) return null;
        // What was there stays, because old data with an error is more use than none.
        setState((before) => ({ data: before.data, error }));
        return loadAgainAfter(error);
      }
      return every;
    });
    return looking.stop;
  }, [load, round, every]);

  const reload = useCallback(() => {
    setState((before) => ({ data: before.data, error: null }));
    setRound({ background: false });
  }, []);
  const refresh = useCallback(() => {
    if (isLive) setRound({ background: true });
  }, [isLive]);
  useWhenVisible(refresh);
  useEffect(() => onFailedChange(refresh), [refresh]);
  return { ...state, reload };
}

export interface Action {
  busy: boolean;
  error: unknown;
  /** Whole seconds until the server listens again, after too many wrong tries. */
  wait: number;
  submit: (event?: FormEvent) => void;
  clear: () => void;
}

/** Something a person asks for with a button. It runs once at a time. */
export function useAction(run: () => Promise<void>): Action {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);
  const [until, setUntil] = useState(0);
  const [wait, setWait] = useState(0);
  const running = useRef(false);

  useEffect(() => {
    if (until === 0) return;
    const count = () => {
      const left = Math.ceil((until - performance.now()) / 1000);
      setWait(Math.max(0, left));
      if (left <= 0) setUntil(0);
    };
    count();
    const timer = setInterval(count, 500);
    return () => clearInterval(timer);
  }, [until]);

  const submit = async (event?: FormEvent) => {
    event?.preventDefault();
    if (running.current || wait > 0) return;
    running.current = true;
    setBusy(true);
    setError(null);
    try {
      await run();
    } catch (error) {
      setError(error);
      const milliseconds = waitAfter(error);
      if (milliseconds > 0) setUntil(performance.now() + milliseconds);
    } finally {
      running.current = false;
      setBusy(false);
    }
  };
  return { busy, error, wait, submit, clear: () => setError(null) };
}

/** Asks before the page is closed or loaded again, while something is on it that is shown once. */
export function useWarnBeforeLeaving(active: boolean): void {
  useEffect(() => {
    if (!active) return;
    const warn = (event: BeforeUnloadEvent) => event.preventDefault();
    addEventListener("beforeunload", warn);
    return () => removeEventListener("beforeunload", warn);
  }, [active]);
}
