// What the status says about the call engine.

import type { Problem, SecondPlace, Status } from "./api.ts";

// The server gives these two reasons for a waiting change in words that begin so, and nothing else
// in the status tells them apart. A test compares them with the server.

/** These are about the change that the status calls "set aside". */
const ASIDE = ["The call engine has failed with ", "The call engine keeps going back to "];
/** This one goes on with the row that was refused, and with the rule. */
const TURNED_DOWN = "The call engine refused the changes, because of ";

/**
 * Whether the pages say that a mobile phone can call and be called. The call engine lets apps
 * connect, and the status says so in `engine_status.takes_apps`. No app is published yet, so the
 * pages do not go by that, and none says that a mobile phone rings. This goes when they do, see
 * `docs/BACKLOG.md`. Until then, the tests switch it on for what the pages say from that day on.
 */
export const APPS = { canConnect: false };

/** Whether every change that was made is in effect. */
export function usesAllChanges(status: Status): boolean {
  const { engine, engine_trouble: trouble, pending_changes: waits, pending } = status;
  const hasAll = waits === false || pending?.state === "not_saved";
  return engine === "connected" && trouble === null && hasAll;
}

/**
 * The engine closes the connection when what it greets a server with changes. That takes half a
 * second, and for about 2 seconds more it can seem to have let another server in.
 */
const MOMENT = 2_500;

/** Says for one status after the other whether the engine may only be gone for a moment. */
export function goneForAMoment(): (status: Status) => boolean {
  let since: number | null = null;
  return ({ engine }) => {
    const now = performance.now();
    if (engine === "unreachable") since ??= now;
    else since = null;
    return since !== null && now - since < MOMENT;
  };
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
export const SMALL_PROBLEMS: Record<string, () => string> = {
  "Shows its number:": () =>
    "Other phones show its number, because its name is not valid. Give it a new name.",
  "Shown without its name": () => "It works, but these pages cannot show its name.",
  "Rings as long as others:": () =>
    "Its phones ring for 30 seconds, because the time that was set is not valid. Set it again.",
  "Not woken:": () =>
    APPS.canConnect ? "It does not ring while its app is closed." : "The server cannot wake it.",
};

/** Such a row is only about a part of what its name says. Whoever has it stays, with all phones. */
const PARTS: Record<string, string> = {
  "then of ": "Calls that nobody takes there do not go on to where they should.",
  "shown by ": "People who are called from there see the main number of the line, and not its own.",
  "minutes of ": "It cannot call people outside for as long as somebody has set.",
  "messages of ": "Callers that nobody takes there leave no message.",
};

/** The row that such a part belongs to, such as "extension 101" for "then of extension 101". */
export function wholeRow(row: string): string {
  const part = Object.keys(PARTS).find((part) => row.startsWith(part)) ?? "";
  return row.slice(part.length);
}

/** Whoever is in it can still call and be called, each with a number of their own. */
export const GROUP = "group ";

/** One of ours in the public network. Its line stays, and so do all phones. */
export const NUMBER = "number ";

/** When somebody is there. Without them, calls to a number go one way at all times. */
export const HOURS = "hours ";

/** What a small problem means, or null for one that keeps phones from working. */
export function smallProblem({ row, rule }: Problem): string | null {
  if (row.startsWith(GROUP)) return `Calls to it may not ring everybody who is in it. ${rule}`;
  const part = Object.entries(PARTS).find(([part]) => row.startsWith(part));
  if (part !== undefined) return `${part[1]} ${rule}`;
  if (row.startsWith(HOURS)) return `Calls go as if somebody was always there. ${rule}`;
  if (row.startsWith(NUMBER)) return `Calls to it do not go where they should. ${rule}`;
  const known = Object.entries(SMALL_PROBLEMS).find(([start]) => rule.startsWith(start));
  return known?.[1]() ?? null;
}

/** An extension whose number the server cannot say. It gives the ID then, which nobody knows. */
export function hasNoNumber(row: string): boolean {
  return /^extension "?[0-9a-f]{32}"?$/.test(wholeRow(row));
}

/**
 * Whether the engine lets this phone sign in, so that it can call and be called. Never so when this
 * page cannot read the status. Null when something was left out that may be the extension of it.
 */
export function takesPhone(status: Status, number: string, username: string): boolean | null {
  if (!isUnderstood(status) || !usesAllChanges(status)) return false;
  const leftOut = status.problems.filter((one) => smallProblem(one) === null);
  const rows = [`extension ${number}`, `device ${username}`];
  if (leftOut.some(({ row }) => rows.includes(row))) return false;
  return leftOut.some(({ row }) => hasNoNumber(row)) ? null : true;
}

const isTime = (at: string) => !Number.isNaN(Date.parse(at));
const SERVICE = ["ready", "not_configured", "failing"];
const EMERGENCY = ["line_answers", "other_office", "no_line_answers", "no_route"];
const PENDING = ["not_applied", "not_saved"];
const isText = (value: unknown) => typeof value === "string";
/** One that was removed. Nobody may know any more whose it was. */
const isPhone = (one: { username: string; extension: string | null }) =>
  isText(one?.username) && (one.extension === null || isText(one.extension));
const isNamed = (one: { name: string }) => isText(one?.name);
const isSecondPlace = (one: SecondPlace) =>
  [one?.username, one?.extension, one?.address, one?.also_at].every(isText);

/**
 * Whether this page knows everything that the status says. The server may have been updated since
 * the page was opened, and what the page cannot read must not pass for good news.
 */
export function isUnderstood(status: Status): boolean {
  const { engine_trouble: trouble, engine_status: said, emergency, pending } = status;
  const { set_aside: aside, older_copy: older, removed_phones: removed } = status;
  const places = status.second_places ?? [];
  const lines = [status.line_password ?? [], status.callback_without_phone ?? []];
  return (
    ["connected", "unreachable"].includes(status.engine) &&
    (trouble === null || (isText(trouble?.kind) && isText(trouble.reason))) &&
    (said === null ||
      (isText(said?.version) &&
        [said.legs, said.emergency_legs, said.phones].every(Number.isInteger) &&
        Array.isArray(said.warnings) &&
        said.warnings.every(isText))) &&
    (emergency === null ||
      (Array.isArray(emergency) && emergency.every(({ state }) => EMERGENCY.includes(state)))) &&
    typeof status.pending_changes === "boolean" &&
    (pending === null ||
      (isText(pending?.reason) && isTime(pending.since) && PENDING.includes(pending.state))) &&
    (aside === null ||
      (["previous", "emergency_only"].includes(aside?.in_use) &&
        isTime(aside.since) &&
        (aside.again_at === null || isTime(aside.again_at)))) &&
    (older === null || isTime(older?.since)) &&
    // While nothing waits, the server knows that there are none.
    (removed === null
      ? status.pending_changes
      : Array.isArray(removed) && removed.every(isPhone)) &&
    Array.isArray(places) &&
    places.every(isSecondPlace) &&
    lines.every((some) => Array.isArray(some) && some.every(isNamed)) &&
    ["ready", "failing"].includes(status.journal) &&
    [status.push?.apns, status.push?.fcm, status.mail].every((state) => SERVICE.includes(state)) &&
    ["ready", "full", "unreadable", "off"].includes(status.voicemail?.state) &&
    Array.isArray(status.ignored_settings) &&
    Array.isArray(status.problems) &&
    status.problems.every((one) => isText(one?.row) && isText(one.rule))
  );
}
