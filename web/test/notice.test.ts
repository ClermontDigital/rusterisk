// What people see, page by page. The first part is about safety: nobody may come away from these
// pages believing that they can call for help from a phone that cannot.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import { FINE, held, LINKED, NO_ANSWER, open, Refused, server, until, words } from "./page.ts";

const NO_EMERGENCY_CALLS =
  "These phones cannot call emergency services. In an emergency, call from a mobile phone.";

/** Above everything else. Only the link for skipping to the page may be before it. */
function beginsWithTheNotice(): boolean {
  return words(document.body)
    .replace(/^Skip to the page/, "")
    .startsWith(NO_EMERGENCY_CALLS);
}

test("every page says first that these phones cannot call emergency services", async (t) => {
  const never = held(() => {});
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
    ["on a link that is cut", "/voicemail", {}, "Open the link in the mail again"],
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
    ["on a link for an address", "/voicemail#confirm=k", {}, "Get voicemail by mail?"],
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
      assert.ok(beginsWithTheNotice(), words(document.body).slice(0, 200));
      page.close();
    });
  }
});

test("the notice does not wait for a script", () => {
  const html = readFileSync(new URL("../index.html", import.meta.url), "utf8");
  const body = html.slice(html.indexOf("<body>")).replace(/<!--.*?-->|<[^>]+>/gs, " ");
  assert.ok(body.replace(/\s+/g, " ").trim().startsWith(NO_EMERGENCY_CALLS));
});

test("nobody is told that calls work when the server stops answering", async () => {
  const page = open("/", server({ "GET session": () => NO_ANSWER }));
  await page.sees("This page cannot tell whether calls work. Try a call.");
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
  await later.sees("This page cannot tell whether calls work. Try a call.");
  assert.ok(later.says("This was so when the server last answered, and may have changed."));
  assert.ok(later.says("Calls may not work"));
  assert.ok(beginsWithTheNotice());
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
