// The offices of a site, and where its desk phones stand.

import assert from "node:assert/strict";
import { test } from "node:test";
import { ApiError, type AuditEntry, type Extension, type Office } from "../src/api.ts";
import { describe } from "../src/audit.ts";
import { explain, explainWith } from "../src/errors.ts";
import { meansForHelp, whatTheyShow } from "../src/help.ts";
import { explainLines } from "../src/line-errors.ts";
import { aboutNetworks } from "../src/offices.ts";
import { REAL } from "./answers.ts";
import { LINE, list } from "./line.ts";
import {
  HEAD_OFFICE,
  open,
  type Page,
  RECEPTION,
  Refused,
  type Server,
  server,
  until,
  words,
} from "./page.ts";

const HOME: Office = { ...HEAD_OFFICE, networks: ["192.168.1.0/24"], lines: [7] };
const NORTH: Office = { ...HEAD_OFFICE, id: 2, name: "North", area_code: "03", desk_phones: 1 };
const [PHONE] = RECEPTION.devices;
assert.ok(PHONE);
const KITCHEN: Extension = {
  ...RECEPTION,
  number: "102",
  name: "Kitchen",
  devices: [
    { ...PHONE, username: "d2222", office: 2 },
    { ...PHONE, username: "m3333", kind: "mobile", name: "Anna's phone", platform: "ios" },
  ],
};
const DONE = { applied: true, lines: "not_used_yet" };
const LOGIN = { username: "d4444", password: "the only password", realm: "rusterisk" };
const WHERE = "In which office does the desk phone stand?";
const NETWORKS = "Networks of the phones there";
const AREA_CODE = "Area code of the office";

const site = (offices: Office[], more: Server = {}): Server =>
  server({
    "GET offices": () => offices,
    "GET lines": () => list(LINE),
    "GET extensions": () => [RECEPTION, KITCHEN],
    ...more,
  });

type Bodies = Record<string, unknown>[];

/** Says what is missing until it is there, and what the change means for calls to 000. */
const asking = (sent: Bodies, answer: unknown, phones: unknown[] = []) => ({
  answer: (body: Record<string, unknown>) => {
    sent.push(body);
    if ("confirm" in body) return answer;
    const emergency = { lines: [], offices: [], phones };
    return new Refused(403, "confirm_needed", null, { emergency });
  },
});

async function confirm(page: Page, act: string): Promise<void> {
  await page.confirm();
  await page.click(act);
}

/** What was sent the second time, which has to be the same as the first time. */
function onlyOne([first, second, ...more]: Bodies): unknown {
  const { confirm: _, ...body } = second ?? {};
  assert.deepEqual(body, first);
  assert.deepEqual(more, []);
  return first;
}

const rows = () =>
  [...document.querySelectorAll("main ul.rows > li > div:first-child")].map((row) =>
    [...row.children].map(words),
  );

test("one office has nothing to be told apart from", async () => {
  const page = open("/offices", site([{ ...HEAD_OFFICE, lines: [7] }]));
  await page.sees("Its phone line: Reception");
  assert.deepEqual(rows(), [["Head office", "Its area code is 07.", "Its phone line: Reception"]]);
  assert.ok(page.has("Add office"));
  assert.ok(!page.has("Remove the office Head office"), "a site has to have one");
  assert.ok(!page.says("Where the desk phones stand"));
});

test("before there can be another one, the first needs an area code", async () => {
  const page = open("/offices", site([{ ...HEAD_OFFICE, area_code: null }]));
  await page.sees("Before you can add another office, Head office needs an area code.");
  assert.ok(!page.has("Add office"));
  assert.ok(page.has("Change the office Head office"));
});

test("with several, each says what is there and what is missing", async () => {
  const page = open("/offices", site([HOME, NORTH]));
  await page.sees("Nobody has said it of 101 Reception, d1111.");
  assert.deepEqual(rows(), [
    [
      "Head office",
      "Its area code is 07.",
      "Its phone line: Reception",
      "Phones that call from 192.168.1.0/24 are here.",
      "No desk phone is said to stand here.",
    ],
    [
      "North",
      "Its area code is 03.",
      "It has no phone line of its own. Calls to 000 from here show a number of another office, " +
        "and emergency services may go to the address of that one.",
      "Nobody has said which networks are here.",
      "1 desk phone is said to stand here.",
    ],
  ]);
  assert.ok(page.has("Remove the office North"));
});

test("a new office says what it lacks before somebody confirms it", async () => {
  const sent: Bodies = [];
  const { answer } = asking(sent, { id: 2, ...DONE });
  const page = open("/offices", site([HOME], { "POST offices": answer }));
  await page.click("Add office");
  await until("the form", () => page.dialog());
  page.type("Name", " North ");
  page.choose(AREA_CODE, "03, Victoria and Tasmania");
  page.type(NETWORKS, "192.168.7.0/24, 192.168.8.0/24");
  await page.click("Add office");
  await page.sees("It has no phone line yet.");
  assert.ok(page.says("192.168.7.0/24, 192.168.8.0/24"));
  await confirm(page, "Add office");
  await page.sees("The office North was added.");
  assert.deepEqual(onlyOne(sent), {
    name: "North",
    area_code: "03",
    networks: ["192.168.7.0/24", "192.168.8.0/24"],
  });
  assert.equal(page.dialog(), null);
});

test("what is wrong with a network stands at the field, with the one that it was", async () => {
  let refusal = new Refused(400, "public_network", null, { field: "networks", at: 1 });
  const page = open("/offices", site([HOME, NORTH], { "PATCH offices/2": () => refusal }));
  await page.click("Change the office North");
  await until("the form", () => page.dialog());
  page.type(NETWORKS, "192.168.7.0/24\n203.0.113.7");
  await page.click("Change office");
  await page.sees("203.0.113.7 is on the internet, and not inside an office.");
  assert.equal(page.field(NETWORKS).getAttribute("aria-invalid"), "true");
  const office = { id: 1, name: "Head office" };
  refusal = new Refused(409, "network_taken", null, { field: "networks", at: 0, office });
  await page.click("Change office");
  await page.sees("192.168.7.0/24 is a network of Head office already, or a part of one.");
  refusal = new Refused(400, "invalid_network", null, { field: "networks", at: 1 });
  await page.click("Change office");
  await page.sees("203.0.113.7 is not a network of phones.");
  assert.ok(!page.says("of a provider"));
});

test("only what is new is sent, and what phones show then is said", async () => {
  const sent: Bodies = [];
  const { answer } = asking(sent, DONE, [{ id: 2, name: "North", phones: 3 }]);
  const page = open("/offices", site([HOME, NORTH], { "PATCH offices/2": answer }));
  await page.click("Change the office North");
  await until("the form", () => page.dialog());
  page.type(NETWORKS, "192.168.7.0/24");
  await page.click("Change office");
  await page.sees("Calls to 000 from 3 of the phones then show a number of North");
  assert.ok(page.says("192.168.7.0/24 (before: nothing)"));
  assert.ok(!page.says("(before: 03)"));
  await confirm(page, "Change office");
  await page.sees("The office North was changed.");
  assert.deepEqual(onlyOne(sent), { networks: ["192.168.7.0/24"] });
});

test("an office that is needed stays, and says for what", async () => {
  const used_by = [
    { kind: "line", id: 8, name: "Sales", why: "office" },
    { kind: "extension", id: "102", name: "Kitchen", why: "desk_phone" },
  ];
  const refusal = new Refused(409, "in_use", null, { used_by, more: 0 });
  const page = open("/offices", site([HOME, NORTH], { "DELETE offices/2": () => refusal }));
  await page.click("Remove the office North");
  await page.click("Remove office");
  await page.sees("The office North was NOT removed.");
  assert.ok(
    page.says("the line Sales is in it and a desk phone of extension 102 stands there."),
    words(page.dialog()),
  );
});

test("several desk phones are put into an office at once", async () => {
  const sent: Bodies = [];
  const { answer } = asking(sent, DONE, [{ id: 2, name: "North", phones: 1 }]);
  const page = open("/offices", site([HOME, NORTH], { "PUT desk-phones/office": answer }));
  await page.click("Say where desk phones stand");
  await until("the form", () => page.dialog());
  assert.ok(page.says("101 Reception, d1111 (no office)"));
  assert.ok(page.says("102 Kitchen, d2222 (North)"));
  assert.ok(!words(page.dialog()).includes("m3333"), "an app is where its person is");
  page.choose("Office", "North");
  await page.click("Choose all that are shown");
  await page.sees("2 chosen.");
  await page.click("Save where they stand");
  await page.sees("Calls to 000 from 1 of the phones then show a number of North");
  assert.ok(page.says("Make sure that this phone is there."));
  await confirm(page, "Save where they stand");
  await page.sees("2 desk phones now stand in North.");
  assert.deepEqual(onlyOne(sent), { office: 2, phones: ["d1111", "d2222"] });
});

test("nobody can also know no more where a phone stands", async () => {
  const sent: Bodies = [];
  const { answer } = asking(sent, DONE);
  const page = open("/offices", site([HOME, NORTH], { "PUT desk-phones/office": answer }));
  await page.click("Say where desk phones stand");
  await until("the form", () => page.dialog());
  page.choose("Office", "Nobody knows");
  page.tick("102 Kitchen, d2222 (North)");
  await page.click("Save where they stand");
  await page.sees("nobody knows");
  await confirm(page, "Save where they stand");
  await page.sees("It is open now where 1 desk phone stands.");
  assert.deepEqual(onlyOne(sent), { office: null, phones: ["d2222"] });
});

test("whoever adds a desk phone says where it stands", async () => {
  const sent: Bodies = [];
  const answers = {
    "POST extensions/101/devices": (body: Record<string, unknown>) => {
      sent.push(body);
      return { device: LOGIN, applied: true };
    },
  };
  const page = open("/extensions/101", site([HOME, NORTH], answers));
  await page.sees("Nobody has said in which office it stands.");
  await page.click("Add a desk phone");
  await page.sees(WHERE);
  assert.deepEqual([...page.list(WHERE).options].map(words), [
    "Choose one",
    "Head office",
    "North",
    "I do not know yet",
  ]);
  assert.ok(page.list(WHERE).required);
  page.choose(WHERE, "North");
  await page.click("Add a desk phone");
  await page.sees("the only password");
  assert.deepEqual(sent, [{ office: 2 }]);
  await page.click("I have entered or saved them");
  await until("nothing is over the page", () => page.dialog() === null);
});

test("the page of an extension says where its desk phone stands", async () => {
  const more = { "GET extensions/102/voicemail": () => new Refused(404, "not_found") };
  const page = open("/extensions/102", site([HOME, NORTH], more));
  await page.sees("It stands in North.");
  assert.ok(!page.says("Nobody has said in which office it stands."), "an app has none");
});

test("a new extension can say it too, and does not have to know", async () => {
  const sent: Bodies = [];
  const answers = {
    "POST extensions": (body: Record<string, unknown>) => {
      sent.push(body);
      return { number: "103", name: "Office", device: LOGIN, applied: true };
    },
  };
  for (const [choice, office] of [
    ["North", { office: 2 }],
    ["I do not know yet", {}],
  ] as const) {
    const page = open("/", site([HOME, NORTH], answers));
    await page.click("Add extension");
    await page.sees(WHERE);
    page.type("Number", "103");
    page.type("Name", "Office");
    page.choose(WHERE, choice);
    await page.click("Add extension");
    await page.sees("the only password");
    assert.deepEqual(sent.pop(), { number: "103", name: "Office", ...office });
  }
});

test("with one office nobody is asked where a phone stands", async () => {
  const page = open("/", site([HOME]));
  await page.click("Add extension");
  await until("the form", () => page.dialog());
  // It would be there by then, as in the test before this one.
  await new Promise((resolve) => setTimeout(resolve, 50));
  assert.ok(!page.says(WHERE));
});

test("what a real server answers about several offices is understood", async () => {
  const page = open(
    "/offices",
    site([], {
      "GET offices": () => REAL["GET offices, several"],
      "GET extensions": () => REAL["GET extensions, one in another office"],
    }),
  );
  await page.sees("Phones that call from 192.168.7.0/24 are here.");
  assert.ok(page.says("1 desk phone is said to stand here."));
  assert.ok(page.says("Nobody has said it of 102 Reception, d7."));

  explainWith(explainLines);
  const plain = (text: string) => words({ textContent: text } as Element);
  const starts: Record<string, string> = {
    office_without_area_code:
      "Once there are several offices, each of them needs an area code. Office",
    network_taken: "192.168.1.7 is a network of Office already, or a part of one.",
    public_network: "203.0.113.7 is on the internet, and not inside an office.",
    last_office: "This is the only office, so it has to stay.",
    in_use:
      "This is still needed: the line Sales is in it and a desk phone of extension 101 stands there.",
  };
  const networks = ["203.0.113.7", "192.168.1.7"];
  const codes = [];
  for (const { error } of REAL["errors about offices"]) {
    const { code, message, ...details } = error;
    codes.push(code);
    const refused = new ApiError(code, message, 409, null, details);
    if (code === "confirm_needed") {
      const [said] = meansForHelp(refused).phones.map(whatTheyShow);
      assert.match(
        plain(said ?? ""),
        /^Calls to 000 from 1 of the phones then show a number of North/,
      );
      continue;
    }
    const said = plain(await aboutNetworks(networks, Promise.reject(refused)).catch(explain));
    assert.ok(said.startsWith(starts[code] ?? "?"), said);
  }
  assert.deepEqual(codes.sort(), ["confirm_needed", ...Object.keys(starts)].sort());

  const record = REAL["audit entries of offices"] as AuditEntry[];
  assert.deepEqual(
    record
      .map((entry) => describe(entry))
      .map(({ text, notes }) => plain([text, ...notes].join(" "))),
    [
      "anna added the office North Area code: 03. Networks of the phones there: 192.168.7.0/24.",
      "anna said where desk phones stand Desk phones: 101 (d1). " +
        "Where they stand: nobody knew, now North.",
    ],
  );
});
