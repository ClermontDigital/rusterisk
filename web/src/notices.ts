// What every page has to say about the state of the phone system.

import type { Extension, Platform, ServiceState, Status } from "./api.ts";
import type { Removal } from "./removals.ts";
import { clockTime } from "./time.ts";

export interface Notice {
  id: string;
  title: string;
  text: string;
}

/** For when nobody knows how the phone system is. Never say then that calls work. */
export const CANNOT_TELL = "This page cannot tell whether calls work. Try a call.";

/**
 * Whether there is no way to call the outside world. No version has phone lines yet, so this is
 * always so. When the status says something about lines, decide it here. Null means that the page
 * does not know, because nobody is signed in or the server has not answered yet.
 */
export function noPhoneLine(_status: Status | null): boolean {
  return true;
}

/**
 * What the server says when Asterisk runs but does not let it in. To look whether Asterisk runs would
 * be the wrong advice then, and a restart does not help.
 */
export const REFUSED =
  "The call engine does not let this server in. The server's log has the details.";
/** Said by the notice about Asterisk already. */
export const NOT_REACHED = "The call engine cannot be reached.";

const WAKING = [
  { platform: "ios", phones: "iPhones", service: "apns", settings: "RUSTERISK_APNS_" },
  { platform: "android", phones: "Android phones", service: "fcm", settings: "RUSTERISK_FCM_" },
] as const;

/** Whether the server can wake this kind of phone when its app is closed. */
export function wakes(platform: Platform | null, { push }: Status): ServiceState {
  const kind = WAKING.find((kind) => kind.platform === platform);
  return kind === undefined ? "not_configured" : push[kind.service];
}

const NO_MAIL = "Until then, no mail about new messages goes out.";

/** What people notice of a setting that is not valid, for those that the server can do without. */
const WITHOUT: Record<string, string> = {
  // Without it the server cannot tell its own pages from those of another site.
  RUSTERISK_URL:
    "Until then, nobody can sign in, and nothing can be changed here. A lost phone cannot be " +
    "removed either.",
  RUSTERISK_WS_URL: "Until then, no mobile phone can be paired.",
  // Without it, everyone who comes through the proxy has the same address.
  RUSTERISK_TRUSTED_PROXIES: "Until then, one person's wrong password can make others wait.",
  RUSTERISK_TIMEZONE: "Until then, the times in mails can be wrong.",
  RUSTERISK_SMTP_SERVER: NO_MAIL,
  RUSTERISK_SMTP_TLS: NO_MAIL,
  RUSTERISK_SMTP_USER: NO_MAIL,
  RUSTERISK_SMTP_PASSWORD_FILE: NO_MAIL,
  RUSTERISK_SMTP_CA_FILE: NO_MAIL,
  RUSTERISK_MAIL_FROM: NO_MAIL,
  RUSTERISK_ADMINS_PLAY_VOICEMAIL: "Until then, nobody can play messages on these pages.",
  RUSTERISK_VOICEMAIL_DAYS: "Until then, messages are deleted after 90 days.",
  RUSTERISK_VOICEMAIL_MB: "Until then, all messages together can take 2,000 MB.",
};
const HARMLESS = ["RUSTERISK_LOG", "RUSTERISK_APPLY_WAIT_MS"];

/** Which kinds of mobile phone are paired. */
export function mobilePlatforms(extensions: Extension[]): Set<Platform> {
  const platforms = extensions.flatMap(({ devices }) => devices.map(({ platform }) => platform));
  return new Set(platforms.filter((platform) => platform !== null));
}

/**
 * `answers` is false when the server itself did not answer the last time, and `status` is then the
 * last one it gave. `paired` is only needed when something in `status.push` is not configured.
 */
export function notices(
  status: Status | null,
  answers: boolean,
  removals: Removal[],
  paired: ReadonlySet<Platform>,
  zone?: string,
): Notice[] {
  const list: Notice[] = [];
  if (!answers) {
    list.push({
      id: "server",
      title: "The Rusterisk server does not answer",
      text:
        `${CANNOT_TELL} Nothing can be changed here until the server answers. This page keeps ` +
        "trying. If it goes on, check your network connection, and that the server is running.",
    });
  }
  const what = "Asterisk, the part that handles the calls";
  const reason = status?.pending?.reason ?? "";
  if (status?.asterisk === "unreachable" && reason === REFUSED) {
    list.push({
      id: "asterisk",
      title: "Changes do not reach the phones",
      text: answers
        ? `${what}, runs but refuses this server. Calls go on, but changes do not count, and a ` +
          "mobile phone may not ring while its app is closed. Ask whoever runs the server to " +
          "check that no second Rusterisk server is running, and to look at the server's log. " +
          "Do not restart anything for this, because that ends calls and does not help."
        : `When the server last answered, ${what}, refused it. Ask whoever runs the server to ` +
          "check that both are running, and that there is no second server.",
    });
  } else if (status?.asterisk === "unreachable") {
    list.push({
      id: "asterisk",
      title: "Calls may not work",
      text: answers
        ? `Rusterisk cannot reach ${what}. Changes are saved and take effect when it is back. If ` +
          "it goes on for more than a minute, ask whoever runs the server to check that Asterisk " +
          "is running."
        : `When the server last answered, it could not reach ${what}. Ask whoever runs the ` +
          "server to check that both are running.",
    });
  }
  const since = status?.pending ? clockTime(status.pending.since, zone) : null;
  if (removals.length > 0) {
    const what = removals.map((removal) => removal.what);
    const others = since === null ? "" : ` Changes have been waiting since ${since}.`;
    list.push({
      id: "removals",
      title: "A removed phone may still work",
      text:
        `Asterisk could not be told yet about removing ${sentenceList(what)}. Until it knows, ` +
        `anyone who has a removed phone may still be able to use it.${others} The server keeps ` +
        "trying, and this notice goes away when it is done.",
    });
  } else if (status?.pending_changes) {
    // The notice about Asterisk has said these already.
    const isSaid = status.asterisk === "unreachable" && [REFUSED, NOT_REACHED].includes(reason);
    const why = reason === "" || isSaid ? "" : ` ${reason}`;
    list.push({
      id: "pending",
      title: since === null ? "Changes are waiting" : `Changes are waiting since ${since}`,
      text:
        `They are saved, but do not work yet.${why} The server keeps trying. ` +
        "Until then, a phone that was removed may still be able to sign in.",
    });
  }
  if (answers && status !== null) {
    list.push(...settings(status), ...waking(status, paired), ...voicemail(status));
  }
  return list;
}

function settings({ ignored_settings: ignored }: Status): Notice[] {
  if (ignored.length === 0) return [];
  let title = "Some settings of the server are not valid";
  if (ignored.length === 1) title = "A setting of the server is not valid";
  if (ignored.includes("RUSTERISK_URL")) title = "Nothing can be changed here for now";
  const text = [
    `Ask whoever runs the server to correct ${sentenceList(ignored)} and start the server again.`,
    "Its log says what is wrong.",
    ...new Set(ignored.map((name) => WITHOUT[name]).filter((what) => what !== undefined)),
  ];
  if (ignored.every((name) => HARMLESS.includes(name))) text.push("This does not affect calls.");
  return [{ id: "settings", title, text: text.join(" ") }];
}

/** A site without mobile phones, or without those of one kind, has nothing to set up. */
function waking({ push }: Status, paired: ReadonlySet<Platform>): Notice[] {
  const list: Notice[] = [];
  const failing = WAKING.filter(({ service }) => push[service] === "failing");
  if (failing.length > 0) {
    list.push({
      id: "push-failing",
      title: `${sentenceList(failing.map(({ phones }) => phones))} may not ring when the app is closed`,
      text:
        "Ask whoever runs the server to look for the reason in its log, and to check the settings " +
        `that begin with ${sentenceList(failing.map(({ settings }) => settings))}. Until the ` +
        "server can wake these phones, count only on phones where the app is open, and on desk " +
        "phones.",
    });
  }
  const missing = WAKING.filter(
    ({ platform, service }) => push[service] === "not_configured" && paired.has(platform),
  );
  if (missing.length > 0) {
    list.push({
      id: "push-not-configured",
      title: `${sentenceList(missing.map(({ phones }) => phones))} do not ring when the app is closed`,
      text:
        "Ask whoever runs the server to set up the waking of these phones, with the settings that " +
        `begin with ${sentenceList(missing.map(({ settings }) => settings))}. That takes a file ` +
        "from the company that publishes the app. Until then, count only on phones where the app " +
        "is open, and on desk phones.",
    });
  }
  return list;
}

/** Mail that nobody has set up is only of interest where an extension has a mail address. */
function voicemail({ mail, voicemail: { state, bytes, limit } }: Status): Notice[] {
  const list: Notice[] = [];
  if (state === "full") {
    const space = Math.round(limit / 1_000_000).toLocaleString();
    list.push({
      id: "voicemail-full",
      title: "Callers cannot leave messages",
      text:
        (bytes >= limit
          ? `All messages together may take ${space} MB, and they do. Delete messages that nobody ` +
            "needs any more, on the pages of the extensions, or ask whoever runs the server to " +
            "set RUSTERISK_VOICEMAIL_MB to more."
          : "The disk of the server is nearly full, or its space cannot be checked. Ask whoever " +
            "runs the server to look at that.") +
        " Until then, callers hear that the mailbox is full. This does not affect calls that " +
        "someone answers.",
    });
  }
  if (state === "unreadable") {
    list.push({
      id: "voicemail-unreadable",
      title: "Voicemail messages may be missing here",
      text:
        "The server cannot read all of them, and sends no mail about those. Ask whoever runs the " +
        "server to look for the reason in its log. Until then, listen to messages on the phones, " +
        "with *97.",
    });
  }
  if (mail === "failing") {
    list.push({
      id: "mail",
      title: "Mail about new messages may not arrive",
      text:
        "The messages themselves are kept, and can be heard on the phones with *97. Ask whoever " +
        "runs the server to look for the reason in its log, and to check the settings that begin " +
        "with RUSTERISK_SMTP_ and RUSTERISK_MAIL_FROM. The server tries each mail again for 24 " +
        "hours.",
    });
  }
  return list;
}

export function sentenceList(items: string[]): string {
  const last = items.at(-1) ?? "";
  return items.length < 2 ? last : `${items.slice(0, -1).join(", ")} and ${last}`;
}
