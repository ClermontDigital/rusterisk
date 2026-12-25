import assert from "node:assert/strict";
import { test } from "node:test";

import { extensionPath, pairingAddress, parseRoute } from "./route.ts";

test("addresses lead to their pages", () => {
  assert.deepEqual(parseRoute("/"), { page: "extensions" });
  assert.deepEqual(parseRoute(extensionPath("101")), { page: "extension", number: "101" });
  for (const page of ["groups", "activity", "account", "setup", "pair", "voicemail"]) {
    assert.deepEqual(parseRoute(`/${page}`), { page });
  }
});

test("anything else is no page", () => {
  for (const path of [
    "/extensions",
    "/extensions/0",
    "/extensions/1234567",
    "/extensions/a",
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
