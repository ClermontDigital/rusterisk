import { type RefObject, useEffect, useEffectEvent, useRef, useState } from "react";

import { ApiError, api, type Device, type Extension, type Pairing } from "../api.ts";
import { MOST_WRONG, serverNow } from "../clock.ts";
import { APPS, takesPhone } from "../engine.ts";
import { wakes } from "../notices.ts";
import { pairingAddress } from "../route.ts";
import { keepLooking } from "../seen.ts";
import { useSite } from "../site.ts";
import { LOOK_AGAIN, useStatusNow } from "../status.ts";
import { clockTime, timeLeft } from "../time.ts";
import { CanCallOutside, ConfirmStep, useTwoSteps } from "./confirm.tsx";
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

interface Offer extends Pairing {
  /** The phones that were there before the first code was shown. */
  known: ReadonlySet<string>;
}

async function phonesOf(number: string, background: boolean, signal?: AbortSignal) {
  const extensions = await api.extensions(background, signal);
  return extensions.find((extension) => extension.number === number)?.devices ?? [];
}

/** Nobody is there any more to hear how it went. The code ends by itself after 10 minutes. */
function abandon(number: string, shown: RefObject<string | null>): void {
  const code = shown.current;
  shown.current = null;
  if (code !== null) api.cancelPairing(number, code, true).catch(() => {});
}

/** A code works only while this is open, so nobody can use one that was copied or photographed. */
export function PairDialog({ extension: { number }, onPaired, onClose }: Props) {
  const site = useSite();
  const [offer, setOffer] = useState<Offer | null>(null);
  const [paired, setPaired] = useState<Device | null>(null);
  /** The code of this dialog, until the server says that it does not work any more. */
  const shown = useRef<string | null>(null);
  const isOpen = useRef(false);

  // For everything that takes the dialog away without closing it, such as Back.
  useEffect(() => {
    isOpen.current = true;
    const leave = () => abandon(number, shown);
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

  const steps = useTwoSteps(async (confirm) => {
    const pairing = await api.offerPairing(number, confirm);
    shown.current = pairing.code;
    if (!isOpen.current) {
      abandon(number, shown);
      return;
    }
    // After the first code was made and before anyone sees it, so that only a new phone counts. It
    // is new whichever code of this dialog it came with.
    const names = async () => (await phonesOf(number, false)).map(({ username }) => username);
    setOffer({ ...pairing, known: offer?.known ?? new Set(await names()) });
    steps.back();
  });
  const show = steps.first;
  const close = useAction(async () => {
    const code = shown.current;
    // The second time it closes anyway, because the first time said what that means.
    if (code !== null && close.error === null) {
      try {
        await api.cancelPairing(number, code);
      } catch (error) {
        // A phone has used it, or it is too old. The list says which.
        if (!(error instanceof ApiError && error.code === "not_found")) throw error;
        onPaired();
      }
      shown.current = null;
    }
    onClose();
  });

  const notCancelled = (
    <div role="alert">
      {offer !== null && close.error !== null && (
        <p className="error">
          <span>
            The code could not be cancelled, so it may work until {clockTime(offer.expires_at)}.
            Until then, look at the list of phones, and remove any that should not be there.
          </span>
        </p>
      )}
    </div>
  );
  if (paired !== null) {
    return (
      <Dialog key="paired" title="The phone is paired" onClose={close.submit} busy={close.busy}>
        <div role="status">
          <Paired number={number} device={paired} />
        </div>
        {notCancelled}
        <div className="buttons">
          <Button look="main" onClick={() => close.submit()} aria-disabled={close.busy}>
            Close
          </Button>
        </div>
      </Dialog>
    );
  }
  return (
    <>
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
              minutes. Whoever scans it gets a phone of {number}, so show it only to the person who
              will use that phone.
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
              onPaired={(device) => {
                setPaired(device);
                onPaired();
                site.refreshStatus();
              }}
              onAgain={() => show.submit()}
            />
            <FormError error={show.error} />
            {notCancelled}
            <div className="buttons">
              <CloseButton>
                {close.error === null ? "Cancel the code and close" : "Close"}
              </CloseButton>
            </div>
          </>
        )}
      </Dialog>
      <ConfirmStep
        steps={steps}
        title={`Show a code for ${number}?`}
        act="Show the code"
        busy="Making it"
      >
        <CanCallOutside number={number} />
        <p>Whoever scans the code can do that.</p>
      </ConfirmStep>
    </>
  );
}

interface PairedProps {
  number: string;
  device: Device;
}

function Paired({ number, device }: PairedProps) {
  if (APPS.canConnect) return <WhenItRings number={number} device={device} />;
  return (
    <p>
      <strong dir="auto">{device.name}</strong> belongs to {number} now. Mobile phones cannot take
      calls yet.
    </p>
  );
}

/** The call engine can take the phone a moment after it was paired, so this goes on looking. */
function WhenItRings({ number, device }: PairedProps) {
  const status = useStatusNow();
  const name = <strong dir="auto">{device.name}</strong>;
  const isTaken = status && takesPhone(status, number, device.username);
  if (status === null || isTaken === null) {
    return (
      <p>
        {name} belongs to {number} now. This page does not know yet whether it rings.
      </p>
    );
  }
  if (!isTaken) {
    return (
      <p>
        {name} belongs to {number} now, but <strong>it does not ring yet</strong>, because the call
        engine does not use it. The notices at the top of the page say why.
      </p>
    );
  }
  const state = wakes(device.platform, status);
  if (state === "ready") {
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
          It {state === "failing" ? "may not" : "does not"} ring when the app is closed.
        </strong>
      </p>
      <p>The notice at the top of the page says what to do about that.</p>
    </>
  );
}

interface CodeProps {
  number: string;
  offer: Offer;
  onPaired: (device: Device) => void;
  onAgain: () => void;
}

function Code({ number, offer, onPaired, onAgain }: CodeProps) {
  const left = timeLeft(offer.expires_at, useServerNow(1000));
  const address = pairingAddress(location.origin, offer.code);
  const text = useLostFocus<HTMLParagraphElement>();
  const [isUnused, setUnused] = useState(false);
  // Not a reason to start looking again: it is a new function each time the page is drawn.
  const found = useEffectEvent(onPaired);

  useEffect(() => {
    // For the server the code may still be good when this page counts down to nothing.
    const isOver = () => timeLeft(offer.expires_at, serverNow() - MOST_WRONG) === null;
    const looking = keepLooking(async (signal) => {
      const wasOver = isOver();
      try {
        const devices = await phonesOf(number, true, signal);
        const device = devices.find(
          ({ kind, username }) => kind === "mobile" && !offer.known.has(username),
        );
        if (device) {
          if (!signal.aborted) found(device);
          return null;
        }
        // Somebody can have set this computer's clock ahead. The answer has put that right.
        if (wasOver && isOver()) setUnused(true);
      } catch {
        // The next look may work. The page itself says when the server does not answer.
      }
      return LOOK_AGAIN;
    });
    return looking.stop;
  }, [number, offer]);

  if (left === null) return <TooOld isUnused={isUnused} onAgain={onAgain} />;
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

interface TooOldProps {
  /** A look after the end of the code has found no phone. */
  isUnused: boolean;
  onAgain: () => void;
}

function TooOld({ isUnused, onAgain }: TooOldProps) {
  const text = useLostFocus<HTMLParagraphElement>();
  return (
    <>
      <p role="alert" ref={text} tabIndex={-1}>
        This code is too old.{isUnused && " Nothing was paired with it."}
      </p>
      <div className="buttons">
        <Button look="main" onClick={onAgain}>
          Show a new code
        </Button>
      </div>
    </>
  );
}
