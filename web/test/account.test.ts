// Signing in and out, who may sign in, and what the pages say when that does not work.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  ANNA,
  focusOn,
  hurry,
  NO_ANSWER,
  open,
  type Page,
  pass,
  Refused,
  type Server,
  server,
  until,
  words,
} from "./page.ts";

const OUT = { state: "signed_out" };

async function signIn(page: Page): Promise<void> {
  await page.sees("I cannot sign in");
  page.type("Name", "anna");
  page.type("Password", "correct horse battery");
  page.type("Code from your authenticator", "123456");
  await page.click("Sign in");
}

test("a sign-in that the browser did not keep is not a wrong password", async () => {
  const page = open("/", server({ "GET session": () => OUT, "POST session": () => undefined }));
  await signIn(page);
  await page.sees("The password and the code were right, but this browser did not keep the");
  await page.sees("Use another browser, or an https:// address.");
});

test("whoever is at another address than the server's learns which one is right", async () => {
  const refused = () => new Refused(403, "wrong_origin");
  const page = open("/", server({ "GET session": () => OUT, "POST session": refused }));
  await signIn(page);
  await page.sees("The server does not accept changes from https://pbx.example. Open Rusterisk at");
  assert.ok(page.says("the address that is set as RUSTERISK_URL on the server"));
});

test("nobody can type a password into a page without encryption", async (t) => {
  Object.assign(globalThis, { isSecureContext: false });
  t.after(() => Object.assign(globalThis, { isSecureContext: true }));
  for (const [path, state] of [
    ["/", "signed_out"],
    ["/setup", "signed_out"],
    ["/", "setup"],
  ] as const) {
    const page = open(path, server({ "GET session": () => ({ state }) }));
    await page.sees("This connection is not safe");
    assert.ok(page.says("Open Rusterisk at its address that starts with https://."));
    assert.equal(document.querySelectorAll("input").length, 0, `${path}, ${state}`);
  }
});

test("each way to sign out ends the session, and says when it did not", async () => {
  const soon = { ...ANNA, expires_at: new Date(Date.now() + 90_000).toISOString() };
  /** Presses the button in this part of the page. */
  const press = (within: string) => {
    const buttons = [...document.querySelectorAll<HTMLElement>(`${within} button`)];
    const button = buttons.find((button) => /^Sign out( now)?$/.test(words(button)));
    assert.ok(button, within);
    button.click();
  };
  const LAST = "That is so after 12 hours";
  const ways: [string, string, object, string, string][] = [
    ["/", ".masthead", ANNA, "Reception", "You are signed out."],
    ["/account", "main", ANNA, "People who can sign in", "You are signed out."],
    ["/setup", "main", ANNA, "You are signed in as anna.", "Setup code"],
    ["/", "dialog", soon, "Are you still there?", "You are signed out."],
    ["/", "dialog", soon, LAST, "You are signed out."],
  ];
  for (const [path, within, session, before, after] of ways) {
    let answer: unknown = NO_ANSWER;
    const answers = { "GET session": () => session, "DELETE session": () => answer };
    const page = open(path, server(answers));
    if (before === LAST) await page.click("Stay signed in");
    await page.sees(before);
    press(within);
    // Where the person can see it, and not behind a dialog.
    const place = within === "dialog" ? "dialog" : "main";
    const says = () => words(document.querySelector(place)).includes("The server does not answer.");
    await until(`the reason, after ${within} on ${path}`, says);
    assert.ok(!page.says(after));
    answer = undefined;
    press(within);
    await page.sees(after);
    assert.ok(!page.dialog());
    assert.deepEqual(page.changes, ["DELETE session", "DELETE session"]);
  }
});

test("the time that is left counts down, and then the page says that it is over", async (t) => {
  hurry(t);
  const soon = { ...ANNA, expires_at: new Date(Date.now() + 90_000).toISOString() };
  let session: object = soon;
  const page = open("/", server({ "GET session": () => session }));
  await page.sees("Are you still there?");
  const left = () => words(document.querySelector(".count"));
  assert.match(left(), /^1:(30|2\d)$/);
  pass(60_000);
  await until("it goes on", () => /^0:(30|2\d)$/.test(left()));
  session = OUT;
  pass(30_000);
  await page.sees("You were signed out.");
  assert.ok(!page.dialog());
});

const BEN = { name: "ben", created_at: "2026-01-30T09:30:00Z", last_sign_in_at: null };
const SELF = { ...BEN, name: "anna", last_sign_in_at: "2026-01-31T09:30:00Z" };

function accounts(refusal?: Refused): Server {
  let list = [SELF, BEN];
  const remove = (name: string) => () => {
    if (refusal === undefined) list = list.filter((account) => account.name !== name);
    return refusal;
  };
  return server({
    "GET accounts": () => list,
    "DELETE accounts/anna": remove("anna"),
    "DELETE accounts/ben": remove("ben"),
  });
}

test("an account is removed only after a question, and the list shows it", async () => {
  const page = open("/account", accounts());
  await page.click("Remove ben");
  await page.sees("ben is signed out everywhere at once, and cannot sign in again.");
  assert.ok(page.says("Setup codes that ben made and nobody has used yet stop working."));
  assert.deepEqual(page.changes, []);
  await page.confirm();
  await page.click("Remove ben");
  await page.sees("The account ben was removed.");
  await until("ben is gone", () => !page.has("Remove ben"));
  assert.ok(page.has("Remove your account"));
  await focusOn("H1");
});

test("whoever removes their own account is signed out, and reads why", async () => {
  const page = open("/account", accounts());
  await page.click("Remove your account");
  await page.sees("You are signed out at once, and cannot sign in again.");
  await page.confirm();
  await page.click("Remove my account");
  await page.sees("Your account was removed, and you are signed out.");
  assert.ok(!page.dialog());
});

test("the last account stays, and the page says what to do first", async () => {
  const page = open("/account", accounts(new Refused(409, "last_account")));
  await page.click("Remove your account");
  await page.confirm();
  await page.click("Remove my account");
  await page.sees("This is the only account that can sign in, so it has to stay.");
  assert.ok(page.says("Invite another person first."));
  // The server has used the code up, but the password can be sent again.
  assert.equal(page.field("Code from your authenticator").value, "");
  assert.equal(page.field("Your password").value, "correct horse battery");
});
