// What people see, page by page. The first part is about safety: nobody may come away from these
// pages believing that they can call for help from a phone that cannot.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { FINE, held, LINKED, NO_ANSWER, open, Refused, server, until, words } from "./page.ts";

const UNKNOWN =
  "This page does not know whether these phones can call emergency services. In an emergency, " +
  "call from a mobile phone.";
const NONE =
  "These phones cannot call emergency services. In an emergency, call from a mobile phone.";
/** Whoever opens these pages holds a phone that can, and may be far from the office. */
const ELSEWHERE =
  "Do not count on the office's desk phones in an emergency. Call from a mobile phone.";

/** Above everything else. Only the link for skipping to the page may be before it. */
function beginsWith(text: string): boolean {
  return words(document.body)
    .replace(/^Skip to the page/, "")
    .startsWith(text);
}

test("every page says first whether these phones can call emergency services", async (t) => {
  const never = held(() => {});
  // Only somebody who is signed in can ask how the phone system is.
  const inside = ["in the list", "for one extension", "in the activity", "on the account page"];
  inside.push("on a page that is not there", "with a setup code too many");
  const states: [string, string, Parameters<typeof server>[0], string][] = [
    ["while loading", "/", { "GET session": never.answer }, "Loading"],
    ["without a server", "/", { "GET session": () => NO_ANSWER }, "server does not answer"],
    ["with a strange answer", "/", { "GET session": () => ({ state: "new" }) }, "Try again"],
    ["with an answer that is none", "/", { "GET session": () => null }, "Try again"],
    ["with a fault in a page", "/", { "GET extensions": () => ({}) }, "page has a fault"],
    ["when nobody can sign in", "/", { "GET session": () => ({ state: "off" }) }, "Nobody can"],
    ["before the first account", "/", { "GET session": () => ({ state: "setup" }) }, "Set up"],
    ["for a new person", "/setup", { "GET session": () => ({ state: "signed_out" }) }, "Set up"],
    ["before signing in", "/", { "GET session": () => ({ state: "signed_out" }) }, "Sign in"],
    ["with a setup code too many", "/setup", {}, "You are signed in"],
    ["on a phone that pairs", "/pair", {}, "Pair this phone in the app"],
    ["on a link that is cut", "/voicemail", {}, "Open the link in the email again"],
    ["on a link that loads", "/voicemail#key=k", { "GET voicemail-link": never.answer }, "Loading"],
    [
      "on a link that works",
      "/voicemail#key=k",
      { "GET voicemail-link": () => LINKED },
      "Voicemail for Reception (101)",
    ],
    [
      "on a link that has expired",
      "/voicemail#key=k",
      { "GET voicemail-link": () => new Refused(403, "link_expired") },
      "This link has expired",
    ],
    ["on a link for an address", "/voicemail#confirm=k", {}, "Get voicemail by email?"],
    ["in the list", "/", {}, "Reception"],
    ["for one extension", "/extensions/101", {}, "Pair a mobile phone"],
    ["in the activity", "/activity", {}, "Nothing has happened yet"],
    ["on the account page", "/account", {}, "People who can sign in"],
    ["on a page that is not there", "/x", {}, "no such page"],
    ["when the status is not known", "/", { "GET status": never.answer }, "Reception"],
  ];
  // React reports the fault, which is meant to be here.
  t.mock.method(console, "error", () => {});
  for (const [when, path, answers, text] of states) {
    await t.test(when, async () => {
      const page = open(path, server(answers));
      await page.sees(text);
      const isElsewhere = ["/pair", "/voicemail"].includes(location.pathname);
      const first = isElsewhere ? ELSEWHERE : inside.includes(when) ? NONE : UNKNOWN;
      await until(`it begins with "${first}"`, () => beginsWith(first));
      const band = document.querySelector("aside");
      assert.equal(band?.getAttribute("aria-label"), "Emergency calls");
      page.close();
    });
  }
});

test("before a script runs, and when none ever does, the page is not without words", () => {
  const html = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  const root = html.slice(html.indexOf('<div id="root">'), html.indexOf("</div>"));
  const text = root
    .replace(/<[^>]+>/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  assert.equal(
    text,
    `${ELSEWHERE} Loading. If this stays, load the page again. If it still stays, this browser ` +
      "may be too old for Rusterisk.",
  );
  assert.match(root, /<aside [^>]*aria-label="Emergency calls"/);
  const icons = readFileSync(new URL("../src/ui/icons.tsx", import.meta.url), "utf8");
  const lines = [...root.matchAll(/\sd="([^"]+)"/g)].map(([, line]) => line ?? "");
  assert.equal(lines.length, 3);
  for (const line of lines) assert.ok(icons.includes(`d="${line}"`), "it is the same drawing");
  assert.match(html, /<html lang="en-AU">/);
});

const CANNOT_TELL = "This page cannot tell whether calls work. Try a call to another extension.";

test("nobody is told that calls work when the server stops answering", async () => {
  const page = open("/", server({ "GET session": () => NO_ANSWER }));
  await page.sees(CANNOT_TELL);
  page.close();

  const engine_trouble = { kind: "unreachable", reason: "The call engine cannot be reached." };
  const gone = { ...FINE, engine: "unreachable", engine_trouble };
  let answers = true;
  const later = open(
    "/",
    server({ "GET status": () => (answers ? gone : new Refused(502, "bad_gateway")) }),
  );
  await later.sees("Reception");
  await later.later();
  await later.sees("Calls may not work");
  answers = false;
  await later.later();
  await later.later();
  await later.sees(CANNOT_TELL);
  assert.ok(later.says("What stands below was so when the server last answered, and may have"));
  assert.ok(later.says("Calls may not work"));
  assert.ok(beginsWith(UNKNOWN));
});

test("when nobody can sign in, the page says why and what to do", async () => {
  let state = "off";
  const page = open("/", server({ "GET session": () => ({ state }) }));
  await page.sees("Nobody can sign in for now");
  assert.ok(page.says("docker compose logs server"));
  state = "signed_out";
  await page.click("Try again");
  await until("the page to sign in", () => page.has("Sign in"));
});
