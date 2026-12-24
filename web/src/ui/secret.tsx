// Things that are shown once.

import { type ReactNode, useId, useState } from "react";

import { Button } from "./form.tsx";
import { WarningIcon } from "./icons.tsx";

/** Takes the sentence away from the button that was used before. The clipboard holds one thing. */
let forgetOther: () => void = () => {};

/** Copies, and says so on the button itself, which is where the person is looking. */
export function CopyButton({ text, children }: { text: string; children: string }) {
  const [state, setState] = useState<"ready" | "copied" | "failed">("ready");
  const [isHeld, setHeld] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(text);
      setState("copied");
      forgetOther();
      forgetOther = () => setHeld(false);
      setHeld(true);
    } catch {
      setState("failed");
    }
    setTimeout(() => setState("ready"), 4000);
  };
  const words = { ready: children, copied: "Copied", failed: "Select it and copy by hand" };
  return (
    <>
      <Button onClick={copy}>{words[state]}</Button>
      <span role="status" className="hidden">
        {state === "ready" ? "" : words[state]}
      </span>
      {isHeld && (
        <p className="hint copied">
          It is in the clipboard at least until something else is copied.
        </p>
      )}
    </>
  );
}

export function ShownOnce({ children }: { children: ReactNode }) {
  return (
    <p className="once">
      <WarningIcon />
      <span>{children}</span>
    </p>
  );
}

/** One line of what a person has to copy to a phone, in letters that cannot be mistaken. */
export function SecretLine({ label, value }: { label: string; value: string }) {
  const id = useId();
  return (
    <div className="secret">
      <span id={id} className="secret-label">
        {label}
      </span>
      <output aria-labelledby={id} className="mono">
        {value}
      </output>
      <CopyButton text={value}>{`Copy ${label.toLowerCase()}`}</CopyButton>
    </div>
  );
}
