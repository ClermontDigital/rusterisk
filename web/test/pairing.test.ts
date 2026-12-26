// Pairing a mobile phone. "It rings now" and "this code has ended" must be true when they are said.

import assert from "node:assert/strict";
import { mock, test } from "node:test";

import type { Device, Platform, ServiceState, Status } from "../src/api.ts";
import { learnServerTime } from "../src/clock.ts";
import { APPS } from "../src/engine.ts";
import {
  FINE,
  held,
  NO_ANSWER,
  open,
  type Page,
  pass,
  RECEPTION,
  Refused,
  server,
  sleep,
  until,
  words,
} from "./page.ts";

/** As it is. All other tests here are about the day on which an engine lets apps connect. */
const TODAY = APPS.canConnect;
APPS.canConnect = true;

const PAIRING = { code: "the-code", expires_at: new Date(Date.now() + 600_000).toISOString() };
const phone = (username: string): Device => ({
  username,
  kind: "mobile",
  name: "Anna's iPhone",
  platform: "ios",
  created_at: "2026-01-31T09:30:00Z",
});

interface Change {
  status?: Partial<Status>;
  cancel?: (() => unknown) | undefined;
}

/** A server on which phones can be paired while the page is open. */
function site(change: Change = {}) {
  const devices: Device[] = [...RECEPTION.devices];
  const cancelled: unknown[] = [];
  const answers = server({
    "GET status": () => ({ ...FINE, ...change.status }),
    "GET extensions": () => [{ ...RECEPTION, devices: [...devices] }],
    "POST extensions/101/pairing": () => PAIRING,
    "DELETE extensions/101/pairing": ({ code }) => {
      cancelled.push(code);
      return change.cancel?.();
    },
  });
  return { answers, devices, cancelled };
}

const CANCEL = "Cancel the code and close";

async function showCode(page: Page): Promise<void> {
  await page.click("Pair a mobile phone");
  await page.click("Show the code");
  await page.sees("scan this code");
}

/** The page looks for the phone every few seconds. The tests do not wait for that. */
async function nextLook(): Promise<void> {
  const real = globalThis.setTimeout;
  const quick = (act: () => void, wait = 0) => real(act, wait > 1000 ? 1 : wait);
  mock.method(globalThis, "setTimeout", quick);
}

test("while no app can connect, nobody is told that a mobile phone rings", async (t) => {
  const before = APPS.canConnect;
  t.after(() => {
    APPS.canConnect = before;
    mock.restoreAll();
  });
  APPS.canConnect = TODAY;
  await nextLook();
  const NOT_YET = "Mobile phones cannot take calls yet.";
  const { answers, devices } = site();
  devices.length = 0;
  const page = open("/extensions/101", answers);
  await page.sees("because it has no phone. Add a desk phone.");
  assert.ok(page.says(NOT_YET));
  const main = [...document.querySelectorAll("main .button.main")];
  assert.deepEqual(main.map(words), ["Add a desk phone"]);
  await showCode(page);
  devices.push(phone("d-new"));
  await until("it is paired", () => page.dialog()?.textContent?.includes("The phone is paired"));
  // The page has the time to learn that the engine is well.
  await page.later();
  const said = words(page.dialog());
  assert.ok(said.includes(`Anna's iPhone belongs to 101 now. ${NOT_YET}`), said);
  assert.doesNotMatch(said, /ring/);
});

test("a phone that was paired since the page was opened is not taken for the new one", async (t) => {
  t.after(() => mock.restoreAll());
  await nextLook();
  const { answers, devices } = site();
  const page = open("/extensions/101", answers);
  await page.sees("Pair a mobile phone");
  devices.push(phone("d-by-someone-else"));
  await showCode(page);
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.ok(page.says("scan this code"), "the code is still there");
  devices.push(phone("d-new"));
  await page.sees("Anna's iPhone now rings when someone calls 101");
});

test("a phone that the call engine does not use does not ring yet", async (t) => {
  t.after(() => mock.restoreAll());
  await nextLook();
  const cases: Partial<Status>[] = [
    { pending_changes: true },
    { engine_trouble: { kind: "other_database", reason: "No." } },
    { problems: [{ row: "device d-new", rule: "An app needs a connection key." }] },
    { problems: [{ row: "extension 101", rule: "This engine does not like it." }] },
  ];
  for (const status of cases) {
    const { answers, devices } = site({ status });
    const page = open("/extensions/101", answers);
    await showCode(page);
    devices.push(phone("d-new"));
    await page.sees("it does not ring yet");
    assert.ok(!page.says("now rings"));
  }
});

test("a phone that the call engine takes a moment later is said to ring then", async (t) => {
  t.after(() => mock.restoreAll());
  await nextLook();
  const change: Parameters<typeof site>[0] = { status: { pending_changes: true } };
  const { answers, devices } = site(change);
  const page = open("/extensions/101", answers);
  await showCode(page);
  devices.push(phone("d-new"));
  await page.sees("it does not ring yet");
  change.status = {};
  await page.sees("Anna's iPhone now rings when someone calls 101");
  // That was so, and nobody knows whether it still is.
  answers["GET status"] = () => NO_ANSWER;
  await page.sees("This page does not know yet whether it rings.");
  assert.ok(!page.says("now rings"));
  // It may only be gone for a moment, and when nobody knows that, nobody says it.
  const status = { engine: "unreachable" } as const;
  const gone = site({ status });
  const other = open("/extensions/101", gone.answers);
  await showCode(other);
  gone.devices.push(phone("d-new"));
  await other.sees("This page does not know yet whether it rings.");
  await other.later();
  await other.sees("it does not ring yet");
});

test("a phone is not said to ring when the page cannot read what the server says", async (t) => {
  t.after(() => mock.restoreAll());
  await nextLook();
  for (const field of ["pending_changes", "problems", "push", "voicemail"]) {
    const { answers, devices } = site();
    const page = open("/extensions/101", answers);
    await showCode(page);
    devices.push(phone("d-new"));
    await page.sees("Anna's iPhone now rings when someone calls 101");
    answers["GET status"] = () => ({ ...FINE, [field]: undefined });
    await page.sees("This page does not know yet whether it rings.");
    assert.ok(!page.says("now rings"), field);
    assert.ok(!page.says("it does not ring yet"), field);
    assert.ok(!page.says("This page has a fault"), field);
  }
});

test("a phone may belong to an extension that was left out and has no number", async (t) => {
  t.after(() => mock.restoreAll());
  await nextLook();
  const row = 'extension "4f1d7c0a92be4e35a8d6b3097c21e5f8"';
  const problems = [{ row, rule: "Left out: its number is not valid." }];
  const { answers, devices } = site();
  const page = open("/extensions/101", answers);
  await showCode(page);
  devices.push(phone("d-new"));
  // The page says the same before its first look at the server, so this waits for that look.
  await page.sees("Anna's iPhone now rings when someone calls 101");
  answers["GET status"] = () => ({ ...FINE, problems });
  await page.sees("This page does not know yet whether it rings.");
  assert.ok(!page.says("now rings") && !page.says("it does not ring yet"));
});

test("a phone rings when only the disk of the engine does not have it", async (t) => {
  t.after(() => mock.restoreAll());
  await nextLook();
  const pending = { since: "2026-01-31T09:30:00Z", reason: "No.", state: "not_saved" } as const;
  const { answers, devices } = site({ status: { pending_changes: true, pending } });
  const page = open("/extensions/101", answers);
  await showCode(page);
  devices.push(phone("d-new"));
  await page.sees("Anna's iPhone now rings when someone calls 101");
});

test("a phone that cannot be woken is not said to ring when its app is closed", async (t) => {
  t.after(() => mock.restoreAll());
  await nextLook();
  const RINGS = "Anna's phone now rings when someone calls 101.";
  const ONLY_OPEN = "When someone calls 101, Anna's phone rings while the app is open.";
  // The other service is the opposite each time, because it says nothing about this phone.
  const cases: [ServiceState, ServiceState, string, string | null][] = [
    ["ready", "not_configured", RINGS, null],
    ["not_configured", "ready", ONLY_OPEN, "It does not ring when the app is closed."],
    ["failing", "ready", ONLY_OPEN, "It may not ring when the app is closed."],
  ];
  const services: [Platform, keyof Status["push"], keyof Status["push"]][] = [
    ["ios", "apns", "fcm"],
    ["android", "fcm", "apns"],
  ];
  for (const [platform, own, other] of services) {
    for (const [state, opposite, says, but] of cases) {
      const push = { [own]: state, [other]: opposite } as Status["push"];
      const { answers, devices } = site({ status: { push } });
      const page = open("/extensions/101", answers);
      await showCode(page);
      devices.push({ ...phone("d-new"), name: "Anna's phone", platform });
      await page.sees(says);
      const said = words(page.dialog());
      assert.equal(said.includes("now rings"), state === "ready", `${platform} ${state}`);
      if (but !== null) assert.ok(said.includes(but), `${platform} ${state}: ${said}`);
    }
  }
});

test("the keyboard and a screen reader find the code that took the place of the button", async (t) => {
  const focused = () => words(document.activeElement);
  const { answers } = site();
  let life = 600_000;
  const page = open("/extensions/101", {
    ...answers,
    "POST extensions/101/pairing": () => ({
      code: `code-${life}`,
      expires_at: new Date(Date.now() + life).toISOString(),
    }),
  });
  await showCode(page);
  await until("the code is read", () => focused().startsWith("In the Rusterisk app"));

  // Someone was at a button that goes when the code is too old, and then asks for another.
  document.querySelector<HTMLElement>("dialog .time-left + .buttons button")?.focus();
  assert.equal(focused(), "Copy as a link");
  const later = Date.now() + 700_000;
  t.mock.method(Date, "now", () => later);
  await until("the code is too old", () => focused().startsWith("This code is too old"));
  t.mock.restoreAll();
  life = 500_000;
  await page.click("Show a new code");
  await until("the new code is read", () => focused().startsWith("In the Rusterisk app"));

  await page.click(CANCEL);
  await until("it is closed", () => !page.dialog());
});

test("the dialog names a phone that came with the code before", async () => {
  const { answers, devices } = site();
  let codes = 0;
  const page = open("/extensions/101", {
    ...answers,
    "POST extensions/101/pairing": () => {
      codes += 1;
      if (codes === 2) devices.push(phone("d-new"));
      const expires_at = new Date(Date.now() + 600_000).toISOString();
      return { code: `code-${codes}`, expires_at };
    },
  });
  await showCode(page);
  pass(700_000);
  await page.click("Show a new code");
  await page.sees("The phone is paired");
  assert.equal(codes, 2);
  await page.click("Close");
  await until("it is closed", () => !page.dialog());
});

test("the dialog says that a code was not used once it has looked after its end", async (t) => {
  t.after(() => mock.restoreAll());
  await nextLook();
  const NOTHING = "Nothing was paired with it.";
  const { answers } = site();
  const list = { now: answers["GET extensions"], looks: 0 };
  const page = open("/extensions/101", {
    ...answers,
    "GET extensions": (...asked) => {
      list.looks += 1;
      return list.now?.(...asked);
    },
  });
  await showCode(page);
  // This one was asked before the end, and is answered after it.
  const late = held(() => [RECEPTION]);
  const { looks } = list;
  list.now = late.answer;
  await until("a look is under way", () => list.looks > looks);
  pass(700_000);
  await page.sees("This code is too old.");
  list.now = () => NO_ANSWER;
  late.release();
  const { looks: before } = list;
  await until("the page has looked again and again", () => list.looks > before + 5);
  assert.ok(!page.says(NOTHING));
  list.now = answers["GET extensions"];
  await page.sees(NOTHING);
  await page.click(CANCEL);
  await until("it is closed", () => !page.dialog());
});

test("a code is not said to be unused while it may still be good for the server", async (t) => {
  t.after(() => mock.restoreAll());
  await nextLook();
  const NOTHING = "Nothing was paired with it.";
  const { answers } = site();
  let looks = 0;
  const page = open("/extensions/101", {
    ...answers,
    "GET extensions": (...asked) => {
      looks += 1;
      return answers["GET extensions"]?.(...asked);
    },
    "POST extensions/101/pairing": () => ({
      ...PAIRING,
      expires_at: new Date(Date.now() + 600_000).toISOString(),
    }),
  });
  await showCode(page);
  // The clock of this page can be wrong by more than this.
  pass(603_000);
  await page.sees("This code is too old.");
  const before = looks;
  await until("the page has looked again and again", () => looks > before + 5);
  assert.ok(!page.says(NOTHING));
  pass(4_000);
  await page.sees(NOTHING);
  await page.click(CANCEL);
  await until("it is closed", () => !page.dialog());
});

test("a clock that is set ahead does not make a good code an unused one", async (t) => {
  const AHEAD = 1_200_000;
  t.after(() => {
    mock.restoreAll();
    learnServerTime(new Date(Date.now()).toUTCString(), Date.now(), Date.now());
  });
  await nextLook();
  const NOTHING = "Nothing was paired with it.";
  const { answers } = site();
  const next = held(() => null);
  let isAhead = false;
  let looks = 0;
  const page = open("/extensions/101", {
    ...answers,
    "GET extensions": async () => {
      if (isAhead) looks += 1;
      if (looks > 1) await next.answer({}, {});
      const time = new Date(Date.now() - (isAhead ? AHEAD : 0));
      return Response.json([RECEPTION], { headers: { Date: time.toUTCString() } });
    },
    "POST extensions/101/pairing": () => ({
      ...PAIRING,
      expires_at: new Date(Date.now() + 600_000).toISOString(),
    }),
  });
  await showCode(page);
  isAhead = true;
  // Only the clock on the wall jumps.
  sleep(AHEAD);
  await until("a look with the wrong time is over", () => looks === 2);
  // Now it is too old, by a little. No other look can have put anything right.
  pass(602_000);
  await page.sees("This code is too old.");
  assert.ok(!page.says(NOTHING));
  next.release();
  pass(5_000);
  await page.sees(NOTHING);
  await page.click(CANCEL);
  await until("it is closed", () => !page.dialog());
});

test("closing the dialog cancels the code", async () => {
  const { answers, cancelled } = site();
  const page = open("/extensions/101", answers);
  await showCode(page);
  assert.ok(page.says("the code stops working when you close it"));
  await page.click(CANCEL);
  await until("it is closed", () => !page.dialog());
  assert.deepEqual(cancelled, ["the-code"]);
  // Nothing to cancel, and nothing asked.
  await page.click("Pair a mobile phone");
  await page.click("Cancel");
  await until("it is closed again", () => !page.dialog());
  assert.equal(cancelled.length, 1);
});

test("a code that could not be cancelled is not said to have ended", async () => {
  const { answers } = site({ cancel: () => NO_ANSWER });
  const page = open("/extensions/101", answers);
  await showCode(page);
  page.escape();
  await page.sees("The code could not be cancelled, so it may work until");
  await page.click("Close");
  await until("it is closed", () => !page.dialog());
});

test("the code is cancelled as well when a phone was paired", async (t) => {
  t.after(() => mock.restoreAll());
  await nextLook();
  const pair = async (cancel?: () => unknown) => {
    const { answers, devices, cancelled } = site({ cancel });
    open("/", answers);
    const page = open("/extensions/101", answers);
    await showCode(page);
    devices.push(phone("d-new"));
    await page.sees("The phone is paired");
    assert.deepEqual(cancelled, []);
    return { page, cancelled };
  };
  // The answer when a phone has used it.
  for (const answer of [undefined, new Refused(404, "not_found")]) {
    const { page, cancelled } = await pair(() => answer);
    await page.click("Close");
    await until("it is closed", () => !page.dialog());
    assert.deepEqual(cancelled, ["the-code"]);
  }
  const left = await pair();
  history.back();
  await until("it is cancelled", () => left.cancelled.length === 1);

  const { page } = await pair(() => NO_ANSWER);
  await page.click("Close");
  await page.sees("The code could not be cancelled, so it may work until");
  await page.click("Close");
  await until("it is closed", () => !page.dialog());
});

test("when a phone was faster than closing, the list shows it", async () => {
  const { answers, devices } = site({ cancel: () => new Refused(404, "not_found") });
  const page = open("/extensions/101", answers);
  await showCode(page);
  devices.push(phone("d-new"));
  await page.click(CANCEL);
  await page.sees("username d-new");
  assert.ok(!page.dialog());
});

test("leaving the page cancels the code, even before it was shown", async () => {
  const { answers, cancelled } = site();
  const offering = held(() => PAIRING);
  open("/", answers);
  const page = open("/extensions/101", answers);
  await showCode(page);
  history.back();
  await until("it is cancelled", () => cancelled.length === 1);

  const slow = open("/extensions/101", {
    ...answers,
    "POST extensions/101/pairing": offering.answer,
  });
  await slow.click("Pair a mobile phone");
  await slow.click("Show the code");
  await until("it is on its way", () => slow.changes.length === 1);
  history.back();
  await slow.sees("Search by number");
  offering.release();
  await until("it is cancelled as well", () => cancelled.length === 2);
});
