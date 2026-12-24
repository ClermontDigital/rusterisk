// What every page has to say about the state of the phone system.

import type { Extension, Platform, Problem, ServiceState, Status } from "./api.ts";
import {
  isAboutAside,
  isUnderstood,
  NOT_REACHED,
  NOT_SAVED,
  REFUSED,
  smallProblem,
  triesAgain,
  usesAllChanges,
} from "./engine.ts";
import type { Removal } from "./removals.ts";
import { shortTime } from "./time.ts";

export interface Notice {
  id: string;
  title: string;
  text: string;
  /** What it is about, when that can be more than one. */
  items?: string[];
  /** Whether it has the button that gives the call engine the last change again. */
  canTryAgain?: boolean;
}

/** For when nobody knows how the phone system is. Never say then that calls work. */
export const CANNOT_TELL = "This page cannot tell whether calls work. Try a call.";

/**
 * The first words of a page while a call to emergency services would go wrong. Also while nobody
 * knows that it would not: because nobody is signed in, or because the engine has not said.
 */
export function emergencyWarning(status: Status | null): string | null {
  const offices = Array.isArray(status?.emergency) ? status.emergency : [];
  const isReached = ["line_answers", "other_office"];
  const without = offices.filter(({ state }) => !isReached.includes(state));
  if (offices.length > 0 && without.length === 0) return null;
  const names = sentenceList(without.map(({ office }) => String(office)));
  const phones =
    without.length === offices.length
      ? "These phones"
      : `The phones of ${without.length === 1 ? "office" : "offices"} ${names}`;
  const hasLine = without.length > 0 && without.every(({ state }) => state === "no_line_answers");
  return hasLine
    ? `${phones} may not reach emergency services, because no phone line answers.`
    : `${phones} cannot call emergency services.`;
}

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

/** Said in front of what is only known from before. */
const BEFORE = "This was so when the server last answered, and may have changed.";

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
  const known = status !== null && isUnderstood(status) ? status : null;
  const serious: Notice[] = [];
  if (known !== null) {
    serious.push(...otherOffice(known), ...stillSignedIn(known));
    serious.push(...unreachable(known), ...setAside(known, zone), ...warnings(known));
  }
  serious.push(...waiting(known, removals, zone));
  if (!answers) {
    return [
      {
        id: "server",
        title: "The Rusterisk server does not answer",
        text:
          `${CANNOT_TELL} Nothing can be changed here until the server answers. This page keeps ` +
          "trying. If it goes on, check your network connection, and that the server is running.",
      },
      ...serious.map((notice) => ({
        ...notice,
        text: `${BEFORE} ${notice.text}`,
        canTryAgain: false,
      })),
    ];
  }
  if (known === null) return status === null ? serious : [UNREADABLE, ...serious];
  return [
    ...serious,
    ...problems(known),
    ...journal(known),
    ...settings(known),
    ...waking(known, paired),
    ...voicemail(known),
  ];
}

const UNREADABLE: Notice = {
  id: "unreadable",
  title: "This page cannot read what the server says",
  text:
    `${CANNOT_TELL} The server may be newer than this page, so load the page again. If that does ` +
    "not help, ask whoever runs the server to look at its log.",
};

function otherOffice({ emergency }: Status): Notice[] {
  const offices = (emergency ?? []).filter(({ state }) => state === "other_office");
  if (offices.length === 0) return [];
  const names = sentenceList(offices.map(({ office }) => String(office)));
  return [
    {
      id: "other-office",
      title: "Emergency services may send help to the wrong address",
      text:
        `No phone line of ${offices.length === 1 ? "office" : "offices"} ${names} answers. Calls ` +
        "to emergency services from there go out on a line of another office, and show its " +
        "address. Whoever calls has to say where they are.",
    },
  ];
}

/** The most serious of what can be wrong with a change, because the phone may be a stolen one. */
function stillSignedIn(status: Status): Notice[] {
  const phones = status.removed_phones ?? [];
  // What the engine has said last can be from before the change that it uses now.
  if (phones.length === 0 || usesAllChanges(status)) return [];
  const isOne = phones.length === 1;
  return [
    {
      id: "still-signed-in",
      title: isOne
        ? "A phone that was removed can still make calls"
        : `${phones.length} phones that were removed can still make calls`,
      text:
        `${isOne ? "It is" : "They are"} signed in, because the call engine does not use the last ` +
        "changes. Until it does, whoever has such a phone can make and take calls with it.",
      items: phones.map(({ username, extension }) =>
        extension === null
          ? `The phone ${username}. It is not known any more whose it was`
          : `Extension ${extension}: the phone ${username}`,
      ),
    },
  ];
}

function unreachable({ engine, pending }: Status): Notice[] {
  if (engine === "connected") return [];
  if (pending?.reason === REFUSED) {
    return [
      {
        id: "engine",
        title: "Changes do not reach the phones",
        text:
          "The call engine runs but refuses this server. Calls go on, but changes do not count, " +
          "and a mobile phone may not ring while its app is closed. Ask whoever runs the server " +
          "to check that no second Rusterisk server is running, and to look at the server's log. " +
          "Do not restart anything for this, because that ends calls and does not help.",
      },
    ];
  }
  return [
    {
      id: "engine",
      title: "Calls may not work",
      text:
        "The server cannot reach the call engine. If the engine still runs, calls go on, but a " +
        "mobile phone may not ring while its app is closed. If it does not, no phone works. Try a " +
        "call to find out. Changes are saved, and wait until the engine is back. If this goes on " +
        "for more than a minute, ask whoever runs the server to check that the engine is running.",
    },
  ];
}

function setAside({ set_aside: aside }: Status, zone?: string): Notice[] {
  if (aside === null) return [];
  const since = shortTime(aside.since, zone);
  const isDown = aside.in_use === "emergency_only";
  const cause =
    aside.again_at === null
      ? "The call engine has failed with the last change at every start."
      : "The call engine has taken the last change more than once, and came back without it each " +
        "time. Its disk may be full or broken, so ask whoever runs the server to look at that.";
  const next =
    aside.again_at !== null
      ? `The server tries again at ${shortTime(aside.again_at, zone)}.`
      : isDown
        ? "The engine tries again by itself from time to time."
        : "It stays like this until someone changes something here, or tries again.";
  const meaning = isDown
    ? `Since ${since} no phone is signed in, so nobody can make or take calls. In an emergency, ` +
      "call from a mobile phone."
    : `Since ${since} phones and calls work as before it, so a phone that was added last does ` +
      "not work, and one that was removed last may work again.";
  return [
    {
      id: "set-aside",
      title: isDown ? "No phone works" : "The last change does not work",
      text: `${meaning} ${cause} ${next}`,
      canTryAgain: true,
    },
  ];
}

/** The engine knows best what it means, so these are its own words. */
function warnings({ engine_status: said }: Status): Notice[] {
  if (said === null || said.warnings.length === 0) return [];
  return [
    {
      id: "warnings",
      title: "The call engine warns",
      text: "Ask whoever runs the server to look at the log of the call engine.",
      items: said.warnings,
    },
  ];
}

/** Why changes wait and what comes next, as far as no other notice says it. */
function why(status: Status): string {
  const reason = status.pending?.reason ?? "";
  if (isAboutAside(reason)) return "The notice about the last change says why, and what is next.";
  const isSaid = status.engine === "unreachable" && [REFUSED, NOT_REACHED].includes(reason);
  const next = triesAgain(status)
    ? "The server keeps trying."
    : "The server does not try this again before something is changed. Ask whoever runs it to " +
      "look at its log, and to check that the server and the call engine are of the same release.";
  return isSaid || reason === NOT_SAVED ? next : `${reason} ${next}`.trim();
}

function waiting(status: Status | null, removals: Removal[], zone?: string): Notice[] {
  const reason = status?.pending?.reason ?? "";
  const since = status?.pending ? shortTime(status.pending.since, zone) : null;
  if (removals.length > 0) {
    const what = sentenceList(removals.map((removal) => removal.what));
    const others = since === null ? "" : ` Changes have been waiting since ${since}.`;
    return [
      {
        id: "removals",
        title: "A removed phone may still work",
        text:
          `The call engine has not taken the removal of ${what} yet. Until it has, anyone who ` +
          `has a removed phone may still be able to use it.${others} ` +
          `${status === null ? "" : `${why(status)} `}This notice goes away when it is done.`,
      },
    ];
  }
  if (!status?.pending_changes) return [];
  // The notice about a change that was set aside has said all of this.
  if (status.set_aside !== null && isAboutAside(reason)) return [];
  if (reason === NOT_SAVED) {
    return [
      {
        id: "not-saved",
        title: "The call engine cannot save changes",
        text:
          "It has the last changes, but could not write them to its disk. If it restarts, a phone " +
          "that was removed may work again until the server reaches it. The server keeps trying. " +
          "Ask whoever runs the server to check that the disk of the engine works and is not full.",
      },
    ];
  }
  return [
    {
      id: "pending",
      title: since === null ? "Changes are waiting" : `Changes are waiting since ${since}`,
      text:
        "They are saved, but do not work yet, so a phone that was removed may still be able to " +
        `sign in. ${why(status)}`,
    },
  ];
}

/** More would push everything else off the screen. */
const MOST_ITEMS = 10;

function problems({ problems: all }: Status): Notice[] {
  const [first] = all;
  if (first === undefined) return [];
  const items = all.slice(0, MOST_ITEMS).map(whatIsWrong);
  if (all.length > MOST_ITEMS) {
    items.push(`${all.length - MOST_ITEMS} more, which are in the server's log`);
  }
  const name = all.length === 1 ? rowName(first.row) : null;
  const leftOut = all.filter((one) => smallProblem(one) === null);
  if (leftOut.length === 0) {
    return [
      {
        id: "problems",
        title:
          name === null
            ? "Some extensions or phones do not work as they should"
            : `${name} does not work as it should`,
        text:
          "What is named here can still make calls. Ask whoever runs the server to look at the " +
          "server's log.",
        items,
      },
    ];
  }
  const canAddPhone = leftOut.every(({ row }) => row.startsWith("device "));
  return [
    {
      id: "problems",
      title: name === null ? "Some extensions or phones do not work" : `${name} does not work`,
      text:
        "The call engine does not have what is named here. It is still stored, with its " +
        "messages, passwords and paired phones. Do not delete it to add it again, because that " +
        "would lose all of this and may not help. Ask whoever runs the server to look at its " +
        "log, and to check that the server and the call engine are of the same release." +
        (canAddPhone ? " Until then, another phone can be added to the same extension." : ""),
      items,
    },
  ];
}

/** What it means for the people there comes first. The rule is for whoever runs the server. */
function whatIsWrong(problem: Problem): string {
  const { row, rule } = problem;
  const meaning = smallProblem(problem);
  if (meaning !== null) return `${rowName(row)}: ${meaning}`;
  if (row.startsWith("extension ")) {
    return `${rowName(row)}: None of its phones can make or take calls. ${rule}`;
  }
  if (row.startsWith("device ")) return `${rowName(row)}: It cannot make or take calls. ${rule}`;
  return `${rowName(row)}: ${rule}`;
}

const ROWS: Record<string, string> = { device: "The phone", trunk: "The phone line" };

/** Such as "The phone d1234" for "device d1234", and "Extension 101" for "extension 101". */
function rowName(row: string): string {
  const [kind = "", ...name] = row.split(" ");
  return [ROWS[kind] ?? kind.charAt(0).toUpperCase() + kind.slice(1), ...name].join(" ");
}

function journal({ journal }: Status): Notice[] {
  if (journal === "ready") return [];
  return [
    {
      id: "journal",
      title: "The page Activity may miss calls to emergency services",
      text:
        "The server cannot save what the call engine writes down about calls. This does not stop " +
        "calls. The engine keeps the newest ones until this is repaired. Ask whoever runs the " +
        "server to look at its log, and to check that its disk is not full.",
    },
  ];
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
