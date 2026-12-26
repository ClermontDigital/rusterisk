// The page behind the links in mails. Whoever comes here has often never seen Rusterisk, and has no
// one to ask, so every end of the way has to say what to do.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  focusOn,
  held,
  hurry,
  LINKED,
  NO_ANSWER,
  open,
  type Page,
  Refused,
  server,
  until,
} from "./page.ts";

/** Before the pages get a server that is made up. It can also read what a "blob:" address leads to. */
const realFetch = globalThis.fetch;

const KEY = "k3y-of-a-link";
const SOUND = new Blob(["sound"], { type: "audio/wav" });
const player = () => document.querySelector("audio") as HTMLAudioElement;

/** Keeps what was asked with which key. */
function asked(answers: Parameters<typeof server>[0]) {
  const list: string[] = [];
  const kept = Object.fromEntries(
    Object.entries(answers ?? {}).map(([what, answer]) => [
      what,
      (body: Record<string, unknown>, headers: Record<string, string>) => {
        list.push(`${what} ${headers.Authorization}`);
        return answer(body, headers);
      },
    ]),
  );
  return { list, answers: server(kept) };
}

const WORKS = {
  "GET voicemail-link": () => LINKED,
  "GET voicemail-link/audio": () => SOUND,
  "PUT voicemail-link/heard": () => undefined,
};

test("the key leaves the address at once, and is kept nowhere", async () => {
  const never = held(() => {});
  for (const use of ["key", "confirm"]) {
    const page = open(`/voicemail#${use}=${KEY}`, server({ "GET voicemail-link": never.answer }));
    await until("the address is clean", () => location.hash === "");
    assert.equal(location.href, "https://pbx.example/voicemail");
    assert.equal(history.state, null);
    assert.ok(!document.documentElement.outerHTML.includes(KEY));
    page.close();
  }
});

test("a message is played only after a click, and is heard only once there is sound", async () => {
  const sound = held(() => SOUND);
  const { list, answers } = asked({ ...WORKS, "GET voicemail-link/audio": sound.answer });
  const page = open(`/voicemail#key=${KEY}`, answers);
  await page.sees("Voicemail for Reception (101)");
  assert.ok(page.says("0412345678") && page.says("42 seconds"));
  assert.deepEqual(list, [`GET voicemail-link Bearer ${KEY}`], "nothing is played or marked yet");
  assert.equal(player().hidden, true);

  await page.click("Play the message from 0412345678");
  await until("it is asked for", () => list.length === 2);
  assert.deepEqual(page.changes, [], "nobody has heard anything yet");
  sound.release();
  await until("it is marked", () => list.length === 3);
  assert.equal(list[1], `GET voicemail-link/audio Bearer ${KEY}`);
  assert.equal(list[2], `PUT voicemail-link/heard Bearer ${KEY}`);
  assert.match(player().src, /^blob:/);
  await focusOn("AUDIO");

  player().pause();
  await player().play();
  assert.equal(list.length, 3, "once is enough");
});

test("a message that the browser does not start by itself is not heard yet", async (t) => {
  const real = HTMLMediaElement.prototype.play;
  t.after(() => {
    HTMLMediaElement.prototype.play = real;
  });
  HTMLMediaElement.prototype.play = async () => {
    throw new DOMException("press play", "NotAllowedError");
  };
  const { list, answers } = asked(WORKS);
  const page = open(`/voicemail#key=${KEY}`, answers);
  await page.click("Play the message from 0412345678");
  await page.sees("The message is ready. Press play once more");
  // What a browser says on its way to playing, or when it never gets there.
  for (const event of ["loadstart", "canplay", "play"]) player().dispatchEvent(new Event(event));
  assert.equal(list.length, 2, "not marked");
  HTMLMediaElement.prototype.play = real;
  await player().play();
  await until("it is marked", () => list.length === 3);
  await until("the advice is gone", () => !page.says("The message is ready"));
});

test("the recording does not stay when the page goes", async () => {
  const page = open(`/voicemail#key=${KEY}`, server(WORKS));
  await page.click("Play the message from 0412345678");
  await until("it is there", () => player().src.startsWith("blob:"));
  const { src } = player();
  assert.equal((await realFetch(src)).ok, true);
  page.close();
  await assert.rejects(async () => realFetch(src));
});

test("when a message could not be marked, the page says that", async () => {
  const refused = { ...WORKS, "PUT voicemail-link/heard": () => new Refused(500, "internal") };
  const page = open(`/voicemail#key=${KEY}`, server(refused));
  await page.click("Play the message from 0412345678");
  await page.sees("could not mark the message as heard, so it may still be shown as new");
});

test("a recording that cannot be read right now is not said to be deleted", async () => {
  let answer: unknown = new Refused(503, "recording_unavailable");
  const page = open(
    `/voicemail#key=${KEY}`,
    server({ ...WORKS, "GET voicemail-link/audio": () => answer }),
  );
  await page.click("Play the message from 0412345678");
  await page.sees("cannot be read right now. That does not mean that it was deleted.");
  assert.deepEqual(page.changes, []);
  answer = SOUND;
  await page.click("Play the message from 0412345678");
  await until("it is marked", () => page.changes.length === 1);
});

test("a recording that the browser cannot play says so", async () => {
  const page = open(`/voicemail#key=${KEY}`, server(WORKS));
  await page.click("Play the message from 0412345678");
  await until("it has begun", () => page.changes.length === 1);
  player().dispatchEvent(new Event("error"));
  await page.sees("this browser cannot play it. Try another browser");
});

const EXPIRED = () => new Refused(403, "link_expired");

test("someone with an expired link can have a new one", async () => {
  let why: Refused | undefined = new Refused(409, "mail_not_configured");
  const { list, answers } = asked({
    "GET voicemail-link": EXPIRED,
    "POST voicemail-link/renew": () => why,
  });
  const page = open(`/voicemail#key=${KEY}`, answers);
  await page.sees("This link has expired");
  assert.deepEqual(page.changes, [], "only when someone asks for it");
  await page.click("Send a new link");
  await page.sees("No new link can be sent now. If you have the Rusterisk app for this extension");
  why = new Refused(502, "mail_failed");
  await page.click("Send a new link");
  await page.sees("The email was NOT sent");
  why = undefined;
  await page.click("Send a new link");
  await page.sees("A new link was sent");
  assert.equal(list.at(-1), `POST voicemail-link/renew Bearer ${KEY}`);
  await focusOn("H1");
});

test("too many mails are not called wrong tries, nor a busy server too many mails", async (t) => {
  let why = "too_many_attempts";
  const answers = {
    "GET voicemail-link": EXPIRED,
    "POST voicemail-link/renew": () => new Refused(429, why),
  };
  const page = open(`/voicemail#key=${KEY}`, server(answers));
  await page.click("Send a new link");
  await page.sees("Too many emails were asked for");

  // That is about the whole network, and not about emails.
  hurry(t);
  why = "too_many_requests";
  const other = open(`/voicemail#key=${KEY}`, server(answers));
  await other.click("Send a new link");
  await other.sees("This was not done, because too many requests came from your network");
});

test("a link that ends while the page is open says so when someone presses play", async () => {
  const cases: [string, string][] = [
    ["link_expired", "This link has expired"],
    ["invalid_link", "This link does not work any more"],
  ];
  for (const [code, says] of cases) {
    const answers = { ...WORKS, "GET voicemail-link/audio": () => new Refused(403, code) };
    const page = open(`/voicemail#key=${KEY}`, server(answers));
    await page.click("Play the message from 0412345678");
    await page.sees(says);
    await focusOn("H1");
    page.close();
  }
});

test("a link that has ended says why, and how to hear messages all the same", async () => {
  const answers = { "GET voicemail-link": () => new Refused(403, "invalid_link") };
  const page = open(`/voicemail#key=${KEY}`, server(answers));
  await page.sees("This link does not work any more");
  assert.ok(page.says("If you have the Rusterisk app for this extension, your messages are there"));
});

test("without the server, the page says so and tries again", async () => {
  let answer: unknown = NO_ANSWER;
  const page = open(`/voicemail#key=${KEY}`, server({ "GET voicemail-link": () => answer }));
  await page.sees("The server does not answer");
  answer = LINKED;
  await page.click("Try again");
  await page.sees("Voicemail for Reception (101)");
});

test("an address is confirmed by a button and not by opening the link", async () => {
  const { list, answers } = asked({ "POST voicemail-link/confirm": () => undefined });
  const page = open(`/voicemail#confirm=${KEY}`, answers);
  await page.sees("Get voicemail by email?");
  assert.deepEqual(list, []);
  await page.click("Confirm this address");
  await page.sees("The email address is confirmed");
  assert.deepEqual(list, [`POST voicemail-link/confirm Bearer ${KEY}`]);
  await focusOn("H1");
});

test("an address that cannot be confirmed says what to do", async () => {
  const confirm = async (code: string): Promise<Page> => {
    const answers = { "POST voicemail-link/confirm": () => new Refused(403, code) };
    const page = open(`/voicemail#confirm=${KEY}`, server(answers));
    await page.click("Confirm this address");
    return page;
  };
  let page = await confirm("link_expired");
  await page.sees("The email address was not confirmed");
  page.close();
  page = await confirm("invalid_link");
  await page.sees("If you have confirmed the address before, there is nothing left to do");
  await focusOn("H1");
});

test("another link in the same tab is taken as well", async () => {
  const { list, answers } = asked(WORKS);
  const page = open(`/voicemail#key=${KEY}`, answers);
  await page.sees("Voicemail for Reception (101)");
  history.replaceState(null, "", "/voicemail#key=another");
  dispatchEvent(new Event("hashchange"));
  await until("the other one is asked for", () => list.length === 2);
  assert.equal(list[1], "GET voicemail-link Bearer another");
  assert.equal(location.hash, "");
});

test("a link works without an account, and asks nothing about one", async () => {
  let sessions = 0;
  const page = open(
    `/voicemail#key=${KEY}`,
    server({
      ...WORKS,
      "GET session": () => {
        sessions += 1;
        return { state: "signed_out" };
      },
    }),
  );
  await page.sees("Voicemail for Reception (101)");
  assert.equal(sessions, 0);
});
