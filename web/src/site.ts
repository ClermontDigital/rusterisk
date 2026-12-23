// What every page inside can use.

import { createContext, useContext } from "react";

import type { Status } from "./api.ts";
import type { Farewell } from "./app.tsx";

export interface Site {
  /** Who is signed in. */
  account: string;
  /** What the server said last about itself, or null when it has not yet. */
  status: Status | null;
  /** Asks for the status now, because something has just been changed. */
  refreshStatus: () => void;
  /** Says that something was done, at the top of the page. */
  say: (text: string) => void;
  /** Keeps telling people about a phone that was removed but may still work. */
  watchRemoval: (what: string) => void;
  leave: (why: Farewell) => void;
}

export const SiteContext = createContext<Site | null>(null);

export function useSite(): Site {
  const site = useContext(SiteContext);
  if (site === null) throw new Error("only for pages inside the shell");
  return site;
}
