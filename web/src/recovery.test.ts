import assert from "node:assert/strict";
import { test } from "node:test";

import { recoveryCodesFile } from "./recovery.ts";

test("the file says what the codes are for, and has one on each line", () => {
  const lines = recoveryCodesFile("anna", ["aaaa-bbbb", "cccc-dddd"], "https://pbx.example")
    .trimEnd()
    .split("\n");
  assert.equal(lines[0], "Recovery codes for anna at https://pbx.example");
  assert.deepEqual(lines.slice(-2), ["aaaa-bbbb", "cccc-dddd"]);
});
