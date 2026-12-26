// What the pages about voicemail work out for themselves.

import type { Extension, Message, Voicemail } from "./api.ts";
import { apart } from "./extensions.ts";
import { calendarDay, clockTime, day, playingTime } from "./time.ts";

/** Who left a message, such as "Kitchen (102)". */
export function caller({ from: { number, name } }: Message): string {
  if (name === null) return number ?? "Number withheld";
  return number === null ? apart(name) : `${apart(name)} (${number})`;
}

/** The same in the middle of a sentence. */
export function fromCaller(message: Message): string {
  const { number, name } = message.from;
  return number === null && name === null ? "from a withheld number" : `from ${caller(message)}`;
}

/** Such as "Yesterday, 4:05 pm", by the clock of this computer. */
export function whenLeft({ left_at }: Message, now: number): string {
  return `${day(left_at, now)}, ${clockTime(left_at)}`;
}

/** How long it is and what becomes of it. */
export function facts({ seconds, heard, delete_on }: Message): string {
  const state = heard ? "heard" : "not heard yet";
  // Where many have been heard, the oldest goes earlier.
  const last = `Will be deleted on ${calendarDay(delete_on)} at the latest.`;
  return `${playingTime(seconds)}, ${state}. ${last}`;
}

export function newMessages(messages: Message[]): number {
  return messages.filter(({ heard }) => !heard).length;
}

/** Such as "3 messages, 1 of them new". */
export function messageCount(messages: Message[]): string {
  const fresh = newMessages(messages);
  if (messages.length === 0) return "No messages";
  if (messages.length === 1) return `1 ${fresh === 1 ? "new " : ""}message`;
  if (fresh === messages.length) return `${messages.length} new messages`;
  return `${messages.length} messages${fresh === 0 ? "" : `, ${fresh} of them new`}`;
}

/** Whether mail about new messages goes out, as far as the settings of the extension go. */
export function isMailed({ mail_to, mail_confirmed }: Voicemail): boolean {
  return mail_to !== null && mail_confirmed;
}

/**
 * Who else sees and hears the messages of an extension. Whoever looks at the list sees who called
 * whom, and has to know that others can as well.
 */
export function whoElse(number: string, voicemail: Voicemail): string {
  const { can_play, mail_to, mail_recording, mail_link } = voicemail;
  const phones = `people with a mobile phone of ${number}`;
  const hasSound = isMailed(voicemail) && (mail_recording || mail_link);
  const hearers = hasSound ? `${phones} or with the email to ${mail_to}` : phones;
  const mail =
    isMailed(voicemail) && !hasSound ? `, and the email to ${mail_to} says who called` : "";
  const start = "Everyone who can sign in here sees who left messages, and when";
  switch (can_play) {
    case true:
      return `${start}, and can play them, and so can ${hearers}${mail}.`;
    case false:
      return `${start}, but only ${hearers} can hear them${mail}.`;
    default:
      return `${start}, and can play them if the site allows that, and so can ${hearers}${mail}.`;
  }
}

/** What someone loses for good when the number goes to a new person. */
export function whatGoes({ devices, name }: Extension, voicemail: Voicemail | null): string[] {
  const mobiles = devices.filter(({ kind }) => kind === "mobile").length;
  const hasPage = devices.some(({ kind }) => kind === "browser");
  const fresh = voicemail === null ? 0 : newMessages(voicemail.messages);
  const unheard = fresh === 0 ? "" : ". Nobody has heard the new ones";
  return [
    voicemail === null
      ? "All voicemail messages"
      : `Voicemail: ${messageCount(voicemail.messages).toLowerCase()}${unheard}`,
    "Recorded greetings, if there are any",
    voicemail === null || voicemail.mail_to === null
      ? "The email address for voicemail, if there is one"
      : `The email address ${voicemail.mail_to}, and the links in emails sent there`,
    mobiles === 0
      ? "Pairing codes that nobody has used yet"
      : `${mobiles === 1 ? "The mobile phone" : `All ${mobiles} mobile phones`} of ${apart(name)}, ` +
        "and pairing codes that nobody has used yet",
    ...(hasPage ? [`The page in a browser with which ${apart(name)} calls`] : []),
  ];
}

/** What the new person finds, and what the person before keeps. */
export function whatStays({ number, devices }: Extension): string[] {
  const desks = devices.filter(({ kind }) => kind === "desk").length;
  return [
    `The number ${number}`,
    ...(desks === 0
      ? []
      : [
          `${desks === 1 ? "The desk phone, with its password" : `${desks} desk phones, with their passwords`}. ` +
            `Whoever knows ${desks === 1 ? "that" : "one of those"} can use the number until the phone is removed`,
        ]),
    "Recordings that were sent by email. They stay in the email account",
    "What the page Activity says about the time before",
  ];
}
