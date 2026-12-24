// What the status says about the call engine.

import type { Status } from "./api.ts";

// The server gives some reasons for a waiting change in these words, and nothing else in the status
// tells them apart. A test compares them with the server.

/** The engine runs, but does not let the server in. Then a restart does not help. */
export const REFUSED =
  "The call engine does not let this server in. The server's log has the details.";
export const NOT_REACHED = "The call engine cannot be reached.";
/** Nothing is waiting then. The engine only forgets the changes when it restarts. */
export const NOT_SAVED =
  "The call engine uses the changes, but cannot save them to its disk. If it restarts, removed " +
  "phones may work again until this server reaches it.";

/** Whether every change that was made is in effect. */
export function usesAllChanges({ engine, pending_changes, pending }: Status): boolean {
  return engine === "connected" && (!pending_changes || pending?.reason === NOT_SAVED);
}

const SERVICE = ["ready", "not_configured", "failing"];
const EMERGENCY = ["line_answers", "other_office", "no_line_answers", "no_route"];

/**
 * Whether this page knows everything that the status says. The server may have been updated since
 * the page was opened, and what the page cannot read must not pass for good news.
 */
export function isUnderstood(status: Status): boolean {
  const { emergency, pending, set_aside: aside, removed_phones: removed } = status;
  return (
    ["connected", "unreachable"].includes(status.engine) &&
    (emergency === null ||
      (Array.isArray(emergency) && emergency.every(({ state }) => EMERGENCY.includes(state)))) &&
    typeof status.pending_changes === "boolean" &&
    (pending === null || typeof pending?.reason === "string") &&
    (aside === null || ["previous", "emergency_only"].includes(aside?.in_use)) &&
    // While nothing waits, the server knows that there are none.
    (Array.isArray(removed) || (removed === null && status.pending_changes)) &&
    ["ready", "failing"].includes(status.journal) &&
    [status.push?.apns, status.push?.fcm, status.mail].every((state) => SERVICE.includes(state)) &&
    ["ready", "full", "unreadable", "off"].includes(status.voicemail?.state) &&
    Array.isArray(status.ignored_settings) &&
    Array.isArray(status.problems)
  );
}
