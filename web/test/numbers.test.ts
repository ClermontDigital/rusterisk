// Our numbers in the public network, and where calls to them go.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { AuditEntry, Extension, OurNumber } from "../src/api.ts";
import { describe } from "../src/audit.ts";
import { REAL } from "./answers.ts";
import { LINE, list, SALES } from "./line.ts";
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

const KITCHEN: Extension = { ...RECEPTION, number: "102", name: "Kitchen", devices: [] };
const MAIN: OurNumber = {
  number: "+61755501234",
  name: null,
  line: 7,
  is_main: true,
  target: { kind: "extension", extension: "101" },
};
const REPAIRS: OurNumber = {
  ...MAIN,
  number: "+61755501235",
  name: "Repairs",
  is_main: false,
  target: { kind: "group", group: 3 },
};
const FREE: OurNumber = {
  ...MAIN,
  number: "+611300975707",
  is_main: false,
  target: { kind: "closed" },
};
const DONE = { applied: true, lines: "not_used_yet" };
const ORDERS = { id: 3, name: "Orders", number: "600", members: ["101"], seconds: 20, next: null };

/** Every change is refused until there is a confirmation. `sent` gets all of them. */
function site(sent: unknown[], numbers: OurNumber[], more: Server = {}): Server {
  const change = (body: Record<string, unknown>) => {
    sent.push(body);
    return "confirm" in body ? DONE : new Refused(403, "confirm_needed");
  };
  return server({
    "GET extensions": () => [RECEPTION, KITCHEN],
    "GET groups": () => [ORDERS],
    "GET lines": () => list(LINE),
    "GET numbers": () => numbers,
    "POST numbers": change,
    "PATCH numbers": change,
    "DELETE numbers": change,
    "PATCH lines/7": change,
    ...more,
  });
}

/** The second step, and what was sent there without what proves who it is. */
async function confirm(page: Page, act: string, sent: unknown[]): Promise<unknown> {
  await until("the second step", () => page.says("Show that it is you"));
  await page.confirm();
  await page.click(act);
  await until("it is sent", () => sent.length === 2);
  const { confirm, ...body } = sent[1] as Record<string, unknown>;
  assert.deepEqual(confirm, { password: "correct horse battery", totp: "123456" });
  assert.deepEqual(body, sent[0], "it is the same both times");
  return body;
}

test("each number says where calls to it go, and nothing says that they arrive", async () => {
  const page = open("/numbers", site([], [MAIN, REPAIRS, FREE]));
  await page.sees("1300 975 707");
  const rows = [...document.querySelectorAll(".rows li")].map(words);
  const buttons = "ChangeName";
  assert.deepEqual(rows, [
    `07 5550 1234Calls go to 101 Reception.It is the main number of the line Reception.${buttons}`,
    `07 5550 1235, RepairsCalls go to the group Orders.${buttons}Remove`,
    `1300 975 707Calls go nowhere, because the office is closed.${buttons}Remove`,
  ]);
  await page.sees("These numbers are saved, but not in use. This version of Rusterisk makes and");
  assert.doesNotMatch(words(document.querySelector("main")), /ready|connected|works/i);
});

test("a block is added with everything that the form says, after a confirmation", async () => {
  const sent: unknown[] = [];
  const page = open("/numbers", site(sent, [MAIN]));
  await page.click("Add numbers");
  assert.ok(!page.says("Line*") && document.querySelectorAll("dialog select").length === 1);
  page.type("Numbers", "07 5550 1240 to 42, 1300 975 707");
  page.choose("Where calls to them go", "Voicemail of 101 Reception");
  await page.click("Add numbers");
  await page.sees("Add 4 numbers?");
  assert.ok(page.says("07 5550 1240, 07 5550 1241, 07 5550 1242, 1300 975 707"));
  assert.ok(page.says("straight to the voicemail of 101 Reception"));
  const target = { kind: "messages", extension: "101" };
  const numbers = ["0755501240", "0755501241", "0755501242", "1300 975 707"];
  assert.deepEqual(await confirm(page, "Add numbers", sent), {
    line: 7,
    numbers: numbers.map((number) => ({ number, name: null, target, when_closed: null })),
  });
  await page.sees("4 numbers were added. This version of Rusterisk does not use phone lines yet.");
});

test("the question before numbers are added shows them as the server has read them", async () => {
  const sent: unknown[] = [];
  // The line belongs to an office in Sydney, and the server knows that.
  const read = { numbers: ["+61255501240", "+61255501241"] };
  const add = (body: Record<string, unknown>) => {
    sent.push(body);
    return "confirm" in body ? DONE : new Refused(403, "confirm_needed", null, read);
  };
  const page = open("/numbers", site([], [MAIN], { "POST numbers": add }));
  await page.click("Add numbers");
  page.type("Numbers", "5550 1240 to 41");
  page.choose("Where calls to them go", "The office is closed");
  await page.click("Add numbers");
  await page.sees("Add 2 numbers?");
  assert.ok(page.says("02 5550 1240, 02 5550 1241"));
  await confirm(page, "Add numbers", sent);
  await page.sees("2 numbers were added.");

  // One alone stands in the question itself.
  read.numbers = ["+61255501240"];
  sent.length = 0;
  await page.click("Add numbers");
  page.type("Numbers", "5550 1240");
  page.choose("Where calls to them go", "The office is closed");
  await page.click("Add numbers");
  await page.sees("Add 02 5550 1240?");
  await confirm(page, "Add numbers", sent);
  await page.sees("02 5550 1240 was added.");
});

test("what is wrong with a number stands at the field, and says which one it is", async () => {
  let why: unknown;
  const page = open("/numbers", site([], [MAIN], { "POST numbers": () => why }));
  await page.click("Add numbers");
  page.type("Numbers", "07 5550 1299 to 1200");
  page.choose("Where calls to them go", "The office is closed");
  await page.click("Add numbers");
  await page.sees('"07 5550 1299 to 1200" is not a block of numbers.');
  assert.deepEqual(page.changes, [], "the page has found that itself");
  await until("the focus is there", () => document.activeElement?.tagName === "TEXTAREA");
  page.type("Numbers", "07 5550 1235, 07 5550 1234");
  for (const [status, code, field, says] of [
    [400, "invalid_number", "numbers.number", "07 5550 1234 cannot be a number of yours."],
    [409, "number_exists", "numbers.number", "07 5550 1234 is there already."],
    [400, "invalid_numbers", "numbers.number", "07 5550 1234 is in here twice."],
  ] as const) {
    why = new Refused(status, code, null, { field, at: 1 });
    await page.click("Add numbers");
    await page.sees(says);
  }
  const rule = "Messages can only go to an extension that takes them.";
  why = new Refused(409, "breaks_rule", null, { row: "number +61755501235", rule });
  await page.click("Add numbers");
  await page.sees(
    "This extension takes no messages, so calls cannot go straight to its voicemail.",
  );
  why = new Refused(400, "invalid_target", null, { field: "numbers.target", at: 0 });
  await page.click("Add numbers");
  await page.sees("The call cannot go there, because it is not there any more.");
  assert.equal(document.activeElement, page.list("Where calls to them go"));
});

test("only what is new about a number is sent", async () => {
  const sent: unknown[] = [];
  const page = open(
    "/numbers",
    site(sent, [MAIN, REPAIRS], { "GET lines": () => list(LINE, SALES) }),
  );
  await page.click("Change 07\u00a05550\u00a01235");
  await page.click("Change");
  await until("the dialog is gone", () => page.dialog() === null);
  assert.deepEqual(sent, [], "nothing is new");
  await page.click("Change 07\u00a05550\u00a01235");
  page.choose("Line", "Sales");
  await page.click("Change");
  assert.deepEqual(await confirm(page, "Change", sent), { numbers: ["+61755501235"], line: 8 });
  await page.sees("07 5550 1235 was changed.");

  sent.length = 0;
  await page.click("Change 07\u00a05550\u00a01234");
  assert.ok(page.says("It is the main number of its line, so it cannot go to another one."));
  page.choose("Where calls to it go", "102 Kitchen");
  await page.click("Change");
  await page.sees("to 102 Kitchen");
  assert.deepEqual(await confirm(page, "Change", sent), {
    numbers: ["+61755501234"],
    target: { kind: "extension", extension: "102" },
  });
});

test("several numbers are changed at once, and what they do not share stays", async () => {
  const sent: unknown[] = [];
  const page = open("/numbers", site(sent, [MAIN, REPAIRS, FREE]));
  await page.click("Choose several");
  await page.sees("None chosen yet.");
  assert.ok(!page.has("Change") && !page.has("Remove"));
  page.tick("07 5550 1235, Repairs");
  page.tick("1300 975 707");
  await page.sees("2 chosen.");
  await page.click("Change");
  assert.equal(page.list("Where calls to them go").value, "");
  await page.click("Change");
  await until("the dialog is gone", () => page.dialog() === null);
  assert.deepEqual(sent, []);
  await page.click("Change");
  page.choose("Where calls to them go", "The office is closed");
  await page.sees("Whoever calls hears from their own provider that nobody can be reached.");
  page.choose("Where calls to them go", "The number is not in use");
  await page.sees("Whoever calls hears from their own provider that the number is not in use.");
  await page.click("Change");
  await page.sees("07 5550 1235, 1300 975 707");
  assert.deepEqual(await confirm(page, "Change", sent), {
    numbers: ["+61755501235", "+611300975707"],
    target: { kind: "not_in_use" },
  });
  await page.sees("2 numbers were changed.");
  await page.click("Choose several");
  await page.click("Choose all that are shown");
  await page.sees("3 chosen. The main number of a line is with them, so they cannot be removed.");
  assert.ok(!page.has("Remove"));
  await page.click("Stop choosing");
  assert.ok(page.has("Remove 07\u00a05550\u00a01235"));
});

test("a number that is removed is gone after a confirmation, and stays without", async () => {
  const sent: unknown[] = [];
  let numbers = [MAIN, REPAIRS];
  const page = open(
    "/numbers",
    site(sent, [], {
      "GET numbers": () => numbers,
      "DELETE numbers": (body) => {
        sent.push(body);
        if (!("confirm" in body)) return new Refused(403, "confirm_needed");
        numbers = [MAIN];
        return DONE;
      },
    }),
  );
  await page.click("Remove 07\u00a05550\u00a01235");
  await page.sees("Nobody outside reaches you at it any more. Tell the provider as well");
  await page.click("Remove");
  assert.deepEqual(await confirm(page, "Remove", sent), { numbers: ["+61755501235"] });
  await page.sees("07 5550 1235 was removed.");
  await until("it is gone", () => !page.says("Repairs"));

  // Somebody else has made it the main number of its line meanwhile.
  numbers = [MAIN, REPAIRS];
  const used_by = [{ kind: "line", id: 7, name: "Reception", why: "main_number" }];
  const other = open(
    "/numbers",
    site(sent, numbers, {
      "DELETE numbers": () => new Refused(409, "in_use", null, { used_by, more: 0 }),
    }),
  );
  await other.click("Remove 07\u00a05550\u00a01235");
  await other.click("Remove");
  await other.sees("07 5550 1235 was NOT removed. A main number is with them, and it stays");
});

test("a name needs no confirmation, and can go again", async () => {
  const sent: unknown[] = [];
  const page = open(
    "/numbers",
    site([], [MAIN, REPAIRS], {
      "PUT numbers/%2B61755501235/name": (body) => {
        sent.push(body);
        return { applied: true };
      },
    }),
  );
  await page.click("Name of 07\u00a05550\u00a01235");
  assert.equal(page.field("Name").value, "Repairs");
  assert.ok(!page.field("Name").required);
  page.type("Name", " Workshop ");
  await page.click("Save the name");
  await page.sees("The new name is Workshop.");
  await page.click("Name of 07\u00a05550\u00a01235");
  page.type("Name", "");
  await page.click("Save the name");
  await page.sees("It has no name now.");
  assert.deepEqual(sent, [{ name: "Workshop" }, { name: null }]);
});

test("without a line or a setting, the page says what comes first", async () => {
  const none = open("/numbers", site([], [], { "GET lines": () => list() }));
  await none.sees("Add a line first");
  await none.sees("Numbers can be saved here, but they are not used yet.");
  assert.ok(!none.has("Add numbers"));
  const settings_missing = ["RUSTERISK_WARNING_MAIL"];
  const missing = open(
    "/numbers",
    site([], [MAIN], { "GET lines": () => ({ ...list(LINE), settings_missing }) }),
  );
  await missing.sees("A setting is missing");
  assert.ok(!missing.has("Add numbers"));
  assert.ok(missing.has("Change 07\u00a05550\u00a01234"), "that costs nothing");
});

test("nobody is offered a voicemail that this server does not have", async () => {
  const off = { ...FINE, voicemail: { ...FINE.voicemail, state: "off" as const } };
  const page = open("/numbers", site([], [MAIN], { "GET status": () => off }));
  await page.click("Add numbers");
  const choices = [...page.list("Where calls to them go").options].map(words);
  assert.ok(choices.includes("101 Reception"));
  assert.ok(!choices.some((choice) => choice.startsWith("Voicemail")));
});

test("a long list can be searched", async () => {
  const numbers = Array.from({ length: 13 }, (_, n) => ({
    ...REPAIRS,
    number: `+6175550${1200 + n}`,
    name: n === 7 ? "Workshop" : null,
  }));
  const page = open("/numbers", site([], numbers));
  await page.sees("07 5550 1212");
  page.type("Search by number, name or where calls go", "workshop");
  await until("the others are gone", () => !page.says("07 5550 1212"));
  assert.ok(page.says("07 5550 1207"));
  page.type("Search by number, name or where calls go", "nobody");
  await page.sees("Nothing matches.");
});

test("a line gets another main number out of those that people can see", async () => {
  const sent: unknown[] = [];
  const page = open("/lines/7", site(sent, [MAIN, REPAIRS, FREE]));
  await page.sees("2 more numbers are on this line.");
  await page.click("Change the main number");
  const choices = [...page.list("Main number").options].map(words);
  assert.deepEqual(choices, ["07 5550 1234", "07 5550 1235 Repairs"]);
  page.choose("Main number", "07 5550 1235 Repairs");
  await page.click("Change the main number");
  await page.sees("Emergency services see it too.");
  const body = await confirm(page, "Change the main number", sent);
  assert.deepEqual(body, { main_number: "+61755501235" });
  await page.sees("The main number is now 07 5550 1235.");
});

test("the page of an extension names the numbers that lead to it", async () => {
  const messages = { kind: "messages", extension: "101" } as const;
  const page = open("/extensions/101", site([], [MAIN, { ...FREE, target: messages }]));
  await page.sees("Calls to 07 5550 1234 from outside come here.");
  assert.ok(page.says("Calls to 1300 975 707 go straight to the voicemail."));
  const other = open("/extensions/102", site([], [MAIN]));
  await other.sees("When nobody answers");
  assert.ok(!other.says("Numbers outside"));
});

test("the record says which numbers it was about, as people write them", () => {
  const entries = REAL["audit entries of numbers"] as AuditEntry[];
  const said = entries.map((entry) => {
    const { text, notes } = describe(entry);
    return words({ textContent: [text, ...notes].join(" ") } as Element);
  });
  const both = "07 5550 1235, 1300 975 707";
  assert.deepEqual(said, [
    `anna added ${both} to the phone line Reception ` +
      "Where calls to them go: voicemail of extension 102, closed.",
    `anna changed ${both} ` +
      "Where calls to them go: voicemail of extension 102, closed, now not in use.",
    "anna changed the name of 07 5550 1235",
    `anna removed ${both} Line: Reception, now nothing. ` +
      "Where calls to them go: not in use, now nothing.",
  ]);
});
