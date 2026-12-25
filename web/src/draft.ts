// What somebody has typed into "Add a line" and not sent yet.

import type { LineForm } from "./lines.ts";

const HOURS_12 = 12 * 60 * 60 * 1000;

let kept: { account: string; since: number; form: LineForm } | null = null;

/**
 * It stays for as long as this tab is open. Looking for a letter from the provider can take longer
 * than a session does, and only the same person gets it back. It is never put into the browser's
 * storage. The password of a line is not in it, so that has to be entered again.
 */
export function keepDraft(account: string, form: LineForm): void {
  kept = { account, since: Date.now(), form };
}

export function draftOf(account: string): LineForm | null {
  if (kept !== null && (kept.account !== account || Date.now() - kept.since > HOURS_12)) {
    forgetDraft();
  }
  return kept?.form ?? null;
}

export function forgetDraft(): void {
  kept = null;
}
