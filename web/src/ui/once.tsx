// What the server can show only once stays on the screen until someone says that it is safe. It
// is above all pages, so leaving a page, the end of a session or a fault in a page cannot take
// it away, and neither can closing the dialog that asked for it. Once the session has ended, it is
// covered until someone asks to see it, because the person who was here may have gone.

import {
  createContext,
  type MouseEvent,
  type ReactNode,
  useContext,
  useMemo,
  useState,
} from "react";

import { Dialog } from "./dialog.tsx";
import { Button } from "./form.tsx";
import { useWarnBeforeLeaving } from "./hooks.ts";
import { closeAndFocusTitle } from "./navigation.tsx";

/** Draws what is in the dialog. It gets the function that takes the dialog away again. */
type Draw = (close: () => void) => ReactNode;

interface Once {
  show: (title: string, draw: Draw) => void;
  /**
   * Covers all of it, once for each end of a session. After that it stays in the clear when someone
   * asks to see it, because they may be reading it off the screen.
   */
  cover: (end: string) => void;
}

const OnceContext = createContext<Once | null>(null);

export function useOnce(): Once {
  const once = useContext(OnceContext);
  if (once === null) throw new Error("only for what is inside OnceLayer");
  return once;
}

interface Shown {
  id: number;
  title: string;
  content: ReactNode;
  close: () => void;
  view: "clear" | "covered" | "removing";
  coveredFor?: string;
}

/** The question is in the title, so that a screen reader says it. */
const titleOf = ({ title, view }: Shown) =>
  view === "removing" ? "Remove this without showing it?" : title;

let last = 0;

export function OnceLayer({ children }: { children: ReactNode }) {
  const [shown, setShown] = useState<Shown[]>([]);
  const once = useMemo<Once>(
    () => ({
      show: (title, draw) => {
        last += 1;
        const id = last;
        const close = () => setShown((shown) => shown.filter((one) => one.id !== id));
        setShown((shown) => [...shown, { id, title, content: draw(close), close, view: "clear" }]);
      },
      cover: (end) =>
        setShown((shown) =>
          shown.map((one) => {
            if (one.coveredFor === end) return one;
            return { ...one, coveredFor: end, view: one.view === "clear" ? "covered" : one.view };
          }),
        ),
    }),
    [],
  );
  const change = (id: number, view: Shown["view"]) =>
    setShown((shown) => shown.map((one) => (one.id === id ? { ...one, view } : one)));
  const inside = ({ id, content, close, view }: Shown) => {
    const cover = () => change(id, "covered");
    const show = () => change(id, "clear");
    const ask = () => change(id, "removing");
    if (view === "covered") return <Covered onShow={show} onRemove={ask} />;
    if (view !== "removing") return content;
    return <Removing onRemove={() => closeAndFocusTitle(close)} onKeep={cover} />;
  };
  return (
    <OnceContext value={once}>
      {children}
      {/* It is another dialog each time, so that the focus goes to its beginning. */}
      {shown.map((one) => (
        <Dialog key={`${one.id} ${one.view}`} title={titleOf(one)}>
          {inside(one)}
        </Dialog>
      ))}
    </OnceContext>
  );
}

/** Whoever comes next can get past it without seeing what was not for them. */
function Covered({ onShow, onRemove }: { onShow: () => void; onRemove: () => void }) {
  useWarnBeforeLeaving(true);
  return (
    <>
      <p>
        This is covered because the person who was shown it may have gone. It is still here because
        the server cannot show it a second time.
      </p>
      <div className="buttons">
        <Button look="main" onClick={onShow}>
          Show it again
        </Button>
        <Button onClick={onRemove}>Remove it without showing it</Button>
      </div>
    </>
  );
}

/** Not for the second half of a double click on the button that led here. */
const single = (act: () => void) => (event: MouseEvent) => {
  if (event.detail < 2) act();
};

function Removing({ onRemove, onKeep }: { onRemove: () => void; onKeep: () => void }) {
  useWarnBeforeLeaving(true);
  return (
    <>
      <p>
        After this, nobody can see it again. It goes on working for whoever has noted it. If nobody
        has, someone who can sign in here has to make a new one.
      </p>
      <div className="buttons">
        <Button look="main" onClick={single(onRemove)}>
          Remove it for good
        </Button>
        <Button onClick={single(onKeep)}>Keep it</Button>
      </div>
    </>
  );
}
