// Phones that were removed while the call engine could not be told. Until it has been, they may
// still be able to sign in, and whoever removed them has to know.

import type { Status } from "./api.ts";
import { usesAllChanges } from "./engine.ts";

export interface Removal {
  /** Such as "the desk phone d1234". */
  what: string;
  /** When the server answered, by a clock that never jumps. */
  at: number;
}

/**
 * Drops what the status says is done. Only a status that was asked for after the removal says
 * anything about it: one that was already on its way can be from before.
 */
export function stillWaiting(removals: Removal[], status: Status, asked: number): Removal[] {
  if (!usesAllChanges(status)) return removals;
  const waiting = removals.filter((removal) => removal.at >= asked);
  return waiting.length === removals.length ? removals : waiting;
}
