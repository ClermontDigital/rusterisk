// Every request to the server goes through here.

import { learnServerTime } from "./clock.ts";

export type Platform = "ios" | "android";

export interface Device {
  username: string;
  kind: "desk" | "mobile";
  name: string | null;
  platform: Platform | null;
  /** Where a desk phone stands, if somebody has said it. A server may not say. */
  office?: number | null;
  created_at: string;
}

export interface Extension {
  number: string;
  name: string;
  devices: Device[];
  /** The mailbox has so many new messages that there is little room for more. */
  nearly_full: boolean;
  /** How long its phones ring. A server may not say. */
  seconds?: number;
  /** Where a call goes that nobody has taken by then. Null: it ends. */
  next?: Target | null;
  /** What people see whom it calls. Null: the main number of the line. */
  shows?: string | null;
  /** For calls to the outside in 24 hours. Null: as many as everybody. 0: nobody can be called. */
  minutes_a_day?: number | null;
}

/** Where a call goes. */
export type Target = { kind: "extension"; extension: string } | { kind: "group"; group: number };

/** Extensions that ring together. */
export interface Group {
  id: number;
  name: string;
  /** Null: nobody can dial it. */
  number: string | null;
  members: string[];
  seconds: number;
  next: Target | null;
}

export interface NewGroup extends Applied {
  id: number;
}

export interface Message {
  id: string;
  left_at: string;
  seconds: number;
  /** No number when the caller hid it, and a name only for our own phones. */
  from: { number: string | null; name: string | null };
  heard: boolean;
  /** A day in the time zone of the site, such as "2027-03-24". */
  delete_on: string;
}

export interface VoicemailSettings {
  on: boolean;
  mail_to: string | null;
  mail_recording: boolean;
  mail_link: boolean;
}

export interface Voicemail extends VoicemailSettings {
  mail_confirmed: boolean;
  nearly_full: boolean;
  /** Whether the site lets people who sign in here play messages. A server may not say. */
  can_play?: boolean;
  messages: Message[];
}

/** What someone with a link from a mail may see. */
export interface LinkedMessage {
  extension: { number: string; name: string };
  message: Message;
  expires_at: string;
}

/** What a desk phone signs in with. The server cannot show the password again. */
export interface PhoneLogin {
  username: string;
  password: string;
  realm: string;
}

export interface Applied {
  applied: boolean;
}

export interface NewPhone extends Applied {
  device: PhoneLogin;
}

export interface NewExtension extends NewPhone {
  number: string;
  name: string;
}

export interface Pairing {
  code: string;
  expires_at: string;
}

export interface Status {
  engine: "connected" | "unreachable";
  /**
   * Why the server and the engine do not work together, also while they are connected. Null when
   * they do, and while nobody knows. A server may know more kinds than `notices.ts`.
   */
  engine_trouble: { kind: string; reason: string } | null;
  /** What the engine says about itself. Null while nobody knows. */
  engine_status: {
    version: string;
    /** Whether apps can connect to it. */
    takes_apps?: boolean;
    /**
     * How many phones are in ordinary calls, and how many are in calls to emergency services. A
     * call on a phone line counts as one more. Nobody is on the phone only when both are 0.
     */
    legs: number;
    emergency_legs: number;
    /** How many are signed in. */
    phones: number;
    warnings: string[];
  } | null;
  /** What a call to emergency services would find, for each office. Null while nobody knows. */
  emergency: OfficeEmergency[] | null;
  pending_changes: boolean;
  pending: Pending | null;
  /** The engine has failed with the last change, and uses something older. */
  set_aside: SetAside | null;
  /** The database is older than what the engine knows. No page can end this. */
  older_copy: { since: string } | null;
  /** Phones that are signed in although they were removed. Null while nobody knows. */
  removed_phones: { username: string; extension: string | null }[] | null;
  /** Desk phones whose password is used at two addresses. Null while nobody knows. */
  second_places?: SecondPlace[] | null;
  /** Whether the server can save what the engine writes down about calls. */
  journal: "ready" | "failing";
  /** What wakes iPhones, and what wakes Android phones. */
  push: { apns: ServiceState; fcm: ServiceState };
  mail: ServiceState;
  voicemail: { state: "ready" | "full" | "unreadable" | "off"; bytes: number; limit: number };
  /** How much of the disk with the server's data is free. Null if nobody can say. */
  disk?: { free_percent: number | null };
  /** Lines whose password the server cannot read any more. Null while nobody knows. */
  line_password?: { id: number; name: string }[] | null;
  /** Lines whose extension for calls back from emergency services has no phone. */
  callback_without_phone?: { id: number; name: string; extension: string }[] | null;
  /** Settings of the server that are not valid, so that it works as if they were not there. */
  ignored_settings: string[];
  /** What the engine was not told, because it is not right. A row is such as "extension 101". */
  problems: Problem[];
}

export interface SecondPlace {
  username: string;
  extension: string;
  /** Where it signed in last. The two addresses take turns. */
  address: string;
  also_at: string;
}

export interface Pending {
  since: string;
  reason: string;
  /** The engine does not use the change yet, or uses it and only does not have it on its disk. */
  state: "not_applied" | "not_saved";
}

export interface Problem {
  row: string;
  rule: string;
}

export interface OfficeEmergency {
  office: number;
  /** Null if the engine has an office that the server does not know. A server may not say. */
  name?: string | null;
  /** One of its own lines answers, only one of another office does, none does, or none is set. */
  state: "line_answers" | "other_office" | "no_line_answers" | "no_route";
  /** Whether nothing is missing on the line that a call for help takes first. */
  ready: boolean;
}

export interface SetAside {
  since: string;
  /** What was set before, or only what a call to emergency services needs. */
  in_use: "previous" | "emergency_only";
  /** When the server tries again. Null when that is left to the engine. */
  again_at: string | null;
}

export type ServiceState = "ready" | "not_configured" | "failing";

export type SessionState =
  | { state: "setup" }
  | { state: "signed_out" }
  /** The server has a problem that keeps everyone from signing in. */
  | { state: "off" }
  | { state: "signed_in"; account: { name: string }; expires_at: string };

export interface Account {
  name: string;
  created_at: string;
  last_sign_in_at: string | null;
}

export interface Invitation {
  setup_code: string;
  expires_at: string;
}

/** An authenticator that is being added, and does not count until it has shown a code. */
export interface Enrolment {
  enrolment: string;
  totp_secret: string;
  totp_url: string;
}

export interface RecoveryCodes {
  recovery_codes: string[];
}

/** A call to emergency services, or an attempt to make one. */
export interface EmergencyCall {
  /** Null when nobody can say when it was. */
  at: string | null;
  /** How many calls have no entry of their own, and for how many of those a line was tried. */
  more: number;
  more_tried: number;
  /**
   * How many answered calls had the entry left out that says so. They are no part of `more`, and
   * some can be missing. A server may not say.
   */
  more_connected?: number;
}

export interface AuditEntry {
  id: number;
  /** When it was written down. A call can have been up to 20 minutes before that. */
  at: string;
  /** Whether that is later than it can be, by the server's clock. A server may not say. */
  clock_wrong?: boolean;
  refused: boolean;
  action: string;
  who: { kind: string; name: string | null };
  address: string | null;
  extension: string | null;
  device: string | null;
  account: string | null;
  /** The name that it had then, and its ID. */
  office?: string | null;
  office_id?: number | null;
  /** The same for a group. */
  group?: string | null;
  group_id?: number | null;
  /** For hours. */
  hours?: string | null;
  hours_id?: number | null;
  /** And for a line. */
  line?: string | null;
  line_id?: number | null;
  /** Five of our numbers at most, and how many more there are. */
  numbers?: string | null;
  /** Null unless this is a change that somebody has confirmed with their password. */
  changes?: { what: string; from: string | null; to: string | null }[] | null;
  number: string | null;
  /** Null for all that is not about such a call, and when the server knows no more about one. */
  call?: EmergencyCall | null;
}

/** A place with phones. */
export interface Office {
  id: number;
  name: string;
  /** Null while nobody has said it. */
  area_code: string | null;
  /** Phones that call from there are in this office. */
  networks: string[];
  /** Its phone lines, in the order in which calls try them. */
  lines: number[];
  /** How many are said to stand here. */
  desk_phones: number;
}

/** What of an office needs a confirmation. */
export type OfficeSettings = Pick<Office, "area_code" | "networks">;

/** Whether the engine uses lines. Null while nobody knows. */
export type LinesState = "used" | "not_used_yet" | null;

/** The answer to a change that is about lines. */
export interface LinesApplied extends Applied {
  lines: LinesState;
}

/** Where calls to one of our numbers in the public network go. */
export type NumberTarget =
  Target | { kind: "messages"; extension: string } | { kind: "closed" } | { kind: "not_in_use" };

/** Where calls go while these hours are closed. */
export interface WhenClosed {
  hours: number;
  target: NumberTarget;
}

/** A number of ours in the public network. */
export interface OurNumber {
  number: string;
  name: string | null;
  /** The ID of its line. */
  line: number;
  /** Whether it is what people see who are called over its line. */
  is_main: boolean;
  target: NumberTarget;
  /** Null: calls always go the same way. */
  when_closed?: WhenClosed | null;
  /** The extensions that show it to people whom they call. */
  shown_by?: string[];
}

export interface NewNumbers {
  line: number;
  numbers: {
    number: string;
    name: string | null;
    target: NumberTarget;
    when_closed: WhenClosed | null;
  }[];
}

export type DayName =
  "monday" | "tuesday" | "wednesday" | "thursday" | "friday" | "saturday" | "sunday";

/** Such as "08:30" to "17:00". A day can end with "24:00". */
export interface Opening {
  from: string;
  to: string;
}

/** When somebody is there. */
export interface HoursPlan {
  name: string;
  /** Null: the one of the site. */
  zone: string | null;
  week: (Opening & { day: DayName })[];
  /** Each of these counts in place of the day of the week. */
  special: { date: string; name: string | null; open: Opening[] }[];
}

export interface Hours extends HoursPlan {
  id: number;
  /** At the moment of the answer. */
  is_open: boolean;
}

export interface HoursList {
  /** The time zone of the site. */
  zone: string;
  items: Hours[];
}

/** Where a provider looks for the number that we show. */
export type ShownIn = "nowhere" | "from" | "asserted_identity" | "remote_party_id";

/** How a provider wants numbers to be written. */
export type NumberForm =
  "national" | "national_without_zero" | "international" | "international_with_plus";

/** What people can call. The last two are 13 and 1300, and 1800. */
export type NumberKind = "landline" | "mobile" | "shared" | "free";

/** What a line signs in with. Nobody can ask the server for the password. */
export interface LineSignIn {
  user: string;
  /** Whether the provider is told where this phone system is. */
  register: boolean;
  /** "unreadable": somebody has to enter it again. */
  password: "set" | "unreadable";
  password_since: string;
}

/** The same on its way to the server. Without a password, the one that is saved stays. */
export interface SignInSettings {
  user: string;
  register: boolean;
  password?: string;
}

/** What of a line can be changed with a confirmation. */
export interface LineSettings {
  office: number;
  server: string;
  /** Null: the name server of the provider says which. */
  port: number | null;
  networks: string[];
  /** Whether the provider is reached through a network of the office. */
  inside: boolean;
  domain: string | null;
  from_user: string | null;
  /** Null: the provider knows us by our address. */
  sign_in: SignInSettings | null;
  shown_in: ShownIn;
  sends: NumberForm;
  /** How many it takes at once. */
  calls: number;
  minutes_a_day: number;
  main_number: string;
}

/** What the call engine says of a line. */
export interface LineNow {
  /** When its state became this one. */
  since: string;
  calls: number;
  /** In the last 24 hours. */
  minutes: number;
  /** Where the provider sees us, if it says so. */
  seen_at: string | null;
  seen_port: number | null;
  signed_in_elsewhere: boolean;
  /** It does not sign in, because this machine may be a copy. */
  held_back: boolean;
  why_failed: string | null;
  /** Addresses that the provider uses and that are not in its networks. */
  unlisted: string[];
  /** Numbers that were called on it and are none of ours. */
  unknown: string[];
}

/** What somebody says who has tried a line with a call to a mobile phone. */
export interface Tried {
  both_heard: boolean;
  number_shown: boolean;
  address_right: boolean;
}

/** A line to a phone provider. */
export interface PhoneLine extends Omit<LineSettings, "sign_in"> {
  id: number;
  /** Counted from 1. */
  place: number;
  name: string;
  /** The port of this machine that is only for this line. */
  our_port: number;
  sign_in: LineSignIn | null;
  target: NumberTarget;
  /** Which extension is rung when emergency services call back, besides the phone that called. */
  callback: string | null;
  /** Null while nobody knows. */
  state: "not_used_yet" | "ready" | "sign_in_failed" | "no_reply" | "no_address" | null;
  /** Null while nobody knows, and as long as no line is used. */
  now: LineNow | null;
  /** Who has tried it as it is. The name is empty if it was nobody with an account. */
  proof: { at: string; by: string } | null;
  /** Why calls to emergency services over it are not certain. A server may know more reasons. */
  emergency_missing: string[];
}

export interface LineList {
  lines: LinesState;
  /** Settings of the machine without which nothing can be added that can cost money. */
  settings_missing: string[];
  most_minutes_a_day: number | null;
  /** The address of this phone system, as a provider sees it. */
  our_address: string | null;
  /** The port that the next line gets. Null: there is no room for one. */
  next_port: number | null;
  /** By all calls to the outside in the last 24 hours. Null while nobody knows. */
  minutes_used: number | null;
  items: PhoneLine[];
}

/** What people can call, and for how long in 24 hours. */
export interface Limits {
  minutes_a_day: number;
  extension_minutes_a_day: number;
  allowed: NumberKind[];
}

export interface NewLine extends LineSettings {
  name: string;
  /** Only if the office has none yet, and the main number does not say it. */
  area_code?: string;
  target: NumberTarget;
  callback: string | null;
  /** With the first line, and with no other. */
  limits?: Limits;
}

/** Said with a change that takes the last route for calls to 000 away from an office. */
export interface Without {
  without_emergency?: boolean;
}

export interface AddedOffice extends LinesApplied {
  id: number;
}

export interface AddedLine extends LinesApplied {
  id: number;
  our_port: number;
}

/** Which entries of the record: these, or all. */
export type Only = "emergencies" | null;

export interface AuditPage {
  entries: AuditEntry[];
  more: boolean;
}

export type SecondFactor = { totp: string } | { recovery_code: string };

export type Confirmation = { password: string } & SecondFactor;

/** Why something did not work. `code` is the server's, or one of the first two below. */
export class ApiError extends Error {
  readonly code: string;
  readonly status: number;
  /** Seconds to wait, when the server asks for that. */
  readonly retryAfter: number | null;
  /** What else the server says about it, such as which field is wrong. */
  readonly details: Record<string, unknown>;

  constructor(
    code: string,
    message: string,
    status = 0,
    retryAfter: number | null = null,
    details: Record<string, unknown> = {},
  ) {
    super(message);
    this.name = "ApiError";
    this.code = code;
    this.status = status;
    this.retryAfter = retryAfter;
    this.details = details;
  }
}

/** No answer, or one from something in between, such as a proxy. */
export const UNREACHABLE = "unreachable";
/** An answer that this page does not understand. */
export const UNEXPECTED = "unexpected";
/** Too many requests at once. The server has not begun with one that it refuses for this. */
export const BUSY = "too_many_requests";
/** The same for a change, after the last time that it was asked for. */
export const NOT_BEGUN = "not_begun";

/** How long a request waits in all for a busy server. With more, the status would count as late. */
const PATIENCE = 2_000;

const TIMEOUT = 30_000;
/**
 * Whoever looks at a page must not wait long to hear that nobody knows how things are. A little
 * more than the 5 seconds that the server waits while another program holds its database.
 */
const STATUS_TIMEOUT = 6_000;
/** A message can be 3 minutes long, which is 3 MB, and not every phone has a good connection. */
const RECORDING_TIMEOUT = 120_000;

/** Changes that are on their way. */
let underWay = 0;
/** Changes whose answer was lost, until the page has loaded what shows how they ended. */
let lost: { shownBy: string | undefined }[] = [];

/**
 * Whether the page knows how every change ended. Only then may it say that something was not done.
 * Nothing shows whether a new password counts, so after a lost answer that is not known for good.
 */
export function knowsAllEndings(): boolean {
  return underWay === 0 && lost.length === 0;
}

/** The server says no with these, although the status is 5xx. With the last two it is shut. */
const CLEAR = ["sign_in_off", "mail_failed", "database_held", "update_on_trial", "data_waits"];

/** Whether the server itself said no. After any other error, a change may have been made. */
export function isRefusal(error: unknown): error is ApiError {
  if (!(error instanceof ApiError) || error.code === UNEXPECTED) return false;
  return (error.status >= 400 && error.status < 500) || CLEAR.includes(error.code);
}

let whenSignedOut: () => void = () => {};

/** Called when the server says that nobody is signed in any more. */
export function onSignedOut(listener: () => void): void {
  whenSignedOut = listener;
}

const whenChangeFailed = new Set<() => void>();

/**
 * Called when a change did not work, or when nobody knows because the answer was lost. What a page
 * shows may be wrong then. The answer stops the calls.
 */
export function onFailedChange(listener: () => void): () => void {
  whenChangeFailed.add(listener);
  return () => {
    whenChangeFailed.delete(listener);
  };
}

interface Options {
  body?: object;
  /** The page asks by itself, so this must not keep a session going. */
  background?: boolean;
  signal?: AbortSignal | undefined;
  /** Goes on when the page is closed, and has nothing to say about who is signed in. */
  parting?: boolean;
  /** For a change: what has to be loaded to see how it ended. Without it, no page shows that. */
  shownBy?: string;
  /** The answer is for the page itself, and people do not see it. */
  unseen?: boolean;
  /** From a link in a mail. It counts instead of the session, which is then not sent. */
  key?: string;
  /**
   * The answer is sound and not JSON. It is fetched and not played from its address, because only a
   * request can carry a key, and only a request can keep it out of the browser's cache.
   */
  recording?: boolean;
  /** Milliseconds, when the answer is worth nothing for as long as others. */
  limit?: number;
}

async function request<T>(method: string, path: string, options: Options = {}): Promise<T> {
  // Signing in and out is nothing that people have to look for afterwards.
  const isWork = path !== "session" && !options.parting;
  try {
    if (method !== "GET") return await (isWork ? change : send)<T>(method, path, options);
    return await (options.unseen ? send : load)<T>(method, path, options);
  } catch (error) {
    // Only now, when it is known how a change ended that was refused for this reason.
    const isSignedOut = error instanceof ApiError && error.status === 401;
    if (isSignedOut && !options.parting) whenSignedOut();
    if (method !== "GET") for (const listener of whenChangeFailed) listener();
    throw error;
  }
}

async function load<T>(method: string, path: string, options: Options): Promise<T> {
  // What was lost after this was asked for may not be in the answer.
  const before = lost;
  const answer = await send<T>(method, path, options);
  lost = lost.filter((change) => change.shownBy !== path || !before.includes(change));
  return answer;
}

async function change<T>(method: string, path: string, options: Options): Promise<T> {
  underWay += 1;
  try {
    return await send<T>(method, path, options);
  } catch (error) {
    if (!isRefusal(error)) lost = [...lost, { shownBy: options.shownBy }];
    throw error;
  } finally {
    underWay -= 1;
  }
}

/** Nobody has to hear that the server was busy for a moment. A change can be sent again as well. */
async function send<T>(
  method: string,
  path: string,
  options: Options,
  patience = PATIENCE,
): Promise<T> {
  let wait: number;
  try {
    return await sendOnce<T>(method, path, options);
  } catch (error) {
    if (!(error instanceof ApiError) || error.code !== BUSY) throw error;
    wait = Math.max(1, error.retryAfter ?? 1) * 1000;
    if (wait > patience) {
      if (method === "GET") throw error;
      throw new ApiError(NOT_BEGUN, error.message, error.status, error.retryAfter);
    }
  }
  await new Promise((resolve) => setTimeout(resolve, wait));
  return send<T>(method, path, options, patience - wait);
}

async function sendOnce<T>(method: string, path: string, options: Options): Promise<T> {
  const headers: Record<string, string> = {};
  // Changes need it even without a body: it keeps other sites from sending them.
  if (method !== "GET") headers["Content-Type"] = "application/json";
  if (options.background) headers["X-Rusterisk-Background"] = "1";
  if (options.key !== undefined) headers.Authorization = `Bearer ${options.key}`;
  const usual = options.recording ? RECORDING_TIMEOUT : TIMEOUT;
  const timeout = AbortSignal.timeout(options.limit ?? usual);
  const init: RequestInit = {
    method,
    headers,
    cache: "no-store",
    credentials: options.key === undefined ? "same-origin" : "omit",
    redirect: "error",
    keepalive: options.parting === true,
    signal: options.signal ? either(options.signal, timeout) : timeout,
  };
  if (options.body) init.body = JSON.stringify(options.body);

  const sent = Date.now();
  try {
    const answer = await fetch(`/api/v1/${path}`, init);
    learnServerTime(answer.headers.get("Date"), sent, Date.now());
    if (answer.ok && options.recording) return (await answer.blob()) as T;
    if (answer.ok) return readJson<T>(answer.status, await answer.text());
    throw readError(answer.status, await answer.text(), answer.headers.get("Retry-After"));
  } catch (error) {
    if (options.signal?.aborted || error instanceof ApiError) throw error;
    throw new ApiError(UNREACHABLE, "The server did not answer.");
  }
}

/** A link from a mail can open on an old phone. Safari before 17.4 has to do without the limit. */
function either(signal: AbortSignal, timeout: AbortSignal): AbortSignal {
  return "any" in AbortSignal ? AbortSignal.any([signal, timeout]) : signal;
}

function readJson<T>(status: number, text: string): T {
  if (text === "") return undefined as T;
  try {
    return JSON.parse(text) as T;
  } catch {
    throw new ApiError(UNEXPECTED, "The server's answer makes no sense.", status);
  }
}

/** Reads the server's own errors, and gives the ones that a proxy makes a code as well. */
export function readError(status: number, text: string, retryAfter: string | null): ApiError {
  const seconds = Number.parseInt(retryAfter ?? "", 10);
  const wait = Number.isNaN(seconds) ? null : seconds;
  try {
    const { error } = JSON.parse(text) as { error: { code: unknown; message: unknown } };
    const { code, message, ...details } = error;
    if (typeof code === "string" && typeof message === "string") {
      return new ApiError(code, message, status, wait, details);
    }
  } catch {
    // Not from the server itself.
  }
  const code = status >= 502 && status <= 504 ? UNREACHABLE : UNEXPECTED;
  return new ApiError(code, `The answer was ${status}.`, status, wait);
}

/**
 * The server does not say which part was wrong. But a recovery code needs other advice than the
 * code from an authenticator, which someone who uses a recovery code may have lost.
 */
async function proving<T>(confirm: Confirmation, answer: Promise<T>): Promise<T> {
  try {
    return await answer;
  } catch (error) {
    const isWrong =
      error instanceof ApiError && ["sign_in_failed", "confirm_failed"].includes(error.code);
    if (!isWrong || !("recovery_code" in confirm)) throw error;
    throw new ApiError(`${error.code}_recovery`, error.message, error.status, error.retryAfter);
  }
}

const seg = encodeURIComponent;

/** Where the list of extensions and their phones is, and the voicemail of one of them. */
const LIST = "extensions";
const GROUPS = "groups";
const HOURS = "hours";
const LINES = "lines";
const LIMITS = "limits";
const NUMBERS = "numbers";
const OFFICES = "offices";
const voicemailOf = (number: string) => `extensions/${seg(number)}/voicemail`;

/**
 * A change that counts only with the password and a code. Without them the server looks whether it
 * could make it, and refuses with "confirm_needed" if so.
 */
function asked<T>(
  method: string,
  path: string,
  body: object,
  confirm: Confirmation | null,
  shownBy?: string,
): Promise<T> {
  const options = shownBy === undefined ? {} : { shownBy };
  if (confirm === null) return request<T>(method, path, { body, ...options });
  return proving(confirm, request<T>(method, path, { body: { ...body, confirm }, ...options }));
}

const SESSION_STATES = ["setup", "signed_out", "off", "signed_in"];

export const api = {
  session: async () => {
    const answer = await request<SessionState>("GET", "session", { background: true });
    // Everything else on the page depends on this one.
    if (SESSION_STATES.includes(answer?.state)) return answer;
    throw new ApiError(UNEXPECTED, "The server's answer makes no sense.");
  },
  signIn: async (name: string, confirm: Confirmation) => {
    await proving(confirm, request<void>("POST", "session", { body: { name, ...confirm } }));
    // Whoever signs in has been told what this page did not know.
    lost = [];
  },
  signOut: () => request<void>("DELETE", "session"),

  startSetup: (code: string, name: string, password: string) =>
    request<Enrolment>("POST", "setup/start", { body: { code, name, password } }),
  finishSetup: (enrolment: string, totp: string) =>
    request<RecoveryCodes>("POST", "setup/finish", { body: { enrolment, totp } }),

  status: (background: boolean, signal?: AbortSignal) =>
    request<Status>("GET", "status", { background, signal, limit: STATUS_TIMEOUT }),
  /** Gives the engine the change again that it has set aside. */
  tryAgain: () => request<Applied>("POST", "engine/try-again", { shownBy: "status" }),

  extensions: (background: boolean, signal?: AbortSignal) =>
    request<Extension[]>("GET", LIST, { background, signal }),
  /** The same, for the notices to find out which phones there are. */
  extensionsUnseen: (signal: AbortSignal) =>
    request<Extension[]>("GET", LIST, { background: true, unseen: true, signal }),
  /**
   * Without `minutes` it calls nobody outside. Null: as long as everybody. The office is where its
   * desk phone stands.
   */
  addExtension: (
    number: string,
    name: string,
    minutes: null | undefined,
    office: number | undefined,
    confirm: Confirmation | null,
  ) => {
    const body = { number, name, minutes_a_day: minutes, office };
    return asked<NewExtension>("POST", "extensions", body, confirm, LIST);
  },
  renameExtension: (number: string, name: string) =>
    request<Applied>("PATCH", `extensions/${seg(number)}`, { body: { name }, shownBy: LIST }),
  deleteExtension: (number: string) =>
    request<Applied>("DELETE", `extensions/${seg(number)}`, { shownBy: LIST }),
  addDeskPhone: (number: string, office: number | undefined, confirm: Confirmation | null) =>
    asked<NewPhone>("POST", `extensions/${seg(number)}/devices`, { office }, confirm, LIST),
  offerPairing: (number: string, confirm: Confirmation | null) =>
    asked<Pairing>("POST", `extensions/${seg(number)}/pairing`, {}, confirm),
  /** A phone may have used the code meanwhile. The answer is "not_found" then. */
  cancelPairing: (number: string, code: string, parting = false) =>
    request<void>("DELETE", `extensions/${seg(number)}/pairing`, { body: { code }, parting }),
  removePhone: (username: string) =>
    request<Applied>("DELETE", `devices/${seg(username)}`, { shownBy: LIST }),
  newPerson: (number: string, name: string, confirm: Confirmation | null) =>
    asked<Applied>("POST", `extensions/${seg(number)}/new-person`, { name }, confirm, LIST),

  changeUnanswered: (number: string, seconds: number, next: Target | null) =>
    request<Applied>("PUT", `extensions/${seg(number)}/unanswered`, {
      body: { seconds, next },
      shownBy: LIST,
    }),
  changeOutside: (
    number: string,
    to: { shows: string | null; minutes_a_day: number | null },
    confirm: Confirmation | null,
  ) => asked<LinesApplied>("PUT", `extensions/${seg(number)}/outside`, to, confirm, LIST),

  groups: (background: boolean, signal?: AbortSignal) =>
    request<Group[]>("GET", GROUPS, { background, signal }),
  addGroup: (group: Omit<Group, "id">) =>
    request<NewGroup>("POST", GROUPS, { body: group, shownBy: GROUPS }),
  changeGroup: (id: number, change: Partial<Omit<Group, "id">>) =>
    request<Applied>("PATCH", `${GROUPS}/${id}`, { body: change, shownBy: GROUPS }),
  removeGroup: (id: number) => request<Applied>("DELETE", `${GROUPS}/${id}`, { shownBy: GROUPS }),

  lines: (background: boolean, signal?: AbortSignal) =>
    request<LineList>("GET", LINES, { background, signal }),
  addLine: (line: NewLine, confirm: Confirmation | null) =>
    asked<AddedLine>("POST", LINES, line, confirm, LINES),
  changeLine: (id: number, change: Partial<LineSettings> & Without, confirm: Confirmation | null) =>
    asked<LinesApplied>("PATCH", `${LINES}/${id}`, change, confirm, LINES),
  removeLine: (id: number, without: Without, confirm: Confirmation | null) =>
    asked<LinesApplied>("DELETE", `${LINES}/${id}`, without, confirm, LINES),
  setCallback: (id: number, callback: string, confirm: Confirmation | null) =>
    asked<LinesApplied>("PUT", `${LINES}/${id}/emergency`, { callback }, confirm, LINES),
  removeCallback: (id: number, without: Without, confirm: Confirmation | null) =>
    asked<LinesApplied>("DELETE", `${LINES}/${id}/emergency`, without, confirm, LINES),
  proveLine: (id: number, tried: Tried, confirm: Confirmation | null) =>
    asked<LinesApplied>("PUT", `${LINES}/${id}/proof`, tried, confirm, LINES),
  takeBackProof: (id: number) =>
    request<LinesApplied>("DELETE", `${LINES}/${id}/proof`, { shownBy: LINES }),
  orderLines: (lines: number[], confirm: Confirmation | null) =>
    asked<LinesApplied>("PUT", `${LINES}/order`, { lines }, confirm, LINES),
  renameLine: (id: number, name: string) =>
    request<Applied>("PUT", `${LINES}/${id}/name`, { body: { name }, shownBy: LINES }),
  /** Null until there is a line. */
  limits: (background: boolean, signal?: AbortSignal) =>
    request<Limits | null>("GET", LIMITS, { background, signal }),
  changeLimits: (limits: Limits, confirm: Confirmation | null) =>
    asked<LinesApplied>("PUT", LIMITS, limits, confirm, LIMITS),

  numbers: (background: boolean, signal?: AbortSignal) =>
    request<OurNumber[]>("GET", NUMBERS, { background, signal }),
  addNumbers: (numbers: NewNumbers, confirm: Confirmation | null) =>
    asked<LinesApplied>("POST", NUMBERS, numbers, confirm, NUMBERS),
  changeNumbers: (
    numbers: string[],
    change: { line?: number; target?: NumberTarget; when_closed?: WhenClosed | null },
    confirm: Confirmation | null,
  ) => asked<LinesApplied>("PATCH", NUMBERS, { numbers, ...change }, confirm, NUMBERS),
  removeNumbers: (numbers: string[], confirm: Confirmation | null) =>
    asked<LinesApplied>("DELETE", NUMBERS, { numbers }, confirm, NUMBERS),
  nameNumber: (number: string, name: string | null) =>
    request<Applied>("PUT", `${NUMBERS}/${seg(number)}/name`, { body: { name }, shownBy: NUMBERS }),

  hours: (background: boolean, signal?: AbortSignal) =>
    request<HoursList>("GET", HOURS, { background, signal }),
  addHours: (plan: HoursPlan) => request<NewGroup>("POST", HOURS, { body: plan, shownBy: HOURS }),
  changeHours: (id: number, plan: HoursPlan) =>
    request<Applied>("PUT", `${HOURS}/${id}`, { body: plan, shownBy: HOURS }),
  removeHours: (id: number) => request<Applied>("DELETE", `${HOURS}/${id}`, { shownBy: HOURS }),

  offices: (background: boolean, signal?: AbortSignal) =>
    request<Office[]>("GET", OFFICES, { background, signal }),
  addOffice: (office: OfficeSettings & { name: string }, confirm: Confirmation | null) =>
    asked<AddedOffice>("POST", OFFICES, office, confirm, OFFICES),
  changeOffice: (id: number, change: Partial<OfficeSettings>, confirm: Confirmation | null) =>
    asked<LinesApplied>("PATCH", `${OFFICES}/${id}`, change, confirm, OFFICES),
  removeOffice: (id: number, confirm: Confirmation | null) =>
    asked<LinesApplied>("DELETE", `${OFFICES}/${id}`, {}, confirm, OFFICES),
  /** Null: nobody knows where they stand. */
  placeDeskPhones: (office: number | null, phones: string[], confirm: Confirmation | null) =>
    asked<LinesApplied>("PUT", "desk-phones/office", { office, phones }, confirm, LIST),
  renameOffice: (id: number, name: string) =>
    request<Applied>("PUT", `${OFFICES}/${id}/name`, { body: { name }, shownBy: OFFICES }),

  voicemail: (number: string, background: boolean, signal?: AbortSignal) =>
    request<Voicemail>("GET", voicemailOf(number), { background, signal }),
  changeVoicemail: (number: string, change: Partial<VoicemailSettings>) =>
    request<Applied>("PATCH", voicemailOf(number), {
      body: change,
      shownBy: voicemailOf(number),
    }),
  sendTestMail: (number: string) => request<void>("POST", `${voicemailOf(number)}/test-mail`),
  recording: (id: string, signal: AbortSignal) =>
    request<Blob>("GET", `voicemail/${seg(id)}/audio`, { recording: true, signal }),
  markHeard: (number: string, id: string) =>
    request<void>("PUT", `voicemail/${seg(id)}/heard`, { shownBy: voicemailOf(number) }),
  deleteMessage: (number: string, id: string) =>
    request<void>("DELETE", `voicemail/${seg(id)}`, { shownBy: voicemailOf(number) }),

  /** The newest entries, or the newest of those before one. */
  audit: (only: Only, before: number | null, background = false, signal?: AbortSignal) => {
    const query = new URLSearchParams();
    if (only !== null) query.set("only", only);
    if (before !== null) query.set("before", String(before));
    const path = String(query) === "" ? "audit" : `audit?${query}`;
    return request<AuditPage>("GET", path, { background, signal });
  },

  accounts: (background: boolean, signal?: AbortSignal) =>
    request<Account[]>("GET", "accounts", { background, signal }),
  invite: (confirm: Confirmation) =>
    proving(confirm, request<Invitation>("POST", "accounts", { body: { confirm } })),
  removeAccount: (name: string, confirm: Confirmation) =>
    proving(confirm, request<void>("DELETE", `accounts/${seg(name)}`, { body: { confirm } })),
  changePassword: (new_password: string, confirm: Confirmation) =>
    proving(confirm, request<void>("PUT", "account/password", { body: { new_password, confirm } })),
  startAuthenticator: (confirm: Confirmation) =>
    proving(
      confirm,
      request<Enrolment>("POST", "account/authenticator/start", { body: { confirm } }),
    ),
  finishAuthenticator: (enrolment: string, totp: string) =>
    request<RecoveryCodes>("POST", "account/authenticator/finish", { body: { enrolment, totp } }),
};

/**
 * For someone who has a link from a mail, and often no account. Whether anyone is signed in here
 * makes no difference to these, and they say nothing about it.
 */
export const linkApi = {
  message: (key: string, signal?: AbortSignal) =>
    send<LinkedMessage>("GET", "voicemail-link", { key, signal }),
  recording: (key: string, signal: AbortSignal) =>
    send<Blob>("GET", "voicemail-link/audio", { key, recording: true, signal }),
  markHeard: (key: string) => send<void>("PUT", "voicemail-link/heard", { key }),
  /** Mails a new link for the same message. This works with one that has expired. */
  renew: (key: string) => send<void>("POST", "voicemail-link/renew", { key }),
  confirmAddress: (key: string) => send<void>("POST", "voicemail-link/confirm", { key }),
};
