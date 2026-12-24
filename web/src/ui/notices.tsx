import { useState } from "react";

import { ApiError, api, type Status } from "../api.ts";
import { emergencyWarning, type Notice } from "../notices.ts";
import { useSite } from "../site.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import { FormError, Submit, TryAgain } from "./form.tsx";
import { useAction } from "./hooks.ts";
import { WarningIcon } from "./icons.tsx";
import { closeAndFocusTitle } from "./navigation.tsx";

/** Above everything else, on every page, for as long as it is so. */
export function EmergencyWarning({ status }: { status: Status | null }) {
  const warning = emergencyWarning(status);
  if (warning === null) return null;
  return (
    <aside className="no-line" aria-label="No emergency calls">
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
  const action = useAction(async () => {
    const { applied } = await api.tryAgain();
    site.refreshStatus();
    if (!applied) throw new ApiError("not_taken", "The call engine does not use it yet.");
    site.say("The call engine uses the last change now.");
    closeAndFocusTitle(onClose);
  });
  return (
    <Dialog title="Try the last change again?" onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <p>
          If the call engine fails with it again, <strong>all calls that are going on end</strong>,
          also those to emergency services. Wait until nobody is on the phone.
        </p>
        <FormError error={action.error} />
        <div className="buttons">
          <Submit action={action} busy="Trying">
            Try it now
          </Submit>
          <CloseButton>Not now</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
