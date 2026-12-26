// When the pages ask the server, and for how long they believe what they have heard.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Device, Status } from "../src/api.ts";
import {
  ANNA,
  FINE,
  held,
  hurry,
  NO_ANSWER,
  open,
  type Page,
  pass,
  RECEPTION,
  Refused,
  type Server,
  server,
  sleep,
  until,
} from "./page.ts";

/** Better than any server says yet: a phone line answers. */
const WELL: Status = { ...FINE, emergency: [{ office: 1, state: "line_answers", ready: true }] };
const UNKNOWN = "This page does not know whether these phones can call emergency services.";
const ALARM = "The Rusterisk server does not answer as it should";
const TIME = "2026-01-31T09:30:00Z";
const never = () => new Promise(() => {});
const aLittle = (milliseconds = 30) => new Promise((resolve) => setTimeout(resolve, milliseconds));

/** Only what the page does every second. The looks are 15 seconds apart. */
function checkOften(t: Parameters<typeof hurry>[0]): void {
  const { setInterval } = globalThis;
  t.mock.method(globalThis, "setInterval", (act: () => void) => setInterval(act, 1));
}

/** Half a second goes by, and every timer of the pages has its turn. */
function halfSeconds(t: Parameters<typeof hurry>[0]): () => Promise<void> {
  const { setTimeout } = globalThis;
  const { timers } = t.mock;
  timers.enable({ apis: ["setTimeout", "setInterval"] });
  return async () => {
    pass(500);
    timers.tick(500);
    await new Promise((resolve) => setTimeout(resolve, 4));
  };
}

/** A page on which all is well, and what the server says from then on. */
async function openWell() {
  const says = { now: (): unknown => WELL, looks: 0 };
  const page = open(
    "/",
    server({
      "GET status": () => {
        says.looks += 1;
        return says.now();
      },
    }),
  );
  await page.sees("Reception");
  await until("the warning is gone", () => !page.says(UNKNOWN));
  return { page, says };
}

test("good news goes when it is too old, also while an answer is still due", async (t) => {
  checkOften(t);
  const { page, says } = await openWell();
  says.now = never;
  pass(15_000);
  page.comeBack();
  pass(2_500);
  await aLittle();
  assert.equal(says.looks, 2);
  assert.ok(!page.says(UNKNOWN), "it is not too old yet");
  pass(500);
  await page.sees(ALARM);
  assert.ok(page.says("This page cannot tell whether calls work."));
  assert.ok(page.says(UNKNOWN));

  says.now = () => WELL;
  page.comeBack();
  await until("all is well again", () => !page.says(ALARM) && !page.says(UNKNOWN));
});

test("a slow server is no reason for an alarm, and one that has stopped is", async (t) => {
  const half = halfSeconds(t);
  let looks = 0;
  let isGone = false;
  const slow = () => {
    looks += 1;
    return isGone ? never() : new Promise((resolve) => setTimeout(() => resolve(WELL), 2_500));
  };
  const page = open("/", server({ "GET status": slow }));
  for (let steps = 0; steps < 10; steps += 1) await half();
  for (let steps = 0; looks < 4 && steps < 200; steps += 1) {
    await half();
    assert.ok(!page.says(ALARM) && !page.says(UNKNOWN), `after ${steps} steps`);
  }
  assert.equal(looks, 4);

  // The answer that was asked for last is the last good one, and counts from then.
  for (let steps = 0; steps < 6; steps += 1) await half();
  isGone = true;
  let steps = 6;
  while (!page.says(ALARM) && steps < 200) {
    await half();
    steps += 1;
  }
  assert.ok(page.says(UNKNOWN));
  assert.ok(steps / 2 <= 22, `the alarm came after ${steps / 2} seconds`);
});

test("a refusal is an alarm as soon as the last good news is old", async (t) => {
  const half = halfSeconds(t);
  // However long the server asks the page to wait.
  for (const refusal of [
    new Refused(503, "update_on_trial", 60),
    new Refused(503, "database_error"),
    new Refused(429, "too_many_requests", 1),
  ]) {
    let answer: unknown = WELL;
    const page = open("/", server({ "GET status": () => answer }));
    for (let steps = 0; steps < 4; steps += 1) await half();
    assert.ok(!page.says(ALARM) && !page.says(UNKNOWN), refusal.code);
    answer = refusal;
    let steps = 4;
    while (!page.says(ALARM) && steps < 200) {
      await half();
      steps += 1;
    }
    assert.ok(page.says(UNKNOWN), refusal.code);
    const seconds = steps / 2;
    assert.ok(seconds >= 18 && seconds < 20, `${refusal.code}: after ${seconds} seconds`);
    // The page does not leave people with the alarm for as long as the server asks it to wait.
    answer = WELL;
    for (let steps = 0; steps < 32; steps += 1) await half();
    assert.ok(!page.says(ALARM) && !page.says(UNKNOWN), `${refusal.code}: 16 seconds later`);
  }
});

test("one lost answer is no alarm when the next look is about to begin", async (t) => {
  const half = halfSeconds(t);
  let looks = 0;
  // It takes a moment until it is lost, so the news is old before the next look begins.
  const lost = () => {
    looks += 1;
    return looks === 2 ? new Promise((resolve) => setTimeout(resolve, 400, NO_ANSWER)) : WELL;
  };
  const page = open("/", server({ "GET status": lost }));
  for (let steps = 0; steps < 4; steps += 1) await half();
  for (let steps = 4; steps < 60; steps += 1) {
    await half();
    assert.ok(!page.says(ALARM) && !page.says(UNKNOWN), `after ${steps / 2} seconds`);
  }
  assert.ok(looks > 2);
});

test("a good answer counts after a refusal, also when the laptop sleeps after it", async (t) => {
  checkOften(t);
  const { page, says } = await openWell();
  says.now = () => new Refused(503, "update_on_trial", 60);
  page.comeBack();
  await until("the server has refused", () => says.looks === 2);
  says.now = () => WELL;
  page.comeBack();
  await until("the server has answered", () => says.looks === 3);
  says.now = never;
  sleep(30_000);
  await until("the page asks when it runs again", () => says.looks === 4);
  await aLittle();
  assert.ok(!page.says(ALARM), "the answer is due, and not late");
});

test("one lost answer is an alarm only when the page knows nothing else", async (t) => {
  checkOften(t);
  const { page, says } = await openWell();
  says.now = () => NO_ANSWER;
  pass(10_000);
  page.comeBack();
  await until("the page has asked", () => says.looks === 2);
  assert.ok(!page.says(ALARM) && !page.says(UNKNOWN));
  says.now = () => WELL;
  page.comeBack();
  await until("the page has asked again", () => says.looks === 3);

  says.now = () => NO_ANSWER;
  pass(20_000);
  await page.sees(ALARM);
  assert.ok(page.says(UNKNOWN));
  await aLittle();
  assert.equal(says.looks, 4, "a server in trouble is not asked all the time");
});

test("a busy server is an alarm only when what the page knows is too old", async (t) => {
  hurry(t);
  const { page, says } = await openWell();
  const { looks } = says;
  says.now = () => new Refused(429, "too_many_requests", 1);
  pass(17_000);
  await until("the page has asked again and again", () => says.looks > looks + 20);
  assert.ok(!page.says(ALARM) && !page.says(UNKNOWN));
  pass(1_000);
  await page.sees(ALARM);
  assert.ok(page.says(UNKNOWN));
  says.now = () => WELL;
  await until("all is well again", () => !page.says(ALARM) && !page.says(UNKNOWN));
});

test("the page waits for as long as a busy server asks it to", async (t) => {
  const { setTimeout } = globalThis;
  const waits: number[] = [];
  t.mock.method(globalThis, "setTimeout", (act: () => void, wait = 0) => {
    waits.push(wait);
    return setTimeout(act, wait >= 1000 ? 1 : wait);
  });
  for (const route of ["GET status", "GET extensions"]) {
    waits.length = 0;
    open("/", server({ [route]: () => new Refused(429, "too_many_requests", 40) }));
    await until(`${route} waits`, () => waits.includes(40_000));
  }
});

test("what was so before a laptop slept is not shown for long after it", async (t) => {
  checkOften(t);
  // Someone can also set the clock back meanwhile.
  for (const by of [-3_600_000, 3_600_000]) {
    const { page, says } = await openWell();
    // Nothing tells the page that it was asleep, and the engine may only be gone for a moment.
    says.now = () => ({ ...WELL, engine: "unreachable" });
    sleep(by);
    await page.sees(UNKNOWN);
    assert.ok(!page.says(ALARM), "the server does answer");
  }
});

test("a page that nobody can see asks for nothing, and asks at once when it is seen", async (t) => {
  hurry(t);
  let asked = 0;
  const counted = (answers: Server): Server => {
    const all: Server = {};
    for (const [route, answer] of Object.entries(answers)) {
      all[route] = (body, headers) => {
        asked += 1;
        return answer(body, headers);
      };
    }
    return all;
  };
  const quiet = async (page: Page) => {
    page.leave();
    // What is on its way still comes.
    await aLittle();
    const before = asked;
    // Also not when all that it knows has become old.
    pass(20_000);
    await aLittle(60);
    assert.equal(asked, before);
    page.comeBack();
    await until("it asks again", () => asked > before + 5);
  };
  // It tries again and again to load the list.
  const failing = open("/", counted(server({ "GET extensions": () => NO_ANSWER })));
  await failing.sees("The server does not answer.");
  await quiet(failing);

  // It asks until it knows whether the session has really only 90 seconds left.
  const expires_at = new Date(Date.now() + 90_000).toISOString();
  let sessions = 0;
  const session = () => {
    sessions += 1;
    return sessions === 1 ? { ...ANNA, expires_at } : NO_ANSWER;
  };
  const ending = open("/", counted(server({ "GET session": session })));
  await until("it asks again and again", () => sessions > 5);
  await quiet(ending);

  const code = { code: "the-code", expires_at: new Date(Date.now() + 600_000).toISOString() };
  const pairing = counted(server({ "POST extensions/101/pairing": () => code }));
  const page = open("/extensions/101", pairing);
  await page.click("Pair a mobile phone");
  await page.click("Show the code");
  await page.sees("scan this code");
  await quiet(page);

  const added = { device: { username: "d2", password: "p", realm: "r" }, applied: true };
  const adding = counted(server({ "POST extensions/101/devices": () => added }));
  const desk = open("/extensions/101", adding);
  await desk.click("Add a desk phone");
  await desk.sees("The call engine is ready for this phone.");
  await quiet(desk);
});

test("nobody asks because the person leaves, nor after the answer that still comes", async (t) => {
  const { page, says } = await openWell();
  page.leave();
  await aLittle();
  assert.equal(says.looks, 1);

  hurry(t);
  const late = held(() => WELL);
  says.now = () => late.answer({}, {});
  page.comeBack();
  await until("it asks again", () => says.looks === 2);
  page.leave();
  late.release();
  await aLittle(60);
  assert.equal(says.looks, 2);
});

test("which phones there are is asked once, and again after a change", async (t) => {
  hurry(t);
  const devices: Device[] = [...RECEPTION.devices];
  const code = { code: "the-code", expires_at: new Date(Date.now() + 600_000).toISOString() };
  let looks = 0;
  let lists = 0;
  const page = open(
    "/extensions/101",
    server({
      "GET status": () => {
        looks += 1;
        return { ...FINE, push: { apns: "not_configured", fcm: "ready" } };
      },
      "GET extensions": () => {
        lists += 1;
        return [{ ...RECEPTION, devices: [...devices] }];
      },
      "POST extensions/101/pairing": () => code,
    }),
  );
  await until("many looks", () => looks > 10);
  assert.equal(lists, 2, "once for the page, and once for its notices");
  await page.click("Pair a mobile phone");
  await page.click("Show the code");
  await page.sees("scan this code");
  const NOTICE = "The server cannot wake iPhones yet";
  assert.ok(!page.says(NOTICE));
  const platform = "ios";
  devices.push({ username: "d2", kind: "mobile", name: "Sam's", platform, created_at: TIME });
  await page.sees(NOTICE);
});
