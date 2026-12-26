import { useState } from "react";

import { recoveryCodesFile } from "../recovery.ts";
import { Button } from "./form.tsx";
import { useWarnBeforeLeaving } from "./hooks.ts";
import { CopyButton, ShownOnce } from "./secret.tsx";

interface Props {
  account: string;
  codes: string[];
  onDone: () => void;
}

function download(name: string, text: string): void {
  const address = URL.createObjectURL(new Blob([text], { type: "text/plain" }));
  const link = document.createElement("a");
  link.href = address;
  link.download = name;
  link.click();
  // Not at once, because some browsers read it a little later.
  setTimeout(() => URL.revokeObjectURL(address), 10_000);
}

export function RecoveryCodesList({ account, codes, onDone }: Props) {
  const [saved, setSaved] = useState(false);
  const [reminded, setReminded] = useState(false);
  useWarnBeforeLeaving(!saved);
  const text = recoveryCodesFile(account, codes, location.origin);
  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        if (saved) onDone();
        else setReminded(true);
      }}
    >
      <p>
        If you ever lose your authenticator, one of these codes signs you in instead. Each works
        once. Keep them somewhere safe that is not the phone with your authenticator.
      </p>
      <ShownOnce>These codes are shown once. Save them now.</ShownOnce>
      <div className="print">
        <p className="print-only">
          Recovery codes for {account} at {location.origin}. Each works once.
        </p>
        <ol className="codes mono">
          {codes.map((code) => (
            <li key={code}>{code}</li>
          ))}
        </ol>
      </div>
      <div className="buttons">
        <Button onClick={() => download("rusterisk-recovery-codes.txt", text)}>Download</Button>
        <CopyButton text={text}>Copy</CopyButton>
        <Button onClick={() => print()}>Print</Button>
      </div>
      <label className="check">
        <input
          type="checkbox"
          checked={saved}
          onChange={(event) => setSaved(event.target.checked)}
        />
        I have saved these codes
      </label>
      <div role="alert">
        {reminded && !saved && (
          <p className="error">
            <span>Save the codes first, then tick the box above. They cannot be shown again.</span>
          </p>
        )}
      </div>
      <div className="buttons">
        <Button type="submit" look="main">
          Finish
        </Button>
      </div>
    </form>
  );
}
