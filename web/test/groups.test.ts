// Groups, and where a call goes that nobody takes.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Extension, Group } from "../src/api.ts";
import { REAL } from "./answers.ts";
import { FINE, open, RECEPTION, Refused, server, until, words } from "./page.ts";

const KITCHEN: Extension = { ...RECEPTION, number: "102", name: "Kitchen", devices: [] };
const BOTH = [RECEPTION, KITCHEN];
const ORDERS: Group = {
  id: 7,
  name: "Orders",
  number: "600",
  members: ["101", "102"],
  seconds: 20,
  next: null,
};
const NIGHT: Group = { ...ORDERS, id: 8, name: "Night", number: null, members: ["102"] };
const IF_NOBODY = "If nobody answers";
const HOW_LONG = "How many seconds it rings";

test("a group is added with everything that the form says", async () => {
  const list: Group[] = [];
  let sent: unknown;
  const page = open(
    "/groups",
    server({
      "GET extensions": () => BOTH,
      "GET groups": () => [...list],
      "POST groups": (body) => {
        sent = body;
        list.push({ ...(body as unknown as Group), id: 7 });
        return { id: 7, applied: true };
      },
    }),
  );
  await page.sees("Add the first group");
  await page.click("Add group");
  await page.sees("Nobody yet. Choose 1 to 32 extensions.");
  page.type("Name", " Orders ");
  page.type("Number", "600");
  page.tick("102 Kitchen");
  page.tick("101 Reception");
  await page.sees("2 chosen. The most is 32.");
  page.type(HOW_LONG, "25");
  page.choose(IF_NOBODY, "102 Kitchen");
  await page.click("Add group");
  await page.sees("The group Orders was added.");
  assert.deepEqual(sent, {
    name: "Orders",
    number: "600",
    members: ["102", "101"],
    seconds: 25,
    next: { kind: "extension", extension: "102" },
  });
  await page.sees("Its number is 600.");
  assert.ok(page.says("It rings 102 Kitchen and 101 Reception."));
  assert.ok(page.says("If nobody answers within 25 seconds, the call goes to 102 Kitchen."));
});

test("a change to a group sends only what is new", async () => {
  const sent: unknown[] = [];
  const page = open(
    "/groups",
    server({
      "GET extensions": () => BOTH,
      "GET groups": () => [ORDERS, NIGHT],
      "PATCH groups/7": (body) => {
        sent.push(body);
        return { applied: sent.length > 1 };
      },
    }),
  );
  await page.click("Change the group Orders");
  page.type("Number", "");
  page.choose(IF_NOBODY, "Night");
  await page.click("Change group");
  // The engine does not use it yet, and that is said.
  await page.sees("The group Orders was changed. ");
  await until("the form is gone", () => page.dialog() === null);
  await page.click("Change the group Orders");
  page.tick("101 Reception");
  await page.click("Change group");
  await until("the second change", () => sent.length === 2);
  assert.deepEqual(sent, [
    { number: null, next: { kind: "group", group: 8 } },
    { members: ["102"] },
  ]);
});

test("a call cannot go to where it comes from", async () => {
  const page = open(
    "/groups",
    server({ "GET extensions": () => BOTH, "GET groups": () => [ORDERS, NIGHT] }),
  );
  await page.click("Change the group Night");
  const choices = () => [...page.list(IF_NOBODY).options].map(words);
  assert.deepEqual(choices(), ["The call ends", "101 Reception", "102 Kitchen", "Orders"]);
  page.close();

  const other = open(
    "/extensions/101",
    server({ "GET extensions": () => BOTH, "GET groups": () => [ORDERS] }),
  );
  await other.click("Change what happens then");
  const its = [...other.list(IF_NOBODY).options].map(words);
  assert.deepEqual(its, ["The call ends", "102 Kitchen", "Orders"]);
});

test("groups are in the order of their names, and each says what it does", async () => {
  const page = open(
    "/groups",
    server({
      "GET extensions": () => BOTH,
      "GET groups": () => [ORDERS, { ...NIGHT, next: { kind: "group", group: 7 } }],
    }),
  );
  await page.sees("Its number is 600.");
  const names = [...document.querySelectorAll(".rows h2")].map(words);
  assert.deepEqual(names, ["Night", "Orders"]);
  assert.ok(page.says("It has no number, so nobody can dial it."));
  assert.ok(page.says("It rings 102 Kitchen."));
  assert.ok(page.says("If nobody answers within 20 seconds, the call goes to the group Orders."));
  assert.ok(page.says("If nobody answers within 20 seconds, the call ends."));
});

test("without an extension there is nobody for a group", async () => {
  const page = open("/groups", server({ "GET extensions": () => [] }));
  await page.sees("There is nobody for a group yet");
  assert.ok(!page.has("Add group"));
  await page.click("Add the extensions first");
  await until("the list of extensions", () => location.pathname === "/");
});

test("what is wrong stands at the field that it is about", async () => {
  let why = new Refused(500, "internal_error");
  const page = open(
    "/groups",
    server({
      "GET extensions": () => BOTH,
      "GET groups": () => [ORDERS],
      "PATCH groups/7": () => why,
    }),
  );
  await page.click("Change the group Orders");
  const circle = { row: "then of group Orders", rule: "This leads in a circle." };
  for (const [code, details, field, says] of [
    ["name_exists", {}, "Name", "Something else has this name already."],
    ["number_exists", {}, "Number", "A group has this number already."],
    ["extension_exists", {}, "Number", "An extension has this number already."],
    ["invalid_seconds", {}, HOW_LONG, "Phones can ring for 5 to 120 seconds."],
    ["invalid_target", {}, IF_NOBODY, "The call cannot go there"],
    ["breaks_rule", circle, IF_NOBODY, "The call would come back to where it was"],
  ] as const) {
    why = new Refused(409, code, null, details);
    await page.click("Change group");
    await page.sees(says);
    const input = field === IF_NOBODY ? page.list(field) : page.field(field);
    assert.equal(input.getAttribute("aria-invalid"), "true", code);
    // Its hint comes first.
    const about = (input.getAttribute("aria-describedby") ?? "").split(" ").at(-1) ?? "";
    assert.ok(words(document.getElementById(about)).includes(says), code);
    await until(`the focus is on ${field}`, () => document.activeElement === input);
    // Once, and not at the end of the form as well.
    assert.equal(words(page.dialog()).split(says).length, 2, code);
  }
  why = new Refused(400, "invalid_member", null, { field: "members", at: 1 });
  await page.click("Change group");
  await page.sees("One of these extensions is not there any more.");
  why = new Refused(409, "breaks_rule", null, { row: "group Orders", rule: "Something else." });
  await page.click("Change group");
  await page.sees("the phone system would refuse it");
});

test("a group that is still needed stays, and the page says who needs it", async () => {
  const needed = REAL["errors about groups"].find(({ error }) => error.code === "in_use");
  assert.ok(needed);
  const { code, message: _, ...details } = needed.error;
  let isNeeded = true;
  const page = open(
    "/groups",
    server({
      "GET extensions": () => BOTH,
      "GET groups": () => (isNeeded ? [ORDERS] : []),
      "DELETE groups/7": () => {
        if (isNeeded) return new Refused(409, code, null, details);
        return { applied: true };
      },
    }),
  );
  await page.click("Remove the group Orders");
  await page.sees("Nobody can call 600 any more. The extensions in it stay");
  await page.click("Remove group");
  await page.sees("The group Orders was NOT removed.");
  assert.ok(page.says("calls that nobody takes at extension 101 go to it"));
  isNeeded = false;
  await page.click("Remove group");
  await page.sees("The group Orders was removed.");
  await page.sees("Add the first group");
  assert.equal(document.activeElement?.tagName, "H1");
});

test("the page of an extension says what happens when nobody answers", async () => {
  let its: Partial<Extension> = { seconds: 30, next: null };
  let sent: unknown;
  const answers = server({
    "GET extensions": () => [{ ...RECEPTION, ...its }, KITCHEN],
    "GET groups": () => [ORDERS],
    "PUT extensions/101/unanswered": (body) => {
      sent = body;
      its = body;
      return { applied: true };
    },
  });
  const page = open("/extensions/101", answers);
  await page.sees("If nobody answers within 30 seconds, the call ends.");
  await page.click("Change what happens then");
  page.type(HOW_LONG, "15");
  page.choose(IF_NOBODY, "Orders");
  await page.click("Change");
  await page.sees("What happens when nobody answers 101 was changed.");
  assert.deepEqual(sent, { seconds: 15, next: { kind: "group", group: 7 } });
  await page.sees("If nobody answers within 15 seconds, the call goes to the group Orders.");

  // Without a phone nothing rings, so there is nothing to wait for.
  its = { ...its, devices: [] };
  await page.later();
  await page.sees("Calls go straight to the group Orders, because there is no phone here.");
  assert.ok(!page.says("within 15 seconds"));
});

test("a server that knows no groups yet is not asked for what happens then", async () => {
  const { seconds: _, next: __, ...older } = RECEPTION;
  const page = open(
    "/extensions/101",
    server({
      "GET extensions": () => [older],
      "GET groups": () => new Refused(404, "not_found"),
    }),
  );
  await page.sees("Voicemail");
  assert.ok(!page.says("When nobody answers"));
});

test("with many extensions, those for a group can be searched for", async () => {
  const many = Array.from({ length: 13 }, (_, n) => ({
    ...RECEPTION,
    number: String(101 + n),
    name: n === 9 ? "Zoe" : `Desk ${n}`,
  }));
  const page = open("/groups", server({ "GET extensions": () => many }));
  await page.click("Add group");
  page.tick("101 Desk 0");
  page.type("Search by number, name or phone", "zoe");
  await until("one is left", () => document.querySelectorAll(".choices label").length === 1);
  page.tick("110 Zoe");
  // Those that are out of sight stay chosen.
  await page.sees("2 chosen. The most is 32.");
});

test("a notice says so when a group does not work as it should", async () => {
  const rule = "Left out: 103 is not there.";
  const status = { ...FINE, problems: [{ row: "group Orders", rule }] };
  const page = open("/", server({ "GET status": () => status }));
  await page.sees("Group Orders does not work as it should");
  assert.ok(page.says(`Calls to it may not ring everybody who is in it. ${rule}`));
});
