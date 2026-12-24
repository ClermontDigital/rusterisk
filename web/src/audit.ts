// The audit record in plain words.

import type { AuditEntry } from "./api.ts";

export type Kind = "change" | "refused" | "emergency";

export interface Line {
  kind: Kind;
  text: string;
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
      return "Someone with a link from a mail";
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
  if (entry.refused) return { kind: "refused", text: refusal(entry) };
  if (entry.action.startsWith("emergency_")) return { kind: "emergency", text: emergency(entry) };
  return { kind: "change", text: change(entry) };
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
      return `${by} confirmed the mail address for the voicemail of ${extension}`;
    case "listen_voicemail":
      return `${by} opened the voicemail of ${extension}`;
    case "use_recovery_code":
      return `${by} used a recovery code instead of the authenticator`;
    case "try_site_again":
      return `${by} had the last change tried again that had not worked`;
    case "check_older_copy":
      return `${by} checked phones and accounts after an older copy of the data had come back`;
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

function emergency(entry: AuditEntry): string {
  const from = entry.extension
    ? `Extension ${entry.extension}`
    : entry.device
      ? `The phone ${entry.device}`
      : "An unknown phone";
  const number = entry.number ?? "an emergency number";
  switch (entry.action) {
    case "emergency_call":
      return `${from} called ${number}, and the call connected`;
    case "emergency_call_tried":
      return (
        `${from} called ${number}. A phone line was tried. If it answered, another entry says ` +
        "so. Without one, the call did not connect"
      );
    case "emergency_call_failed":
      return `${from} called ${number}. There was no phone line to try, so the call did not connect`;
    default:
      // Such as one that the server itself could not read.
      return `${from} called ${number}. It is not known here if the call connected`;
  }
}
