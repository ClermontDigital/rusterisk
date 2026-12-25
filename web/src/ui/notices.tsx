import { type ReactNode, useState } from "react";

import { ApiError, api } from "../api.ts";
import { type Notice, whoIsCalling } from "../notices.ts";
import { useSite } from "../site.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import { FormError, Submit, TryAgain } from "./form.tsx";
import { useAction } from "./hooks.ts";
import { WarningIcon } from "./icons.tsx";
import { closeAndFocusTitle, useFocusTitleAfter, useLostFocus } from "./navigation.tsx";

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
        {list.map((notice, index) => (
          <Card
            key={notice.id}
            notice={notice}
            isFirst={index === 0}
            onTryAgain={() => setAsking(true)}
          />
        ))}
      </div>
      {isAsking && <TryLastChange onClose={close} />}
    </>
  );
}

interface CardProps {
  notice: Notice;
  isFirst: boolean;
  onTryAgain: () => void;
}

/**
 * The list begins with the worst, so the first one opens by itself. Each closes only when somebody
 * closes it, also when a worse one comes before it.
 */
function Card({ notice, isFirst, onTryAgain }: CardProps) {
  const { title, text, items = [], areRestless, canTryAgain, isAboutHelp, isUrgent } = notice;
  const neverFolds = Boolean(isAboutHelp || isUrgent || canTryAgain);
  const opens = isFirst || neverFolds;
  const [isOpen, setOpen] = useState(opens);
  const [before, setBefore] = useState(opens);
  if (before !== opens) {
    setBefore(opens);
    if (opens) setOpen(true);
  }
  const name = (
    <>
      <WarningIcon />
      <h2>{title}</h2>
    </>
  );
  const more = (
    <div className="notice-more">
      <p>{text}</p>
      {items.length > 0 && (
        <ul aria-live={areRestless ? "off" : undefined}>
          {items.map((item) => (
            <li key={item}>{item}</li>
          ))}
        </ul>
      )}
      {canTryAgain && <TryAgain onAgain={onTryAgain}>Try the last change again</TryAgain>}
    </div>
  );
  return (
    <section className={isAboutHelp ? "notice help" : "notice"}>
      {neverFolds ? (
        <>
          <div className="notice-title">{name}</div>
          {more}
        </>
      ) : (
        <Folding name={name} isOpen={isOpen} onToggle={setOpen}>
          {more}
        </Folding>
      )}
    </section>
  );
}

interface FoldingProps {
  name: ReactNode;
  isOpen: boolean;
  onToggle: (isOpen: boolean) => void;
  children: ReactNode;
}

/** Somebody can be at its title when the notice goes, or when it may not fold any more. */
function Folding({ name, isOpen, onToggle, children }: FoldingProps) {
  const details = useFocusTitleAfter<HTMLDetailsElement>();
  return (
    <details ref={details} open={isOpen} onToggle={(event) => onToggle(event.currentTarget.open)}>
      <summary className="notice-title">{name}</summary>
      {children}
    </details>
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
