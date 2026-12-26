import assert from "node:assert/strict";
import { test } from "node:test";

import type { PhoneLine } from "./api.ts";
import {
  callsIn,
  differences,
  EMPTY_LINE,
  formOf,
  type LineForm,
  needsPassword,
  networksIn,
  recorded,
  saysAreaCode,
  settingsIn,
  suggestMinutes,
  textForProvider,
} from "./lines.ts";
import { shownNumber } from "./our-numbers.ts";

test("numbers are written as people here write them", () => {
  const shown = (number: string) => shownNumber(number).replaceAll("\u00a0", " ");
  assert.equal(shown("+61755501234"), "07 5550 1234");
  assert.equal(shown("+61491570156"), "0491 570 156");
  assert.equal(shown("+611300975707"), "1300 975 707");
  assert.equal(shown("+61131234"), "131234");
  for (const other of ["+6491234567", "+61130012345", "1300123456", ""]) {
    assert.equal(shown(other), other);
  }
});

test("only a landline says its area code", () => {
  for (const number of ["07 5550 1234", "(07) 5550-1234", "+61 7 5550 1234", "61755501234"]) {
    assert.ok(saysAreaCode(number), number);
  }
  for (const number of ["5550 1234", "0491 570 156", "+61 491 570 156", "1300 123 456", ""]) {
    assert.ok(!saysAreaCode(number), number);
  }
});

test("addresses can be copied out of a letter in whatever form they stand there", () => {
  const networks = ["203.0.113.0/24", "198.51.100.20", "198.51.100.21"];
  assert.deepEqual(networksIn(" 203.0.113.0/24,198.51.100.20;\n\t198.51.100.21\n"), networks);
  assert.deepEqual(networksIn(" \n, "), []);
});

test("a suggestion is never more than the machine allows", () => {
  assert.deepEqual(suggestMinutes(2, 2000), { all: 500, one: 240 });
  assert.deepEqual(suggestMinutes(11, 2000), { all: 1400, one: 240 });
  assert.deepEqual(suggestMinutes(500, 2000), { all: 2000, one: 240 });
  assert.deepEqual(suggestMinutes(5, 100), { all: 100, one: 100 });
});

test("minutes are said as calls, because each counts as two at least", () => {
  assert.match(callsIn(1000), /1,000 minutes are at most 500 calls\.$/);
});

test("the text for the provider has our address, or says that it is missing", () => {
  assert.match(textForProvider("198.51.100.7", 5062), /^Our address: 198\.51\.100\.7$/m);
  assert.match(textForProvider("198.51.100.7", 5062), /^Our port for this line: UDP 5062$/m);
  assert.match(textForProvider(null, 5062), /^Our address: \(we will tell you\)$/m);
});

test("the text for the provider asks how it knows us, and for no password in a mail", () => {
  const text = textForProvider("198.51.100.7", 5062);
  assert.match(text, /^1\. How you know our phone system: by its address, or by a user name/m);
  assert.match(text, /how you give us the password safely\.$/m);
  assert.doesNotMatch(text, /does not register/);
});

const SIGNS_IN: PhoneLine = {
  id: 7,
  place: 1,
  name: "Reception",
  office: 1,
  server: "sip.provider.example",
  port: null,
  networks: ["203.0.113.0/24"],
  inside: false,
  domain: null,
  from_user: null,
  sign_in: {
    user: "0755501234",
    register: true,
    password: "set",
    password_since: "2026-01-31T09:30:00Z",
  },
  shown_in: "asserted_identity",
  sends: "national",
  calls: 4,
  minutes_a_day: 500,
  our_port: 5062,
  main_number: "+61755501234",
  target: { kind: "not_in_use" },
  callback: null,
  state: "not_used_yet",
  now: null,
  proof: null,
  emergency_missing: [],
};
const LOST: PhoneLine = {
  ...SIGNS_IN,
  sign_in: SIGNS_IN.sign_in && { ...SIGNS_IN.sign_in, password: "unreadable" },
};
const BY_ADDRESS: PhoneLine = { ...SIGNS_IN, sign_in: null };

test("a password is needed where the server would refuse the change without one", () => {
  const needs = (line: PhoneLine, change: Partial<LineForm>) =>
    needsPassword({ ...formOf(line), ...change }, line);
  assert.ok(needsPassword({ ...EMPTY_LINE, knows_us: "password" }, null), "a new line");
  assert.ok(!needsPassword({ ...EMPTY_LINE, knows_us: "address" }, null));
  assert.ok(needs(BY_ADDRESS, { knows_us: "password" }), "it had none");
  assert.ok(needs(SIGNS_IN, { server: "sip.other.example" }));
  assert.ok(needs(LOST, { user: "0755509999" }), "the engine has it only for the old name");
  for (const [line, change] of [
    [SIGNS_IN, {}],
    [SIGNS_IN, { server: " SIP.Provider.Example " }],
    [SIGNS_IN, { user: "0755509999", port: "5060", domain: "other.example" }],
    [SIGNS_IN, { server: "sip.other.example", knows_us: "address" }],
    [LOST, { minutes: "100" }],
    [LOST, { register: false }],
  ] as const) {
    assert.ok(!needs(line, change), JSON.stringify(change));
  }
});

test("a password is sent as it was typed, and only if somebody typed one", () => {
  const form = formOf(SIGNS_IN);
  const saved = { user: "0755501234", register: true };
  assert.deepEqual(settingsIn(form, "").sign_in, saved);
  assert.deepEqual(settingsIn(form, " a b ").sign_in, { ...saved, password: " a b " });
  assert.equal(settingsIn({ ...form, knows_us: "address" }, "a b").sign_in, null);
});

test("what is about to change never says the password", () => {
  const before = settingsIn(formOf(SIGNS_IN), "");
  const none = settingsIn(formOf(BY_ADDRESS), "");
  const said = (...args: Parameters<typeof differences>) =>
    differences(...args).map(({ name, from, to }) => `${name}: ${from}, ${to}`);
  const now = { user: "0755501234", register: false, password: "Not for anybody" };
  assert.deepEqual(said({ sign_in: now, calls: 10 }, before, []), [
    "Password: the one that is saved, the one you entered",
    "Tells the provider where we are: yes, no",
    "Calls at once: 4, 10",
  ]);
  assert.deepEqual(said({ sign_in: now }, none, []), [
    "How the provider knows us: By our address, By a user name and a password",
    "User name: nothing, 0755501234",
    "Password: nothing, the one you entered",
    "Tells the provider where we are: nothing, no",
  ]);
  assert.deepEqual(said({ sign_in: null }, before, []), [
    "How the provider knows us: By a user name and a password, By our address",
  ]);
});

test("what the record says about a field is in the words of the form", () => {
  assert.equal(recorded("minutes_a_day", "2000"), "2,000");
  assert.equal(recorded("shown_in", "asserted_identity"), "P-Asserted-Identity");
  assert.equal(recorded("sends", "national"), "such as 0755501234");
  assert.equal(recorded("port", null), "nothing");
  assert.equal(recorded("port", "5060"), "5060");
  // A newer server can have words that this page does not know.
  assert.equal(recorded("shown_in", "somewhere"), "somewhere");
});
