// What the status says about the call engine.

import type { Problem, Status } from "./api.ts";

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
/** These begin so, and are about the change that the status calls "set aside". */
const ASIDE = ["The call engine has failed with ", "The call engine keeps going back to "];
/** This one goes on with the row that was refused, and with the rule. */
const TURNED_DOWN = "The call engine refused the changes, because of ";

/** Whether every change that was made is in effect. */
export function usesAllChanges({ engine, pending_changes, pending }: Status): boolean {
  return engine === "connected" && (!pending_changes || pending?.reason === NOT_SAVED);
}

export function isAboutAside(reason: string): boolean {
  return ASIDE.some((start) => reason.startsWith(start));
}

/**
 * Whether the server goes on by itself until the changes are in use. It does not ask again about a
 * row that the engine has refused, nor about a change that the engine itself has set aside.
 */
export function triesAgain({ pending, set_aside: aside }: Status): boolean {
  const reason = pending?.reason ?? "";
  if (isAboutAside(reason)) return aside !== null && aside.again_at !== null;
  return !reason.startsWith(TURNED_DOWN) || reason.startsWith(`${TURNED_DOWN}site:`);
}

/** The engine has what these are about all the same. It lacks what any other problem is about. */
export const SMALL_PROBLEMS: Record<string, string> = {
  "Shows its number:":
    "Other phones show its number, because its name is not valid. Give it a new name.",
  "Has no voicemail:":
    "Callers cannot leave a message, because its mailbox is not valid. Its phones work.",
  "Shown without its name": "It works, but these pages cannot show its name.",
  "Not woken:": "It does not ring while its app is closed. Keep the app open on it.",
};

/** What a small problem means, or null for one that keeps phones from working. */
export function smallProblem({ rule }: Problem): string | null {
  const known = Object.entries(SMALL_PROBLEMS).find(([start]) => rule.startsWith(start));
  return known?.[1] ?? null;
}

/** Whether the engine lets this phone sign in, so that it can call and be called. */
export function takesPhone(status: Status, number: string, username: string): boolean {
  const rows = [`extension ${number}`, `device ${username}`];
  const isLeftOut = (one: Problem) => rows.includes(one.row) && smallProblem(one) === null;
  return usesAllChanges(status) && !status.problems.some(isLeftOut);
}

const isTime = (at: string) => !Number.isNaN(Date.parse(at));
const SERVICE = ["ready", "not_configured", "failing"];
const EMERGENCY = ["line_answers", "other_office", "no_line_answers", "no_route"];

/**
 * Whether this page knows everything that the status says. The server may have been updated since
 * the page was opened, and what the page cannot read must not pass for good news.
 */
export function isUnderstood(status: Status): boolean {
  const { engine_status: said, emergency, pending, set_aside: aside } = status;
  const { removed_phones: removed } = status;
  return (
    ["connected", "unreachable"].includes(status.engine) &&
    (said === null || (typeof said?.version === "string" && Array.isArray(said.warnings))) &&
    (emergency === null ||
      (Array.isArray(emergency) && emergency.every(({ state }) => EMERGENCY.includes(state)))) &&
    typeof status.pending_changes === "boolean" &&
    (pending === null || (typeof pending?.reason === "string" && isTime(pending.since))) &&
    (aside === null ||
      (["previous", "emergency_only"].includes(aside?.in_use) &&
        isTime(aside.since) &&
        (aside.again_at === null || isTime(aside.again_at)))) &&
    // While nothing waits, the server knows that there are none.
    (Array.isArray(removed) || (removed === null && status.pending_changes)) &&
    ["ready", "failing"].includes(status.journal) &&
    [status.push?.apns, status.push?.fcm, status.mail].every((state) => SERVICE.includes(state)) &&
    ["ready", "full", "unreadable", "off"].includes(status.voicemail?.state) &&
    Array.isArray(status.ignored_settings) &&
    Array.isArray(status.problems)
  );
}
