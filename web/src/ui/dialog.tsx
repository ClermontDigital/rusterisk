import {
  createContext,
  type ReactNode,
  type SyntheticEvent,
  useContext,
  useId,
  useLayoutEffect,
  useRef,
} from "react";

import { Button } from "./form.tsx";

interface Props {
  title: string;
  children: ReactNode;
  /** Without it the dialog cannot be closed by accident, because what it shows is shown once. */
  onClose?: (() => void) | undefined;
  /** Something is on its way to the server, and closing the dialog would not stop it. */
  busy?: boolean;
  /** What it says has to be read before anything is filled in, so it does not begin at a field. */
  readFirst?: boolean;
}

const CloseContext = createContext<(() => void) | undefined>(undefined);

/** The browser's own dialog, which keeps the focus inside and gives it back afterwards. */
export function Dialog({ title, children, onClose, busy = false, readFirst = false }: Props) {
  const dialog = useRef<HTMLDialogElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const id = useId();
  const close = busy ? undefined : onClose;
  const beginsAtTitle = useRef(readFirst);

  useLayoutEffect(() => {
    const element = dialog.current;
    if (!element) return;
    element.showModal();
    const first = element.querySelector<HTMLElement>("input:not([hidden]):not([readonly])");
    (beginsAtTitle.current ? heading.current : (first ?? heading.current))?.focus();
    // Closed before it goes, or the browser does not give the focus back.
    return () => element.close();
  }, []);

  const cancel = (event: SyntheticEvent) => {
    event.preventDefault();
    close?.();
  };
  // Some browsers close it at the second Escape, whatever the page says about that.
  const closed = () => {
    const element = dialog.current;
    if (element === null || element.open) return;
    if (close) close();
    else element.showModal();
  };
  return (
    <dialog
      ref={dialog}
      aria-labelledby={id}
      closedby={close ? "closerequest" : "none"}
      onCancel={cancel}
      onClose={closed}
    >
      <h2 id={id} ref={heading} tabIndex={-1}>
        {title}
      </h2>
      <CloseContext value={close}>{children}</CloseContext>
    </dialog>
  );
}

/** Closes the dialog that it is in, unless that is busy. */
export function CloseButton({ children }: { children: string }) {
  const close = useContext(CloseContext);
  return (
    <Button onClick={() => close?.()} aria-disabled={close === undefined}>
      {children}
    </Button>
  );
}
