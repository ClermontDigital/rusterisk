// What no page may say, whoever writes the next one.

import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

const folder = new URL("../src/", import.meta.url);
const names = readdirSync(folder, { recursive: true, encoding: "utf8" }).filter(
  (name) => /\.tsx?$/.test(name) && !name.endsWith(".test.ts"),
);
/** Without comments, and with sentences in one piece that are in several lines in the code. */
const sources = [...names, "../index.html"].map((name): [string, string] => [
  name,
  readFileSync(new URL(name, folder), "utf8")
    .replace(/\/\*.*?\*\/|<!--.*?-->|(?<=^|\s)\/\/[^\n]*/gs, "")
    .replace(/["`]\s*\+\s*["`]/g, "")
    .replace(/\s+/g, " "),
]);

const NEVER: [string, RegExp][] = [
  // Playing messages on a desk phone.
  ["what this phone system does not have", /\*97|desk_listening/],
  // It is a way to lose every phone, and whoever reads a page may not know that.
  ["how to start with an empty database", /START_EMPTY/],
  ["to try a call without saying which", /\btry a call\b(?! to another extension)/i],
  ["to use a mobile phone, where all others say to call from one", /\buse a mobile phone/i],
  [
    "mail, which is on paper for some people",
    /\b(an?|by|change|each|no|sends?|test|the|your) mails?\b|\bmail (about|account|address|from|server)|\bmailed\b/i,
  ],
  ["to look among the unwanted mail", /\bunwanted\b/i],
  ["to press a link", /\bpress(ed)? (the|a|that) link/i],
];

test("the words of all pages are looked at", () => {
  assert.ok(sources.length > 40, `only ${sources.length} found`);
  const all = sources.map(([, text]) => text).join(" ");
  // In several lines in the code.
  assert.match(all, /Try a call to another extension to find out\. Changes are saved, and wait/);
  assert.match(all, /The email was NOT sent, because the email server refused it/);
});

for (const [what, words] of NEVER) {
  test(`what no page says: ${what}`, () => {
    for (const [name, text] of sources) assert.doesNotMatch(text, words, name);
  });
}
