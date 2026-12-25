// Phone lines. Nothing on these pages may say that one works.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { AuditEntry, Extension, Limits, LineList, PhoneLine } from "../src/api.ts";
import { describe } from "../src/audit.ts";
import { forgetDraft } from "../src/draft.ts";
import { REAL } from "./answers.ts";
import {
  ANNA,
  held,
  NO_ANSWER,
  NO_LINES,
  open,
  type Page,
  RECEPTION,
  Refused,
  server,
  until,
  words,
} from "./page.ts";

const KITCHEN: Extension = {
  ...RECEPTION,
  number: "102",
  name: "Kitchen",
  devices: RECEPTION.devices.map((device) => ({ ...device, username: "d2222" })),
};
const LINE: PhoneLine = {
  id: 7,
  place: 1,
  name: "Reception",
  office: 1,
  server: "sip.provider.example",
  port: null,
  networks: ["203.0.113.0/24", "198.51.100.20"],
  inside: false,
  domain: null,
  from_user: null,
  shown_in: "asserted_identity",
  sends: "national",
  calls: 4,
  minutes_a_day: 500,
  our_port: 5062,
  sign_in: null,
  main_number: "+61755501234",
  target: { kind: "extension", extension: "101" },
  callback: "102",
  state: "not_used_yet",
  emergency_missing: ["not_used_yet", "proof"],
};
const SALES: PhoneLine = {
  ...LINE,
  id: 8,
  place: 2,
  name: "Sales",
  main_number: "+61491570156",
  target: { kind: "not_in_use" },
  callback: null,
  emergency_missing: ["not_used_yet", "route", "proof"],
};
const LIMITS: Limits = {
  minutes_a_day: 1000,
  extension_minutes_a_day: 200,
  allowed: ["landline", "mobile"],
};
const NOT_WORKING =
  "This version of Rusterisk makes and takes no calls on phone lines yet, and calls to 000 do not " +
  "go out.";
const DONE = { applied: true, lines: "not_used_yet" };
const list = (...items: PhoneLine[]): LineList => ({ ...NO_LINES, next_port: 5064, items });

/** Refuses until there is a confirmation, as the server does, and keeps what was sent. */
function confirming(sent: unknown[], answer: () => unknown, details = {}) {
  return (body: Record<string, unknown>) => {
    sent.push(body);
    return "confirm" in body ? answer() : new Refused(403, "confirm_needed", null, details);
  };
}

async function fillIn(page: Page): Promise<void> {
  await page.sees("Before you begin");
  page.type("Name", " Reception ");
  page.type("Server", "sip.provider.example ");
  page.choose("How the provider knows us", "By our address");
  page.type("Addresses of the provider", "203.0.113.0/24,\n 198.51.100.20");
  page.type("Calls at once", "4");
  page.type("Main number", "07 5550 1234");
  page.choose("Where calls to it go", "101 Reception");
  page.choose("Who is rung when emergency services call back?", "102 Kitchen");
}

test("the first line is added with everything that the form says, after a confirmation", async () => {
  const sent: Record<string, unknown>[] = [];
  let items: PhoneLine[] = [];
  const page = open(
    "/lines",
    server({
      "GET extensions": () => [RECEPTION, KITCHEN],
      "GET lines": () => ({ ...NO_LINES, items }),
      "POST lines": confirming(
        sent,
        () => {
          items = [LINE];
          return { id: 7, our_port: 5062, ...DONE };
        },
        { can_call_outside: { extensions: 2, phones: 2 } },
      ),
    }),
  );
  await page.sees("Add the first line");
  assert.ok(page.says(`Lines can be saved here, but they are not used yet. ${NOT_WORKING}`));
  await page.click("Add line");
  await fillIn(page);
  page.type("Minutes a day on this line", "400");
  page.tick("1800 numbers");
  await page.click("Add line");
  await until("the second step", () => page.dialog());
  assert.ok(page.says("every phone here can call the outside, 2 in all"));
  assert.ok(page.says("101 Reception: the desk phone d1111"));
  await page.confirm();
  await page.click("Add line");
  await page.sees("The line Reception was added. This version of Rusterisk does not use phone");
  assert.equal(location.pathname, "/lines/7");

  const { confirm, ...line } = sent[1] ?? {};
  assert.deepEqual(sent[0], line, "it is the same both times");
  assert.deepEqual(confirm, { password: "correct horse battery", totp: "123456" });
  assert.deepEqual(line, {
    office: 1,
    server: "sip.provider.example",
    port: null,
    networks: ["203.0.113.0/24", "198.51.100.20"],
    inside: false,
    domain: null,
    from_user: null,
    shown_in: "asserted_identity",
    sends: "national",
    calls: 4,
    minutes_a_day: 400,
    name: "Reception",
    main_number: "07 5550 1234",
    sign_in: null,
    target: { kind: "extension", extension: "101" },
    callback: "102",
    limits: {
      minutes_a_day: 500,
      extension_minutes_a_day: 240,
      allowed: ["landline", "mobile", "free"],
    },
  });
});

/** For phones, and nobody else has to see it. */
const SECRET = "Not for anybody";
const SIGNS_IN: PhoneLine = {
  ...LINE,
  sign_in: {
    user: "0755501234",
    register: true,
    password: "set",
    password_since: "2026-01-31T09:30:00Z",
  },
};

test("the password of a new line is sent, and no page keeps it or shows it", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open(
    "/lines/add",
    server({
      "GET extensions": () => [RECEPTION, KITCHEN],
      "POST lines": confirming(sent, () => ({ id: 7, our_port: 5062, ...DONE })),
    }),
  );
  await fillIn(page);
  assert.ok(!page.says("Password of the line"), "it needs none");
  page.choose("How the provider knows us", "By a user name and a password");
  await page.sees("Password of the line");
  const field = () => page.field("Password of the line");
  page.type("User name", " 0755501234 ");
  page.type("Password of the line", `${SECRET} `);
  await page.sees("This begins or ends with a space.");
  page.type("Password of the line", SECRET);
  assert.equal(field().type, "password");
  assert.equal(field().autocomplete, "new-password", "a browser must not put another one here");
  assert.ok(field().required);

  // Somebody looks for the letter meanwhile.
  await page.click("All lines");
  await page.sees("Add the first line");
  await page.click("Add line");
  await page.sees("Password of the line");
  assert.equal(page.field("User name").value, " 0755501234 ");
  assert.equal(field().value, "");
  page.type("Password of the line", SECRET);

  await page.click("Add line");
  await until("the second step", () => page.dialog());
  assert.match(
    words(page.dialog()),
    /By the user name .?0755501234.? and the password you entered/,
  );
  assert.ok(!page.says(SECRET));
  await page.confirm();
  await page.click("Add line");
  await page.sees("The line Reception was added.");
  const sign_in = { user: "0755501234", register: true, password: SECRET };
  assert.deepEqual(
    sent.map((line) => line.sign_in),
    [sign_in, sign_in],
  );
});

test("another server needs the password again, and nothing else does", async () => {
  const sent: Record<string, unknown>[] = [];
  let answer: unknown = new Refused(400, "password_needed", null, { field: "sign_in.password" });
  const page = open(
    "/lines/7",
    server({
      "GET lines": () => list(SIGNS_IN),
      "PATCH lines/7": (body) => {
        sent.push(body);
        return answer;
      },
    }),
  );
  await page.sees("By a user name and a password");
  assert.ok(page.says("0755501234"));
  assert.ok(page.says("No page shows it."));
  await page.click("Change");
  const field = () => page.field("Password of the line");
  assert.ok(!field().required);
  assert.ok(page.says("One is saved, and no page shows it. Leave this empty to keep it."));
  page.tick("Tell the provider where this phone system is. Most need that for calls to you.");
  await page.click("Change line");
  // An old page can be wrong about that, and then the server says it.
  await page.sees("Enter the password as well.");
  await until("the focus is there", () => document.activeElement === field());
  assert.deepEqual(sent.pop(), { sign_in: { user: "0755501234", register: false } });

  page.tick("Tell the provider where this phone system is. Most need that for calls to you.");
  page.type("Server", "sip.other.example");
  await page.sees("This is another server. Enter the password that belongs to it");
  assert.ok(field().required);
  page.type("Password of the line", SECRET);
  answer = new Refused(403, "confirm_needed");
  await page.click("Change line");
  await page.sees("the one you entered (before: the one that is saved)");
  assert.ok(!page.says(SECRET));
  assert.deepEqual(sent, [
    {
      server: "sip.other.example",
      sign_in: { user: "0755501234", register: true, password: SECRET },
    },
  ]);
});

test("a password that is lost is asked for, and holds nothing else up", async () => {
  const sent: Record<string, unknown>[] = [];
  const lost = SIGNS_IN.sign_in && { ...SIGNS_IN.sign_in, password: "unreadable" as const };
  const page = open(
    "/lines/7",
    server({
      "GET lines": () => list({ ...SIGNS_IN, sign_in: lost }),
      "PATCH lines/7": confirming(sent, () => DONE),
    }),
  );
  await page.sees("The server cannot read it any more. Enter it again");
  await page.click("Change");
  assert.ok(page.says("The server cannot read the saved one any more."));
  page.type("Calls at once", "2");
  await page.click("Change line");
  await page.sees("2 (before: 4)");
  assert.deepEqual(sent.pop(), { calls: 2 });
  await page.click("Back");
  page.choose("How the provider knows us", "By our address");
  await page.click("Change line");
  await page.sees("The password of this line is deleted here.");
  assert.deepEqual(sent.pop(), { calls: 2, sign_in: null });
});

test("a later line brings no limits, and says the area code only if nothing else does", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open(
    "/lines/add",
    server({
      "GET extensions": () => [RECEPTION, KITCHEN],
      "GET lines": () => list(LINE),
      "GET offices": () => [{ id: 1, name: "Head office", area_code: null, lines: [7] }],
      "POST lines": confirming(sent, () => ({ id: 8, our_port: 5064, ...DONE })),
    }),
  );
  await fillIn(page);
  assert.ok(!page.says("Area code of the office"), "the number says it");
  assert.ok(!page.says("What people can call"));
  page.type("Main number", "0491 570 156");
  await page.sees("Area code of the office");
  page.choose("Area code of the office", "07, Queensland");
  page.choose("Who is rung when emergency services call back?", "Nobody yet");
  page.choose("Where calls to it go", "Nobody has said it yet");
  await page.click("Add line");
  await until("the second step", () => page.dialog());
  assert.ok(!page.says("This is the first line"));
  const [line] = sent;
  assert.equal(line?.area_code, "07");
  assert.equal(line?.callback, null);
  assert.deepEqual(line?.target, { kind: "not_in_use" });
  assert.ok(line && !("limits" in line));
});

test("what is wrong stands at its field, and costs no code", async () => {
  let why = new Refused(400, "invalid_network", null, { field: "networks", at: 1 });
  const page = open(
    "/lines/add",
    server({ "GET extensions": () => [RECEPTION, KITCHEN], "POST lines": () => why }),
  );
  await fillIn(page);
  const mistakes: [Refused, string, string][] = [
    [why, "Addresses of the provider", "198.51.100.20 is not an address of a provider."],
    [
      new Refused(400, "private_network", null, { field: "networks", at: 0 }),
      "Addresses of the provider",
      "203.0.113.0/24 is an address inside an office.",
    ],
    [
      new Refused(400, "invalid_number", null, { field: "main_number" }),
      "Main number",
      "This cannot be the main number of a line.",
    ],
    [
      new Refused(409, "number_exists", null, { field: "main_number" }),
      "Main number",
      "Another line has this number already.",
    ],
    [
      new Refused(409, "too_many_minutes", null, { field: "limits.minutes_a_day", most: 2000 }),
      "Minutes a day for everybody together",
      "This machine allows 2000 minutes a day at the most.",
    ],
    [
      new Refused(400, "invalid_user", null, { field: "from_user" }),
      "Name in our address",
      "This name has 1 to 128 letters",
    ],
  ];
  for (const [refusal, label, text] of mistakes) {
    why = refusal;
    await page.click("Add line");
    await page.sees(text);
    const field = page.field(label);
    await until(`the focus is on ${label}`, () => document.activeElement === field);
    assert.equal(field.getAttribute("aria-invalid"), "true");
    assert.equal(page.dialog(), null, "nobody is asked for a code");
  }
  // It opened by itself, because the last mistake is in there.
  assert.ok(document.querySelector("details")?.open);

  why = new Refused(409, "setting_missing", null, { settings: ["RUSTERISK_SMTP_SERVER"] });
  await page.click("Add line");
  await page.sees("Whoever runs the server has to set RUSTERISK_SMTP_SERVER there first.");
});

test("what was typed is there again for the same person only", async () => {
  let session: object = ANNA;
  const answers = server({
    "GET session": () => session,
    "GET extensions": () => [RECEPTION, KITCHEN],
    "DELETE session": () => undefined,
  });
  const page = open("/lines/add", answers);
  await fillIn(page);
  await page.click("All lines");
  await page.sees("Add the first line");
  await page.click("Add line");
  await page.sees("Before you begin");
  assert.equal(page.field("Main number").value, "07 5550 1234");

  session = { ...ANNA, account: { name: "ben" } };
  const other = open("/lines/add", answers);
  await other.sees("Before you begin");
  assert.equal(other.field("Main number").value, "");

  other.type("Main number", "07 5550 9999");
  await other.click("Sign out");
  await until("nobody is signed in", () => !other.says("Before you begin"));
  const again = open("/lines/add", answers);
  await again.sees("Before you begin");
  assert.equal(again.field("Main number").value, "");
});

test("a lost answer does not say whether the line was added", async () => {
  forgetDraft();
  const page = open(
    "/lines/add",
    server({
      "GET extensions": () => [RECEPTION, KITCHEN],
      "POST lines": confirming([], () => NO_ANSWER),
    }),
  );
  await fillIn(page);
  await page.click("Add line");
  await until("the second step", () => page.dialog());
  await page.confirm();
  await page.click("Add line");
  await page.sees("this page cannot tell whether the line was added");
  forgetDraft();
});

test("without the settings of the machine nobody fills in a form for nothing", async () => {
  const answers = server({
    "GET lines": () => ({
      ...NO_LINES,
      settings_missing: ["RUSTERISK_WARNING_MAIL", "RUSTERISK_MOST_MINUTES_A_DAY"],
      most_minutes_a_day: null,
    }),
  });
  for (const path of ["/lines", "/lines/add"]) {
    const page = open(path, answers);
    await page.sees("Settings are missing");
    assert.ok(page.says("RUSTERISK_WARNING_MAIL: who gets an email about each change"));
    assert.ok(!page.has("Add line"));
  }
  const full = open("/lines", server({ "GET lines": () => ({ ...list(LINE), next_port: null }) }));
  await full.sees("There are 1 lines, and that is the most that there can be.");
  assert.ok(!full.has("Add line"));
});

test("the list says where calls go, and that no line is in use", async () => {
  const page = open(
    "/lines",
    server({
      "GET extensions": () => [RECEPTION, KITCHEN],
      "GET lines": () => list(LINE, SALES),
      "GET limits": () => LIMITS,
    }),
  );
  await page.sees(`These lines are saved, but not in use. ${NOT_WORKING}`);
  const names = [...document.querySelectorAll(".rows h2")].map(words);
  assert.deepEqual(names, ["Reception", "Sales"]);
  await page.sees("Calls to 07 5550 1234 go to 101 Reception.");
  assert.ok(page.says("Calls to 0491 570 156 go nowhere, because nobody has said where."));
  assert.ok(page.says("Nobody is rung when emergency services call back."));
  assert.ok(page.says("not in use yet"));
  await page.sees("In 24 hours, everybody together can call for 1,000 minutes, and one extension");
  assert.ok(page.says("People can call landlines and mobile phones, and no other numbers but"));
  assert.ok(page.says("Its area code is 07."));
});

test("no page about lines says that one works", async () => {
  for (const path of ["/lines", "/lines/7", "/lines/add"]) {
    const page = open(path, server({ "GET lines": () => list(LINE), "GET limits": () => LIMITS }));
    await page.sees(NOT_WORKING);
    assert.ok(!document.querySelector("main .done"), path);
    assert.doesNotMatch(words(document.querySelector("main")), /\b(ready|connected|works)\b/i);
  }
});

test("a line says what to let in, what is missing for 000, and never to try that", async () => {
  const page = open(
    "/lines/8",
    server({
      "GET extensions": () => [RECEPTION, KITCHEN],
      "GET lines": () => list(LINE, { ...SALES, our_port: 5064, from_user: "61491570156" }),
    }),
  );
  await page.sees("The provider reaches this phone system at 198.51.100.7, UDP 5064.");
  assert.ok(page.says("has to let in UDP 5064, and UDP 10000 to 10519 for sound"));
  assert.ok(page.says("203.0.113.0/24"));
  assert.ok(page.says("Name in our address"));
  assert.ok(!page.says("Domain in our address"), "it has none");
  assert.ok(page.says("Do not rely on this line for calls to 000:"));
  assert.ok(page.says("Nobody is rung when emergency services call back."));
  assert.ok(page.says("Nobody has seen yet that a call over this line reaches them."));
  assert.ok(page.says("Never try it by calling 000."));
  page.close();

  const inside = open(
    "/lines/7",
    server({ "GET lines": () => list({ ...LINE, inside: true, networks: ["192.168.1.2"] }) }),
  );
  await inside.sees("nothing has to be let in from the internet for this line");
  const gone = open("/lines/9", server({ "GET lines": () => list(LINE) }));
  await gone.sees("This line is not there. It may have been removed.");
});

test("a change to a line sends only what is new, and shows what it was", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open(
    "/lines/7",
    server({
      "GET lines": () => list(LINE),
      "PATCH lines/7": confirming(sent, () => DONE),
    }),
  );
  await page.click("Change");
  page.type("Server", "sip.other.example");
  page.type("Minutes a day on this line", "1500");
  await page.click("Change line");
  await page.sees("sip.other.example (before: sip.provider.example)");
  assert.ok(page.says("1,500 (before: 500)"));
  await page.confirm();
  await page.click("Change line");
  await page.sees("The line Reception was changed.");
  assert.equal(page.dialog(), null);
  const change = { server: "sip.other.example", minutes_a_day: 1500 };
  assert.deepEqual(sent[0], change);
  assert.deepEqual({ ...sent[1], confirm: null }, { ...change, confirm: null });

  await page.click("Change");
  await page.click("Change line");
  await until("the form is gone", () => page.dialog() === null);
  assert.equal(sent.length, 2, "nothing was new");
});

test("a wrong code leaves the form as it is, and Back leads to it", async () => {
  let isWrong = true;
  const page = open(
    "/lines/7",
    server({
      "GET lines": () => list(LINE),
      "PATCH lines/7": confirming([], () => (isWrong ? new Refused(403, "confirm_failed") : DONE)),
    }),
  );
  await page.click("Change");
  page.type("Calls at once", "10");
  await page.click("Change line");
  await page.sees("10 (before: 4)");
  await page.confirm();
  await page.click("Change line");
  await page.sees("The password or the code is wrong.");
  assert.equal(page.field("Your password").value, "correct horse battery");
  assert.equal(page.field("Code from your authenticator").value, "");
  await page.click("Back");
  await until("the form again", () => page.has("Cancel"));
  assert.equal(page.field("Calls at once").value, "10");
  isWrong = false;
  await page.click("Change line");
  await page.confirm();
  await page.click("Change line");
  await page.sees("The line Reception was changed.");
});

test("a line is removed after a word about its number and about 000", async () => {
  let items = [LINE, { ...SALES, office: 2 }];
  const page = open(
    "/lines/7",
    server({
      "GET lines": () => list(...items),
      "GET offices": () => [
        { id: 1, name: "Head office", area_code: "07", lines: [7] },
        { id: 2, name: "Workshop", area_code: "07", lines: [8] },
      ],
      "DELETE lines/7": confirming([], () => {
        items = items.slice(1);
        return DONE;
      }),
    }),
  );
  await page.click("Remove line");
  await page.sees("nobody reaches you at 07 5550 1234 any more");
  assert.ok(page.says("Head office has no other line for calls to 000."));
  await page.click("Remove line");
  await page.confirm();
  await page.click("Remove line");
  await page.sees("The line Reception was removed.");
  assert.equal(location.pathname, "/lines");
  assert.ok(!page.dialog());
});

test("the order is changed step by step, and saved once", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open(
    "/lines",
    server({
      "GET lines": () => list(LINE, SALES, { ...SALES, id: 9, name: "Third" }),
      "PUT lines/order": confirming(sent, () => DONE),
    }),
  );
  await page.click("Change the order");
  await page.click("Move Third up");
  await page.click("Move Third up");
  // There is nothing above the first one.
  await page.click("Move Third up");
  await page.click("Move Reception down");
  await page.click("Save the order");
  await page.confirm();
  await page.click("Save the order");
  await page.sees("The order of the lines was changed.");
  assert.deepEqual(sent[0], { lines: [9, 8, 7] });
});

test("the limits are changed, also below what the machine allows now", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open(
    "/lines",
    server({
      "GET lines": () => ({ ...list(LINE), most_minutes_a_day: 600 }),
      "GET limits": () => LIMITS,
      "PUT limits": confirming(sent, () => DONE),
    }),
  );
  await page.click("Change the limits");
  assert.ok(page.says("This machine allows 600 minutes a day at the most."));
  page.type("Minutes a day for everybody together", "900");
  page.tick("Mobile phones, which begin with 04");
  await page.click("Change the limits");
  await page.sees("900 (before: 1,000)");
  assert.ok(page.says("People can call landlines, and no other numbers but emergency services."));
  await page.confirm();
  await page.click("Change the limits");
  await page.sees("The limits for calls to the outside were changed.");
  assert.deepEqual(sent[0], {
    minutes_a_day: 900,
    extension_minutes_a_day: 200,
    allowed: ["landline"],
  });
});

test("names need no confirmation, and an area code does", async () => {
  const sent: Record<string, unknown>[] = [];
  const naming = held(() => ({ applied: true }));
  const page = open(
    "/lines",
    server({
      "PUT offices/1/name": (body) => {
        sent.push(body);
        return { applied: true };
      },
      "PATCH offices/1": confirming(sent, () => DONE),
      "GET lines": () => list(LINE),
      "PUT lines/7/name": naming.answer,
    }),
  );
  await page.click("Rename the office Head office");
  page.type("Name", "Workshop");
  await page.click("Rename");
  await page.sees("The new name is Workshop.");
  await page.click("Change the area code of Head office");
  page.choose("Area code of the office", "03, Victoria and Tasmania");
  await page.click("Change the area code");
  await page.sees("03 (before: 07)");
  await page.confirm();
  await page.click("Change the area code");
  await page.sees("The area code of Head office was changed.");
  assert.deepEqual(sent.slice(0, 2), [{ name: "Workshop" }, { area_code: "03" }]);

  await page.click("Reception");
  await page.click("Rename");
  page.type("Name", "Front desk");
  await page.click("Rename");
  naming.release();
  await page.sees("The new name is Front desk.");
});

test("the ports for sound are those of the engine", async () => {
  const limits = new URL("../../crates/types/src/limits.rs", import.meta.url);
  const ports = /SOUND_PORTS: RangeInclusive<u16> = (\d+)\.\.=(\d+);/.exec(
    readFileSync(limits, "utf8"),
  );
  const { SOUND_PORTS } = await import("../src/lines.ts");
  assert.equal(SOUND_PORTS, `${ports?.[1]} to ${ports?.[2]}`);
});

test("the pages say what the server really answers about a line", async () => {
  const real = REAL["GET lines"];
  const page = open(
    "/lines/1",
    server({
      "GET extensions": () => [RECEPTION, KITCHEN],
      "GET lines": () => real,
      "GET offices": () => REAL["GET offices, one with a line"],
    }),
  );
  await page.sees("Calls to 07 5550 1234 go to 101 Reception.");
  assert.ok(page.says("Whoever is called over this line sees 07 5550 1234."));
  assert.ok(page.says("If emergency services call back, 102 Kitchen is rung."));
  const { text, notes } = describe(REAL["audit entry of lines/1"] as AuditEntry);
  assert.equal(text, "anna changed the phone line Reception");
  assert.deepEqual(notes, ["Calls at once: 4, now 10."]);
  const codes = REAL["errors about lines"].map(({ error }) => [error.code, error.field, error.at]);
  assert.deepEqual(codes, [
    ["confirm_needed", undefined, undefined],
    ["private_network", "networks", 1],
    ["too_many_minutes", "limits.minutes_a_day", undefined],
    ["password_needed", "sign_in.password", undefined],
  ]);
});

test("the pages say what the server really answers about a line that signs in", async () => {
  let lines = REAL["GET lines, one signs in"];
  const page = open("/lines/1", server({ "GET lines": () => lines }));
  await page.sees("By a user name and a password");
  assert.ok(page.says("No page shows it."));
  page.close();
  lines = REAL["GET lines, one with a lost password"];
  const lost = open(
    "/lines/1",
    server({ "GET lines": () => lines, "GET status": () => REAL["GET status"].line_password }),
  );
  await lost.sees("The server cannot read it any more.");
  await lost.sees("The password of a phone line has to be entered again");

  const notes = (entry: unknown) => describe(entry as AuditEntry).notes;
  assert.deepEqual(notes(REAL["audit entry of lines/1, which signs in now"]), [
    "Signs in with a user name and a password: no, now yes.",
    "Tells the provider where we are: yes.",
  ]);
  assert.deepEqual(notes(REAL["audit entry of lines/1, with another password"]), [
    "User name: a new one, which is not shown.",
    "Password: a new one, which is not shown.",
  ]);
});
