// New extensions, phones and people, once somebody can call people outside with them.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { AuditEntry, Extension } from "../src/api.ts";
import { describe } from "../src/audit.ts";
import { REAL } from "./answers.ts";
import {
  FINE,
  open,
  type Page,
  RECEPTION,
  Refused,
  type Server,
  server,
  until,
  words,
} from "./page.ts";

const LIMITS = { minutes_a_day: 5000, extension_minutes_a_day: 1500, allowed: ["landline"] };
const LOGIN = { username: "d2222", password: "the only password", realm: "rusterisk" };
const NEW = { number: "103", name: "Kitchen", device: LOGIN, applied: true };
const HOW_LONG = "How long it can call people outside";
const YES = "Delete all this and change the name";

/** Says what is missing until it is there, as for whatever can cost money. */
function confirming(sent: Record<string, unknown>[], answer: unknown) {
  return (body: Record<string, unknown>) => {
    sent.push(body);
    return "confirm" in body ? answer : new Refused(403, "confirm_needed");
  };
}

const site = (more: Server, extension: Partial<Extension> = {}) =>
  server({
    "GET limits": () => LIMITS,
    "GET extensions": () => [{ ...RECEPTION, ...extension }],
    ...more,
  });

async function fillIn(page: Page): Promise<void> {
  await page.click("Add extension");
  await until("the form", () => page.dialog());
  page.type("Number", "103");
  page.type("Name", "Kitchen");
}

/** The second step says what it is for. */
async function confirm(page: Page, says: string, act: string): Promise<void> {
  await page.sees(says);
  assert.ok(page.says("People outside can be called from"));
  assert.ok(page.says("and that can cost money."));
  await page.confirm();
  await page.click(act);
}

test("a new extension calls nobody outside unless somebody says so", async () => {
  const sent: Record<string, unknown>[] = [];
  const answers = {
    "POST extensions": (body: Record<string, unknown>) => {
      sent.push(body);
      return NEW;
    },
  };
  const page = open("/", site(answers));
  await fillIn(page);
  await page.sees(HOW_LONG);
  assert.deepEqual([...page.list(HOW_LONG).options].map(words), [
    "Not at all, only emergency services",
    "As long as everybody, 1,500 minutes in 24 hours",
  ]);
  await page.click("Add extension");
  await page.sees("the only password");
  assert.deepEqual(sent, [{ number: "103", name: "Kitchen" }]);
});

test("without a line there is nothing to choose", async () => {
  const page = open("/", server({ "POST extensions": () => NEW }));
  await fillIn(page);
  await page.click("Add extension");
  await page.sees("the only password");
  assert.ok(!page.says(HOW_LONG));
});

test("one that calls outside needs the password and a code", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open("/", site({ "POST extensions": confirming(sent, NEW) }));
  await fillIn(page);
  await page.sees(HOW_LONG);
  page.choose(HOW_LONG, "As long as everybody, 1,500 minutes in 24 hours");
  await page.click("Add extension");
  await confirm(page, "Add extension 103?", "Add extension");
  await page.sees("Set up the phone for 103");
  assert.ok(page.says("the only password"));
  const { confirm: proof, ...body } = sent[1] ?? {};
  assert.deepEqual(body, { number: "103", name: "Kitchen", minutes_a_day: null });
  assert.deepEqual(body, sent[0]);
  assert.deepEqual(proof, { password: "correct horse battery", totp: "123456" });
});

test("a mistake shows in the first step, where it can be put right", async () => {
  const refused = new Refused(409, "extension_exists", null, { field: "number" });
  const page = open("/", site({ "POST extensions": () => refused }));
  await fillIn(page);
  await page.sees(HOW_LONG);
  page.choose(HOW_LONG, "As long as everybody, 1,500 minutes in 24 hours");
  await page.click("Add extension");
  await until("it is said", () => page.field("Number").getAttribute("aria-invalid") === "true");
  assert.ok(!page.says("Your password"));
});

test("a desk phone that can call outside needs them as well", async () => {
  const sent: Record<string, unknown>[] = [];
  const answer = { device: LOGIN, applied: true };
  const page = open(
    "/extensions/101",
    site({ "POST extensions/101/devices": confirming(sent, answer) }),
  );
  await page.click("Add a desk phone");
  await confirm(page, "Add a desk phone to 101?", "Add a desk phone");
  await page.sees("the only password");
  await page.click("I have entered or saved them");
  await until("nothing is over the page", () => page.dialog() === null);
  await page.sees("A desk phone was added to 101.");
  assert.deepEqual(
    sent.map((body) => Object.keys(body)),
    [[], ["confirm"]],
  );
});

test("whoever goes back has added nothing, and can begin again", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open(
    "/extensions/101",
    site({ "POST extensions/101/devices": confirming(sent, {}) }),
  );
  await page.click("Add a desk phone");
  await page.sees("Add a desk phone to 101?");
  await page.click("Back");
  await until("nothing is over the page", () => page.dialog() === null);
  await page.click("Add a desk phone");
  await page.sees("Add a desk phone to 101?");
  assert.equal(sent.length, 2);
});

test("a code for a phone that can call outside is shown only after that", async () => {
  const sent: Record<string, unknown>[] = [];
  const pairing = { code: "abcd", expires_at: new Date(Date.now() + 600_000).toISOString() };
  const page = open(
    "/extensions/101",
    site({
      "GET status": () => FINE,
      "POST extensions/101/pairing": confirming(sent, pairing),
      "DELETE extensions/101/pairing": () => undefined,
    }),
  );
  await page.click("Pair a mobile phone");
  await page.click("Show the code");
  await page.sees("Whoever scans the code can do that.");
  assert.ok(!page.says("scan this code"));
  await confirm(page, "Show a code for 101?", "Show the code");
  await page.sees("scan this code");
  await until("only one dialog", () => document.querySelectorAll("dialog").length === 1);
  await page.click("Cancel the code and close");
  await until("it is closed", () => page.dialog() === null);
  assert.equal(page.changes.at(-1), "DELETE extensions/101/pairing");
});

test("a new person who can call outside is confirmed, and what goes is said again", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open(
    "/extensions/101",
    site({ "POST extensions/101/new-person": confirming(sent, { applied: true }) }),
  );
  await page.click("New person");
  await until("the question", () => page.dialog());
  page.type("Name of the new person", "Ben");
  page.type("Type 101 to show that you mean it", "101");
  await page.click(YES);
  await page.sees("Gone for good after this:");
  await confirm(page, "Give 101 to Ben?", YES);
  await page.sees("101 is now for Ben, with an empty mailbox.");
  assert.equal(page.dialog(), null);
  assert.deepEqual(
    sent.map(({ name }) => name),
    ["Ben", "Ben"],
  );
});

test("the record says that a new extension can call outside", () => {
  const said = (REAL["audit entries of phones that call outside"] as AuditEntry[]).map((entry) => {
    const { text, notes } = describe(entry);
    // Which phones they are depends on all other answers of that test.
    return [text, ...notes].join(" ").replace(/ d\d+/, " d1");
  });
  assert.deepEqual(said, [
    "anna added extension 103 with the desk phone d1 " +
      "Minutes a day for calls to the outside: 0, now as many as everybody.",
    "anna added the desk phone d1 to extension 103",
  ]);
});
