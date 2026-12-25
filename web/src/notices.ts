// What every page has to say about the state of the phone system.

import type { Extension, Platform, Problem, ServiceState, Status } from "./api.ts";
import { CANNOT_TELL, officeNames } from "./emergency.ts";
import {
  APPS,
  GROUP,
  HOURS,
  hasNoNumber,
  isAboutAside,
  isUnderstood,
  NUMBER,
  smallProblem,
  triesAgain,
  usesAllChanges,
  wholeRow,
} from "./engine.ts";
import { apart } from "./extensions.ts";
import { shownNumber } from "./our-numbers.ts";
import type { Removal } from "./removals.ts";
import { sentenceList } from "./sentence.ts";
import { shortTime } from "./time.ts";

export interface Notice {
  id: string;
  title: string;
  text: string;
  /** What it is about, when that can be more than one. */
  items?: string[];
  /** Whether the items change so often that nobody wants to hear each change. */
  areRestless?: boolean;
  /** Whether it has the button that gives the call engine the last change again. */
  canTryAgain?: boolean;
  /** Whether it is about help in an emergency. Nothing else is as bright, and it never folds. */
  isAboutHelp?: boolean;
  /** Whether it never folds for another reason. */
  isUrgent?: boolean;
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

const NO_MAIL = "Until then, the server sends no email, also no warnings.";

/** What people notice of a setting that is not valid, for those that the server can do without. */
const WITHOUT: Record<string, string> = {
  // Without it the server cannot tell its own pages from those of another site.
  RUSTERISK_URL:
    "Until then, nobody can sign in, and nothing can be changed here. A lost phone cannot be " +
    "removed either.",
  RUSTERISK_NAME: "Until then, nobody gets to these pages.",
  RUSTERISK_WS_URL: "Until then, no mobile phone can be paired.",
  RUSTERISK_TIMEZONE: "Until then, the times in emails can be wrong.",
  RUSTERISK_SMTP_SERVER: NO_MAIL,
  RUSTERISK_SMTP_TLS: NO_MAIL,
  RUSTERISK_SMTP_USER: NO_MAIL,
  RUSTERISK_SMTP_PASSWORD_FILE: NO_MAIL,
  RUSTERISK_SMTP_CA_FILE: NO_MAIL,
  RUSTERISK_MAIL_FROM: NO_MAIL,
  RUSTERISK_WARNING_MAIL: "Until then, warnings are only in the server's log.",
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

/** Said once, in the first notice, about all others. Their titles alone would say it as a fact. */
const BEFORE = "What stands below was so when the server last answered, and may have changed.";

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
    serious.push(...engine(known), ...setAside(known, zone), ...olderCopy(known, zone));
    serious.push(...warnings(known));
  }
  serious.push(...waiting(known, removals, zone));
  if (!answers) {
    const others = serious.length === 0 ? "" : ` ${BEFORE}`;
    return [
      {
        id: "server",
        // It may have answered with an error.
        title: "The Rusterisk server does not answer as it should",
        text:
          `${CANNOT_TELL} Changes may not be possible until this is over. This page keeps ` +
          "trying. If it goes on, check your network connection, and ask whoever runs the server " +
          `to check that it is running and to look at its log.${others}`,
      },
      ...serious.map((notice) => ({ ...notice, canTryAgain: false })),
    ];
  }
  if (known === null) return status === null ? serious : [UNREADABLE, ...serious];
  return [
    ...serious,
    ...problems(known),
    ...linePasswords(known),
    ...callsBack(known),
    ...notReady(known),
    ...journal(known),
    ...settings(known),
    ...waking(known, paired),
    ...voicemail(known),
    ...secondPlaces(known),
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
  return [
    {
      id: "other-office",
      title: "Emergency services may send help to the wrong address",
      text:
        `No phone line of ${officeNames(offices)} answers. Calls ` +
        "to emergency services from there go out on a line of another office, and show its " +
        "address. Whoever calls has to say where they are.",
      isAboutHelp: true,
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
      isUrgent: true,
    },
  ];
}

const RUNS =
  "The call engine runs, and goes on with what it was told last. Changes are saved, but do not " +
  "reach it.";
const NO_RESTART =
  "Do not start the call engine again for this, because that ends all calls and does not help.";

/**
 * What can be wrong between the server and the call engine. To start the engine again can only help
 * when it does not answer, so it is not the advice for anything else.
 */
export const TROUBLES: Record<string, { title: string; text: string }> = {
  unreachable: {
    title: "Calls may not work",
    text:
      "The server cannot reach the call engine. If the engine still runs, calls go on. If it " +
      "does not, no phone works. Try a call to another extension to find out. Changes are saved, " +
      "and wait until the engine is back. If this goes on for more than a minute, ask whoever " +
      "runs the server to check that the engine is running.",
  },
  silent: {
    title: "Calls may not work",
    text:
      "The call engine does not answer the server. Try a call to another extension to find out " +
      "if calls work. Changes are saved, and wait until the engine answers. If this goes on for " +
      "more than a minute, ask whoever runs the server to look at the log of the engine. To " +
      "start the engine again can help, but it ends all calls.",
  },
  wrong_user: {
    title: "Changes do not reach the phones",
    text:
      `${RUNS} It does not let this server in, because the server runs as the wrong user. Ask ` +
      "whoever runs the server to look at the server's log, which names the right one. " +
      NO_RESTART,
  },
  another_server: {
    title: "Changes do not reach the phones",
    text:
      `${RUNS} It does not let this server in, and the reason may be that another one is ` +
      "connected. Ask whoever runs the server to check that no second Rusterisk server is " +
      `running, and to look at the server's log. ${NO_RESTART}`,
  },
  other_version: {
    title: "Changes do not reach the phones",
    text:
      `${RUNS} The two are of releases that do not fit together. Ask whoever runs the server to ` +
      "update both to the same release, when nobody is on the phone, because an update of the " +
      "engine ends all calls. To start it again without an update does not help.",
  },
  other_database: {
    title: "The call engine has other phones than these pages",
    text:
      "It has the phones of another database, and keeps them. So phones that are shown here may " +
      "not work, some that are not shown may, and changes do not count. Ask whoever runs the " +
      `server to restore the right database from a backup. ${NO_RESTART}`,
  },
};

function engine({ engine, engine_trouble: trouble }: Status): Notice[] {
  if (trouble === null) return engine === "connected" ? [] : [NOT_KNOWN_YET];
  const { title, text } = TROUBLES[trouble.kind] ?? {
    title: "Something is wrong between the server and the call engine",
    text:
      `${CANNOT_TELL} Changes are saved, but may not reach the phones. ${trouble.reason} Ask ` +
      "whoever runs the server to look into that. Do not start the call engine again before, " +
      "because that ends all calls.",
  };
  // The two can be connected although something is wrong, and then the server does wake them.
  const others =
    engine === "connected" || !APPS.canConnect
      ? ""
      : " Until this is over, a mobile phone may not ring while its app is closed.";
  return [{ id: "engine", title, text: text + others }];
}

/** The server has only just started, or has not found out yet why the connection ended. */
const NOT_KNOWN_YET: Notice = {
  id: "engine",
  title: "It is not known yet whether calls work",
  text:
    "The server is not connected to the call engine, and cannot say why yet. This page looks " +
    "again by itself. If you need to know now, try a call to another extension. Changes are " +
    "saved, and wait for the engine.",
};

function setAside({ set_aside: aside }: Status, zone?: string): Notice[] {
  if (aside === null) return [];
  const since = shortTime(aside.since, zone);
  // The server cannot tell yet whether desk phones still work then, so this is true either way.
  const isRest = aside.in_use === "emergency_only";
  // An engine that uses all of an older change has not kept what came after it. With a time for
  // the next try, its disk may have kept less than it was told, and that can be a removal.
  const mayBeBack = !isRest || aside.again_at !== null;
  const back = mayBeBack ? ", and one that was removed last may work again" : "";
  const cause =
    aside.again_at === null
      ? "The call engine has failed with the last change at every start."
      : "The call engine has taken the last change more than once, and came back without it each " +
        "time. Its disk may be full or broken, so ask whoever runs the server to look at that.";
  // The engine tries by itself only in one of the two cases.
  const next =
    aside.again_at === null
      ? "It can stay like this until someone changes something here, or tries again."
      : `The server tries again at ${shortTime(aside.again_at, zone)}.`;
  const meaning = isRest
    ? `Since ${since} the call engine works with only a part of what was set before. Nobody can ` +
      "make or take calls in the app or in a browser. Desk phones may work, but one that was " +
      `added or changed last does not${back}. In an emergency, call from a mobile phone.`
    : `Since ${since} phones and calls work as before it, so a phone that was added last does ` +
      `not work${back}.`;
  return [
    {
      id: "set-aside",
      title: isRest ? "Phones may not work" : "The last change does not work",
      text: `${meaning} ${cause} ${next}`,
      canTryAgain: true,
    },
  ];
}

/** Nothing on these pages ends it, because the accounts are from the older copy as well. */
function olderCopy({ older_copy: older }: Status, zone?: string): Notice[] {
  if (older === null) return [];
  return [
    {
      id: "older-copy",
      title: "Phones and accounts that were removed may work again",
      text:
        `Since ${shortTime(older.since, zone)} the server works with an older copy of its data, ` +
        "such as one from a backup. What was changed after that copy was made is gone, so " +
        "removed phones and accounts can be back, and old passwords too. Look through the phones " +
        "and the accounts now, and remove what should not be there. The person who looks after " +
        "the machine that the server runs on also has to deal with this, on that machine. Nobody " +
        "can end this notice on these pages.",
    },
  ];
}

/**
 * The engine knows best what it means, so these are its own words. One of them can be that no phone
 * can call for help, and the title does not say so.
 */
function warnings({ engine_status: said }: Status): Notice[] {
  if (said === null || said.warnings.length === 0) return [];
  return [
    {
      id: "warnings",
      title: "The call engine warns",
      text: "Ask whoever runs the server to look at the log of the call engine.",
      items: said.warnings,
      isUrgent: true,
    },
  ];
}

/** Whose calls would end, for someone who is about to do what can end all of them. */
export function whoIsCalling(status: Status | null): string {
  const said = status !== null && isUnderstood(status) ? status.engine_status : null;
  if (said === null) return "This page does not know whether anybody is on the phone.";
  const { legs: others, emergency_legs: urgent } = said;
  const forHelp = urgent > 0 ? "Somebody is in a call to emergency services now." : "";
  if (others === 0) return forHelp || "Nobody is on the phone now.";
  // A call to the outside has a phone in it, and a phone line.
  const all = others === 1 ? "" : ` ${others} phones and phone lines are in calls.`;
  // Calls for help come first, because they decide.
  return forHelp
    ? `${forHelp} Others are on the phone as well.`
    : `Somebody is on the phone now.${all}`;
}

const KEEPS_TRYING = "The server keeps trying.";

/** Why changes wait and what comes next, as far as no other notice says it. */
function why(status: Status): string {
  // The last removal can be newer than this status, and then nothing is known about it yet.
  if (status.pending?.state !== "not_applied") return KEEPS_TRYING;
  const { reason } = status.pending;
  if (isAboutAside(reason)) return "The notice about the last change says why, and what is next.";
  if (reason === status.engine_trouble?.reason) return "The notice about the call engine says why.";
  const next = triesAgain(status)
    ? KEEPS_TRYING
    : "The server does not try this again before something is changed. Ask whoever runs it to " +
      "look at its log, and to check that the server and the call engine are of the same release.";
  return `${reason} ${next}`.trim();
}

function waiting(status: Status | null, removals: Removal[], zone?: string): Notice[] {
  const pending = status?.pending ?? null;
  const since = pending?.state === "not_applied" ? shortTime(pending.since, zone) : null;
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
  if (status.set_aside !== null && isAboutAside(pending?.reason ?? "")) return [];
  if (pending?.state === "not_saved") return [notSaved(status)];
  return [
    {
      id: "pending",
      title:
        since === null ? "Some changes do not work yet" : `Changes since ${since} do not work yet`,
      text:
        "They are saved, but the call engine does not use them yet, so a phone that was removed " +
        `may still be able to sign in. ${why(status)}`,
    },
  ];
}

/** Nothing waits here, and no phone works that should not. Only a restart can change that. */
function notSaved(status: Status): Notice {
  if (!usesAllChanges(status)) {
    return {
      id: "not-saved",
      title: "The call engine may have lost the last changes",
      text:
        "It used them when the server last reached it, but did not have them on its disk. If it " +
        "has started again since then, a phone that was removed may work again until the server " +
        "reaches the engine.",
    };
  }
  return {
    id: "not-saved",
    title: "All changes work, but the call engine has not saved them yet",
    text:
      "Phones that were removed cannot sign in any more. The engine only does not have the last " +
      "changes on its disk. It keeps trying, and this notice goes away by itself. Do not start " +
      "the engine again before that, because a removed phone could then work again until the " +
      "server reaches the engine. If this goes on for more than a few minutes, ask whoever runs " +
      "the server to check that the disk of the engine works and is not full.",
  };
}

/** More would push everything else off the screen. */
const MOST_ITEMS = 10;

function problems({ problems: all }: Status): Notice[] {
  const leftOut = all.filter((one) => smallProblem(one) === null);
  const small = all.filter((one) => smallProblem(one) !== null);
  const canAddPhone = leftOut.every(({ row }) => row.startsWith("device "));
  return [
    ...rows(
      "problems",
      leftOut,
      "The call engine does not have what is named here. It is still stored, with its " +
        "messages, passwords and paired phones. Do not delete it to add it again, because that " +
        "would lose all of this and may not help. Ask whoever runs the server to look at its " +
        "log, and to check that the server and the call engine are of the same release." +
        (canAddPhone ? " Until then, another phone can be added to the same extension." : ""),
    ),
    ...rows(
      "small-problems",
      small,
      "This does not keep any phone from making calls. Ask whoever runs the server to look at " +
        "the server's log.",
    ),
  ];
}

function rows(id: "problems" | "small-problems", all: Problem[], text: string): Notice[] {
  const [first] = all;
  if (first === undefined) return [];
  const items = all.slice(0, MOST_ITEMS).map(whatIsWrong);
  if (all.length > MOST_ITEMS) {
    items.push(`${all.length - MOST_ITEMS} more, which are in the server's log`);
  }
  const isSmall = id === "small-problems";
  const isOne = all.length === 1 && !first.row.startsWith(HOURS);
  const title = isOne
    ? `${rowName(first.row)} does not work${isSmall ? " as it should" : ""}`
    : `${someOf(all)} do not work${isSmall ? " as they should" : ""}`;
  return [{ id, title, text, items }];
}

function someOf(all: Problem[]): string {
  if (all.every(({ row }) => row.startsWith(NUMBER))) return "Some numbers";
  if (all.every(({ row }) => row.startsWith(HOURS))) return "Some opening hours";
  const hasGroup = all.some(({ row }) => wholeRow(row).startsWith(GROUP));
  return hasGroup ? "Some extensions, groups or phones" : "Some extensions or phones";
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

const ROWS: Record<string, string> = {
  device: "The phone",
  trunk: "The phone line",
  hours: "Opening hours",
};

/**
 * Such as "The phone d1234" for "device d1234", and "Extension 101" for both "extension 101" and
 * "then of extension 101".
 */
function rowName(row: string): string {
  if (hasNoNumber(row)) return "An extension whose number is not known";
  const [kind = "", ...name] = wholeRow(row).split(" ");
  if (row.startsWith(NUMBER)) return `Number ${shownNumber(name.join(" "))}`;
  return [ROWS[kind] ?? kind.charAt(0).toUpperCase() + kind.slice(1), ...name].join(" ");
}

/** The engine has them, so this ends no call yet. Nobody can see from here whether it loses them. */
function linePasswords({ line_password }: Status): Notice[] {
  const lines = line_password ?? [];
  if (lines.length === 0) return [];
  return [
    {
      id: "line-passwords",
      title: "The password of a phone line has to be entered again",
      text:
        "The server cannot read any more what these lines sign in with. Enter the password with " +
        '"Change" on the page of each. It is in the letter of the provider. Or ask whoever runs ' +
        "the server to put its file totp-key back from a backup. The call engine goes on with the " +
        "password that it has, as long as it has one. If it loses that, nobody can call on these " +
        "lines any more, and calls to emergency services may not get through.",
      items: lines.map(({ name }) => apart(name)),
    },
  ];
}

function callsBack({ callback_without_phone }: Status): Notice[] {
  const lines = callback_without_phone ?? [];
  if (lines.length === 0) return [];
  return [
    {
      id: "calls-back",
      title: "The extension for calls back from emergency services has no phone",
      text: 'Add a phone to it, or choose another one on the page "Calls to 000".',
      items: lines.map(({ name, extension }) => `${apart(name)}: extension ${extension}`),
    },
  ];
}

/** A line answers there, and that alone says little. */
function notReady({ emergency }: Status): Notice[] {
  const offices = (emergency ?? []).filter(
    ({ state, ready }) => state === "line_answers" && ready !== true,
  );
  if (offices.length === 0) return [];
  return [
    {
      id: "not-ready",
      title: "Do not count on calls to 000 yet",
      text:
        `A phone line of ${officeNames(offices)} answers, but something is still missing there. ` +
        'The page "Calls to 000" says what it is. Never try it by calling 000.',
    },
  ];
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

/** What an office can rely on as long as some phones are not woken. */
const countOn = () =>
  APPS.canConnect
    ? "count only on phones where the app is open, and on desk phones."
    : "count only on desk phones.";

/** A site without mobile phones, or without those of one kind, has nothing to set up. */
function waking({ push }: Status, paired: ReadonlySet<Platform>): Notice[] {
  const list: Notice[] = [];
  const failing = WAKING.filter(({ service }) => push[service] === "failing");
  if (failing.length > 0) {
    const phones = sentenceList(failing.map(({ phones }) => phones));
    list.push({
      id: "push-failing",
      title: APPS.canConnect
        ? `${phones} may not ring when the app is closed`
        : `The server may not be able to wake ${phones}`,
      text:
        "Ask whoever runs the server to look for the reason in its log, and to check the settings " +
        `that begin with ${sentenceList(failing.map(({ settings }) => settings))}. Until the ` +
        `server can wake these phones, ${countOn()}`,
    });
  }
  const missing = WAKING.filter(
    ({ platform, service }) => push[service] === "not_configured" && paired.has(platform),
  );
  if (missing.length > 0) {
    const phones = sentenceList(missing.map(({ phones }) => phones));
    list.push({
      id: "push-not-configured",
      title: APPS.canConnect
        ? `${phones} do not ring when the app is closed`
        : `The server cannot wake ${phones} yet`,
      text:
        "Ask whoever runs the server to set up the waking of these phones, with the settings that " +
        `begin with ${sentenceList(missing.map(({ settings }) => settings))}. That takes a file ` +
        `from the company that publishes the app. Until then, ${countOn()}`,
    });
  }
  return list;
}

/** Email that nobody has set up is only of interest where an extension has an address for it. */
function voicemail({ mail, voicemail: { state, bytes, limit } }: Status): Notice[] {
  const list: Notice[] = [];
  if (state === "off") {
    list.push({
      id: "voicemail-off",
      title: "Callers cannot leave messages",
      text:
        "The call engine cannot use its folder for voicemail. Ask whoever runs the server to look " +
        "for the reason in the log of the call engine. This does not affect calls that someone " +
        "answers.",
    });
  }
  if (state === "full") {
    const space = Math.round(limit / 1_000_000).toLocaleString();
    list.push({
      id: "voicemail-full",
      title: "Callers may not be able to leave messages",
      text:
        (bytes >= limit
          ? `All messages together may take ${space} MB, and they do. Only mailboxes with less ` +
            "than 20 MB still take new ones. Delete messages that nobody needs any more, on the " +
            "pages of the extensions, or ask whoever runs the server to set " +
            "RUSTERISK_VOICEMAIL_MB to more."
          : "The disk of the server is nearly full, or its space cannot be checked. Ask whoever " +
            "runs the server to look at that.") +
        " This does not affect calls that someone answers.",
    });
  }
  if (state === "unreadable") {
    list.push({
      id: "voicemail-unreadable",
      title: "Voicemail messages may be missing here",
      text:
        "The server cannot read all of them, and sends no email about those. That does not mean " +
        "that they were deleted. Ask whoever runs the server to look for the reason in its log.",
    });
  }
  if (mail === "failing") {
    list.push({
      id: "mail",
      title: "Email from the server may not arrive",
      text:
        "That is email about new messages, and warnings for whoever runs the server. The " +
        "messages themselves are kept. Ask whoever runs the server to look for the reason in its " +
        "log, and to check the settings that begin with RUSTERISK_SMTP_ and RUSTERISK_MAIL_FROM. " +
        "The server tries an email again for up to 24 hours.",
    });
  }
  return list;
}

/** The engine names no more than this at a time, so there can be others. */
const MOST_SECOND_PLACES = 20;

/**
 * A hint, because only the office can know the other phone. The words and their order stay the same
 * while the two addresses change places, or a screen reader would read all of it again each time.
 */
function secondPlaces({ second_places: places }: Status): Notice[] {
  const all = [...(places ?? [])].sort(
    (a, b) => Number(a.extension) - Number(b.extension) || (a.username < b.username ? -1 : 1),
  );
  if (all.length === 0) return [];
  // The status has no more than that. If it ever has, they must not fill the page.
  const phones = all.slice(0, MOST_SECOND_PLACES);
  const between = new Map<string, string[]>();
  for (const { username, extension, address, also_at } of phones) {
    const both = `the network addresses ${sentenceList([address, also_at].sort())}`;
    between.set(both, [...(between.get(both) ?? []), `${username} of extension ${extension}`]);
  }
  const items = [...between].map(([both, names]) =>
    names.length === 1
      ? `The phone ${sentenceList(names)}, from ${both}`
      : `${names.length} phones, all from ${both}: ${sentenceList(names)}`,
  );
  if (all.length > phones.length) items.push(`${all.length - phones.length} more`);
  const atLeast = all.length < MOST_SECOND_PLACES ? "" : "At least ";
  return [
    {
      id: "second-places",
      title:
        all.length === 1
          ? "A desk phone signs in from two places. Are both yours?"
          : `${atLeast}${all.length} desk phones sign in from two places. Are they all yours?`,
      text:
        "A password in two phones lets only one of them ring at a time. If both are yours, add a " +
        "desk phone for one of them, and enter the new username and password in it. This notice " +
        "then goes away after a day. If you do not know the other phone, somebody else can make " +
        "and take calls with your extension. Add a desk phone to it, enter the new username and " +
        "password in your phone, and then remove the one with the username that is named here.",
      items,
      areRestless: true,
    },
  ];
}
