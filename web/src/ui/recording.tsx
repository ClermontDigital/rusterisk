// Plays a recording that the page has fetched. Only one is in the memory of the browser at a time,
// and it goes with the page. None is ever in the browser's cache.

import { useCallback, useEffect, useRef, useState } from "react";

import { Button, FormError } from "./form.tsx";
import { useAction } from "./hooks.ts";
import { WarningIcon } from "./icons.tsx";

interface Props {
  /** In the middle of a sentence, such as "the message from 0412345678". */
  what: string;
  look?: "main" | "plain";
  load: (signal: AbortSignal) => Promise<Blob>;
  /** Called once, when there is sound, and not because someone has only asked for it. */
  onStarted: () => void;
}

let closeOther: () => void = () => {};

export function Recording({ what, look = "plain", load, onStarted }: Props) {
  const player = useRef<HTMLAudioElement>(null);
  const asking = useRef<AbortController>(null);
  const hasStarted = useRef(false);
  const [source, setSource] = useState<string | null>(null);
  const [trouble, setTrouble] = useState<"blocked" | "broken" | null>(null);

  const close = useCallback(() => {
    asking.current?.abort();
    setSource(null);
    setTrouble(null);
  }, []);
  useEffect(() => () => asking.current?.abort(), []);

  const play = useAction(async () => {
    closeOther();
    closeOther = close;
    const abort = new AbortController();
    const { signal } = abort;
    asking.current = abort;
    // Safari lets this element play later only if something is done with it during the click.
    player.current?.load();
    try {
      const recording = await load(signal);
      if (!signal.aborted) setSource(URL.createObjectURL(recording));
    } catch (error) {
      if (!signal.aborted) throw error;
    }
  });

  useEffect(() => {
    const element = player.current;
    if (source === null || element === null) return;
    // The button has gone, and this has taken its place.
    element.focus();
    element.play().catch((error: unknown) => {
      const isBlocked = error instanceof DOMException && error.name === "NotAllowedError";
      if (isBlocked) setTrouble("blocked");
    });
    return () => {
      // Without all of this, a browser can go on playing, or keep the recording.
      element.pause();
      element.removeAttribute("src");
      element.load();
      URL.revokeObjectURL(source);
    };
  }, [source]);

  const started = () => {
    setTrouble(null);
    if (hasStarted.current) return;
    hasStarted.current = true;
    onStarted();
  };
  return (
    <>
      {source === null && (
        <Button
          look={look}
          onClick={() => play.submit()}
          aria-disabled={play.busy}
          aria-label={play.busy ? undefined : `Play ${what}`}
        >
          {play.busy ? "Getting the message" : "Play"}
        </Button>
      )}
      {/* biome-ignore lint/a11y/useMediaCaption: nobody has written down what the caller says. */}
      <audio
        ref={player}
        hidden={source === null}
        src={source ?? undefined}
        controls
        controlsList="nodownload"
        tabIndex={0}
        aria-label={`Player for ${what}`}
        onPlaying={started}
        onError={() => setTrouble("broken")}
      />
      <div role="status">
        {trouble === "blocked" && <p>The message is ready. Press play once more, in the player.</p>}
      </div>
      <FormError error={play.error} />
      {trouble === "broken" && (
        <p className="error" role="alert">
          <WarningIcon />
          <span>
            The message has arrived, but this browser cannot play it. Try another browser, or the
            Rusterisk app on a mobile phone of the extension.
          </span>
        </p>
      )}
    </>
  );
}
