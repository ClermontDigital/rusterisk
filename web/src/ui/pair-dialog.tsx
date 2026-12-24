import { type RefObject, useEffect, useEffectEvent, useRef, useState } from "react";

import {
  ApiError,
  api,
  type Device,
  type Extension,
  type Pairing,
  type ServiceState,
} from "../api.ts";
import { usesAllChanges } from "../engine.ts";
import { wakes } from "../notices.ts";
import { pairingAddress } from "../route.ts";
import { useSite } from "../site.ts";
import { clockTime, timeLeft } from "../time.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import { Button, FormError } from "./form.tsx";
import { useAction, useServerNow } from "./hooks.ts";
import { useLostFocus } from "./navigation.tsx";
import { QrCode } from "./qr.tsx";
import { CopyButton } from "./secret.tsx";

interface Props {
  extension: Extension;
  onPaired: () => void;
  onClose: () => void;
}

/** Someone is holding the phone and looking at this. */
const LOOK_AGAIN = 2_500;

interface Offer extends Pairing {
  /** The phones that were there before the code was shown. */
  known: ReadonlySet<string>;
}

interface Paired {
  device: Device;
  /** Whether the call engine knows about the phone. Without that, calls do not reach it. */
  rings: boolean;
  /** Whether it also rings when the app is closed. */
  wakes: ServiceState;
}

async function phonesOf(number: string, background: boolean, signal?: AbortSignal) {
  const extensions = await api.extensions(background, signal);
  return extensions.find((extension) => extension.number === number)?.devices ?? [];
}

/** Nobody is there any more to hear how it went. The code ends by itself after 10 minutes. */
function abandon(number: string, unused: RefObject<string | null>): void {
  const code = unused.current;
  unused.current = null;
  if (code !== null) api.cancelPairing(number, code, true).catch(() => {});
}

/** A code works only while this is open, so nobody can use one that was copied or photographed. */
export function PairDialog({ extension: { number }, onPaired, onClose }: Props) {
  const site = useSite();
  const [offer, setOffer] = useState<Offer | null>(null);
  const [paired, setPaired] = useState<Paired | null>(null);
  const unused = useRef<string | null>(null);
  const isOpen = useRef(false);

  // For everything that takes the dialog away without closing it, such as Back.
  useEffect(() => {
    isOpen.current = true;
    const leave = () => abandon(number, unused);
    addEventListener("pagehide", leave);
    return () => {
      isOpen.current = false;
      removeEventListener("pagehide", leave);
      // In development React takes everything away once, and brings it back at once.
      setTimeout(() => {
        if (!isOpen.current) leave();
      });
    };
  }, [number]);

  const show = useAction(async () => {
    const pairing = await api.offerPairing(number);
    unused.current = pairing.code;
    if (!isOpen.current) {
      abandon(number, unused);
      return;
    }
    // After the code was made and before anyone sees it, so a new phone can only be from this one.
    const devices = await phonesOf(number, false);
    setOffer({ ...pairing, known: new Set(devices.map(({ username }) => username)) });
  });
  const close = useAction(async () => {
    const code = unused.current;
    // The second time it closes anyway, because the first time said what that means.
    if (code !== null && close.error === null) {
      try {
        await api.cancelPairing(number, code);
      } catch (error) {
        // A phone was faster, or the code is too old. The list says which.
        if (!(error instanceof ApiError && error.code === "not_found")) throw error;
        onPaired();
      }
      unused.current = null;
    }
    onClose();
  });

  if (paired !== null) {
    return (
      <Dialog key="paired" title="The phone is paired" onClose={onClose}>
        <WhenItRings number={number} paired={paired} />
        <div className="buttons">
          <Button look="main" onClick={onClose}>
            Close
          </Button>
        </div>
      </Dialog>
    );
  }
  return (
    <Dialog
      key="pair"
      title={`Pair a mobile phone with ${number}`}
      onClose={close.submit}
      busy={show.busy || close.busy}
    >
      {offer === null ? (
        <>
          <p>
            Have the phone ready with the Rusterisk app on it. The code you get works once, for 10
            minutes. Whoever scans it can make and take calls as {number}, so show it only to the
            person who will use that phone.
          </p>
          <FormError error={show.error} />
          <div className="buttons">
            <Button look="main" onClick={() => show.submit()} aria-disabled={show.busy}>
              Show the code
            </Button>
            <CloseButton>Cancel</CloseButton>
          </div>
        </>
      ) : (
        <>
          <Code
            key={offer.code}
            number={number}
            offer={offer}
            onPaired={(paired) => {
              unused.current = null;
              setPaired(paired);
              onPaired();
              site.refreshStatus();
            }}
            onAgain={() => show.submit()}
          />
          <FormError error={show.error} />
          <div role="alert">
            {close.error !== null && (
              <p className="error">
                <span>
                  The code could not be cancelled, so it works until {clockTime(offer.expires_at)}.
                  Until then, look at the list of phones, and remove any that should not be there.
                </span>
              </p>
            )}
          </div>
          <div className="buttons">
            <CloseButton>
              {close.error === null ? "Cancel the code and close" : "Close"}
            </CloseButton>
          </div>
        </>
      )}
    </Dialog>
  );
}

function WhenItRings({ number, paired }: { number: string; paired: Paired }) {
  const name = <strong dir="auto">{paired.device.name}</strong>;
  if (!paired.rings) {
    return (
      <p>
        {name} belongs to {number} now, but <strong>it does not ring yet</strong>, because the call
        engine does not know about it. The notices at the top of the page say why, and the phone
        rings once that is over.
      </p>
    );
  }
  if (paired.wakes === "ready") {
    return (
      <p>
        {name} now rings when someone calls {number}.
      </p>
    );
  }
  return (
    <>
      <p>
        When someone calls {number}, {name} rings while the app is open.{" "}
        <strong>
          It {paired.wakes === "failing" ? "may not" : "does not"} ring when the app is closed.
        </strong>
      </p>
      <p>The notice at the top of the page says what to do about that.</p>
    </>
  );
}

interface CodeProps {
  number: string;
  offer: Offer;
  onPaired: (paired: Paired) => void;
  onAgain: () => void;
}

function Code({ number, offer, onPaired, onAgain }: CodeProps) {
  const left = timeLeft(offer.expires_at, useServerNow(1000));
  const address = pairingAddress(location.origin, offer.code);
  const text = useLostFocus<HTMLParagraphElement>();
  // Not a reason to start looking again: it is a new function each time the page is drawn.
  const found = useEffectEvent(onPaired);

  useEffect(() => {
    const abort = new AbortController();
    const { signal } = abort;
    let timer: ReturnType<typeof setTimeout>;
    const look = async () => {
      try {
        const devices = await phonesOf(number, true, signal);
        const device = devices.find(
          ({ kind, username }) => kind === "mobile" && !offer.known.has(username),
        );
        if (device) {
          const status = await api.status(true, signal);
          const rows = [`device ${device.username}`, `extension ${number}`];
          const isLeftOut = status.problems.some(({ row }) => rows.includes(row));
          const rings = usesAllChanges(status) && !isLeftOut;
          const paired = { device, rings, wakes: wakes(device.platform, status) };
          if (!signal.aborted) found(paired);
          return;
        }
      } catch {
        // The next look may work. The page itself says when the server does not answer.
      }
      if (!signal.aborted) timer = setTimeout(look, LOOK_AGAIN);
    };
    timer = setTimeout(look, LOOK_AGAIN);
    return () => {
      clearTimeout(timer);
      abort.abort();
    };
  }, [number, offer]);

  if (left === null) return <TooOld onAgain={onAgain} />;
  return (
    <>
      <p ref={text} tabIndex={-1}>
        In the Rusterisk app on the phone, scan this code. This page says when it has worked. Keep
        it open until then, because the code stops working when you close it.
      </p>
      <QrCode text={address} label={`QR code that pairs a phone with extension ${number}`} />
      <p className="time-left">
        <span className="count">{left}</span> left
      </p>
      <div className="buttons">
        <CopyButton text={address}>Copy as a link</CopyButton>
      </div>
    </>
  );
}

function TooOld({ onAgain }: { onAgain: () => void }) {
  const text = useLostFocus<HTMLParagraphElement>();
  return (
    <>
      <p role="alert" ref={text} tabIndex={-1}>
        This code is too old. Nothing was paired with it.
      </p>
      <div className="buttons">
        <Button look="main" onClick={onAgain}>
          Show a new code
        </Button>
      </div>
    </>
  );
}
