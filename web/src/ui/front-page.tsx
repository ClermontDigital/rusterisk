import type { ReactNode } from "react";

import { EmergencyWarning } from "./notices.tsx";

const KEYS = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "0", "#"];

/** What is around a page for someone who is not signed in. */
export function FrontPage({ children }: { children: ReactNode }) {
  return (
    <div className="front">
      <EmergencyWarning status={null} />
      <header className="front-panel">
        <p className="name">Rusterisk</p>
        <div className="keys" aria-hidden="true">
          {KEYS.map((key) => (
            <span key={key}>{key}</span>
          ))}
        </div>
      </header>
      <main className="front-main">{children}</main>
    </div>
  );
}
