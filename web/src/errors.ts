// What to tell people when something did not work: what happened, and what to do next.

import { ApiError, BUSY, isRefusal, NOT_BEGUN, UNREACHABLE } from "./api.ts";
import { serverIsAhead } from "./clock.ts";
import { whatNeedsIt } from "./groups.ts";
import { sentenceList } from "./sentence.ts";
import { duration } from "./time.ts";

/** An authenticator code is good for about a minute and a half. */
const CLOCKS_DIFFER = 45_000;

const TEXTS: Record<string, string> = {
  unauthorized: "You are signed out. Sign in again and repeat what you did.",
  sign_in_failed:
    "The name, the password or the code is wrong. Each code works once, so wait until your " +
    "authenticator shows the next one, then try again.",
  confirm_failed:
    "The password or the code is wrong. Each code works once, so if you have just used this one, " +
    "wait for the next. After five wrong tries you are signed out.",
  wrong_code:
    "That is not the code your authenticator shows now. Wait for the next code and enter it here.",
  enrolment_ended: "This took more than 10 minutes, or five codes were wrong. Start again.",
  invalid_setup_code:
    "This setup code does not work. It may have been used already, or be more than 24 hours old. " +
    "Check it, or ask for a new one.",
  other_account:
    "This setup code is for an account that is there already. Enter the name of that account.",
  account_exists: "Someone already has this name. Choose another.",
  last_account:
    "This is the only account that can sign in, so it has to stay. Invite another person first.",
  extension_exists: "An extension has this number already. Choose a different one.",
  number_exists: "A group has this number already. Choose a different one.",
  name_exists: "Something else has this name already. Choose a different one.",
  invalid_members: "Choose 1 to 32 extensions, each of them once.",
  invalid_member:
    "One of these extensions is not there any more. Close this, open it again and choose anew.",
  invalid_seconds: "Phones can ring for 5 to 120 seconds. Change it and try again.",
  invalid_target:
    "The call cannot go there, because it is not there any more. Choose something else.",
  too_many_devices:
    "This extension has 10 phones, and that is the most it can have. Remove one that is no longer " +
    "used, then try again.",
  site_full:
    "This site has as many extensions, phones or groups as it can have. Remove one that is no longer " +
    "used, then try again.",
  breaks_rule:
    "Nothing was changed, because the phone system would refuse it. Load the page again and check " +
    "what you entered. If that does not help, ask whoever runs the server to look at its log.",
  no_app_address:
    "Mobile phones cannot be paired yet, because the server does not know the address they should " +
    "connect to. Ask whoever runs the server to set RUSTERISK_WS_URL.",
  invalid_number:
    "An extension number has 2 to 6 digits and does not start with 0. Change it and try again.",
  emergency_number: "This number is kept for emergency calls. Choose a different one.",
  outside_number:
    "Numbers with six digits that start with 13 belong to businesses in Australia, and nobody here " +
    "could call that business any more. Choose a different one.",
  invalid_name:
    "A name has 1 to 40 letters, digits, spaces, dots, apostrophes or hyphens. Remove anything " +
    "else and try again.",
  invalid_mail_address:
    "The server does not take this address. It needs one address without a name, such as " +
    "reception@example.com, and without accents. Change it and try again.",
  name_too_long: "This name is too long for some phones. Shorten it and try again.",
  invalid_account_name:
    "The name for signing in has 1 to 32 characters: small letters a to z, digits, dots, hyphens " +
    "and underscores. Change it and try again.",
  invalid_password: "The password needs 12 to 128 characters. A few words in a row work well.",
  common_password: "This password is one of the first that someone would guess. Choose another.",
  not_found: "This is no longer there. Someone else may have removed it. Load the page again.",
  no_mail_address: "There is no email address yet. Enter one first, then send a test email.",
  mail_not_configured:
    "This server cannot send email yet. Ask whoever runs the server to set up the settings that " +
    "begin with RUSTERISK_SMTP_ and RUSTERISK_MAIL_FROM.",
  mail_failed:
    "The email was NOT sent, because the email server refused it or did not answer. Try again in " +
    "a few minutes. If that does not help, ask whoever runs the server to look at its log.",
  not_allowed:
    "This site does not let people who sign in here play messages. They can be heard in the app, " +
    "on the mobile phones of the extension.",
  message_not_found:
    "This message is not there any more. Someone may have deleted it, or its time was over.",
  recording_unavailable:
    "The recording cannot be read right now. That does not mean that it was deleted. Try again in " +
    "a minute. If that does not help, ask whoever runs the server to look at its log.",
  invalid_link: "This link does not work any more.",
  link_expired: "This link has expired.",
  needs_account: "Only someone who is signed in with an account can do this. Sign in first.",
  [BUSY]: "Too many requests came from your network at the same time. Wait a moment and try again.",
  [NOT_BEGUN]:
    "This was not done, because too many requests came from your network at the same time. Wait " +
    "a moment and try again.",
  too_many_sign_ins:
    "Too many people are signing in at the same time. This was not a wrong try. Wait a few " +
    "seconds and try again.",
  too_slow:
    "The server took too long. If you were changing something, see whether it was done before " +
    "you try again.",
  internal:
    "Something went wrong on the server. Try again. If it keeps happening, ask whoever runs the " +
    "server to look at its log.",
  database_held:
    "The server could not do this, because another program holds its database, for example to " +
    "copy it. Nothing was changed, and this does not affect calls. Try again in a minute. If " +
    "that does not help, ask whoever runs the server to look at its log.",
  update_on_trial:
    "Nothing was changed. The phone system is being updated, and nobody can change anything here " +
    "until that is over. This does not stop phones or calls. Try again later. If this takes " +
    "long, ask whoever runs the server.",
  data_waits:
    "Nothing was changed. These pages are shut until whoever runs the server has done something " +
    "there, so tell them. The server's log says what. Until then nobody can call with the app or " +
    "in a browser. This does not stop desk phones.",
  sign_in_off:
    "Nothing was changed. The server has a problem with a setting or a file that it needs to " +
    "check who you are. Ask whoever runs the server to look at its log and put that right.",
  [UNREACHABLE]:
    "The server does not answer. Check your network connection. If you were changing something, " +
    "see whether it was done before you try again.",

  invalid_area_code:
    "The area code is 02, 03, 07 or 08, and an office has only one. Choose one of these, or change " +
    "that of the office first.",
  no_area_code: "The office has no area code yet. Choose the one that people leave out there.",
  invalid_office: "This office is not there any more. Load the page again and choose another.",
  invalid_callback:
    "This extension is not there any more. Choose another that can be rung when emergency " +
    "services call back.",
  invalid_host:
    "This is not the name or address of a server. It is such as sip.provider.example or " +
    "203.0.113.20. For a box of the provider in your office, it has to be the address of the box.",
  invalid_networks: "Enter 1 to 50 addresses of the provider. None can stand for a whole country.",
  too_many_private:
    "The box of a provider in your office has 4 addresses at most. Enter those, and not the whole " +
    "network of the office.",
  invalid_user:
    "This name has 1 to 128 letters, digits and signs, and no spaces or quotes. Change it, or " +
    "leave it empty.",
  invalid_port: "A port is a number from 1 to 65535. Change it, or leave it empty.",
  invalid_calls: "A line takes 1 to 100 calls at once. Change it and try again.",
  invalid_minutes: "Enter whole minutes, such as 500. A line needs at least 1.",
  invalid_choice: "This page and the server do not fit together. Load the page again.",
  invalid_limit:
    "Somebody else has added or removed a line meanwhile, so the limits do not fit any more. Load " +
    "the page again.",
  invalid_order:
    "Somebody else has added or removed a line meanwhile. Close this, open it again and choose " +
    "the order anew.",
  invalid_sign_in:
    "This version cannot sign in to a provider yet. A line needs a provider that knows you by " +
    "your address.",
  lines_full: "There are as many lines as there can be. Remove one that is no longer used first.",
  numbers_full:
    "There are as many numbers as there can be. Remove one that is no longer used first.",
  confirm_needed: "This needs your password and a code. Nothing was changed yet.",

  // The rest is from these pages, for when what to do next depends on what was asked.
  "invalid_number main_number":
    "This cannot be the main number of a line. Enter it as you dial it, such as 07 5550 1234. It " +
    "is a landline or a mobile number, because people cannot see a call from a 13, 1300, 1800 or " +
    "190 number.",
  "number_exists main_number": "Another line has this number already. Enter a different one.",
  line_unanswered:
    "The server did not answer in time, so this page cannot tell whether the line was added. Look " +
    "at the lines before you try again.",
  goes_in_a_circle:
    "The call would come back to where it was, or go on to more places than it can. Choose " +
    "something else, or change where calls go from there.",
  not_taken:
    "The call engine has not said yet that it uses the last change. That can take a moment. " +
    "Close this and look at the top of the page. If the engine does not use it, a notice there " +
    "says why.",
  sign_in_failed_recovery:
    "The name, the password or the recovery code is wrong. Check the recovery code, or use " +
    "another one. Each works once.",
  confirm_failed_recovery:
    "The password or the recovery code is wrong. Check the recovery code, or use another one. " +
    "After five wrong tries you are signed out.",
  extension_unanswered:
    "The server did not answer in time, so this page cannot tell whether the extension was " +
    "added. If it is in the list now, nobody has seen the password of its phone. Open it, remove " +
    "that phone and add a desk phone.",
  phone_unanswered:
    "The server did not answer in time, so this page cannot tell whether a phone was added. If " +
    "there is a new one in the list now, nobody has seen its password. Remove it and add another.",
  invitation_unanswered:
    "The server did not answer in time, so this page cannot tell whether a setup code was made. " +
    "If it was, nobody has seen it, and it stops working after 24 hours. Make another.",
  last_step_unanswered:
    "The server did not answer in time, so this page cannot tell whether that worked. Check your " +
    "network connection, then enter the next code.",
  no_new_link:
    "No new link can be sent now. If you have the Rusterisk app for this extension, you can hear " +
    "the message there. Otherwise ask whoever looks after the phone system.",
  not_the_number:
    "This is not the number of the extension, so nothing was changed. Type the number to show " +
    "that you mean it.",
  password_unanswered:
    "The server did not answer in time, so this page cannot tell whether your password was " +
    "changed. When you sign in the next time, try the new one first, then the old one.",
  test_mail_unanswered:
    "The server did not answer in time, so this page cannot tell whether a test email was sent. " +
    "Look in the email account before you send another.",
  new_link_unanswered:
    "The server did not answer in time, so this page cannot tell whether a new link was sent. " +
    "Look in your email in a few minutes, before you ask for another.",
  authenticator_unsure:
    "An answer from the server was lost. The new authenticator may count already, but nobody has " +
    "seen the new recovery codes, so do this once more. Use a code from the new authenticator " +
    "here, or from the old one if that is refused.",
};

export function isUnanswered(error: unknown): boolean {
  return error instanceof ApiError && error.code === UNREACHABLE;
}

/** The server answers, and has too much to do for this network at the moment. */
export function isBusy(error: unknown): boolean {
  return error instanceof ApiError && error.code === BUSY;
}

/** Whether what was to be removed is still there for certain. */
export function isStillThere(error: unknown): boolean {
  return isRefusal(error) && !["not_found", "message_not_found"].includes(error.code);
}

/** There was no answer, or the server gave up in the middle. Either way it may have been done. */
export function isUnsure(error: unknown): boolean {
  return isUnanswered(error) || (error instanceof ApiError && error.code === "too_slow");
}

/** Gives an unknown ending a code of its own, when what to do next depends on what was asked. */
export async function ifUnanswered<T>(code: string, answer: Promise<T>): Promise<T> {
  try {
    return await answer;
  } catch (error) {
    throw isUnsure(error) ? new ApiError(code, "The server did not answer.") : error;
  }
}

/**
 * Gives a refusal a code of its own, when the server's says too little about what was asked. `was`
 * is the server's code, or the status when all codes with it mean the same here.
 */
export async function ifRefused<T>(
  was: string | number,
  code: string,
  answer: Promise<T>,
): Promise<T> {
  try {
    return await answer;
  } catch (error) {
    if (!(error instanceof ApiError) || ![error.code, error.status].includes(was)) throw error;
    throw new ApiError(code, error.message, error.status, error.retryAfter);
  }
}

export function explain(error: unknown): string {
  if (!(error instanceof ApiError)) {
    return "This page has a fault. Load it again, and repeat what you did.";
  }
  if (error.code === "too_many_attempts") {
    return `There were too many wrong tries. Wait ${duration((error.retryAfter ?? 60) * 1000)}, then try again.`;
  }
  if (error.code === "too_many_mails") {
    return `Too many emails were asked for. Wait ${duration((error.retryAfter ?? 60) * 1000)}, then try again.`;
  }
  if (error.code === "wrong_origin") {
    return (
      `The server does not accept changes from ${globalThis.location?.origin ?? "this address"}. ` +
      "Open Rusterisk at the address that is set as RUSTERISK_URL on the server."
    );
  }
  if (error.code === "in_use") return whatNeedsIt(error);
  if (error.code === "setting_missing") {
    const { settings } = error.details;
    const names = Array.isArray(settings) ? sentenceList(settings.map(String)) : "a setting";
    return `Nothing was changed. Whoever runs the server has to set ${names} there first.`;
  }
  if (error.code === "too_many_minutes") {
    return (
      `This machine allows ${error.details.most ?? "fewer"} minutes a day at the most. Enter ` +
      "less, or ask whoever runs the server to raise RUSTERISK_MOST_MINUTES_A_DAY."
    );
  }
  if (error.code === "invalid_network") {
    return (
      `${error.details.value ?? "One of these"} is not an address of a provider. It is such as ` +
      "203.0.113.20 or 203.0.113.0/24."
    );
  }
  if (error.code === "private_network") {
    return (
      `${error.details.value ?? "This"} is an address inside an office. If the provider has put ` +
      "a box there, say so below. If not, look for the right one in its letter."
    );
  }
  if (error.code === "breaks_rule" && String(error.details.row).startsWith("then of ")) {
    return TEXTS.goes_in_a_circle ?? "";
  }
  // The server's own words are better than none for a code that is newer than this page.
  const ofField = TEXTS[`${error.code} ${error.details.field}`];
  const text =
    ofField ?? TEXTS[error.code] ?? `${error.message} Load the page again and try once more.`;
  return CODE_ERRORS.has(error.code) ? text + clockHint(serverIsAhead()) : text;
}

const CODE_ERRORS = new Set(["sign_in_failed", "confirm_failed", "wrong_code"]);

/** Codes depend on the time, so a wrong clock looks just like a wrong code. */
export function clockHint(ahead: number): string {
  if (Math.abs(ahead) < CLOCKS_DIFFER) return "";
  return (
    ` The clocks of this device and of the server are ${duration(Math.abs(ahead))} apart. ` +
    "Codes only work when the clocks of the server and of your authenticator are both right."
  );
}

/** How long to wait before the page tries again by itself. */
const TRY_AGAIN = 5_000;

/** When to load something again by itself, in milliseconds. Null when that would not help. */
export function loadAgainAfter(error: unknown): number | null {
  if (!isUnanswered(error) && !isBusy(error)) return null;
  return Math.max(TRY_AGAIN, waitAfter(error));
}

/**
 * Whether the person has to wait before another try, and how long, in milliseconds. Not while
 * another program holds the database: that can end at any moment, and a stolen phone cannot wait.
 */
export function waitAfter(error: unknown): number {
  if (!(error instanceof ApiError) || error.code === "database_held") return 0;
  return (error.retryAfter ?? 0) * 1000;
}
