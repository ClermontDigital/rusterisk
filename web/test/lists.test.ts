// What the pages show has to be what the server has, and people have to find their way.

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { AuditEntry, Device, Extension, SessionState, Status } from "../src/api.ts";
import {
  ANNA,
  FINE,
  focusOn,
  held,
  hurry,
  NO_ANSWER,
  open,
  type Page,
  pass,
  RECEPTION,
  Refused,
  type Server,
  server,
  until,
  VOICEMAIL,
  words,
} from "./page.ts";

const PHONE: Device = {
  username: "d-lost",
  kind: "mobile",
  name: "Anna's iPhone",
  platform: "ios",
  created_at: "2025-06-15T12:00:00Z",
};
const NEW_PHONE = { ...PHONE, username: "d-new", created_at: "2026-01-31T12:00:00Z" };
/** The buttons that remove a phone. */
const REMOVE = '.rows button[aria-label^="Remove"]';
const TWO_PHONES: Extension = { ...RECEPTION, devices: [PHONE, NEW_PHONE] };

test("a change whose answer was lost shows in the list, whether it was made or not", async () => {
  const list: Extension[] = [RECEPTION];
  const page = open(
    "/",
    server({
      "GET extensions": () => [...list],
      "POST extensions": () => {
        list.push({ ...RECEPTION, number: "102", name: "Kitchen" });
        return NO_ANSWER;
      },
    }),
  );
  await page.click("Add extension");
  page.type("Name", "Kitchen");
  await page.click("Add extension");
  await page.sees("102 Kitchen");
});

test("what a name may hold is said before a name is refused", async () => {
  const RULE = "Up to 40 letters, digits, spaces, dots, apostrophes and hyphens.";
  for (const [path, button] of [
    ["/", "Add extension"],
    ["/extensions/101", "Rename"],
    ["/extensions/101", "New person"],
  ] as const) {
    const page = open(path, server());
    await page.click(button);
    await until(`the rule after ${button}`, () => words(page.dialog()).includes(RULE));
    page.close();
  }
  const source = readFileSync(new URL("../../crates/types/src/text.rs", import.meta.url), "utf8");
  assert.match(source, /A name is 1 to 40 letters, digits, spaces, dots, apostrophes or hyphens,/);
});

test("what others changed shows when someone comes back to the page", async () => {
  let name = "Reception";
  const page = open("/", server({ "GET extensions": () => [{ ...RECEPTION, name }] }));
  await page.click("Delete extension 101");
  await page.sees("Nobody can call Reception on 101 any more");
  name = "Someone else";
  page.comeBack();
  // Also where someone is about to say yes to something.
  await page.sees("Nobody can call Someone else on 101 any more");
});

test("nobody is asked to remove a phone without knowing which one", async () => {
  let devices = [PHONE, NEW_PHONE];
  const page = open(
    "/extensions/101",
    server({
      "GET extensions": () => [{ ...TWO_PHONES, devices }],
      "DELETE devices/d-lost": () => {
        devices = [NEW_PHONE];
        return { applied: true };
      },
    }),
  );
  await page.sees("Anna's iPhone");
  const labels = [...document.querySelectorAll(REMOVE)].map((button) =>
    button.getAttribute("aria-label"),
  );
  assert.equal(new Set(labels).size, 2, String(labels));
  assert.match(labels[0] ?? "", /username d-lost, added .*2025/);

  document.querySelector<HTMLElement>(REMOVE)?.focus();
  document.querySelector<HTMLElement>(REMOVE)?.click();
  await until("the question", () => page.dialog());
  const question = words(page.dialog());
  assert.match(question, /Added.*2025/);
  assert.match(question, /d-lost/);
  assert.match(question, /more than one phone with this name/);
  await page.click("Remove phone");
  await page.sees("username d-lost, cannot sign in any more");
  await until("the phone is gone", () => document.querySelectorAll(REMOVE).length === 1);
  // The button that had the focus is gone too.
  assert.equal(document.activeElement?.tagName, "H1");
});

test("when a removal was refused, the page says that the phone is still there", async () => {
  let why = "sign_in_off";
  const page = open(
    "/extensions/101",
    server({
      "GET extensions": () => [TWO_PHONES],
      "GET status": () => ({ ...FINE, ignored_settings: ["RUSTERISK_URL"] }),
      "DELETE devices/d-lost": () => {
        if (why === "sign_in_off") return new Refused(503, why);
        return why === "" ? NO_ANSWER : new Refused(404, why);
      },
      "DELETE extensions/101": () => new Refused(503, "sign_in_off"),
    }),
  );
  await page.sees("nothing can be changed here. A lost phone cannot be removed either.");
  document.querySelector<HTMLElement>(REMOVE)?.click();
  await page.click("Remove phone");
  await page.sees("This phone was NOT removed. Whoever has it can still use it.");
  assert.ok(page.says("Nothing was changed."));
  // It is not said when it may not be so.
  for (const [code, says] of [
    ["", "see whether it was done"],
    ["not_found", "Someone else may have removed it"],
  ] as const) {
    why = code;
    await page.click("Remove phone");
    await until(says, () => words(page.dialog()).includes(says));
    assert.ok(!page.says("NOT removed"), code);
  }
  await page.click("Keep it");
  await page.click("Delete extension");
  await page.click("Delete extension 101");
  await page.sees("Extension 101 was NOT deleted. Whoever has a phone of it can still use that.");
});

test("a stolen phone can be removed as soon as nothing holds the database any more", async () => {
  let isHeld = true;
  let status: Status = FINE;
  const page = open(
    "/extensions/101",
    server({
      "GET extensions": () => [isHeld ? TWO_PHONES : RECEPTION],
      "GET status": () => status,
      "DELETE devices/d-lost": () =>
        isHeld ? new Refused(503, "database_held", 60) : { applied: true },
    }),
  );
  await until("the phones", () => document.querySelector(REMOVE));
  document.querySelector<HTMLElement>(REMOVE)?.click();
  await page.click("Remove phone");
  await page.sees("This phone was NOT removed. Whoever has it can still use it.");
  assert.ok(page.says("because another program holds its database"));
  isHeld = false;
  // It is the same button, and does not count down first.
  await page.click("Remove phone");
  await until("it is closed", () => !page.dialog());
  assert.deepEqual(page.changes, ["DELETE devices/d-lost", "DELETE devices/d-lost"]);
  // The call engine has just said so. What is wrong later can be the opposite.
  const DONE = "username d-lost, cannot sign in any more.";
  await page.sees(DONE);
  status = { ...FINE, journal: "failing" };
  await page.later();
  await page.sees("The page Activity may miss");
  await until("the old message has gone", () => !page.says(DONE));
});

const NOT_DONE = "If you were changing something, it was not done.";
const UNSURE = "This page cannot tell whether your last change was done.";
/** It can be that nobody can sign in, for example after a copy was put back. */
const NO_WAY_IN = "If signing in does not work, open “I cannot sign in” below.";
const SIGNED_OUT = new Refused(401, "unauthorized");

async function rename(page: Page): Promise<void> {
  await page.click("Rename");
  await until("the form", () => page.dialog());
  await page.click("Rename");
}

test("after a sign-out, the page says whether a change was done only when it knows", async () => {
  let isIn = true;
  let asked = 0;
  const only = (answer: () => unknown) => () => (isIn ? answer() : SIGNED_OUT);
  const answers = server({
    "GET session": () => (isIn ? ANNA : { state: "signed_out" }),
    "GET status": () => {
      asked += 1;
      return isIn ? FINE : SIGNED_OUT;
    },
    "GET extensions": only(() => [RECEPTION]),
    "GET extensions/101/voicemail": only(() => VOICEMAIL),
  });

  // Refused for that reason, so it was not done.
  let page = open("/extensions/101", { ...answers, "PATCH extensions/101": () => SIGNED_OUT });
  await rename(page);
  await page.sees(NOT_DONE);
  assert.ok(page.says(NO_WAY_IN));

  // On its way when the page heard of it from something else.
  const renaming = held(() => ({ applied: true }));
  page = open("/extensions/101", { ...answers, "PATCH extensions/101": renaming.answer });
  await rename(page);
  await until("it is on its way", () => page.changes.length === 1);
  isIn = false;
  page.comeBack();
  await page.sees(UNSURE);
  assert.ok(!page.says(NOT_DONE) && page.says(NO_WAY_IN));
  // The answer comes too late for the page that asked, and must not wake it up again.
  asked = 0;
  renaming.release();
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.equal(asked, 0);

  // Its answer was lost, and the page hears of the sign-out when it looks what became of it.
  isIn = true;
  const losing = () => {
    isIn = false;
    return NO_ANSWER;
  };
  page = open("/extensions/101", { ...answers, "PATCH extensions/101": losing });
  await rename(page);
  await page.sees(UNSURE);

  // Lost, and since then the page could load the voicemail, but not the name.
  isIn = true;
  let isLost = false;
  let messages = 0;
  page = open("/extensions/101", {
    ...answers,
    // The bad news comes last.
    "GET extensions": only(async () => {
      if (!isLost) return [RECEPTION];
      await new Promise((resolve) => setTimeout(resolve, 10));
      return NO_ANSWER;
    }),
    "GET extensions/101/voicemail": only(() => {
      messages += 1;
      return VOICEMAIL;
    }),
    "PATCH extensions/101": () => {
      isLost = true;
      return NO_ANSWER;
    },
  });
  await rename(page);
  await until("the messages are loaded again", () => messages === 2);
  await new Promise((resolve) => setTimeout(resolve, 40));
  isIn = false;
  page.comeBack();
  await page.sees(UNSURE);

  // Lost as well, but the page has shown since then what became of it.
  isIn = true;
  let listed = 0;
  page = open("/extensions/101", {
    ...answers,
    "GET extensions": only(() => {
      listed += 1;
      return [RECEPTION];
    }),
    "PATCH extensions/101": () => NO_ANSWER,
  });
  await rename(page);
  await page.sees("see whether it was done");
  await until("the list is loaded again", () => listed === 2);
  await new Promise((resolve) => setTimeout(resolve, 20));
  isIn = false;
  page.comeBack();
  await page.sees(NOT_DONE);
});

test("after a lost answer, a new password is not said to be the old one", async () => {
  let isIn = true;
  const page = open(
    "/account",
    server({
      "GET session": () => (isIn ? ANNA : { state: "signed_out" }),
      "PUT account/password": () => NO_ANSWER,
    }),
  );
  await page.click("Change password");
  await page.sees("Your recovery codes go on working after this.");
  assert.ok(page.says("replace your authenticator, which gives you new ones"));
  page.type("New password", "correct horse battery");
  page.type("Password you have now", "old password 12");
  page.type("Code from your authenticator", "123456");
  await page.click("Change password");
  await page.sees("cannot tell whether your password was changed");
  // The page loads the accounts and the status meanwhile, and neither says anything about it.
  page.comeBack();
  await new Promise((resolve) => setTimeout(resolve, 20));
  isIn = false;
  page.comeBack();
  await page.sees(UNSURE);
  await page.sees("try the new one first, then the old one");
  assert.ok(!page.says(NOT_DONE));
});

test("a search is still there after Back, but not when someone asks for all extensions", async () => {
  const kitchen = { ...RECEPTION, number: "102", name: "Kitchen" };
  const page = open("/", server({ "GET extensions": () => [RECEPTION, kitchen] }));
  await page.sees("Kitchen");
  page.type("Search by number, name or phone", "recep");
  await until("only one is found", () => !page.says("Kitchen"));
  document.querySelector<HTMLElement>(".entry")?.click();
  await page.sees("Pair a mobile phone");
  history.back();
  await page.sees("1 of 2 extensions");
  assert.ok(!page.says("Kitchen"));
  document.querySelector<HTMLElement>(".entry")?.click();
  await page.click("All extensions");
  await page.sees("Kitchen");
});

test("skipping to the page does not add a step to Back", async () => {
  const page = open("/");
  await page.sees("Reception");
  const before = [location.href, history.length];
  await page.click("Skip to the page");
  assert.equal(document.activeElement?.tagName, "MAIN");
  assert.deepEqual([location.href, history.length], before);
});

test("a page that could not be loaded has a button to try again", async () => {
  for (const [path, route] of [
    ["/", "GET extensions"],
    ["/extensions/101", "GET extensions"],
    ["/activity", "GET audit"],
    ["/account", "GET accounts"],
  ] as const) {
    let works = false;
    const right = server();
    const page = open(path, {
      ...right,
      [route]: (...asked) => (works ? right[route]?.(...asked) : new Refused(503, "too_slow")),
    });
    await page.sees("The server took too long");
    works = true;
    await page.click("Try again");
    await until(`${path} is loaded`, () => !page.has("Try again"));
    assert.ok(!page.says("The server took too long"), `${path}: ${words(document.body)}`);
    // The button that had the focus is gone.
    await focusOn("H1");
  }
});

test("what a busy server refuses is loaded as soon as it can be, without a click", async (t) => {
  hurry(t);
  const BUSY = "Too many requests came from your network at the same time.";
  const busy = new Refused(429, "too_many_requests", 1);
  let works = false;
  const right = server();
  const later = (route: string): Server => ({
    ...right,
    [route]: (...asked) => (works ? right[route]?.(...asked) : busy),
  });
  const list = open("/", later("GET extensions"));
  await list.sees(BUSY);
  works = true;
  await list.sees("Reception");
  assert.ok(!list.says(BUSY));
});

test("the first page goes on by itself when the server can answer again", async (t) => {
  hurry(t);
  for (const [refusal, title] of [
    [new Refused(429, "too_many_requests", 1), "The Rusterisk server is busy"],
    [NO_ANSWER, "The Rusterisk server does not answer"],
  ] as const) {
    let answer = (): unknown => refusal;
    let asked = 0;
    const session = () => {
      asked += 1;
      return answer();
    };
    const page = open("/", server({ "GET session": session }));
    await page.sees(title);
    page.leave();
    // What was on its way still ends, and a busy server is asked three times in a row.
    let unseen = -1;
    for (let looks = 0; looks < 20 && unseen !== asked; looks += 1) {
      unseen = asked;
      await new Promise((resolve) => setTimeout(resolve, 30));
    }
    assert.equal(asked, unseen, "not while nobody sees the page");
    // At once when someone comes back, and after that by itself.
    page.comeBack();
    await until("it asks again and again", () => asked > unseen + 6);
    const next = held(() => ANNA);
    answer = () => next.answer({}, {});
    const before = asked;
    await until("it is asking", () => asked > before);
    assert.ok(page.says(title), "that is so until there is an answer");
    next.release();
    await page.sees("Reception");
  }
});

test("newer activity does not leave a gap above older entries", async () => {
  const entry = (id: number) => ({
    id,
    at: "2026-01-31T09:30:00Z",
    refused: false,
    action: "delete_extension",
    who: { kind: "account", name: "anna" },
    extension: String(id),
    address: null,
    device: null,
    account: null,
    number: null,
  });
  let newest = 104;
  let asked = 0;
  const page = open(
    "/activity",
    server({
      "GET audit": () => {
        asked += 1;
        const top = asked === 1 ? newest : asked === 2 ? 102 : newest;
        return { entries: [entry(top), entry(top - 1)], more: true };
      },
    }),
  );
  await page.sees("extension 103");
  await page.click("Show older activity");
  await page.sees("extension 101");
  newest = 110;
  page.comeBack();
  await new Promise((resolve) => setTimeout(resolve, 30));
  assert.equal(asked, 2);
  assert.ok(page.says("extension 104"));
  assert.ok(page.says("newer activity does not appear here by itself"));
  await page.click("Show the newest");
  await page.sees("extension 110");
  assert.ok(!page.says("extension 101"), "there would be a gap");
  assert.ok(!page.says("does not appear here by itself"));
  await focusOn("H1");
  // From now on it does so again.
  newest = 112;
  page.comeBack();
  await page.sees("extension 112");
});

test("older entries that come after the list has begun again leave no gap", async () => {
  const entry = (id: number): AuditEntry => ({
    id,
    at: "2026-01-31T09:30:00Z",
    refused: false,
    action: "delete_extension",
    who: { kind: "account", name: "anna" },
    extension: String(id),
    address: null,
    device: null,
    account: null,
    number: null,
    call: null,
  });
  let newest = 110;
  let asked = 0;
  let slow: "newest" | "older" | null = null;
  let answers = held(() => null);
  const page = open(
    "/activity",
    server({
      "GET audit": async (_body, _headers, query) => {
        asked += 1;
        const before = query?.get("before") ?? null;
        const top = before === null ? newest : Number(before) - 1;
        if (slow === (before === null ? "newest" : "older")) await answers.answer({}, {});
        return { entries: [entry(top), entry(top - 1)], more: true };
      },
    }),
  );
  const shown = () =>
    [...document.querySelectorAll(".activity li")]
      .map((li) => /xtension (\d+)/.exec(words(li))?.[1])
      .join();
  const arrives = async () => {
    answers.release();
    await new Promise((resolve) => setTimeout(resolve, 30));
  };
  await until("the newest", () => shown() === "110,109");
  await page.click("Show older activity");
  await until("older ones", () => shown() === "110,109,108,107");

  // The person goes back while more are on their way.
  slow = "older";
  await page.click("Show older activity");
  await until("it is asking", () => asked === 3);
  await page.click("Show the newest");
  await until("the newest again", () => shown() === "110,109");
  await arrives();
  assert.equal(shown(), "110,109");

  // Something new comes first.
  answers = held(() => null);
  asked = 0;
  await page.click("Show older activity");
  await until("it is asking again", () => asked === 1);
  newest = 112;
  page.comeBack();
  await until("what is new", () => shown() === "112,111");
  await arrives();
  assert.equal(shown(), "112,111");

  // Something new comes last.
  answers = held(() => null);
  asked = 0;
  slow = "newest";
  newest = 114;
  page.comeBack();
  await until("it looks for it", () => asked === 1);
  await page.click("Show older activity");
  await until("older ones again", () => shown() === "112,111,110,109");
  await arrives();
  await until("only what is new", () => shown() === "114,113");
  assert.ok(!page.has("Show the newest"));
});

test("this tab notices when another one signed in as someone else, or out", async () => {
  let session: SessionState = ANNA;
  const page = open("/", server({ "GET session": () => session }));
  await page.sees("anna");
  await page.click("Add extension");
  session = { ...ANNA, account: { name: "ben" } };
  page.comeBack();
  await until("the new name", () => words(document.querySelector(".who-name")) === "ben");
  assert.ok(!page.dialog(), "what anna had begun is not left for ben");
  // Two windows side by side are both visible all the time.
  session = { ...ANNA, account: { name: "carla" } };
  dispatchEvent(new Event("focus"));
  await until("the name", () => words(document.querySelector(".who-name")) === "carla");
  session = { state: "signed_out" };
  page.comeBack();
  await page.sees("You were signed out. That happens after 30 minutes without use,");
  assert.ok(page.says("five wrong tries with your password or code,"));
  assert.ok(page.says("or work on the server."));
});

test("a sign-in that cannot go on for longer says so, whatever the reason is", async () => {
  const expires_at = new Date(Date.now() + 90_000).toISOString();
  const page = open("/", server({ "GET session": () => ({ ...ANNA, expires_at }) }));
  await page.sees("Are you still there?");
  await page.click("Stay signed in");
  await page.sees("That is so after 12 hours, and while the server cannot save anything.");
  await page.click("Go on");
  await until("it is closed", () => !page.dialog());
});

test("whoever stays signed in sees that the page asks, and why it did not work", async () => {
  const soon = { ...ANNA, expires_at: new Date(Date.now() + 90_000).toISOString() };
  let session: unknown = soon;
  const asking = held(() => NO_ANSWER);
  // The page itself has an answer. This is only about what the person has asked for.
  const status = (_: unknown, headers: Record<string, string>) =>
    "X-Rusterisk-Background" in headers ? FINE : asking.answer({}, {});
  const page = open("/", server({ "GET session": () => session, "GET status": status }));
  await page.sees("Are you still there?");
  await page.click("Stay signed in");
  await until("it says so", () => page.has("Asking the server"));
  page.escape();
  assert.ok(page.dialog(), "it does not go while nobody knows");
  asking.release();
  await until("the reason", () => words(page.dialog()).includes("The server does not answer."));

  // The server knows that it is used, but the page does not hear for how long it goes on.
  const answers = server({ "GET session": () => session });
  const other = open("/", answers);
  await other.sees("Are you still there?");
  session = NO_ANSWER;
  await other.click("Stay signed in");
  await until("the reason", () => words(other.dialog()).includes("The server does not answer."));
  session = { ...ANNA, expires_at: new Date(Date.now() + 1_800_000).toISOString() };
  await other.click("Stay signed in");
  await until("it is closed", () => !other.dialog());
});

test("a sign-out from the warning says that it is on its way, and then why it failed", async () => {
  const expires_at = new Date(Date.now() + 90_000).toISOString();
  const fails = () => held(() => new Refused(503, "database_held"));
  let leaving = fails();
  let stays = 0;
  const status = (_: unknown, headers: Record<string, string>) => {
    if ("X-Rusterisk-Background" in headers) return FINE;
    stays += 1;
    return NO_ANSWER;
  };
  const page = open(
    "/",
    server({
      "GET session": () => ({ ...ANNA, expires_at }),
      "GET status": status,
      "DELETE session": () => leaving.answer({}, {}),
    }),
  );
  await page.sees("Are you still there?");
  await page.click("Sign out now");
  await until("it says so", () => page.has("Signing out"));
  page.escape();
  leaving.release();
  const HELD = "another program holds its database";
  const LOST = "The server does not answer.";
  const says = (text: string) => words(page.dialog()).includes(text);
  await until("why nobody was signed out", () => says(HELD));
  assert.equal(stays, 0, "Escape does nothing meanwhile");
  await page.click("Stay signed in");
  await until("why nobody stays signed in", () => says(LOST));
  assert.ok(!says(HELD));
  leaving = fails();
  await page.click("Sign out now");
  await until("it says so", () => page.has("Signing out"));
  assert.ok(!says(LOST));
  leaving.release();
  await until("why nobody was signed out", () => says(HELD));
});

test("a page that has gone does not go on asking how long someone is signed in", async (t) => {
  hurry(t);
  const soon = { ...ANNA, expires_at: new Date(Date.now() + 90_000).toISOString() };
  const asking = held(() => NO_ANSWER);
  let asked = 0;
  const session = () => {
    asked += 1;
    return asked === 1 ? soon : asking.answer({}, {});
  };
  const page = open("/", server({ "GET session": session }));
  await until("it asks", () => asked === 2);
  page.close();
  asking.release();
  await new Promise((resolve) => setTimeout(resolve, 60));
  assert.equal(asked, 2);
});

test("what was done is news only once, and goes when something is wrong", async () => {
  let status: Status = FINE;
  const answers = server({
    "GET status": () => status,
    "PATCH extensions/101": () => ({ applied: true }),
  });
  const page = open("/extensions/101", answers);
  const DONE = "Extension 101 is now called Front desk.";
  const rename = async () => {
    await page.click("Rename");
    page.type("Name", "Front desk");
    await page.click("Rename");
    await page.sees(DONE);
  };
  await rename();
  await page.click("Account");
  await page.sees("People who can sign in");
  await page.click("Extensions");
  await page.click("101 Reception 1 desk phone");
  await page.sees("Pair a mobile phone");
  assert.ok(!page.says(DONE));

  await rename();
  await page.later();
  assert.ok(page.says(DONE), "nothing has happened since");
  status = { ...FINE, journal: "failing" };
  await page.later();
  await page.sees("The page Activity may miss calls to emergency services");
  await until("the old message has gone", () => !page.says(DONE));

  await rename();
  await page.later();
  assert.ok(page.says(DONE), "that was wrong before");
  status = FINE;
  await page.later();
  await until("it is over", () => !page.says("The page Activity may miss"));
  assert.ok(page.says(DONE), "what is over takes nothing away");
});

test("only what says that a change is in use goes when a notice comes", async () => {
  const reason = "The call engine is being told now.";
  const pending = { since: "2026-01-31T09:30:00Z", reason, state: "not_applied" as const };
  const ways: [string, string, (page: Page) => Promise<void>][] = [
    [
      "PATCH extensions/101",
      "Extension 101 is now called Front desk.",
      async (page) => {
        await page.click("Rename");
        page.type("Name", "Front desk");
        await page.click("Rename");
      },
    ],
    [
      "POST extensions/101/new-person",
      "101 is now for Ben, with an empty mailbox.",
      async (page) => {
        await page.click("New person");
        await until("the question", () => page.dialog());
        page.type("Name of the new person", "Ben");
        page.type("Type 101 to show that you mean it", "101");
        await page.click("Delete all this and change the name");
      },
    ],
    [
      "DELETE extensions/101",
      "Extension 101 was deleted.",
      async (page) => {
        await page.click("Delete extension");
        await page.click("Delete extension 101");
      },
    ],
  ];
  for (const [change, DONE, act] of ways) {
    for (const applied of [true, false]) {
      let status: Status = FINE;
      const page = open(
        "/extensions/101",
        server({
          "GET extensions": () => [{ ...RECEPTION, devices: [] }],
          "GET status": () => status,
          [change]: () => {
            if (!applied) status = { ...FINE, pending_changes: true, pending };
            return { applied };
          },
        }),
      );
      await act(page);
      await page.sees(DONE);
      if (applied) status = { ...FINE, journal: "failing" };
      await page.later();
      await page.sees(applied ? "The page Activity may miss" : "do not work yet");
      if (applied) await until(`the message of ${change} has gone`, () => !page.says(DONE));
      else assert.ok(page.says(DONE), `what ${change} says is still true`);
    }
  }
});

test("a call from before midnight is under its own day, and each day is there once", async () => {
  /** By the clock of this computer, as the page counts the days. */
  const at = (day: number, hour: number, minute: number) =>
    new Date(2026, 0, day, hour, minute).toISOString();
  const entry = (id: number, written: string, call: AuditEntry["call"] = null): AuditEntry => ({
    id,
    at: written,
    refused: false,
    action: call === null ? "delete_extension" : "emergency_call_failed",
    who: call === null ? { kind: "account", name: "anna" } : { kind: "device", name: "d1" },
    address: null,
    extension: String(100 + id),
    device: call === null ? null : "d1",
    account: null,
    number: call === null ? null : "000",
    call,
  });
  const waited = { at: at(30, 23, 58), more: 6, more_tried: 0 };
  // The newest one is that call, and what follows is from after midnight.
  const first = [entry(9, at(31, 0, 5), waited), entry(8, at(31, 0, 2)), entry(7, at(31, 0, 1))];
  const second = [entry(6, at(30, 23, 59)), entry(5, at(30, 9, 0)), entry(4, at(29, 9, 0))];
  let asked = 0;
  const page = open(
    "/activity",
    server({
      "GET audit": () => {
        asked += 1;
        return asked === 1 ? { entries: first, more: true } : { entries: second, more: false };
      },
    }),
  );
  await page.sees("6 more calls from this phone have no entry of their own.");
  /** The extensions under each day. */
  const days = () =>
    [...document.querySelectorAll(".day")].map((day) =>
      [...day.querySelectorAll("li")].map((li) => /xtension (\d+)/.exec(words(li))?.[1]),
    );
  assert.deepEqual(days(), [["108", "107"], ["109"]]);
  assert.equal(document.querySelectorAll(".day time")[2]?.getAttribute("datetime"), waited.at);
  await page.click("Show older activity");
  await page.sees("extension 104");
  assert.deepEqual(days(), [["108", "107"], ["109", "106", "105"], ["104"]]);
  const headings = [...document.querySelectorAll(".day h2")].map((title) => words(title));
  assert.equal(new Set(headings).size, 3, headings.join());
});

test("a call whose time puts it far down is named above the list", async () => {
  const at = (day: number) => new Date(2026, 0, day, 12).toISOString();
  const entry = (id: number, time: string, isCall: boolean): AuditEntry => ({
    id,
    at: time,
    refused: false,
    action: isCall ? "emergency_call_failed" : "delete_extension",
    who: isCall ? { kind: "device", name: "d1" } : { kind: "account", name: "anna" },
    address: null,
    extension: "101",
    device: isCall ? "d1" : null,
    account: null,
    number: isCall ? "000" : null,
    call: isCall ? { at: time, more: 0, more_tried: 0 } : null,
  });
  const ONE = "1 call to an emergency number was saved later than its place in this list shows.";
  const THREE =
    "3 calls to emergency numbers were saved later than their places in this list show.";
  const openWith = (entries: AuditEntry[]) =>
    open("/activity", server({ "GET audit": () => ({ entries, more: false }) }));
  let page = openWith([entry(2, at(31), true), entry(1, at(20), false)]);
  await page.sees("called 000");
  assert.ok(!page.says("saved later"), "it is at the top");

  page = openWith([entry(2, at(20), true), entry(1, at(31), false)]);
  await page.sees(ONE);
  /** The names of the days, from the top. */
  const days = () => [...document.querySelectorAll(".day h2")].map((title) => words(title));
  const WHY = "came late, or a clock was wrong.";
  assert.ok(page.says(`${ONE} Look under ${days()[1]}. Either it ${WHY}`));

  const calls = [entry(4, at(20), true), entry(3, at(20), true), entry(2, at(10), true)];
  page = openWith([...calls, entry(1, at(31), false)]);
  await page.sees(THREE);
  assert.ok(page.says(`${THREE} Look under ${days()[1]} and ${days()[2]}. Either they ${WHY}`));

  const marked = { ...entry(2, at(31), true), clock_wrong: true };
  page = openWith([entry(3, at(20), false), marked, entry(1, at(31), false)]);
  await page.sees(`${ONE} Look under “Time not known”. Either it ${WHY}`);
});

test("what has a time that cannot be right stays where the record has it", async () => {
  const entry = (id: number, at: string, clock_wrong = false): AuditEntry => ({
    id,
    at,
    clock_wrong,
    refused: false,
    action: "delete_extension",
    who: { kind: "account", name: "anna" },
    address: null,
    extension: String(100 + id),
    device: null,
    account: null,
    number: null,
    call: null,
  });
  /** What stands under each day, and "?" before it when that has no time. */
  const days = async (...entries: AuditEntry[]) => {
    const page = open("/activity", server({ "GET audit": () => ({ entries, more: false }) }));
    await page.sees("extension 101");
    assert.ok(page.says("If it was wrong, an entry can stand under another day."));
    return [...document.querySelectorAll(".day")].map((day) => {
      const isUnknown = words(day.querySelector("h2")) === "Time not known";
      const all = [...day.querySelectorAll("li")];
      assert.equal(day.querySelectorAll("time").length, isUnknown ? 0 : all.length);
      const ids = all.map((li) => /xtension 10(\d)/.exec(words(li))?.[1]);
      return `${isUnknown ? "?" : ""}${ids.join()}`;
    });
  };
  const AHEAD = "2031-03-03T09:30:00Z";
  const JANUARY_31 = "2026-01-31T09:30:00Z";
  const JANUARY_29 = "2026-01-29T09:30:00Z";
  assert.deepEqual(
    await days(
      entry(6, JANUARY_31),
      entry(5, AHEAD, true),
      entry(4, "2031-03-05T09:30:00Z", true),
      entry(3, JANUARY_31),
      entry(2, JANUARY_29),
      entry(1, AHEAD, true),
    ),
    ["6,3", "?5,4", "2", "?1"],
  );
  // The clock has fallen back, so all that was there before is later than now.
  const FALLEN = "2020-01-01T00:01:00Z";
  assert.deepEqual(
    await days(entry(3, FALLEN), entry(2, JANUARY_31, true), entry(1, JANUARY_29, true)),
    ["3", "?2,1"],
  );
  // Nothing was written down after it.
  assert.deepEqual(await days(entry(2, AHEAD, true), entry(1, JANUARY_31)), ["?2", "1"]);
});

test("the page Activity can show only the calls to emergency numbers", async () => {
  const isCall = (id: number) => [5, 3, 2].includes(id);
  const entry = (id: number): AuditEntry => ({
    id,
    at: "2026-01-31T09:30:00Z",
    refused: false,
    action: isCall(id) ? "emergency_call_failed" : "delete_extension",
    who: isCall(id) ? { kind: "device", name: "d1" } : { kind: "account", name: "anna" },
    address: null,
    extension: String(100 + id),
    device: isCall(id) ? "d1" : null,
    account: null,
    number: isCall(id) ? "000" : null,
    call: null,
  });
  const asked: string[] = [];
  const filtered = held(() => null);
  const page = open(
    "/activity",
    server({
      "GET audit": async (_body, _headers, query) => {
        asked.push(String(query));
        const isOnly = query?.get("only") === "emergencies";
        if (isOnly) await filtered.answer({}, {});
        const before = Number(query?.get("before") ?? 7);
        const all = [6, 5, 4, 3, 2, 1].filter((id) => id < before && (!isOnly || isCall(id)));
        return { entries: all.slice(0, 2).map(entry), more: all.length > 2 };
      },
    }),
  );
  /** The extensions that are named, in this order. */
  const shown = () =>
    [...document.querySelectorAll(".activity li")]
      .map((li) => /xtension (\d+)/.exec(words(li))?.[1])
      .join();
  await until("the newest", () => shown() === "106,105");
  await page.click("Show older activity");
  await until("older ones", () => shown() === "106,105,104,103");

  const only = page.field("Show only calls to emergency numbers");
  only.click();
  await until("nothing is left of what else has happened", () => shown() === "");
  assert.ok(!page.says("There is no entry"), "that is not known yet");
  filtered.release();
  await until("the newest calls", () => shown() === "105,103");
  await page.click("Show older activity");
  await until("older calls", () => shown() === "105,103,102");
  assert.ok(!page.has("Show older activity"));
  only.click();
  await until("everything again", () => shown() === "106,105");
  const calls = ["only=emergencies", "only=emergencies&before=3"];
  assert.deepEqual(asked, ["", "before=5", ...calls, ""]);
});

test("without an entry, the page Activity does not say that nobody called", async () => {
  const page = open("/activity", server({}));
  await page.sees("Nothing has happened yet.");
  page.field("Show only calls to emergency numbers").click();
  await page.sees("There is no entry about a call to an emergency number.");
  assert.ok(!page.says("Nothing has happened yet."));
  assert.ok(page.says("so a missing entry does not prove that nobody called."));
});

test("the page says that a call can be missing in the record", async () => {
  const page = open("/activity", server({}));
  await page.sees("so a missing entry does not prove that nobody called.");
  const more = document.querySelector("details");
  assert.doesNotMatch(words(more), /does not prove/, "that is there before anybody opens it");
  const text = words(more);
  assert.match(text, /^Which calls can be missing/);
  // The numbers are those of the call engine and of the server.
  const source = (path: string) => readFileSync(new URL(`../../${path}`, import.meta.url), "utf8");
  const limits = source("crates/types/src/limits.rs");
  assert.match(text, /from the 21st call of a phone within ten minutes/);
  assert.match(limits, /RECORD_WHOLE_OF_DEVICE: usize = 20;/);
  assert.match(limits, /RECORD_WITHIN: Duration = Duration::from_secs\(10 \* 60\);/);
  assert.match(text, /from the 6th of a phone that has not signed in/);
  assert.match(limits, /RECORD_WHOLE_OF_ADDRESS: usize = 5;/);
  // The longest wait is this one twice.
  assert.match(text, /some calls from the last 20 minutes can be missing/);
  assert.match(limits, /RECORD_SELDOM: Duration = Duration::from_secs\(10 \* 60\);/);
  assert.match(text, /The newest 1,000 entries about emergency numbers are kept/);
  assert.match(source("server/src/db/audit.rs"), /\bemergencies: 1_000,/);
});

test("every right password with a wrong code is an entry of its own", async () => {
  const attempt = (id: number) => ({
    id,
    at: "2026-01-31T09:30:00Z",
    refused: true,
    action: "second_factor",
    who: { kind: "unknown", name: null },
    address: "192.0.2.7",
    extension: null,
    device: null,
    account: "anna",
    number: null,
  });
  const entries = [attempt(3), attempt(2), attempt(1)];
  const page = open("/activity", server({ "GET audit": () => ({ entries, more: false }) }));
  await page.sees("Someone gave the right password for anna but a wrong code.");
  assert.equal(document.querySelectorAll(".activity li").length, 3);
});

test("signing in does not seem to do nothing when the server goes away", async () => {
  let isIn = false;
  let answers = true;
  const page = open(
    "/",
    server({
      "GET session": () => (!answers ? NO_ANSWER : isIn ? ANNA : { state: "signed_out" }),
      "POST session": () => {
        isIn = true;
        answers = false;
        return undefined;
      },
    }),
  );
  await page.sees("I cannot sign in");
  page.type("Name", "anna");
  page.type("Password", "correct horse battery");
  page.type("Code from your authenticator", "123456");
  await page.click("Sign in");
  await page.sees("The Rusterisk server does not answer");
  answers = true;
  await page.click("Try again");
  await page.sees("Reception");
});

const CODE = "Code from your authenticator";
const RECOVERY = "Recovery code";
const CODES = { [CODE]: "123456", [RECOVERY]: "first-code" };
/** What the server refuses for a while, and the codes that can be sent again after it. */
const PUT_OFF: [Refused, string[]][] = [
  [new Refused(429, "too_many_requests", 1), [CODE, RECOVERY]],
  [new Refused(429, "too_many_sign_ins", 5), [CODE, RECOVERY]],
  [new Refused(429, "too_many_attempts", 40), [RECOVERY]],
  [new Refused(503, "database_held", 60), [RECOVERY]],
  // That can go on for days, and nobody knows who sits here then.
  [new Refused(503, "update_on_trial", 60), []],
  // It may have been done, and the code is used up then.
  [new Refused(503, "too_slow"), []],
];

test("when a sign-in is put off, a code stays only while it is still good", async (t) => {
  hurry(t);
  for (const [refusal, good] of PUT_OFF) {
    for (const [field, code] of Object.entries(CODES)) {
      const when = `${field} after ${refusal.code}`;
      let isIn = false;
      let isPutOff = true;
      const page = open(
        "/",
        server({
          "GET session": () => (isIn ? ANNA : { state: "signed_out" }),
          "POST session": ({ totp, recovery_code }) => {
            if (isPutOff) return refusal;
            isIn = (totp ?? recovery_code) === code;
            return undefined;
          },
        }),
      );
      await page.sees("I cannot sign in");
      page.type("Name", "anna");
      page.type("Password", "correct horse battery");
      if (field === RECOVERY) await page.click("Use a recovery code instead");
      page.type(field, code);
      await page.click("Sign in");
      await until(`${when} is explained`, () => document.querySelector("form .error"));
      assert.equal(page.field(field).value, good.includes(field) ? code : "", when);
      assert.equal(page.field("Name").value, "anna", when);
      assert.equal(page.field("Password").value, "correct horse battery", when);
      isPutOff = false;
      pass(60_000);
      if (!good.includes(field)) page.type(field, code);
      await page.click("Sign in");
      await page.sees("Reception");
    }
  }
});

test("what is put off signs nobody out, and a dialog keeps a code while it is good", async (t) => {
  hurry(t);
  const invitation = { setup_code: "the-setup-code", expires_at: "2026-02-01T09:30:00Z" };
  for (const [refusal, good] of PUT_OFF) {
    for (const [field, code] of Object.entries(CODES)) {
      const when = `${field} after ${refusal.code}`;
      let isPutOff = true;
      let asked = 0;
      const page = open(
        "/account",
        server({
          "GET session": () => {
            asked += 1;
            return asked > 1 && isPutOff ? refusal : ANNA;
          },
          "POST accounts": () => (isPutOff ? refusal : invitation),
        }),
      );
      await page.click("Invite another person");
      await page.confirm();
      if (field === RECOVERY) await page.click("Use a recovery code instead");
      page.type(field, code);
      await page.click("Make a setup code");
      await until(`${when} is explained`, () => page.dialog()?.querySelector(".error"));
      assert.equal(page.field(field).value, good.includes(field) ? code : "", when);
      assert.equal(page.field("Your password").value, "correct horse battery", when);
      page.comeBack();
      await until("the page has asked who is signed in", () => asked > 1);
      isPutOff = false;
      pass(60_000);
      if (!good.includes(field)) page.type(field, code);
      await page.click("Make a setup code");
      await page.sees("the-setup-code");
    }
  }
});

test("a wrong recovery code does not send anyone to the authenticator that they lost", async () => {
  const page = open(
    "/",
    server({
      "GET session": () => ({ state: "signed_out" }),
      "GET status": () => FINE,
      "POST session": () => new Refused(403, "sign_in_failed"),
    }),
  );
  await page.sees("I cannot sign in");
  page.type("Name", "anna");
  page.type("Password", "correct horse battery");
  page.type("Code from your authenticator", "123456");
  await page.click("Sign in");
  await page.sees("wait until your authenticator shows the next one");
  assert.equal(page.field(CODE).value, "", "it works once");
  await page.click("Use a recovery code instead");
  page.type("Recovery code", "abcd");
  await page.click("Sign in");
  await page.sees("Check the recovery code, or use another one");
  assert.ok(!page.says("wait until your authenticator"));
});
