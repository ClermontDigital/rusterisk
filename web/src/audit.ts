// The audit record in plain words.

import type { AuditEntry, EmergencyCall } from "./api.ts";
import { FIELDS, recorded } from "./lines.ts";
import { shownNumber } from "./our-numbers.ts";
import { dateAndTime, day, startOfDay } from "./time.ts";

export type Kind = "change" | "refused" | "emergency";

export interface Line {
  kind: Kind;
  text: string;
  /** What else there is to know, in whole sentences. */
  notes: string[];
}

/** When it happened, as far as anybody knows. */
export function timeOf({ at, call }: AuditEntry): string {
  return call?.at ?? at;
}

/** What stands above the entries with a wrong time, in place of a day. */
export const NO_TIME = "Time not known";

export interface Day {
  key: string;
  name: string;
  entries: AuditEntry[];
}

/**
 * Each day once, the newest first. A call from just before midnight can be written down after it.
 * Within a day everything stays in the order of the record.
 *
 * What has a wrong time comes right below the day of what was written down after it. If it were at
 * the top, a clock that falls back would put all that is old above a new call for help.
 */
export function byDay(entries: AuditEntry[]): Day[] {
  const now = Date.now();
  const days = new Map<number, { name: string; entries: AuditEntry[]; below: AuditEntry[] }>();
  const first: AuditEntry[] = [];
  let below = first;
  for (const entry of entries) {
    if (entry.clock_wrong) {
      below.push(entry);
      continue;
    }
    const at = timeOf(entry);
    const start = startOfDay(Date.parse(at));
    let one = days.get(start);
    if (one === undefined) {
      one = { name: day(at, now), entries: [], below: [] };
      days.set(start, one);
    }
    one.entries.push(entry);
    below = one.below;
  }
  const sorted = [...days].sort(([a], [b]) => b - a);
  const all = sorted.flatMap(([start, one]) => [
    { key: `${start}`, name: one.name, entries: one.entries },
    { key: `below ${start}`, name: NO_TIME, entries: one.below },
  ]);
  all.unshift({ key: "first", name: NO_TIME, entries: first });
  return all.filter((one) => one.entries.length > 0);
}

/**
 * Each call to an emergency number that stands below something that was written down before it, and
 * the name of the day that it stands under.
 */
export function outOfPlace(days: Day[]): { id: number; under: string }[] {
  const calls: { id: number; under: string }[] = [];
  let oldest = Number.POSITIVE_INFINITY;
  for (const { name, entries } of days) {
    for (const entry of entries) {
      const isCall = describe(entry).kind === "emergency";
      if (isCall && entry.id > oldest) calls.push({ id: entry.id, under: name });
      oldest = Math.min(oldest, entry.id);
    }
  }
  return calls;
}

function who({ who }: AuditEntry): string {
  switch (who.kind) {
    case "account":
      return who.name ?? "Someone";
    case "admin-token":
      return "Someone with the admin token";
    case "device":
      return `The phone ${who.name ?? ""}`.trim();
    case "pairing-code":
      return "Someone with a pairing code";
    case "mail-link":
      return "Someone with a link from an email";
    case "connection":
      return `The other system ${who.name ?? ""}`.trim();
    case "command":
      return "Someone at the server";
    case "system":
      return "The phone system";
    default:
      return "Someone";
  }
}

/** Every entry can be read on its own, so nothing here depends on the one before it. */
export function describe(entry: AuditEntry): Line {
  const notes = [...(entry.clock_wrong ? [withoutTime(entry)] : []), ...whatChanged(entry)];
  if (entry.refused) return { kind: "refused", text: refusal(entry), notes };
  if (entry.action.startsWith("emergency_")) {
    return { kind: "emergency", text: emergency(entry), notes: [...notes, ...aboutCall(entry)] };
  }
  return { kind: "change", text: change(entry), notes };
}

/** Where it means something that there is nothing. */
const NOTHING: Record<string, string> = {
  connection: "none",
  number_range: "none",
  comes_from: "anywhere",
  shows: "the main number of the line",
  office_of_phones: "nobody knew",
  own_minutes_a_day: "as many as everybody",
  when_closed: "the same way",
};

/** Each part of a change that somebody has confirmed, such as "Calls at once: 4, now 10." */
function whatChanged({ changes, numbers }: AuditEntry): string[] {
  const names = numbers
    ? { ...FIELDS, target: "Where calls to them go", when_closed: "Where they go while closed" }
    : FIELDS;
  return (changes ?? []).map(({ what, from, to }) => {
    const name = names[what] ?? what.replaceAll("_", " ");
    const nothing = NOTHING[what];
    if (nothing !== undefined) {
      const said = (value: string | null) => (value === null ? nothing : recorded(what, value));
      return `${name}: ${said(from)}, now ${said(to)}.`;
    }
    // The server says only that it is another one, such as with a password.
    if (from === null && to === null) return `${name}: a new one, which is not shown.`;
    if (from === null) return `${name}: ${recorded(what, to)}.`;
    if (to === null) return `${name}: ${recorded(what, from)}, now nothing.`;
    return `${name}: ${recorded(what, from)}, now ${recorded(what, to)}.`;
  });
}

function withoutTime(entry: AuditEntry): string {
  return (
    "It is not known when this was, because the clock was wrong then or is wrong now. The clock " +
    `said ${dateAndTime(timeOf(entry))}.`
  );
}

function change(entry: AuditEntry): string {
  const by = who(entry);
  const extension = `extension ${entry.extension ?? "?"}`;
  const device = entry.device ?? "?";
  const account = entry.account ?? "?";
  const group = entry.group ?? "?";
  const hours = entry.hours ?? "?";
  const line = entry.line ?? "?";
  const numbers = entry.numbers?.replace(/\+[0-9]+/g, shownNumber) ?? "?";
  const own = entry.who.kind === "account" && entry.who.name === entry.account;
  switch (entry.action) {
    case "create_extension":
      return `${by} added ${extension}${entry.device ? ` with the desk phone ${device}` : ""}`;
    case "rename_extension":
      return `${by} renamed ${extension}`;
    case "delete_extension":
      return `${by} deleted ${extension} and its phones`;
    case "add_desk_phone":
      return `${by} added the desk phone ${device} to ${extension}`;
    case "offer_pairing":
      return `${by} made a pairing code for ${extension}`;
    case "pair":
      return `A mobile phone was paired with ${extension} as ${device}`;
    case "delete_device":
      return entry.who.kind === "device"
        ? `The phone ${device} signed out of ${extension}`
        : `${by} removed the phone ${device} from ${extension}`;
    case "offer_account":
      return `${by} made a setup code to invite another person`;
    case "create_account":
      return `${account} set up an account`;
    case "restore_account":
      return `${account} set up the account again after a reset`;
    case "reset_account":
      return `${by} reset the account ${account}`;
    case "restored":
      return (
        `${by} ended the wait after a restore. Every session, app, page in a browser, code, ` +
        "link and password from before is gone. Desk phones that were kept still work"
      );
    case "delete_account":
      return own ? `${account} removed their own account` : `${by} removed the account ${account}`;
    case "change_password":
      return `${by} changed their password`;
    case "replace_authenticator":
      return `${by} replaced their authenticator`;
    case "sign_in":
      return `${account} signed in`;
    case "cancel_pairing":
      return `${by} cancelled a pairing code for ${extension}`;
    case "new_person":
      return `${by} gave ${extension} to a new person`;
    case "play_voicemail":
      return `${by} played a voicemail message of ${extension}`;
    case "mark_voicemail":
      return `${by} marked a voicemail message of ${extension} as heard`;
    case "delete_voicemail":
      return `${by} deleted a voicemail message of ${extension}`;
    case "change_voicemail":
      return `${by} changed the voicemail settings of ${extension}`;
    case "confirm_mail":
      return `${by} confirmed the email address for the voicemail of ${extension}`;
    case "change_unanswered":
      return `${by} changed what happens when nobody answers ${extension}`;
    case "allow_browser":
      return `${by} let ${extension} call with a page in a browser, as ${device}`;
    case "end_browser":
      return `${by} ended the calls in a browser of ${extension}, which were ${device}`;
    case "add_origin":
      return `${by} added an address of pages that can be phones`;
    case "remove_origin":
      return `${by} removed an address of pages that can be phones`;
    case "add_connection":
      return `${by} added a connection for another system`;
    case "new_connection_secret":
      return `${by} made a new secret for the connection of another system`;
    case "remove_connection":
      return `${by} took back the connection of another system`;
    case "hand_over":
      return `${by} said which other system ${extension} belongs to`;
    case "change_outside":
      return `${by} changed how ${extension} calls the outside`;
    case "add_group":
      return `${by} added the group ${group}`;
    case "change_group":
      return `${by} changed the group ${group}`;
    case "remove_group":
      return `${by} removed the group ${group}`;
    case "add_hours":
      return `${by} added the hours ${hours}`;
    case "change_hours":
      return `${by} changed the hours ${hours}`;
    case "remove_hours":
      return `${by} removed the hours ${hours}`;
    case "add_office":
      return `${by} added the office ${entry.office ?? "?"}`;
    case "remove_office":
      return `${by} removed the office ${entry.office ?? "?"}`;
    case "place_desk_phones":
      return `${by} said where desk phones stand`;
    case "change_office":
      return `${by} changed the office ${entry.office ?? "?"}`;
    case "rename_office":
      return `${by} renamed the office ${entry.office ?? "?"}`;
    case "add_line":
      return `${by} added the phone line ${line}`;
    case "change_line":
      return `${by} changed the phone line ${line}`;
    case "rename_line":
      return `${by} renamed the phone line ${line}`;
    case "remove_line":
      return `${by} removed the phone line ${line}`;
    case "set_emergency_route":
      return `${by} chose who is rung when emergency services call back on the phone line ${line}`;
    case "remove_emergency_route":
      return `${by} removed who is rung when emergency services call back on the phone line ${line}`;
    case "prove_line":
      return `${by} said that the phone line ${line} was tried, and that all was right`;
    case "take_back_proof":
      return `${by} took back that the phone line ${line} was tried`;
    case "order_lines":
      return `${by} changed the order of the phone lines`;
    case "add_numbers":
      return `${by} added ${numbers} to the phone line ${line}`;
    case "change_numbers":
      return `${by} changed ${numbers}`;
    case "rename_number":
      return `${by} changed the name of ${numbers}`;
    case "remove_numbers":
      return `${by} removed ${numbers}`;
    case "change_limits":
      return `${by} changed the limits for calls to the outside`;
    case "use_recovery_code":
      return `${by} used a recovery code instead of the authenticator`;
    case "try_site_again":
      return `${by} had the last change tried again that had not worked`;
    default:
      // A newer server can do things that this page does not know.
      return `${by} did something else: ${entry.action.replaceAll("_", " ")}`;
  }
}

function refusal(entry: AuditEntry): string {
  switch (entry.action) {
    case "sign_in":
      return entry.account
        ? `Someone tried to sign in as ${entry.account} and failed`
        : "Someone tried to sign in with a name that has no account";
    case "second_factor":
      return (
        `Someone gave the right password for ${entry.account ?? "an account"} but a wrong code. If ` +
        "it was not the owner of the account, someone else knows the password, and it has to be " +
        "changed"
      );
    case "confirm":
      return `${entry.account ?? "Someone"} gave a wrong password or code to confirm a change`;
    case "set_up":
      return "Someone tried a setup code that does not work";
    case "pair":
      return "A mobile phone tried a pairing code that does not work";
    case "admin_sign_in":
      return "Someone tried an admin token that does not work";
    case "voicemail_link":
      return "Someone tried a link to voicemail that does not work, or not any more";
    case "device_sign_in":
      return "A mobile phone tried to sign in but is not known, or was removed";
    case "connection_sign_in":
      return "Another system tried a secret that does not work, or not from there";
    case "connection_elsewhere":
      return (
        `The right secret of ${entry.who.name ?? "another system"} came from an address that is ` +
        "in none of its networks. If its server has not moved, someone else has the secret, and " +
        "it needs a new one"
      );
    default:
      return `Something was refused: ${entry.action.replaceAll("_", " ")}`;
  }
}

function caller({ who, extension, device }: AuditEntry): string {
  const name = extension ? `extension ${extension}` : device ? `the phone ${device}` : null;
  if (name === null) return "An unknown phone";
  // Without a sign-in nobody has proved the name, and it can be that of somebody else.
  if (who.kind !== "device") return `Somebody who gave the name of ${name}`;
  return `${name.charAt(0).toUpperCase()}${name.slice(1)}`;
}

function emergency(entry: AuditEntry): string {
  const from = caller(entry);
  const number = entry.number ?? "an emergency number";
  switch (entry.action) {
    case "emergency_call":
      return `${from} called ${number}, and the call was answered`;
    case "emergency_call_tried":
      return (
        `${from} called ${number}. A phone line was tried. If it was answered, another entry ` +
        "says so, or an entry counts it. Without either, it is not known here if it was answered"
      );
    case "emergency_call_failed":
      return (
        `${from} called ${number}. No phone line was tried, so the call did not reach emergency ` +
        "services"
      );
    case "emergency_call_unread":
      return (
        "Somebody called an emergency number. The server could not read who it was, or whether " +
        "the call was answered"
      );
    default:
      return `${from} called ${number}. It is not known here if the call was answered`;
  }
}

/** These say themselves whether somebody answered. Any other call can be one of those counted. */
const SAYS_ITSELF = ["emergency_call", "emergency_call_failed"];

function aboutCall({ action, call, clock_wrong, who }: AuditEntry): string[] {
  const isOnePhone = who.kind === "device";
  const connected = call?.more_connected ?? 0;
  const list: string[] = [];
  if (!call?.at && !clock_wrong) {
    list.push("The time shown is when this was written down. The call can have been earlier.");
  }
  if (call && call.more > 0) list.push(withoutEntry(call, isOnePhone));
  if (connected > 0) list.push(answered(connected, isOnePhone, !SAYS_ITSELF.includes(action)));
  return list;
}

/**
 * All phones that have not signed in are counted together. The entry has the address of only one of
 * them, and nobody may think that all these calls came from there.
 */
function withoutEntry({ more, more_tried: tried }: EmergencyCall, isOnePhone: boolean): string {
  const others = isOnePhone
    ? ""
    : " Phones that have not signed in are counted together, so others may have called as well.";
  const from = isOnePhone ? " from this phone" : "";
  if (more === 1) {
    const line = tried === 0 ? "" : " A phone line was tried for it.";
    return `1 more call${from} has no entry of its own.${line}${others}`;
  }
  const lines = tried === 0 ? "" : ` For ${tried} of them a phone line was tried.`;
  return `${more} more calls${from} have no entry of their own.${lines}${others}`;
}

/** What waited to be written down when the call engine broke down is missing, so "at least". */
function answered(count: number, isOnePhone: boolean, canBeThis: boolean): string {
  if (count === 1) {
    const whose = isOnePhone ? "this phone" : "a phone that has not signed in";
    const which = canBeThis ? " It can be this call or another one." : "";
    return `At least 1 call from ${whose} was answered and has no entry that says so.${which}`;
  }
  const whose = isOnePhone ? "this phone" : "phones that have not signed in";
  const which = canBeThis ? " This call can be one of them." : "";
  const them = `At least ${count} calls from ${whose} were answered`;
  return `${them} and have no entry that says so.${which}`;
}
