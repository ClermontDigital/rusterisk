// What goes on by itself only while someone can see the page.

/** Starts something each time that the page can be seen, and ends it when it cannot any more. */
export function whileSeen(start: () => () => void): () => void {
  let end = () => {};
  const changed = () => {
    end();
    end = document.visibilityState === "visible" ? start() : () => {};
  };
  changed();
  document.addEventListener("visibilitychange", changed);
  return () => {
    end();
    document.removeEventListener("visibilitychange", changed);
  };
}

export interface Looking {
  /** Looks again at once. What an earlier look still finds does not count. */
  now: () => void;
  stop: () => void;
}

/**
 * Looks now, then again and again, and at once when the page is seen again. Each look says after
 * how many milliseconds the next one is due, or null when there is nothing left to find out.
 */
export function keepLooking(look: (signal: AbortSignal) => Promise<number | null>): Looking {
  let timer: ReturnType<typeof setTimeout> | undefined;
  let abort = new AbortController();
  let isDone = false;
  const now = async () => {
    clearTimeout(timer);
    abort.abort();
    abort = new AbortController();
    const { signal } = abort;
    const next = await look(signal);
    if (signal.aborted) return;
    isDone = next === null;
    if (next !== null && document.visibilityState === "visible") timer = setTimeout(now, next);
  };
  const end = whileSeen(() => {
    if (!isDone) void now();
    return () => clearTimeout(timer);
  });
  return {
    now: () => void now(),
    stop: () => {
      end();
      abort.abort();
    },
  };
}
