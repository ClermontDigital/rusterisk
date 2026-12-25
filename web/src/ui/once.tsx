// What the server can show only once stays on the screen until someone says that it is safe. It
// is above all pages, so leaving a page, the end of a session or a fault in a page cannot take
// it away, and neither can closing the dialog that asked for it. Once the session has ended, it is
// covered until someone asks to see it, because the person who was here may have gone.

import { createContext, type ReactNode, useContext, useMemo, useState } from "react";

import { Dialog } from "./dialog.tsx";
import { Button } from "./form.tsx";
import { useWarnBeforeLeaving } from "./hooks.ts";

/** Draws what is in the dialog. It gets the function that takes the dialog away again. */
type Draw = (close: () => void) => ReactNode;

interface Once {
  show: (title: string, draw: Draw) => void;
  /** Covers all of it, but nothing for a second time: someone may be reading it off the screen. */
  cover: () => void;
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
  view: "new" | "covered" | "shown again";
}

let last = 0;

export function OnceLayer({ children }: { children: ReactNode }) {
  const [shown, setShown] = useState<Shown[]>([]);
  const once = useMemo<Once>(
    () => ({
      show: (title, draw) => {
        last += 1;
        const id = last;
        const close = () => setShown((shown) => shown.filter((one) => one.id !== id));
        setShown((shown) => [...shown, { id, title, content: draw(close), view: "new" }]);
      },
      cover: () =>
        setShown((shown) =>
          shown.map((one) => (one.view === "new" ? { ...one, view: "covered" } : one)),
        ),
    }),
    [],
  );
  const showAgain = (id: number) =>
    setShown((shown) =>
      shown.map((one) => (one.id === id ? { ...one, view: "shown again" } : one)),
    );
  return (
    <OnceContext value={once}>
      {children}
      {/* It is another dialog each time, so that the focus goes to its beginning. */}
      {shown.map(({ id, title, content, view }) => (
        <Dialog key={`${id} ${view}`} title={title}>
          {view === "covered" ? <Covered onShow={() => showAgain(id)} /> : content}
        </Dialog>
      ))}
    </OnceContext>
  );
}

function Covered({ onShow }: { onShow: () => void }) {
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
      </div>
    </>
  );
}
