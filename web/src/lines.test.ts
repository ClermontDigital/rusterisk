import assert from "node:assert/strict";
import { test } from "node:test";

import {
  callsIn,
  networksIn,
  recorded,
  saysAreaCode,
  shownNumber,
  suggestMinutes,
  textForProvider,
} from "./lines.ts";

test("numbers are written as people here write them", () => {
  const shown = (number: string) => shownNumber(number).replaceAll("\u00a0", " ");
  assert.equal(shown("+61755501234"), "07 5550 1234");
  assert.equal(shown("+61491570156"), "0491 570 156");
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

test("what the record says about a field is in the words of the form", () => {
  assert.equal(recorded("minutes_a_day", "2000"), "2,000");
  assert.equal(recorded("shown_in", "asserted_identity"), "P-Asserted-Identity");
  assert.equal(recorded("sends", "national"), "such as 0755501234");
  assert.equal(recorded("port", null), "nothing");
  assert.equal(recorded("port", "5060"), "5060");
  // A newer server can have words that this page does not know.
  assert.equal(recorded("shown_in", "somewhere"), "somewhere");
});
