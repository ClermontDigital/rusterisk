import assert from "node:assert/strict";
import { test } from "node:test";

import { readLink } from "./link.ts";

test("a link from a mail plays a message or confirms an address", () => {
  assert.deepEqual(readLink("#key=abc-_9"), { use: "play", key: "abc-_9" });
  assert.deepEqual(readLink("#confirm=abc"), { use: "confirm", key: "abc" });
});

test("a link without a key, or with one that cannot be sent, is none", () => {
  for (const hash of ["", "#", "#key=", "#other=abc", "#key=a%0Ab", "#key=ü", "#key=a b"]) {
    assert.equal(readLink(hash), null, hash);
  }
  assert.equal(readLink(`#key=${"a".repeat(201)}`), null);
});
