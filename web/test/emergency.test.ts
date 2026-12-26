// The page about calls to 000. Nothing on it may say that such a call gets through.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { AuditEntry, Extension, Office, PhoneLine } from "../src/api.ts";
import { describe } from "../src/audit.ts";
import { whatThen, withoutRoute } from "../src/help.ts";
import { REAL } from "./answers.ts";
import { LINE, list, SALES } from "./line.ts";
import {
  HEAD_OFFICE,
  open,
  RECEPTION,
  Refused,
  type Server,
  server,
  until,
  words,
} from "./page.ts";

const KITCHEN: Extension = { ...RECEPTION, number: "102", name: "Kitchen" };
const CELLAR: Extension = { ...RECEPTION, number: "103", name: "Cellar", devices: [] };
const HOME: Office = { ...HEAD_OFFICE, lines: [7, 8] };
const WORKSHOP: Office = { ...HEAD_OFFICE, id: 2, name: "Workshop" };
const DONE = { applied: true, lines: "not_used_yet" };
const TITLE = "Calls to 000";

const answers = (lines: PhoneLine[], offices: Office[], more: Server = {}): Server =>
  server({
    "GET extensions": () => [RECEPTION, KITCHEN, CELLAR],
    "GET lines": () => list(...lines),
    "GET offices": () => offices,
    ...more,
  });

/** What the server says about an office whose last one would go. */
const lost = (shown: object | null) => [{ kind: "office", id: 1, name: "Head office", shown }];

/** As the server does it: first whether it is meant, then the password and a code. */
function asking(sent: Record<string, unknown>[], shown: object | null, answer = () => DONE) {
  const [office] = lost(shown);
  return (body: Record<string, unknown>) => {
    sent.push(body);
    if (body.without_emergency !== true) {
      return new Refused(409, "last_route", null, { offices: [{ ...office, why: "x" }] });
    }
    if ("confirm" in body) return answer();
    const emergency = { lines: ["Reception"], offices: lost(shown) };
    return new Refused(403, "confirm_needed", null, { emergency });
  };
}

test("each office has its lines in the order in which calls to 000 try them", async () => {
  // Without anybody who is rung, a line comes after the others, wherever it stands in the list.
  const first = { ...SALES, place: 1 };
  const page = open("/emergency", answers([first, { ...LINE, place: 2 }], [HOME, WORKSHOP]));
  await page.sees("A call to 000 tries these lines in this order.");
  assert.equal(document.title.split(" - ")[0], TITLE);
  assert.ok(page.says("calls to 000 do not go out."), "no line is in use");
  assert.ok(page.says("Never try it by calling 000."));
  const names = [...document.querySelectorAll("ol h3")].map((name) => name.textContent);
  assert.deepEqual(names, ["Reception", "Sales"]);
  assert.ok(page.says("102 Kitchen is rung when they call back."));
  assert.ok(page.says("Nobody has chosen who is rung when emergency services call back."));
  assert.ok(page.says("Nobody has tried this line as it is now, with a call to a mobile phone."));

  // Reception comes first for them too.
  assert.ok(page.says("Calls to 000 from here are to go over the line Reception of Head office."));
  assert.ok(page.says("then see 07 5550 1234, and may go to the address of that office."));
});

test("without any line, the page says to take a mobile phone", async () => {
  const page = open("/emergency", answers([], [HOME]));
  await page.sees("There is no phone line for calls to 000. In an emergency, call from a mobile");
  assert.ok(!page.says("Which address they see"));
});

test("somebody is chosen, and a mistake shows at the choice", async () => {
  const sent: Record<string, unknown>[] = [];
  let line: PhoneLine = SALES;
  const page = open(
    "/emergency",
    answers([], [HOME], {
      "GET lines": () => list(line),
      "PUT lines/8/emergency": (body) => {
        sent.push(body);
        if (body.callback === "103") {
          return new Refused(400, "invalid_callback", null, { field: "callback" });
        }
        const emergency = { lines: ["Sales"], offices: [] };
        if (!("confirm" in body)) return new Refused(403, "confirm_needed", null, { emergency });
        line = { ...SALES, callback: "102", emergency_missing: ["not_used_yet", "proof"] };
        return DONE;
      },
    }),
  );
  await page.click("Choose who is rung for Sales");
  const label = "Who is rung when emergency services call back?";
  const choices = [...page.list(label).options].map((choice) => choice.textContent);
  assert.deepEqual(choices, [
    "Choose one",
    "101 Reception",
    "102 Kitchen",
    "103 Cellar, has no phone",
  ]);
  page.choose(label, "103 Cellar, has no phone");
  await page.click("Save");
  await page.sees("This extension is not there any more.");
  page.choose(label, "102 Kitchen");
  await page.click("Save");
  await page.sees("102 Kitchen (before: nobody)");
  assert.ok(!page.says("can change where calls to 000"), "nobody can have tried it yet");
  await page.confirm();
  await page.click("Save");
  await page.sees("102 Kitchen is now chosen for calls back on Sales.");
  await page.sees("102 Kitchen is rung when they call back.");
  assert.deepEqual(sent[1], { callback: "102" });
});

test("the last one goes only once somebody has said that it is meant", async () => {
  const sent: Record<string, unknown>[] = [];
  let line: PhoneLine = LINE;
  const page = open(
    "/emergency",
    answers([], [HOME], {
      "GET lines": () => list(line),
      "DELETE lines/7/emergency": asking(sent, { id: 1, name: "Head office" }, () => {
        line = { ...LINE, callback: null };
        return DONE;
      }),
    }),
  );
  await page.click("Remove who is rung for Reception");
  await page.sees("call back on 07 5550 1234, 102 Kitchen does not ring any more.");
  const what = "Head office then still has a phone line, but nobody is chosen there who is rung";
  assert.ok(!page.says(what), "nobody has asked the server yet");
  await page.click("Remove");
  await page.sees("Nothing was changed, because this is about calls to 000.");
  assert.ok(page.says(what));
  // Without the tick, the server says the same again.
  await page.click("Remove");
  await until("the second answer", () => sent.length === 2);
  assert.ok(!page.has("Back"));
  page.tick("I know that, and I mean it");
  await page.click("Remove");
  await until("the second step", () => page.has("Back"));
  assert.ok(page.says(what), "whoever confirms it reads it again");
  await page.confirm();
  await page.click("Remove");
  await page.sees("Nobody is chosen for Reception any more.");
  const { confirm, ...rest } = sent[3] ?? {};
  assert.deepEqual([sent[0], sent[1], sent[2], rest], [{}, {}, ...Array(2).fill(MEANT)]);
  assert.ok(confirm);
});

const MEANT = { without_emergency: true };

test("the last line of an office is removed only after a word about calls to 000", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open("/lines/7", answers([LINE], [HOME], { "DELETE lines/7": asking(sent, null) }));
  await page.click("Remove line");
  await page.sees("Head office has no other line for calls to 000.");
  await page.click("Remove line");
  await page.sees("The line Reception was NOT removed.");
  const what = "Head office then has no phone line for calls to 000. In an emergency, call from a";
  assert.ok(page.says(what));
  assert.ok(!page.says("has no other line"), "it is not said twice");
  page.tick("I know that, and I mean it");
  await page.click("Remove line");
  await page.confirm();
  assert.ok(page.says(what));
  await page.click("Remove line");
  await page.sees("The line Reception was removed.");
  assert.deepEqual(sent.slice(0, 2), [{}, MEANT]);
});

test("a line goes to another office only after a word about whose number is shown", async () => {
  const sent: Record<string, unknown>[] = [];
  const page = open(
    "/lines/7",
    answers([LINE], [HOME, WORKSHOP], {
      "PATCH lines/7": asking(sent, { id: 2, name: "Workshop" }),
    }),
  );
  await page.click("Change");
  page.choose("Office", "Workshop");
  await page.click("Change line");
  await page.sees("Whoever calls 000 there shows a number of Workshop, and emergency services may");
  page.tick("I know that, and I mean it");
  await page.click("Change line");
  await page.confirm();
  await page.click("Change line");
  await page.sees("The line Reception was changed.");
  assert.deepEqual(sent.slice(0, 2), [{ office: 2 }, { office: 2, ...MEANT }]);
});

test("once lines are used, what somebody has tried before does not count any more", async () => {
  const lines = [LINE, SALES].map((line) => ({ ...line, emergency_missing: ["proof"] }));
  const page = open(
    "/lines",
    answers([], [HOME], {
      "GET lines": () => ({ ...list(...lines), lines: "used" }),
      "PUT lines/order": () =>
        new Refused(403, "confirm_needed", null, {
          emergency: { lines: ["Reception", "Sales"], offices: [], proofs: ["Sales"] },
        }),
    }),
  );
  await page.click("Change the order");
  await page.click("Move Sales up");
  await page.click("Save the order");
  await page.sees("where calls to 000 over Reception and Sales arrive. Never try it by calling");
  assert.ok(page.says("Somebody has tried Sales. That does not count any more after this"));
});

test("the page says what is missing for a line that a real server knows", async () => {
  let lines = REAL["GET lines, nobody can be rung"];
  const page = open(
    "/emergency",
    server({
      "GET extensions": () => REAL["GET extensions"],
      "GET lines": () => lines,
      "GET offices": () => REAL["GET offices, one with a line"],
    }),
  );
  await page.sees("has no phone");
  lines = REAL["GET lines, one without a route"];
  const other = open(
    "/emergency",
    server({ "GET lines": () => lines, "GET offices": () => REAL["GET offices, one with a line"] }),
  );
  await other.sees("Nobody has chosen who is rung when emergency services call back.");
});

test("what a real server says about an office without a route is understood", () => {
  const errors = REAL["errors about routes"].map(({ error }) => error);
  const lost = errors.filter(({ code }) => code === "last_route");
  const inWords = (offices: unknown) =>
    withoutRoute(offices).map((one) => words({ textContent: whatThen(one) } as Element));
  const said = lost.map(({ offices }) => inWords(offices));
  assert.match(said[0]?.[0] ?? "", /^Office then still has a phone line, but nobody is chosen/);
  assert.match(said[1]?.[0] ?? "", /^Office then has no phone line for calls to 000\./);
  // What is confirmed after it means the same.
  const last = errors.slice(-2).map(({ emergency }) => inWords(emergency?.offices));
  assert.deepEqual(last, said);
});

test("the record says who was chosen, and which office is without somebody", () => {
  const said = (REAL["audit entries of routes"] as AuditEntry[]).map((entry) => {
    const { text, notes } = describe(entry);
    return words({ textContent: [text, ...notes].join(" ") } as Element);
  });
  const rung = "who is rung when emergency services call back on the phone line Reception";
  const who = "Rung when emergency services call back: 102";
  assert.deepEqual(said, [
    `anna chose ${rung} ${who}.`,
    `anna removed ${rung} ${who}, now nothing. ` +
      "Offices with somebody who is rung then: Office, now nothing.",
  ]);
});
