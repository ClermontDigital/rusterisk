// The audit record in plain words.

import type { AuditEntry, EmergencyCall } from "./api.ts";
import { dateAndTime, daysBetween } from "./time.ts";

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

/**
 * The calls to emergency numbers that stand more than a day below what was written down before
 * them. The page sorts by the time that the call engine says, and its clock can have been wrong.
 * The newest entry is the first, as in the record.
 */
export function outOfPlace(entries: AuditEntry[]): AuditEntry[] {
  const lower: AuditEntry[] = [];
  let latest = 0;
  for (const entry of [...entries].reverse()) {
    if (entry.clock_wrong) continue;
    const time = Date.parse(timeOf(entry));
    const isLower = daysBetween(time, latest) > 1;
    if (isLower && describe(entry).kind === "emergency") lower.unshift(entry);
    latest = Math.max(latest, time);
  }
  return lower;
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
  const notes = entry.clock_wrong ? [withoutTime(entry)] : [];
  if (entry.refused) return { kind: "refused", text: refusal(entry), notes };
  if (entry.action.startsWith("emergency_")) {
    return { kind: "emergency", text: emergency(entry), notes: [...notes, ...aboutCall(entry)] };
  }
  return { kind: "change", text: change(entry), notes };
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
        `${by} ended the wait after a restore. Every session, app, code, link and password from ` +
        "before is gone. Desk phones that were kept still work"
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

/** All phones that have not signed in are counted together, so these can be the calls of others. */
function withoutEntry({ more, more_tried: tried }: EmergencyCall, isOnePhone: boolean): string {
  if (more === 1) {
    const whose = isOnePhone ? "this phone" : "a phone that has not signed in";
    const line = tried === 0 ? "" : " A phone line was tried for it.";
    return `1 more call from ${whose} has no entry of its own.${line}`;
  }
  const whose = isOnePhone ? "this phone" : "phones that have not signed in";
  const lines = tried === 0 ? "" : ` For ${tried} of them a phone line was tried.`;
  return `${more} more calls from ${whose} have no entry of their own.${lines}`;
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
