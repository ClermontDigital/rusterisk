// Draws the pages for a test, in a small stand-in for a browser, with a server that says what the
// test wants. What only a real browser can show, such as sizes and colours, is not tested here.

import assert from "node:assert/strict";
import { afterEach, type TestContext } from "node:test";

import { Window } from "happy-dom";
import { type ComponentType, createElement } from "react";

import type {
  Account,
  Extension,
  LineList,
  LinkedMessage,
  Message,
  Office,
  SessionState,
  Status,
  Voicemail,
} from "../src/api.ts";
import { REAL } from "./answers.ts";

const window = new Window({ url: "https://pbx.example/" });
Object.assign(window, { isSecureContext: true, scrollTo() {} });
for (const name of [
  "window",
  "document",
  "location",
  "history",
  "navigator",
  "isSecureContext",
  "addEventListener",
  "removeEventListener",
  "dispatchEvent",
  "scrollTo",
  "Event",
  "Node",
  "HTMLElement",
  "HTMLIFrameElement",
  "HTMLMediaElement",
]) {
  const value = (window as unknown as Record<string, unknown>)[name];
  const isMethod = /^[a-z]/.test(name) && typeof value === "function";
  Object.defineProperty(globalThis, name, {
    value: isMethod ? value.bind(window) : value,
    configurable: true,
    writable: true,
  });
}

/** What goes by for the pages, beyond the time that a test takes. */
let passed = 0;
let slept = 0;
const now = performance.now.bind(performance);
const wall = Date.now.bind(Date);
Object.defineProperty(performance, "now", { value: () => now() + passed, configurable: true });
Object.defineProperty(Date, "now", {
  value: () => wall() + passed + slept,
  configurable: true,
  writable: true,
});

/** Time goes by. The timers of the pages do not notice it. */
export function pass(milliseconds: number): void {
  passed += milliseconds;
}

/** As in some browsers while a laptop sleeps: the clock that never jumps stands still. */
export function sleep(milliseconds: number): void {
  slept += milliseconds;
}

/** What the pages do again and again they do at once, because a test does not wait for that. */
export function hurry(t: TestContext): void {
  const { setTimeout, setInterval } = globalThis;
  const soon = (wait: number) => (wait >= 1000 ? 1 : wait);
  t.mock.method(globalThis, "setTimeout", (act: () => void, wait = 0) =>
    setTimeout(act, soon(wait)),
  );
  t.mock.method(globalThis, "setInterval", (act: () => void, wait = 0) =>
    setInterval(act, soon(wait)),
  );
}

// These look for a document as soon as they are loaded.
const { createRoot } = await import("react-dom/client");
const { App, pagesAt } = await import("../src/app.tsx");

/** In a browser some of them come later. Here they are ready, so that a page opens at once. */
const PAGES: Record<string, ComponentType> = {
  "/pair": await pagesAt("/pair"),
  "/voicemail": await pagesAt("/voicemail"),
};
const VISITOR = await pagesAt("/");

export const ANNA: Extract<SessionState, { state: "signed_in" }> = {
  state: "signed_in",
  account: { name: "anna" },
  expires_at: new Date(Date.now() + 1_800_000).toISOString(),
};
const { fine } = REAL["GET status"];
/** As the server says it, but with phones that are signed in, and with what wakes others. */
export const FINE: Status = {
  ...(fine as Status),
  engine_status: { ...fine.engine_status, phones: 2 } as Status["engine_status"],
  push: { apns: "ready", fcm: "ready" },
};
export const RECEPTION: Extension = {
  number: "101",
  name: "Reception",
  devices: [
    {
      username: "d1111",
      kind: "desk",
      name: null,
      platform: null,
      created_at: "2026-01-31T09:30:00Z",
    },
  ],
  nearly_full: false,
  seconds: 30,
  next: null,
};
export const MESSAGE: Message = {
  id: "v1",
  left_at: "2026-01-31T09:30:00Z",
  seconds: 42,
  from: { number: "0412345678", name: null },
  heard: false,
  delete_on: "2026-05-01",
};
export const VOICEMAIL: Voicemail = {
  on: true,
  mail_to: null,
  mail_confirmed: false,
  mail_recording: false,
  mail_link: false,
  nearly_full: false,
  messages: [],
};
export const LINKED: LinkedMessage = {
  extension: { number: "101", name: "Reception" },
  message: MESSAGE,
  expires_at: "2026-02-07T09:30:00Z",
};
/** A site has at least one. */
export const HEAD_OFFICE: Office = {
  id: 1,
  name: "Head office",
  area_code: "07",
  networks: [],
  lines: [],
  desk_phones: 0,
};
/** While nobody has added one, on a machine that has all it needs. */
export const NO_LINES: LineList = {
  lines: "not_used_yet",
  settings_missing: [],
  most_minutes_a_day: 2000,
  our_address: "198.51.100.7",
  next_port: 5062,
  minutes_used: null,
  items: [],
};
const ACCOUNT: Account = {
  name: "anna",
  created_at: "2026-01-30T09:30:00Z",
  last_sign_in_at: "2026-01-31T09:30:00Z",
};

/** What the server answers with: a body, or a refusal. */
export class Refused {
  readonly status: number;
  readonly code: string;
  /** Seconds. */
  readonly retryAfter: number | null;
  /** What stands beside the code. */
  readonly details: Record<string, unknown>;
  constructor(status: number, code: string, retryAfter: number | null = null, details = {}) {
    this.status = status;
    this.code = code;
    this.retryAfter = retryAfter;
    this.details = details;
  }
}

/** The network is down, or the answer is lost on its way. */
export const NO_ANSWER = new Refused(0, "");

type Answer = (
  body: Record<string, unknown>,
  headers: Record<string, string>,
  query?: URLSearchParams,
) => unknown;

/** One for each route, such as "GET session". A test changes what it is about. */
export type Server = Record<string, Answer>;

export function server(answers: Server = {}): Server {
  return {
    "GET session": () => ANNA,
    "GET status": () => FINE,
    "GET extensions": () => [RECEPTION],
    "GET groups": () => [],
    "GET lines": () => NO_LINES,
    "GET limits": () => null,
    "GET numbers": () => [],
    "GET hours": () => ({ zone: "Australia/Brisbane", items: [] }),
    "GET offices": () => [HEAD_OFFICE],
    "GET extensions/101/voicemail": () => VOICEMAIL,
    "GET accounts": () => [ACCOUNT],
    "GET audit": () => ({ entries: [], more: false }),
    "GET connections": () => [],
    "GET origins": () => [],
    ...answers,
  };
}

/** An answer that waits until the test lets it go. */
export function held(answer: () => unknown): { answer: Answer; release: () => void } {
  let release = () => {};
  const released = new Promise<void>((resolve) => {
    release = resolve;
  });
  return { answer: () => released.then(answer), release };
}

const moment = () => new Promise((resolve) => setTimeout(resolve, 5));

/**
 * Waits until something is so. After that, the page has a moment for what follows when it shows
 * something new, such as moving the focus. A person is never faster than that, but a test is.
 */
export async function until(what: string, isSo: () => unknown): Promise<void> {
  for (let tries = 0; tries < 300; tries += 1) {
    if (isSo()) return void (await moment());
    await moment();
  }
  assert.fail(`never happened: ${what}\n\nThe page says:\n${words(document.body)}`);
}

/** The page moves the focus a moment after it shows something new. */
export async function focusOn(tag: string): Promise<void> {
  await until(`the focus is on ${tag}`, () => document.activeElement?.tagName === tag);
}

/** What keeps names apart from the text around them cannot be seen or heard. */
const APART = /[\u2068\u2069]/g;

/** The text of a part of the page, with single spaces. */
export function words(element: Element | null | undefined): string {
  return (element?.textContent ?? "").replace(APART, "").replace(/\s+/g, " ").trim();
}

/** What a screen reader calls it. */
export function nameOf(element: Element): string {
  const label = element.getAttribute("aria-label");
  return label === null ? words(element) : label.replace(APART, "");
}

export class Page {
  /** Every change that was asked for, such as "POST extensions". */
  readonly changes: string[] = [];
  #server: Server;
  readonly close: () => void;

  constructor(path: string, server: Server) {
    this.#server = server;
    globalThis.fetch = async (input, init) => this.#fetch(String(input), init ?? {});
    history.pushState(null, "", path);
    const container = document.createElement("div");
    document.body.replaceChildren(container);
    const root = createRoot(container);
    root.render(createElement(App, { Pages: PAGES[location.pathname] ?? VISITOR }));
    this.close = () => root.unmount();
  }

  async #fetch(address: string, init: RequestInit): Promise<Response> {
    const method = init.method ?? "GET";
    const [path = "", query] = address.replace("/api/v1/", "").split("?");
    const what = `${method} ${path}`;
    if (method !== "GET") this.changes.push(what);
    const answer = this.#server[what];
    if (answer === undefined) return refuse(new Refused(404, "not_found"));
    const body = await answer(
      typeof init.body === "string" ? JSON.parse(init.body) : {},
      (init.headers ?? {}) as Record<string, string>,
      new URLSearchParams(query),
    );
    init.signal?.throwIfAborted();
    if (body === NO_ANSWER) throw new TypeError("no network");
    if (body instanceof Refused) return refuse(body);
    if (body instanceof Response) return body;
    if (body instanceof Blob) return new Response(body);
    return body === undefined ? new Response(null, { status: 204 }) : Response.json(body);
  }

  says(text: string): boolean {
    return words(document.body).includes(text);
  }

  /** Waits for a text, wherever it is. */
  async sees(text: string): Promise<void> {
    await until(`"${text}" is there`, () => this.says(text));
  }

  dialog(): HTMLDialogElement | null {
    return [...document.querySelectorAll("dialog")].at(-1) ?? null;
  }

  /** In the dialog when there is one, because the rest of the page is out of reach then. */
  #find(selector: string, name: string): HTMLElement | undefined {
    const within = this.dialog() ?? document.body;
    return [...within.querySelectorAll<HTMLElement>(selector)].find(
      (element) => nameOf(element) === name,
    );
  }

  has(name: string): boolean {
    return this.#find("a, button", name) !== undefined;
  }

  async click(name: string): Promise<void> {
    let element: HTMLElement | undefined;
    // It can change its words in the moment after it was seen, for example to "Wait 5 s".
    while (element === undefined) {
      await until(`"${name}" can be pressed`, () => this.has(name));
      element = this.#find("a, button", name);
    }
    // As in a browser, where it stays there after a click.
    element.focus();
    element.click();
  }

  field(label: string): HTMLInputElement {
    const found = this.#find("label", label) as HTMLLabelElement | undefined;
    const input = found?.querySelector("input") ?? document.getElementById(found?.htmlFor ?? "");
    assert.ok(input, `there is a field "${label}"`);
    return input as HTMLInputElement;
  }

  /** React learns about it only when it does not come from its own code. */
  type(label: string, text: string): void {
    const input = this.field(label);
    const set = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(input), "value")?.set;
    set?.call(input, text);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  }

  /** Puts a tick into a box, or takes it away. */
  tick(label: string): void {
    this.field(label).click();
  }

  list(label: string): HTMLSelectElement {
    const found = this.#find("label", label) as HTMLLabelElement | undefined;
    const list = document.getElementById(found?.htmlFor ?? "");
    assert.ok(list instanceof window.HTMLSelectElement, `there is a list "${label}"`);
    return list as unknown as HTMLSelectElement;
  }

  /** Takes one of the choices in a list. */
  choose(label: string, choice: string): void {
    const list = this.list(label);
    const found = [...list.options].find((option) => words(option) === choice);
    assert.ok(found, `"${label}" has the choice "${choice}"`);
    const set = Object.getOwnPropertyDescriptor(Object.getPrototypeOf(list), "value")?.set;
    set?.call(list, found.value);
    list.dispatchEvent(new Event("change", { bubbles: true }));
  }

  /** What every change to an account asks for again. */
  async confirm(): Promise<void> {
    await until("the form", () => this.dialog());
    const password = this.says("Password you have now") ? "Password you have now" : "Your password";
    this.type(password, "correct horse battery");
    this.type("Code from your authenticator", "123456");
  }

  /** What Escape does to a dialog in a browser. */
  escape(): void {
    const dialog = this.dialog();
    if (dialog?.dispatchEvent(new Event("cancel", { cancelable: true }))) dialog.close();
  }

  /** The person goes to another tab. */
  leave(): void {
    show("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
  }

  /** The person goes to another tab and comes back. */
  comeBack(): void {
    show("visible");
    document.dispatchEvent(new Event("visibilitychange"));
  }

  /** The same after a while, so the page asks for the status again. */
  async later(): Promise<void> {
    pass(10_000);
    this.comeBack();
    await new Promise((resolve) => setTimeout(resolve, 20));
  }
}

function show(value: DocumentVisibilityState): void {
  Object.defineProperty(document, "visibilityState", { value, configurable: true });
}

let page: Page | null = null;

/** Opens one page. The one before is closed, because there is only one window. */
export function open(path: string, answers: Server = server()): Page {
  page?.close();
  show("visible");
  page = new Page(path, answers);
  return page;
}

afterEach(() => {
  page?.close();
  passed = 0;
  slept = 0;
});

function refuse({ status, code, retryAfter, details }: Refused): Response {
  const headers: Record<string, string> = {};
  if (retryAfter !== null) headers["Retry-After"] = String(retryAfter);
  const error = { code, message: `The server says ${code}.`, ...details };
  return Response.json({ error }, { status, headers });
}
