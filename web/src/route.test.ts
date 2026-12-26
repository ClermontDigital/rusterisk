import assert from "node:assert/strict";
import { test } from "node:test";

import { ADD_LINE, extensionPath, linePath, pairingAddress, parseRoute } from "./route.ts";

test("addresses lead to their pages", () => {
  assert.deepEqual(parseRoute("/"), { page: "extensions" });
  assert.deepEqual(parseRoute(extensionPath("101")), { page: "extension", number: "101" });
  assert.deepEqual(parseRoute(linePath(1_767_225_600)), { page: "line", id: 1_767_225_600 });
  assert.deepEqual(parseRoute(ADD_LINE), { page: "add-line" });
  for (const page of [
    "groups",
    "lines",
    "numbers",
    "emergency",
    "systems",
    "activity",
    "account",
    "setup",
    "pair",
    "voicemail",
  ]) {
    assert.deepEqual(parseRoute(`/${page}`), { page });
  }
});

test("anything else is no page", () => {
  for (const path of [
    "/extensions",
    "/extensions/0",
    "/extensions/1234567",
    "/extensions/a",
    "/lines/0",
    "/lines/12345678901",
    "/lines/new",
    "/x",
  ]) {
    assert.deepEqual(parseRoute(path), { page: "unknown" }, path);
  }
});

test("a pairing code stays out of what is sent to a server", () => {
  const address = new URL(pairingAddress("https://pbx.example", "abc/?&"));
  assert.equal(address.origin + address.pathname + address.search, "https://pbx.example/pair");
  assert.equal(new URLSearchParams(address.hash.slice(1)).get("code"), "abc/?&");
});
