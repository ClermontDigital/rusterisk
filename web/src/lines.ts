// What the pages say about phone lines, and what they work out for themselves.

import {
  ApiError,
  type LineList,
  type LineSettings,
  type LinesApplied,
  type LinesState,
  type NewLine,
  type NumberForm,
  type NumberKind,
  type NumberTarget,
  type Office,
  type PhoneLine,
  type ShownIn,
  type SignInSettings,
} from "./api.ts";
import { apart } from "./extensions.ts";
import { fromChoice, type Places } from "./groups.ts";
import { goesTo } from "./numbers.ts";
import { shownNumber } from "./our-numbers.ts";
import { sentenceList } from "./sentence.ts";
import { WHILE_UNUSED } from "./site.ts";

/** The engine's ports for sound, which a firewall has to let in from a provider. */
export const SOUND_PORTS = "10000 to 10519";
/** The engine counts at least this many minutes for each call to the outside. */
export const LEAST_MINUTES = 2;
/** The server's limit. */
export const MOST_CALLS = 100;

export const AREA_CODES: Record<string, string> = {
  "02": "02, New South Wales and the ACT",
  "03": "03, Victoria and Tasmania",
  "07": "07, Queensland",
  "08": "08, South Australia, Western Australia and the Northern Territory",
};

export const SHOWN_IN: Record<ShownIn, string> = {
  asserted_identity: "P-Asserted-Identity",
  from: "From",
  remote_party_id: "Remote-Party-ID",
  nowhere: "Nowhere, because it shows a number of its own",
};

export const FORMS: Record<NumberForm, string> = {
  national: "0755501234",
  national_without_zero: "755501234",
  international: "61755501234",
  international_with_plus: "+61755501234",
};

export const KINDS: Record<NumberKind, string> = {
  landline: "Landlines, which begin with 02, 03, 07 or 08",
  mobile: "Mobile phones, which begin with 04",
  shared: "13 and 1300 numbers",
  free: "1800 numbers",
};

const KINDS_IN_A_SENTENCE: Record<NumberKind, string> = {
  landline: "landlines",
  mobile: "mobile phones",
  shared: "13 and 1300 numbers",
  free: "1800 numbers",
};

export function count(amount: number): string {
  return new Intl.NumberFormat("en-AU").format(amount);
}

/** Whether a number says itself where it is, so that nobody has to be asked for the area code. */
export function saysAreaCode(number: string): boolean {
  return /^(\+?61|0)[2378][0-9]{8}$/.test(number.replace(/[\s()-]/g, ""));
}

/** Out of a letter of the provider, where they can stand in lines, or with commas. */
export function networksIn(text: string): string[] {
  return text.split(/[\s,;]+/).filter(Boolean);
}

/** Where calls to a number go, as a whole sentence. */
export function callsTo(number: string, target: NumberTarget, places: Places): string {
  return `Calls to ${shownNumber(number)} go ${goesTo(target, places)}.`;
}

export const NOBODY_CHOSEN = "Nobody has chosen who is rung when emergency services call back.";

const STATES: Record<string, string> = {
  ready: "The provider answers.",
  sign_in_failed: "The provider does not let this line sign in.",
  no_reply: "The provider does not answer.",
  no_address: "The name of the provider's server leads nowhere.",
};
const NOT_SAID = "The call engine has not said yet how this line is.";

/** How a line is, as a whole sentence. Never that it "works", because nobody here can know that. */
export function howItIs({ state }: PhoneLine): string {
  if (state === null) return NOT_SAID;
  return STATES[state] ?? "This page does not know what the server says about this line.";
}

/** What is wrong with it and what to do, besides that. */
export function troubles({ now }: PhoneLine): string[] {
  if (now === null) return [];
  const all = [];
  if (now.why_failed !== null) all.push(now.why_failed);
  if (now.held_back) {
    all.push(
      "This line does not sign in, because this machine may be a copy of the one that does. So no " +
        "calls come in on it here. Once the other machine is off for good, whoever runs the " +
        "server has to set RUSTERISK_MACHINE. The guide says how.",
    );
  }
  if (now.signed_in_elsewhere) {
    all.push(
      "Somebody else is signed in at the provider with the name of this line. Calls ring there " +
        "too, or only there. Switch that off, or ask the provider for a new password.",
    );
  }
  return all;
}

/** How much a line is used. */
export function useOf({ now, minutes_a_day }: PhoneLine): string | null {
  if (now === null) return null;
  const calls =
    now.calls === 0
      ? "No call is on it now."
      : now.calls === 1
        ? "1 call is on it now."
        : `${count(now.calls)} calls are on it now.`;
  return `${calls} ${usedOf(now.minutes, minutes_a_day)}`;
}

export function usedOf(used: number, most: number): string {
  return `In the last 24 hours, ${count(used)} of ${count(most)} minutes to the outside were used.`;
}

export const ALL_IS_DONE = "All is done that can be done before such a call.";

/** Why calls to emergency services over a line are not certain, each as a whole sentence. */
export function missingForHelp(line: PhoneLine): string[] {
  const { emergency_missing, callback } = line;
  return emergency_missing.map((reason) => {
    switch (reason) {
      case "not_known":
        return NOT_SAID;
      case "no_answer":
        return howItIs(line);
      case "held_back":
        return "This line does not sign in here, so they cannot call back.";
      case "signed_in_elsewhere":
        return "Somebody else is signed in with its name, so a call back can ring there.";
      case "not_used_yet":
        return "This version of Rusterisk does not use phone lines yet.";
      case "route":
        return NOBODY_CHOSEN;
      case "callback_has_no_phone":
        return `Extension ${callback ?? "?"} is to be rung when they call back, and has no phone.`;
      case "proof":
        return "Nobody has tried this line as it is now, with a call to a mobile phone.";
      default:
        // A newer server can know more.
        return "The server has another reason, which this page does not know.";
    }
  });
}

/** What the limits come to, for somebody who has never seen a bill for minutes. */
export function callsIn(minutes: number): string {
  const calls = Math.floor(minutes / LEAST_MINUTES);
  return (
    `Each call to the outside counts as at least ${LEAST_MINUTES} minutes, so ` +
    `${count(minutes)} minutes are at most ${count(calls)} calls.`
  );
}

export function whatCanBeCalled(allowed: NumberKind[]): string {
  if (allowed.length === 0) return "People can call nobody outside but emergency services.";
  const kinds = allowed.map((kind) => KINDS_IN_A_SENTENCE[kind] ?? "numbers of another kind");
  return `People can call ${sentenceList(kinds)}, and no other numbers but emergency services.`;
}

/** A suggestion for a day, from how many people there are. Never more than the machine allows. */
export function suggestMinutes(extensions: number, most: number): { all: number; one: number } {
  const all = Math.min(most, Math.max(500, Math.ceil((extensions * 120) / 100) * 100));
  return { all, one: Math.min(all, 240) };
}

/** Said after a change, and whether that is good news. */
export function saidOf(done: string, { applied, lines }: LinesApplied): [string, boolean] {
  if (lines === "not_used_yet") return [`${done} ${NOT_USED}`, false];
  return applied ? [done, true] : [`${done} ${WHILE_UNUSED}`, false];
}

const NOT_USED = "This version of Rusterisk does not use phone lines yet.";

/** What stands above all that is said about lines, so that nobody takes a line for one that works. */
export function whileNotUsed(
  state: LinesState,
  isAny: boolean,
  what: "Lines" | "Numbers" | null,
): string | null {
  if (state !== "not_used_yet") return null;
  const now =
    "This version of Rusterisk makes and takes no calls on phone lines yet, and calls to 000 do " +
    "not go out.";
  if (what === null) return now;
  const saved = isAny
    ? `These ${what.toLowerCase()} are saved, but not in use.`
    : `${what} can be saved here, but they are not used yet.`;
  return `${saved} ${now}`;
}

/** What each setting is for that somebody has to make on the machine. */
const SETTINGS: Record<string, string> = {
  RUSTERISK_WARNING_MAIL: "who gets an email about each change that can cost money",
  RUSTERISK_SMTP_SERVER: "how this server sends email, with the settings that belong to it",
  RUSTERISK_MOST_MINUTES_A_DAY: "how many minutes a day nobody here can go above",
};

export function settingFor(name: string): string {
  const what = SETTINGS[name];
  return what === undefined ? name : `${name}: ${what}`;
}

/**
 * For the support of the provider. It asks for all that the form needs, because letters often leave
 * out the networks, and for what only the provider can limit.
 */
export function textForProvider(ourAddress: string | null, ourPort: number): string {
  return `We are connecting our own phone system to your service.

Our address: ${ourAddress ?? "(we will tell you)"}
Our port for this line: UDP ${ourPort}
Our ports for sound: UDP ${SOUND_PORTS}, at the same address
Sound: G.711, A-law or mu-law

Please tell us:

1. How you know our phone system: by its address, or by a user name and a password. If it is a \
password, whether we have to register for calls to us, and how you give us the password safely.
2. The name or the address of your server, and its port if DNS does not say it.
3. All addresses and networks from which you send us messages (SIP) and sound (RTP).
4. How many calls we can have at once.
5. How phone numbers have to be written: ${Object.values(FORMS).slice(0, 3).join(", ")} or \
${FORMS.international_with_plus}.
6. Where you look for the number that we show: From, P-Asserted-Identity or Remote-Party-ID.
7. Whether our address (From) needs a certain name or domain.
8. All phone numbers of this service, and the street address that emergency services (000) see for \
each of them.

Please also set a limit on your side for what our calls can cost in a day, and stop calls to other \
countries and to premium numbers.
`;
}

/** How a provider can know that it is us who calls. */
export const KNOWS_US = {
  address: "By our address",
  password: "By a user name and a password",
};

/**
 * What somebody types about a line. All of it is text until it is sent. The password is not in
 * here, because this stays in the tab while other pages are open.
 */
export interface LineForm {
  name: string;
  office: string;
  server: string;
  /** Empty: somebody still has to choose it. */
  knows_us: keyof typeof KNOWS_US | "";
  user: string;
  register: boolean;
  port: string;
  networks: string;
  inside: boolean;
  domain: string;
  from_user: string;
  shown_in: ShownIn;
  sends: NumberForm;
  calls: string;
  /** Null: as it is suggested. */
  minutes: string | null;
  main_number: string;
  area_code: string;
  /** As in a list of choices. */
  target: string;
  /** The number of an extension, or "nobody". Empty: somebody still has to decide it. */
  callback: string;
  all_minutes: string | null;
  one_minutes: string | null;
  allowed: NumberKind[];
}

export const NOBODY = "nobody";

export const EMPTY_LINE: LineForm = {
  name: "",
  office: "",
  server: "",
  knows_us: "",
  user: "",
  register: true,
  port: "",
  networks: "",
  inside: false,
  domain: "",
  from_user: "",
  shown_in: "asserted_identity",
  sends: "national",
  calls: "",
  minutes: null,
  main_number: "",
  area_code: "",
  target: "",
  callback: "",
  all_minutes: null,
  one_minutes: null,
  allowed: ["landline", "mobile"],
};

/** The form for a line that is there already. */
export function formOf(line: PhoneLine): LineForm {
  return {
    ...EMPTY_LINE,
    name: line.name,
    office: String(line.office),
    server: line.server,
    knows_us: line.sign_in === null ? "address" : "password",
    user: line.sign_in?.user ?? "",
    register: line.sign_in?.register ?? true,
    port: line.port === null ? "" : String(line.port),
    networks: line.networks.join("\n"),
    inside: line.inside,
    domain: line.domain ?? "",
    from_user: line.from_user ?? "",
    shown_in: line.shown_in,
    sends: line.sends,
    calls: String(line.calls),
    minutes: String(line.minutes_a_day),
    main_number: line.main_number,
  };
}

const orNull = (text: string): string | null => text.trim() || null;

/**
 * Whether the server would refuse this without a password. It never gives one that is saved to
 * another server, where somebody could read it.
 */
export function needsPassword(form: LineForm, line: PhoneLine | null): boolean {
  if (form.knows_us !== "password") return false;
  const saved = line?.sign_in ?? null;
  if (line === null || saved === null) return true;
  const isOtherServer = form.server.trim().toLowerCase() !== line.server.toLowerCase();
  const isOtherUser = form.user.trim() !== saved.user;
  return isOtherServer || (isOtherUser && saved.password === "unreadable");
}

/** The password as it was typed: a space can be a part of it. */
function signInOf({ knows_us, user, register }: LineForm, password: string): SignInSettings | null {
  if (knows_us !== "password") return null;
  return { user: user.trim(), register, ...(password !== "" && { password }) };
}

/** What can be changed later, without what only its own dialogs change. */
export function settingsIn(form: LineForm, password: string): Omit<LineSettings, "main_number"> {
  const port = orNull(form.port);
  return {
    office: Number(form.office),
    server: form.server.trim(),
    port: port === null ? null : Number(port),
    networks: networksIn(form.networks),
    inside: form.inside,
    domain: orNull(form.domain),
    from_user: orNull(form.from_user),
    sign_in: signInOf(form, password),
    shown_in: form.shown_in,
    sends: form.sends,
    calls: Number(form.calls),
    minutes_a_day: Number(form.minutes),
  };
}

/** Whether somebody has to say the area code of the office. */
export function needsAreaCode(form: LineForm, office: Office | undefined): boolean {
  return office?.area_code === null && form.main_number !== "" && !saysAreaCode(form.main_number);
}

/** What is sent to add a line. The first one brings the limits for the whole site. */
export function newLine(
  form: LineForm,
  password: string,
  isFirst: boolean,
  asksAreaCode: boolean,
): NewLine {
  return {
    ...settingsIn(form, password),
    name: form.name.trim(),
    main_number: form.main_number.trim(),
    target: fromChoice(form.target) ?? { kind: "not_in_use" },
    callback: form.callback === NOBODY ? null : form.callback,
    ...(asksAreaCode && { area_code: form.area_code }),
    ...(isFirst && {
      limits: {
        minutes_a_day: Number(form.all_minutes),
        extension_minutes_a_day: Number(form.one_minutes),
        allowed: form.allowed,
      },
    }),
  };
}

export const KNOWN = "How the provider knows us";

/** The names of fields as they stand in the record and before a confirmation. */
export const FIELDS: Record<string, string> = {
  area_code: "Area code",
  office: "Office",
  phone_networks: "Networks of the phones there",
  desk_phones: "Desk phones",
  office_of_phones: "Where they stand",
  server: "Server of the provider",
  sign_in: "Signs in with a user name and a password",
  user: "User name",
  password: "Password",
  register: "Tells the provider where we are",
  port: "Port of the provider",
  networks: "Addresses of the provider",
  inside: "Box of the provider in the office",
  domain: "Domain in our address",
  from_user: "Name in our address",
  shown_in: "Where our number is shown",
  sends: "How numbers are written",
  main_number: "Main number",
  calls: "Calls at once",
  minutes_a_day: "Minutes a day on this line",
  callback: "Rung when emergency services call back",
  emergency_offices: "Offices with somebody who is rung then",
  line: "Line",
  target: "Where calls to the main number go",
  numbers: "Numbers",
  order: "Order of the lines",
  site_minutes_a_day: "Minutes a day for all calls to the outside",
  extension_minutes_a_day: "Minutes a day for one extension",
  allowed: "Kinds of numbers that can be called",
  shows: "Number that people see who are called",
  own_minutes_a_day: "Minutes a day for calls to the outside",
  page_address: "Address of the pages",
  connection: "Connection of another system",
  rights: "What it may do",
  number_range: "Extension numbers that it can give out",
  comes_from: "Networks that its requests come from",
  old_secret: "The secret that it had",
};

/** One field of a line, as people read it. */
export function inWords(field: string, value: unknown, offices: Office[]): string {
  if (value === null || value === undefined || value === "") return "nothing";
  switch (field) {
    case "office":
      return apart(offices.find(({ id }) => id === value)?.name ?? `office ${value}`);
    case "networks":
      return Array.isArray(value) ? value.join(", ") : String(value);
    case "inside":
    case "register":
      return value ? "yes" : "no";
    case "shown_in":
      return SHOWN_IN[value as ShownIn] ?? String(value);
    case "sends":
      return `such as ${FORMS[value as NumberForm] ?? value}`;
    case "calls":
    case "minutes_a_day":
      return count(Number(value));
    default:
      return String(value);
  }
}

export interface Difference {
  name: string;
  from: string;
  to: string;
}

type Changeable = Omit<LineSettings, "main_number">;

/** What is about to change, for whoever has to confirm it. The password is not in it. */
export function differences(
  changed: Partial<Changeable>,
  before: Changeable,
  offices: Office[],
): Difference[] {
  return Object.entries(changed).flatMap(([field, value]) => {
    if (field === "sign_in") return signInDifferences(changed.sign_in ?? null, before.sign_in);
    const from = inWords(field, before[field as keyof Changeable], offices);
    return [{ name: FIELDS[field] ?? field, from, to: inWords(field, value, offices) }];
  });
}

function signInDifferences(
  now: SignInSettings | null,
  before: SignInSettings | null,
): Difference[] {
  const how = (sign_in: object | null) => KNOWS_US[sign_in === null ? "address" : "password"];
  const all: Difference[] = [];
  const add = (field: string, from: string, to: string) => {
    if (from !== to) all.push({ name: FIELDS[field] ?? field, from, to });
  };
  add(KNOWN, how(before), how(now));
  if (now === null) return all;
  add("user", before?.user ?? "nothing", now.user);
  if (now.password !== undefined) {
    add("password", before === null ? "nothing" : "the one that is saved", "the one you entered");
  }
  const isTold = (sign_in: SignInSettings | null) => inWords("register", sign_in?.register, []);
  add("register", isTold(before), isTold(now));
  return all;
}

/** What the record says about one field, in the words of these pages. */
export function recorded(field: string, value: string | null): string {
  if (value === null) return "nothing";
  if (field === "main_number" || field === "shows") return shownNumber(value);
  if (field === "shown_in" || field === "sends") return inWords(field, value, []);
  const isAmount = /^[0-9]+$/.test(value) && field.endsWith("minutes_a_day");
  return isAmount ? count(Number(value)) : value;
}

/** The lines of an office but one. Without any, calls to 000 from there have no line of its own. */
export function othersOf({ id, office }: PhoneLine, { items }: LineList): PhoneLine[] {
  return items.filter((line) => line.office === office && line.id !== id);
}

/** The error if it is about this field of a request, which then shows it. */
export function errorAt(error: unknown, field: string): unknown {
  return error instanceof ApiError && error.details.field === field ? error : null;
}

/** The error, if it is about none of these fields. */
export function errorElsewhere(error: unknown, fields: string[]): unknown {
  return fields.some((field) => errorAt(error, field) !== null) ? null : error;
}

/** Says with an error about one of several what that one was, because its place helps nobody. */
export async function naming<T>(
  field: "networks" | "numbers" | "numbers.number",
  sent: string[],
  answer: Promise<T>,
): Promise<T> {
  try {
    return await answer;
  } catch (error) {
    if (!(error instanceof ApiError) || error.details.field !== field) throw error;
    const value = sent[Number(error.details.at)];
    if (value === undefined) throw error;
    const details = { ...error.details, value };
    throw new ApiError(error.code, error.message, error.status, error.retryAfter, details);
  }
}
