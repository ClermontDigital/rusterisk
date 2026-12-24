import { ApiError, api, type Status } from "../api.ts";
import { emergencyWarning, type Notice } from "../notices.ts";
import { useSite } from "../site.ts";
import { FormError, TryAgain } from "./form.tsx";
import { useAction } from "./hooks.ts";
import { WarningIcon } from "./icons.tsx";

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

/** What is wrong now. A screen reader says it as soon as it appears. */
export function Notices({ list }: { list: Notice[] }) {
  return (
    <div role="alert" className="notices">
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
            {canTryAgain && <TryLastChange />}
          </div>
        </section>
      ))}
    </div>
  );
}

function TryLastChange() {
  const site = useSite();
  const action = useAction(async () => {
    const { applied } = await api.tryAgain();
    site.refreshStatus();
    if (!applied) throw new ApiError("not_taken", "The call engine does not use it yet.");
    site.say("The call engine uses the last change now.");
  });
  return (
    <>
      <FormError error={action.error} />
      <TryAgain onAgain={() => action.submit()} busy={action.busy} />
    </>
  );
}
