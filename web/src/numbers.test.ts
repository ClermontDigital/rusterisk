import assert from "node:assert/strict";
import { test } from "node:test";

import { ApiError, type NumberTarget, type OurNumber } from "./api.ts";
import {
  choiceOf,
  common,
  numbersIn,
  searchNumbers,
  targetOf,
  theNumbers,
  withCountry,
} from "./numbers.ts";
import { leadingTo } from "./our-numbers.ts";

const NUMBER: OurNumber = {
  number: "+61755501234",
  name: null,
  line: 7,
  is_main: true,
  target: { kind: "extension", extension: "101" },
};
const plain = (text: string | null) =>
  text?.replace(/[\u2068\u2069]/g, "").replaceAll("\u00a0", " ");

/** The code of what is wrong with it. */
function codeOf(text: string): string {
  try {
    numbersIn(text);
  } catch (error) {
    if (error instanceof ApiError) return error.code;
    throw error;
  }
  return "nothing";
}

test("numbers come out of a letter as they stand there, each once", () => {
  assert.deepEqual(numbersIn(" 07 5550 1234,\n(07) 5550-1235;\r\n\n0755501234\n1300 975 707 "), [
    "0755501234",
    "(07) 5550-1235",
    "1300 975 707",
  ]);
  // What is no number at all is for the server to refuse, which says which one it was.
  assert.deepEqual(numbersIn("the main one\n5550 1234"), ["the main one", "5550 1234"]);
  assert.deepEqual(numbersIn(" \n"), []);
});

test("a block becomes all of its numbers", () => {
  const block = ["0755501298", "0755501299", "0755501300"];
  for (const text of [
    "07 5550 1298 to 07 5550 1300",
    "07 5550 1298 - 07 5550 1300",
    "07 5550 1298 TO 300",
    "07 5550 1298\u20131300",
    "(07) 5550-1298 \u2014 (07) 5550-1300",
  ]) {
    assert.deepEqual(numbersIn(text), block, text);
  }
  assert.deepEqual(numbersIn("+61 7 5550 1298 to 99"), ["+61755501298", "+61755501299"]);
});

test("a block that makes no sense is named, and a large one is not cut off", () => {
  for (const text of [
    "07 5550 1299 to 07 5550 1200",
    "07 5550 1200 to 5550 07 1299 11",
    "+61 7 5550 1299 to 00",
    "07 5550 1200 to",
    "07 5550 1200 to 1 to 2",
    "07 5550 1200 to the end",
    "0755501200 to +61755501299",
  ]) {
    const expected = text.endsWith("to") ? "nothing" : "invalid_block";
    assert.equal(codeOf(text), expected, text);
  }
  assert.equal(codeOf("07 5550 1200 to 1299"), "nothing");
  assert.equal(codeOf("07 5550 1200 to 1300"), "too_many_numbers");
  assert.equal(codeOf("07 5550 1200 to 1299, 07 5550 1300"), "too_many_numbers");
  // A slip of the finger must not make a page count to a thousand million.
  assert.equal(codeOf("0755501200 to 0999999999"), "too_many_numbers");
});

test("every target can be chosen, and comes back as it was", () => {
  const targets: NumberTarget[] = [
    { kind: "extension", extension: "101" },
    { kind: "group", group: 7 },
    { kind: "messages", extension: "101" },
    { kind: "closed" },
    { kind: "not_in_use" },
  ];
  for (const target of targets) assert.deepEqual(targetOf(choiceOf(target)), target);
  assert.equal(new Set(targets.map(choiceOf)).size, targets.length);
  assert.equal(targetOf(""), null);
});

test("several have in common only what all of them have", () => {
  const other = { ...NUMBER, number: "+61755501235", line: 8 };
  assert.equal(
    common([NUMBER, other], ({ target }) => choiceOf(target)),
    "extension 101",
  );
  assert.equal(
    common([NUMBER, other], ({ line }) => line),
    null,
  );
  assert.equal(
    common([], ({ line }) => line),
    null,
  );
  assert.equal(plain(theNumbers(["+61755501234"])), "07 5550 1234");
  assert.equal(theNumbers(["+61755501234", "+61755501235"]), "2 numbers");
  assert.equal(plain(theNumbers([withCountry("0755501234")])), "07 5550 1234");
  assert.equal(plain(theNumbers([withCountry("1300 975 707")])), "1300 975 707");
  assert.equal(withCountry("131234"), "+61131234");
  assert.equal(withCountry("5550 1234"), "55501234", "the server knows the area code");
});

test("a number is found by any form of it, its name, and where its calls go", () => {
  const places = { extensions: [], groups: [{ id: 7, name: "Orders" }] as never[] };
  const all: OurNumber[] = [
    NUMBER,
    { ...NUMBER, number: "+61755501235", name: "Repairs", target: { kind: "group", group: 7 } },
  ];
  const found = (query: string) =>
    searchNumbers(all, query, places, []).map(({ number }) => number.slice(-1));
  assert.deepEqual(found(""), ["4", "5"]);
  for (const query of ["5550 1235", "0755501235", "+61755501235", "repair", "ORDERS 07"]) {
    assert.deepEqual(found(query), ["5"], query);
  }
  assert.deepEqual(found("extension 101"), ["4"]);
  assert.deepEqual(found("nothing"), []);
});

test("an extension knows the numbers that lead to it, and not all of a hundred", () => {
  const to = (n: number, target: NumberTarget): OurNumber => ({
    ...NUMBER,
    number: `+6175550120${n}`,
    target,
  });
  const here: NumberTarget = { kind: "extension", extension: "101" };
  assert.equal(
    leadingTo("101", [to(1, { kind: "closed" }), to(2, { kind: "group", group: 101 })]),
    null,
  );
  assert.equal(leadingTo("102", [to(1, here)]), null);
  assert.equal(
    plain(
      leadingTo("101", [to(1, here), to(2, { kind: "messages", extension: "101" }), to(3, here)]),
    ),
    "Calls to 07 5550 1201 and 07 5550 1203 from outside come here. " +
      "Calls to 07 5550 1202 go straight to the voicemail.",
  );
  const many = [1, 2, 3, 4, 5, 6].map((n) => to(n, here));
  assert.match(plain(leadingTo("101", many)) ?? "", /07 5550 1204 and 2 more from outside/);
});
