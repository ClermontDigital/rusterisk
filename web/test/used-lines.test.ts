// Lines that the call engine uses: how each is, and whether somebody has tried it. No page may say
// more than is known.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { AuditEntry, Limits, LineNow, PhoneLine } from "../src/api.ts";
import { describe } from "../src/audit.ts";
import { endsCalls, meansForHelp, tryAgain } from "../src/help.ts";
import { REAL } from "./answers.ts";
import { LINE, SALES, USED, used } from "./line.ts";
import { HEAD_OFFICE, open, Refused, type Server, server, until, words } from "./page.ts";

const LIMITS: Limits = { minutes_a_day: 1000, extension_minutes_a_day: 200, allowed: ["mobile"] };
const DONE = { applied: true, lines: "used" };
const TRY = "Try this line";
const RIGHT = "Save that all was right";
const SOMEBODY = { at: "2026-01-31T09:30:00Z", by: "anna" };

const now = (change: Partial<LineNow>): PhoneLine => ({
  ...USED,
  now: { ...(USED.now as LineNow), ...change },
});
const answers = (more: Server = {}): Server =>
  server({ "GET limits": () => LIMITS, "GET lines": () => used(USED), ...more });

test("the list says how each line is, and how much is used up", async () => {
  const lines = [
    USED,
    { ...USED, id: 8, name: "Sales", state: "no_reply" },
    { ...USED, id: 9, name: "Workshop", state: null, now: null },
    { ...USED, id: 10, name: "Cellar", state: "a new one" },
  ] as PhoneLine[];
  const page = open("/lines", answers({ "GET lines": () => used(...lines) }));
  await page.sees("In the last 24 hours, 40 of 1,000 minutes to the outside were used.");
  const rows = [...document.querySelectorAll(".rows li")].map(words);
  const says = [
    "The provider answers.",
    "The provider does not answer.",
    "The call engine has not said yet how this line is.",
    "This page does not know what the server says about this line.",
  ];
  for (const [n, text] of says.entries()) assert.ok(rows[n]?.includes(text), rows[n]);
  assert.ok(!page.says("not in use"));
  assert.ok(!document.querySelector("main .done"), "nothing here is a reason to be glad");
});

test("a line says how it is, and what is wrong with it", async () => {
  const page = open("/lines/7", answers());
  await page.sees("How it is now The provider answers.");
  assert.ok(page.says("2 calls are on it now. In the last 24 hours, 31 of 500 minutes to the"));
  assert.ok(!page.says("The provider sees this phone system at"), "it has not said it");
  assert.ok(!page.says("Compare this with your provider's letter."));
  page.close();

  const wrong = now({
    calls: 1,
    seen_at: "198.51.100.99",
    seen_port: 5062,
    signed_in_elsewhere: true,
    held_back: true,
    why_failed: "The provider says 403.",
    unlisted: ["192.0.2.77"],
    unknown: ["0755509999"],
  });
  const line = { ...wrong, state: "sign_in_failed" as const };
  const other = open("/lines/7", answers({ "GET lines": () => used(line) }));
  for (const text of [
    "The provider does not let this line sign in. The provider says 403.",
    "This line does not sign in, because this machine may be a copy of the one that does.",
    "Somebody else is signed in at the provider with the name of this line.",
    "1 call is on it now.",
    "sees this phone system at 198.51.100.99, port 5062. That is not the address that is set here",
    "not in its networks here. Calls from there do not get in: 192.0.2.77 Compare this with",
    "are not among your numbers here: 0755509999 Compare this with",
  ]) {
    await other.sees(text);
  }
  assert.ok(!other.has("Add"), "nobody is to add what only stands here");
});

test("a line that nobody knows about says so", async () => {
  const line = { ...USED, state: null, now: null, emergency_missing: ["not_known", "proof"] };
  const page = open("/lines/7", answers({ "GET lines": () => ({ ...used(line), lines: null }) }));
  await page.sees("The call engine has not said yet how this line is.");
  assert.ok(!page.says("That has been so since"));
  assert.ok(!page.says("The provider answers"));
});

test("somebody who has tried a line says each thing on its own", async () => {
  const sent: Record<string, unknown>[] = [];
  let line = USED;
  let isThere = false;
  const page = open(
    "/lines/7",
    answers({
      "GET lines": () => used(line),
      "PUT lines/7/proof": (body) => {
        sent.push(body);
        const { both_heard, number_shown, address_right } = body;
        if (!(both_heard && number_shown && address_right)) return new Refused(400, "not_proven");
        if (!isThere) return new Refused(409, "no_test_call");
        if (!("confirm" in body)) return new Refused(403, "confirm_needed");
        line = { ...USED, proof: SOMEBODY, emergency_missing: [] };
        return DONE;
      },
    }),
  );
  await page.sees("Nobody has tried this line as it is now, with a call to a mobile phone.");
  await page.click(TRY);
  await page.sees("Never call 000 for this.");
  assert.ok(page.says("an extension that shows 07 5550 1234 to people outside"));
  await page.click(RIGHT);
  await page.sees("Nothing was saved, because all three have to be right.");
  page.tick("Both sides heard each other");
  page.tick("The mobile phone showed 07 5550 1234");
  page.tick(
    "The provider has said which street address belongs to 07 5550 1234, and it is that of Head office",
  );
  await page.click(RIGHT);
  await page.sees("The server knows of no such call on this line.");
  isThere = true;
  await page.click(RIGHT);
  await page.sees("Emergency services may go to that address.");
  await page.confirm();
  await page.click("Save");
  await page.sees("It is saved that the line Reception was tried.");
  await page.sees("anna has tried this line on");
  assert.ok(page.says("All is done that can be done before such a call."));
  assert.ok(page.says("Never try it by calling 000."), "it still holds");
  assert.ok(!page.has(TRY));
  assert.deepEqual(sent[0], { both_heard: false, number_shown: false, address_right: false });
  const all = { both_heard: true, number_shown: true, address_right: true };
  assert.deepEqual({ ...sent.at(-1), confirm: null }, { ...all, confirm: null });
});

test("whoever finds out that something was wrong takes it back without a code", async () => {
  let line: PhoneLine = { ...USED, proof: { ...SOMEBODY, by: "" }, emergency_missing: [] };
  const page = open(
    "/lines/7",
    answers({
      "GET lines": () => used(line),
      "DELETE lines/7/proof": () => {
        line = USED;
        return DONE;
      },
    }),
  );
  // It was the admin token, and that has no name.
  await page.sees("Somebody has tried this line on");
  await page.click("Something was wrong after all");
  await page.click("It counts as not tried");
  await page.sees("The line Reception counts as not tried now.");
  await until("it can be tried again", () => page.has(TRY));
});

test("before a change is confirmed, the page says how many calls end with it", async () => {
  let ends: unknown = 3;
  const page = open(
    "/lines/7",
    answers({
      "DELETE lines/7": () =>
        new Refused(403, "confirm_needed", null, { ends_calls: ends, emergency: {} }),
    }),
  );
  for (const [calls, text] of [
    [3, "This ends the calls on this line, 3 now. A call to 000 goes on."],
    [0, "This ends the calls on this line. There are none now."],
    [null, "This ends the calls on this line. How many there are is not known. A call to 000"],
  ] as const) {
    ends = calls;
    await page.click("Remove line");
    await page.click("Remove line");
    await page.sees(text);
    await page.click("Back");
    await page.click("Keep it");
    await until("the page again", () => page.dialog() === null);
  }
  const none = { details: { emergency: {} } } as unknown as Parameters<typeof endsCalls>[0];
  assert.equal(endsCalls(none), null);
});

test("the page about 000 says what is missing once lines are used, and never that it works", async () => {
  const reasons = ["no_answer", "held_back", "signed_in_elsewhere", "proof"];
  const lines: PhoneLine[] = [
    { ...USED, state: "no_reply", emergency_missing: reasons },
    { ...USED, id: 8, place: 2, name: "Sales", proof: SOMEBODY, emergency_missing: [] },
    { ...SALES, id: 9, place: 3, state: null, emergency_missing: ["not_known", "route", "proof"] },
  ];
  const office = { ...HEAD_OFFICE, lines: [7, 8, 9] };
  const page = open(
    "/emergency",
    answers({ "GET lines": () => used(...lines), "GET offices": () => [office] }),
  );
  await page.sees("A call to 000 tries these lines in this order.");
  const rows = [...document.querySelectorAll("ol.rows > li")].map(words);
  for (const text of [
    "The provider does not answer.",
    "This line does not sign in here, so they cannot call back.",
    "Somebody else is signed in with its name, so a call back can ring there.",
    "Nobody has tried this line as it is now",
  ]) {
    assert.ok(rows[0]?.includes(text), rows[0]);
  }
  assert.ok(rows[1]?.includes("All is done that can be done before such a call."), rows[1]);
  assert.ok(rows[2]?.includes("The call engine has not said yet how this line is."), rows[2]);
  assert.ok(page.says("No page can tell whether such a call gets through."));
  assert.doesNotMatch(words(document.querySelector("main")), /\b(ready|works)\b/i);
});

test("the pages say what a real server answers about a line in use", async () => {
  let lines = REAL["GET lines, one in trouble"];
  const page = open(
    "/lines/1",
    server({
      "GET lines": () => lines,
      "GET status": () => REAL["GET status"].line_untried,
      "GET limits": () => LIMITS,
    }),
  );
  await page.sees("Do not count on calls to 000 yet");
  await page.sees("The provider says 403.");
  assert.ok(page.says("192.0.2.77"));
  assert.ok(page.says("Nobody has tried this line as it is now"));
  assert.ok(!document.querySelector(".no-line"), "a line answers");
  page.close();
  lines = REAL["GET lines, one that was tried"];
  const tried = open(
    "/lines/1",
    server({
      "GET lines": () => lines,
      "GET status": () => REAL["GET status"].line_tried,
      "GET limits": () => LIMITS,
    }),
  );
  await tried.sees("alice has tried this line on");
  assert.ok(tried.says("All is done that can be done before such a call."));
  assert.ok(!tried.says("Do not count on calls to 000 yet"));

  const refused = REAL["errors about proofs"].map(({ error }) => error);
  const codes = ["not_proven", "no_test_call", "confirm_needed"];
  assert.deepEqual(
    refused.map(({ code }) => code),
    codes,
  );
  const needed = { details: refused[2] } as unknown as Parameters<typeof endsCalls>[0];
  assert.match(endsCalls(needed) ?? "", /, 2 now\. A call to 000 goes on\.$/);
  const [arrive, again] = tryAgain(meansForHelp(needed));
  assert.match(arrive ?? "", /where calls to 000 over \u2068Reception\u2069 arrive/);
  assert.match(again ?? "", /^Somebody has tried \u2068Reception\u2069\. That does not count/);
  const said = REAL["audit entries of proofs"].map((entry) => describe(entry as AuditEntry).text);
  assert.deepEqual(said, [
    "alice said that the phone line Reception was tried, and that all was right",
    "alice took back that the phone line Reception was tried",
  ]);
});

test("a line that is saved for an engine that uses none is never one to be tried", async () => {
  const page = open(
    "/lines/7",
    answers({ "GET lines": () => ({ ...used(LINE), lines: "not_used_yet" }) }),
  );
  await page.sees("not in use");
  assert.ok(!page.has(TRY));
  assert.ok(!page.says("How it is now"));
});
