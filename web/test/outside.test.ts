// Who can call people outside from an extension, for how long, and which number they see.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Extension, OurNumber, PhoneLine } from "../src/api.ts";
import { date } from "../src/time.ts";
import { LINE, list, SALES } from "./line.ts";
import { open, RECEPTION, Refused, type Server, server, until, words } from "./page.ts";

const LIMITS = { minutes_a_day: 1000, extension_minutes_a_day: 200, allowed: ["landline"] };
const MAIN: OurNumber = {
  number: "+61755501234",
  name: null,
  line: 7,
  is_main: true,
  target: { kind: "extension", extension: "101" },
  shown_by: [],
};
const REPAIRS: OurNumber = {
  ...MAIN,
  number: "+61755501235",
  name: "Repairs",
  is_main: false,
  shown_by: ["101"],
};
const FREE: OurNumber = { ...MAIN, number: "+611300975707", is_main: false };
const CHANGE = "Change calls to the outside";
const SHOWN = "What people see who are called";
const HOW_LONG = "How long it can call people outside";
const DONE = { applied: true, lines: "not_used_yet" };

const site = (extension: Partial<Extension>, more: Server = {}, lines: PhoneLine[] = [LINE]) =>
  server({
    "GET extensions": () => [{ ...RECEPTION, ...extension }],
    "GET lines": () => list(...lines),
    "GET limits": () => (lines.length === 0 ? null : LIMITS),
    "GET numbers": () => (lines.length === 0 ? [] : [MAIN, REPAIRS, FREE]),
    ...more,
  });

test("the page of an extension says for how long it can call, and what people see", async () => {
  for (const [extension, lines, says] of [
    [
      {},
      [LINE],
      "People outside can be called from here as long as everybody, 200 minutes in 24 hours. " +
        "They see the main number of the line.",
    ],
    [
      { shows: "+61755501235", minutes_a_day: 1500 },
      [LINE],
      "People outside can be called from here for 1,500 minutes in 24 hours. They see " +
        "07 5550 1235. If another line has to take the call, they see the main number of that one.",
    ],
    [
      { minutes_a_day: 0 },
      [LINE],
      "Nobody outside can be called from here but emergency services.",
    ],
    [{}, [], "Once there is a phone line, people outside can be called from here."],
  ] as const) {
    const page = open("/extensions/101", site(extension, {}, [...lines]));
    await page.sees(says);
    assert.ok(page.says("This version of Rusterisk makes no calls on phone lines yet."));
  }
});

test("an extension that could call nobody gets minutes only after a look at its phones", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open(
    "/extensions/101",
    site(
      { minutes_a_day: 0 },
      {
        "PUT extensions/101/outside": (body) => {
          sent.push(body);
          if (body.minutes_a_day === 1999) {
            // Somebody has lowered the setting since this page was loaded.
            const details = { field: "minutes_a_day", most: 1000 };
            return new Refused(409, "too_many_minutes", null, details);
          }
          if ("confirm" in body) return DONE;
          const can_call_outside = { extensions: 1, phones: 1 };
          return new Refused(403, "confirm_needed", null, { can_call_outside });
        },
      },
      // A line whose provider shows none but the main number.
      [LINE, { ...SALES, shown_in: "nowhere" }],
    ),
  );
  await page.click(CHANGE);
  await until("the numbers", () => page.list(SHOWN).options.length > 1);
  const choices = (label: string) => [...page.list(label).options].map(words);
  assert.deepEqual(choices(SHOWN), [
    "The main number of the line",
    "07 5550 1234",
    "07 5550 1235 Repairs",
  ]);
  assert.deepEqual(choices(HOW_LONG), [
    "As long as everybody, 200 minutes in 24 hours",
    "Not at all, only emergency services",
    "For minutes of its own",
  ]);
  page.choose(HOW_LONG, "For minutes of its own");
  await page.type("Minutes in 24 hours", "1999");
  await page.click("Save");
  await page.sees("This machine allows 1000 minutes a day at the most.");
  await page.type("Minutes in 24 hours", "300");
  await page.sees("300 minutes are at most 150 calls.");
  page.choose(SHOWN, "07 5550 1235 Repairs");
  await page.click("Save");
  await page.sees("Until now, nobody outside could be called from 101 but emergency services.");
  assert.ok(page.says("07 5550 1235 (before: the main number of the line)"));
  assert.ok(page.says("300 minutes in 24 hours (before: nobody but emergency services)"));
  assert.ok(page.says("Look through its phones first, and remove any that you do not know:"));
  assert.ok(page.says(`added ${date("2026-01-31T09:30:00Z")}`));
  await page.confirm();
  await page.click("Save");
  await page.sees("Calls of 101 Reception to the outside were changed.");
  const { confirm, ...body } = sent[2] ?? {};
  assert.deepEqual(body, { shows: "+61755501235", minutes_a_day: 300 });
  assert.deepEqual(body, sent[1]);
  assert.ok(confirm);
});

test("nothing is sent when nothing is new, and less needs no look at the phones", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open(
    "/extensions/101",
    site(
      { shows: "+61755501235" },
      {
        "PUT extensions/101/outside": (body) => {
          sent.push(body);
          return new Refused(403, "confirm_needed");
        },
      },
    ),
  );
  await page.click(CHANGE);
  await page.click("Save");
  await until("it closes", () => !page.has("Save"));
  assert.deepEqual(sent, []);
  await page.click(CHANGE);
  page.choose(HOW_LONG, "Not at all, only emergency services");
  await page.click("Save");
  await page.sees("nobody but emergency services (before: as long as everybody, 200 minutes");
  assert.ok(!page.says("Look through its phones"));
  assert.ok(!page.says("Number that people see"), "this stays as it is");
  assert.deepEqual(sent, [{ shows: "+61755501235", minutes_a_day: 0 }]);
});

test("a number that somebody has removed meanwhile is still what is chosen", async () => {
  const page = open(
    "/extensions/101",
    site(
      { shows: "+61755501299" },
      {
        "PUT extensions/101/outside": () =>
          new Refused(404, "number_not_found", null, { field: "shows" }),
      },
    ),
  );
  await page.click(CHANGE);
  await until("the numbers", () => page.list(SHOWN).options.length > 3);
  assert.equal(page.list(SHOWN).value, "+61755501299");
  page.choose(HOW_LONG, "Not at all, only emergency services");
  await page.click("Save");
  await page.sees("People who are called cannot see this number.");
});

test("a number that an extension shows says so, and is not removed", async () => {
  const used = { kind: "extension", id: "101", name: "Reception", why: "shown" };
  const page = open(
    "/numbers",
    site(
      { shows: "+61755501235" },
      { "DELETE numbers": () => new Refused(409, "in_use", null, { used_by: [used], more: 0 }) },
    ),
  );
  await page.sees("People see it who are called by 101 Reception.");
  await page.click("Remove 07\u00a05550\u00a01235");
  await page.click("Remove");
  await page.sees("People who are called by 101 Reception see a number that nobody could see");
});

test("the page of the lines names those with minutes of their own", async () => {
  const other = (number: string, minutes_a_day: number | null): Extension => ({
    ...RECEPTION,
    number,
    name: "Hall",
    minutes_a_day,
  });
  const extensions = [other("103", 0), RECEPTION, other("102", 1500), other("104", null)];
  const page = open("/lines", site({}, { "GET extensions": () => extensions }));
  await page.sees("With minutes of their own: 102 Hall (1,500) and 103 Hall (none).");
});
