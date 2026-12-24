import assert from "node:assert/strict";
import { test } from "node:test";

import type { Device, Extension } from "./api.ts";
import {
  exactPhoneName,
  inOrder,
  phoneCount,
  phoneName,
  search,
  suggestNumber,
} from "./extensions.ts";

const desk: Device = {
  username: "d00aa",
  kind: "desk",
  name: null,
  platform: null,
  created_at: "2026-01-31T09:30:00Z",
};
const mobile: Device = {
  ...desk,
  username: "d11bb",
  kind: "mobile",
  name: "René's phone",
  platform: "ios",
};
const extension = (number: string, name: string, devices: Device[] = []): Extension => ({
  number,
  name,
  devices,
  nearly_full: false,
});
const ALL = [
  extension("1000", "Warehouse"),
  extension("99", "Front desk", [desk]),
  extension("101", "René", [mobile]),
];
const found = (query: string) => search(ALL, query).map(({ number }) => number);

test("the search looks at numbers, names and phones", () => {
  assert.deepEqual(found("10"), ["1000", "101"]);
  assert.deepEqual(found("DESK front"), ["99"]);
  assert.deepEqual(found("rene"), ["101"]);
  assert.deepEqual(found("d00aa"), ["99"]);
  assert.deepEqual(found("  "), ["1000", "99", "101"]);
  assert.deepEqual(found("front 101"), []);
});

test("the search does not run two fields together", () => {
  assert.deepEqual(search([extension("10", "1 Hall")], "101"), []);
});

test("numbers are in the order in which people count", () => {
  assert.deepEqual(
    inOrder(ALL).map(({ number }) => number),
    ["99", "101", "1000"],
  );
});

test("the suggested number is free, and nobody else has it", () => {
  const after = (...numbers: string[]) => suggestNumber(numbers.map((n) => extension(n, "x")));
  assert.equal(after(), "101");
  assert.equal(after("101"), "102");
  assert.equal(after("105"), "107");
  assert.equal(after("109"), "113");
  assert.equal(after("116"), "120");
  assert.equal(after("999999"), "");
  // Six digits that start with 13 reach a business.
  assert.equal(after("129999"), "140000");
  assert.equal(after("1299"), "1300");
});

test("phones are counted and named in words", () => {
  assert.equal(phoneCount([]), "No phone");
  assert.equal(phoneCount([desk]), "1 desk phone");
  assert.equal(phoneCount([desk, desk, mobile]), "2 desk phones, 1 mobile phone");
  assert.equal(phoneName(desk), "the desk phone d00aa");
  assert.equal(phoneName(mobile), "the mobile phone \u2068René's phone\u2069");
});

test("two phones with the same name are told apart", () => {
  const lost = { ...mobile, username: "d22cc", created_at: "2025-06-15T12:00:00Z" };
  const names = [mobile, lost].map(exactPhoneName);
  assert.match(names[0] ?? "", /^the mobile phone .*René's phone.*, username d11bb, added .*2026/);
  assert.match(names[1] ?? "", /, username d22cc, added .*2025/);
  assert.match(exactPhoneName(desk), /^the desk phone d00aa, added .*2026/);
});
