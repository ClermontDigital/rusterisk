// What the server can show only once stays on the screen until someone says that it is safe. It
// is above all pages, so leaving a page, the end of a session or a fault in a page cannot take
// it away, and neither can closing the dialog that asked for it.

import { createContext, Fragment, type ReactNode, useCallback, useContext, useState } from "react";

/** Draws a dialog, which gets the function that takes it away again. */
type Draw = (close: () => void) => ReactNode;

const OnceContext = createContext<((draw: Draw) => void) | null>(null);

export function useShowOnce(): (draw: Draw) => void {
  const show = useContext(OnceContext);
  if (show === null) throw new Error("only for what is inside OnceLayer");
  return show;
}

let last = 0;

export function OnceLayer({ children }: { children: ReactNode }) {
  const [shown, setShown] = useState<{ id: number; dialog: ReactNode }[]>([]);
  const show = useCallback((draw: Draw) => {
    last += 1;
    const id = last;
    const close = () => setShown((shown) => shown.filter((other) => other.id !== id));
    setShown((shown) => [...shown, { id, dialog: draw(close) }]);
  }, []);
  return (
    <OnceContext value={show}>
      {children}
      {shown.map(({ id, dialog }) => (
        <Fragment key={id}>{dialog}</Fragment>
      ))}
    </OnceContext>
  );
}
