import type { ReactNode } from "react";

import { parseRoute } from "../route.ts";
import { EmergencyWarning } from "./emergency.tsx";

const KEYS = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "*", "0", "#"];

/** Whoever opens these looks at them on a phone of their own, and that one can call for help. */
const ELSEWHERE = ["pair", "voicemail"];

/** What is around a page for someone who is not signed in. */
export function FrontPage({ children }: { children: ReactNode }) {
  const isElsewhere = ELSEWHERE.includes(parseRoute(location.pathname).page);
  return (
    <div className="front">
      <EmergencyWarning status={null} isElsewhere={isElsewhere} />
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
