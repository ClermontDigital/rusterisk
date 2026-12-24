import { useState } from "react";

import { ApiError, api, type Status } from "../api.ts";
import { emergencyWarning, NOT_FROM_DESKS, type Notice, whoIsCalling } from "../notices.ts";
import { useSite } from "../site.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import { FormError, Submit, TryAgain } from "./form.tsx";
import { useAction } from "./hooks.ts";
import { WarningIcon } from "./icons.tsx";
import { closeAndFocusTitle, useLostFocus } from "./navigation.tsx";

interface EmergencyProps {
  status: Status | null;
  /** The person may not be in the office, and could take "these phones" for their own. */
  isElsewhere?: boolean;
}

/** Above everything else, on every page, for as long as it is so. */
export function EmergencyWarning({ status, isElsewhere = false }: EmergencyProps) {
  const warning = isElsewhere ? NOT_FROM_DESKS : emergencyWarning(status);
  if (warning === null) return null;
  return (
    <aside className="no-line" aria-label="Emergency calls">
      <p className="inside">
        <strong>{warning}</strong> In an emergency, call from a mobile phone.
      </p>
    </aside>
  );
}

/**
 * What is wrong now. A screen reader says what is new in it, and does not begin again with all the
 * others, as it would with an alert.
 */
export function Notices({ list }: { list: Notice[] }) {
  const [isAsking, setAsking] = useState(false);
  const close = () => {
    if (list.some(({ canTryAgain }) => canTryAgain)) setAsking(false);
    // The button that opened the dialog has gone meanwhile.
    else closeAndFocusTitle(() => setAsking(false));
  };
  return (
    <>
      <div aria-live="polite" className="notices">
        {list.map(({ id, title, text, items = [], canTryAgain }) => (
          <section key={id} className="notice">
            <WarningIcon />
            <div>
              <h2>{title}</h2>
              <p>{text}</p>
              {items.length > 0 && (
                <ul>
                  {items.map((item) => (
                    <li key={item}>{item}</li>
                  ))}
                </ul>
              )}
              {canTryAgain && (
                <TryAgain onAgain={() => setAsking(true)}>Try the last change again</TryAgain>
              )}
            </div>
          </section>
        ))}
      </div>
      {isAsking && <TryLastChange onClose={close} />}
    </>
  );
}

function TryLastChange({ onClose }: { onClose: () => void }) {
  const site = useSite();
  const [isTold, setTold] = useState(false);
  const isUrgent = (site.status?.engine_status?.emergency_legs ?? 0) > 0;
  // Each time that the engine is told, all calls can end. So nobody can press again and again.
  const instead = isTold
    ? "To try it once more, close this and begin again."
    : isUrgent
      ? "Somebody needs help. Do not try it before that call has ended."
      : null;
  const action = useAction(async () => {
    const { applied } = await api.tryAgain();
    site.refreshStatus();
    if (!applied) {
      setTold(true);
      throw new ApiError("not_taken", "The call engine does not use it yet.");
    }
    site.say("The call engine uses the last change now.", true);
    closeAndFocusTitle(onClose);
  });
  return (
    <Dialog title="Try the last change again?" onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <p>
          If the call engine fails with it again, <strong>all calls that are going on end</strong>,
          also those to emergency services. Wait until nobody is on the phone.
        </p>
        <p role="status">
          <strong>{whoIsCalling(site.status)}</strong>
        </p>
        <FormError error={action.error} />
        {instead !== null && <Instead key={instead}>{instead}</Instead>}
        <div className="buttons">
          {instead === null && (
            <Submit action={action} busy="Trying">
              Try it now
            </Submit>
          )}
          <CloseButton>{isTold ? "Close" : "Not now"}</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

/** Takes the place of the button, and the focus with it. */
function Instead({ children }: { children: string }) {
  const text = useLostFocus<HTMLParagraphElement>();
  return (
    <p ref={text} tabIndex={-1}>
      {children}
    </p>
  );
}
