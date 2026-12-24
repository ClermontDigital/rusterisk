// What every page inside can use.

import { createContext, useContext } from "react";

import type { Status } from "./api.ts";
import type { Farewell } from "./visitor.tsx";

/**
 * Said when the server did not hear from the call engine that it uses a change. That can come a
 * moment later, so nobody may be told that it does not work. If it does not come, a notice says it.
 */
export const WHILE_UNUSED =
  "If the call engine does not use this, the notices at the top of the page say why.";

export interface Site {
  /** Who is signed in. */
  account: string;
  /** What the server says about itself, or null while nobody knows. */
  status: Status | null;
  /** Asks for the status now, because something has just been changed. */
  refreshStatus: () => void;
  /**
   * Says that something was done, at the top of the page. When it says that the call engine uses a
   * change, it goes as soon as a new notice comes, because that can say the opposite.
   */
  say: (text: string, isInUse?: boolean) => void;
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
