// What no page may say, whoever writes the next one.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

test("no page speaks of what this phone system does not have", () => {
  const folder = new URL("../src/", import.meta.url);
  const names = readdirSync(folder, { recursive: true, encoding: "utf8" });
  const sources = names.filter((name) => /\.tsx?$/.test(name) && !name.endsWith(".test.ts"));
  assert.ok(sources.length > 40, `only ${sources.length} found`);
  // Another engine, and playing messages on a desk phone.
  const words = /asterisk|\*97|desk_listening/i;
  for (const name of [...sources, "../index.html"]) {
    assert.doesNotMatch(readFileSync(new URL(name, folder), "utf8"), words, name);
  }
});
