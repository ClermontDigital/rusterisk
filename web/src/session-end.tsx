// Warns before a session ends, so that nobody loses what they were typing.

import { type FormEvent, useEffect, useState } from "react";

import { ApiError, api, type SessionState, UNREACHABLE } from "./api.ts";
import { serverNow } from "./clock.ts";
import { keepLooking } from "./seen.ts";
import { clockTime, timeLeft } from "./time.ts";
import { Dialog } from "./ui/dialog.tsx";
import { Button, FormError, Submit } from "./ui/form.tsx";
import { useAction, useServerNow } from "./ui/hooks.ts";

const WARN_BEFORE = 2 * 60_000;
/** When the server did not answer. */
const TRY_AGAIN = 5_000;

interface Props {
  expiresAt: string;
  /** Learns when the session ends now: everything that is done puts it off. */
  onAsk: () => Promise<SessionState | null>;
  onSignOut: () => Promise<void>;
}

export function SessionEnd({ expiresAt, onAsk, onSignOut }: Props) {
  const [warnedFor, setWarnedFor] = useState<string | null>(null);
  const [accepted, setAccepted] = useState<string | null>(null);

  useEffect(() => {
    const looking = keepLooking(async (signal) => {
      const left = Date.parse(expiresAt) - serverNow();
      if (left > WARN_BEFORE) return left - WARN_BEFORE + 1000;
      // What this page knows may be old, because it asks only now.
      const session = await onAsk();
      if (signal.aborted || session === null) return TRY_AGAIN;
      if (session.state === "signed_in" && session.expires_at === expiresAt) {
        setWarnedFor(expiresAt);
      }
      return null;
    });
    return looking.stop;
  }, [expiresAt, onAsk]);

  if (warnedFor !== expiresAt || accepted === expiresAt) return null;
  return (
    <Warning
      expiresAt={expiresAt}
      onStay={async () => {
        // Not in the background, so this counts as use.
        await api.status(false);
        const session = await onAsk();
        if (session === null) throw new ApiError(UNREACHABLE, "The server did not answer.");
        return session.state !== "signed_in" || session.expires_at !== expiresAt;
      }}
      onAccept={() => setAccepted(expiresAt)}
      onEnd={onAsk}
      onSignOut={onSignOut}
    />
  );
}

interface WarningProps {
  expiresAt: string;
  /** False when the session cannot go on for longer. */
  onStay: () => Promise<boolean>;
  onAccept: () => void;
  onEnd: () => Promise<unknown>;
  onSignOut: () => Promise<void>;
}

function Warning({ expiresAt, onStay, onAccept, onEnd, onSignOut }: WarningProps) {
  const [isLast, setIsLast] = useState(false);
  const left = timeLeft(expiresAt, useServerNow(1000));
  const isOver = left === null;
  useEffect(() => {
    if (isOver) void onEnd();
  }, [isOver, onEnd]);

  // The notices would say why it does not work, but they are behind this dialog.
  const stay = useAction(async () => {
    if (!(await onStay())) setIsLast(true);
  });
  const signOut = useAction(onSignOut);
  // Only what was pressed last has something to say.
  const stayIn = (event?: FormEvent) => {
    signOut.clear();
    stay.submit(event);
  };
  const signOutNow = (
    <Button
      onClick={() => {
        stay.clear();
        signOut.submit();
      }}
      aria-disabled={signOut.busy}
    >
      {signOut.busy ? "Signing out" : "Sign out now"}
    </Button>
  );
  return isLast ? (
    <Dialog title="You have to sign in again soon" onClose={onAccept}>
      <p>
        This sign-in cannot go on for longer. That is so after 12 hours, and while the server cannot
        save anything. Finish what you are doing before {clockTime(expiresAt)}, then sign in again.
      </p>
      <FormError error={signOut.error} />
      <div className="buttons">
        <Button look="main" onClick={onAccept}>
          Go on
        </Button>
        {signOutNow}
      </div>
    </Dialog>
  ) : (
    <Dialog title="Are you still there?" onClose={stayIn} busy={stay.busy || signOut.busy}>
      <form onSubmit={stayIn}>
        <p>
          You will be signed out in <span className="count">{left ?? "0:00"}</span>, because nothing
          was done here for a while.
        </p>
        <FormError error={signOut.error ?? stay.error} />
        <div className="buttons">
          <Submit action={stay} busy="Asking the server">
            Stay signed in
          </Submit>
          {signOutNow}
        </div>
      </form>
    </Dialog>
  );
}
