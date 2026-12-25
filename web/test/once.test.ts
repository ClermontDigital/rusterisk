// What the server can show only once must not be lost, whatever someone presses and whatever
// happens to the page meanwhile.

import assert from "node:assert/strict";
import { resolveObjectURL } from "node:buffer";
import { test } from "node:test";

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
  Refused,
  server,
  until,
  words,
} from "./page.ts";

const NEW_PHONE = {
  number: "102",
  name: "Kitchen",
  device: { username: "d2222", password: "the only password", realm: "rusterisk" },
  applied: true,
};
const SCAN = { enrolment: "e1", totp_secret: "ABCDEFGH", totp_url: "otpauth://totp/x?secret=ABCD" };
const CODES = { recovery_codes: ["first-code", "second-code"] };
const INVITATION = { setup_code: "the-setup-code", expires_at: "2026-02-01T09:30:00Z" };
const SIGNED_OUT = new Refused(401, "unauthorized");

async function addExtension(page: Page): Promise<void> {
  await page.click("Add extension");
  page.type("Name", "Kitchen");
  await page.click("Add extension");
}

const COVERED =
  "This is covered because the person who was shown it may have gone. It is still here because " +
  "the server cannot show it a second time.";

/** Turns and not only time, so that a slow machine draws what an answer changes as well. */
async function someTurns(): Promise<void> {
  for (let turns = 0; turns < 10; turns += 1) await new Promise((next) => setTimeout(next, 5));
}

/** Everything that someone could press by mistake, or that could happen by itself. */
async function tryToLoseIt(page: Page): Promise<void> {
  page.escape();
  page.dialog()?.dispatchEvent(new Event("cancel", { cancelable: true }));
  history.back();
  await new Promise((resolve) => setTimeout(resolve, 20));
  // The status is asked for, and the answer is that nobody is signed in any more.
  page.comeBack();
  await new Promise((resolve) => setTimeout(resolve, 20));
}

test("a new phone's password waits, through Cancel, Escape, Back and the end of a session", async () => {
  const adding = held(() => NEW_PHONE);
  let isIn = true;
  const answers = server({
    "GET session": () => (isIn ? ANNA : { state: "signed_out" }),
    "GET status": () => (isIn ? FINE : SIGNED_OUT),
    "POST extensions": adding.answer,
  });
  // The page that Back leads to.
  open("/account", answers);
  const page = open("/", answers);
  await addExtension(page);
  await until("it is on its way", () => page.changes.includes("POST extensions"));
  // Closing would not stop it.
  await page.click("Cancel");
  page.escape();
  assert.ok(page.has("Adding"), "the dialog is still there");
  history.back();
  await page.sees("People who can sign in");
  assert.ok(!page.dialog());
  adding.release();
  await page.sees("the only password");

  isIn = false;
  await tryToLoseIt(page);
  await page.sees(COVERED);
  assert.ok(page.says("Name"), "the page to sign in is behind it");
  assert.match(words(page.dialog()), /^Set up the phone for 102/);
  assert.ok(!document.body.innerHTML.includes("the only password"), "someone else may be here");
  assert.ok(asksFirst(), "the browser asks before the page goes");
  await page.click("Show it again");
  await page.sees("the only password");
  await tryToLoseIt(page);
  assert.ok(page.says("the only password"), "someone is reading it");
  await page.click("I have entered or saved them");
  await until("it is gone", () => !page.says("the only password"));
});

test("what one person was shown is covered for the next, whoever that is", async () => {
  const states = [{ state: "signed_out" }, { ...ANNA, account: { name: "ben" } }];
  for (const next of states) {
    let session: object = ANNA;
    const answers = { "GET session": () => session, "POST accounts": () => INVITATION };
    const page = open("/account", server(answers));
    await page.click("Invite another person");
    await page.confirm();
    await page.click("Make a setup code");
    await page.sees("the-setup-code");
    session = next;
    page.comeBack();
    await page.sees(COVERED);
    assert.ok(!document.body.innerHTML.includes("the-setup-code"));
    await page.click("Show it again");
    await page.sees("the-setup-code");
  }

  // The session of a new account can end before this page has heard of it.
  const answers = {
    "GET session": () => ({ state: "signed_out" }),
    "POST setup/start": () => SCAN,
    "POST setup/finish": () => CODES,
  };
  const page = open("/setup", server(answers));
  await setUp(page);
  await page.sees("first-code");
  page.comeBack();
  await page.sees("Show it again");
  assert.ok(!document.body.innerHTML.includes("first-code"));
  await page.click("Show it again");
  await page.sees("first-code");
});

test("the end of the session covers it also when the server is silent", async (t) => {
  hurry(t);
  const inThreeMinutes = () => new Date(Date.now() + 180_000).toISOString();
  let expires_at = inThreeMinutes();
  let asked = 0;
  let isSilent = false;
  let isOut = false;
  const unlessSilent = (answer: () => unknown) => () => (isSilent ? NO_ANSWER : answer());
  const page = open(
    "/",
    server({
      "GET session": unlessSilent(() => {
        asked += 1;
        return isOut ? { state: "signed_out" } : { ...ANNA, expires_at };
      }),
      "GET status": unlessSilent(() => FINE),
      "POST extensions": () => NEW_PHONE,
    }),
  );
  await addExtension(page);
  await page.sees("the only password");

  // The page asks before the end, and hears that the session goes on.
  pass(100_000);
  expires_at = inThreeMinutes();
  const before = asked;
  page.comeBack();
  await until("it asks", () => asked > before);
  await someTurns();
  pass(100_000);
  await someTurns();
  assert.ok(page.says("the only password"), "that was the end before");

  isSilent = true;
  pass(70_000);
  await someTurns();
  assert.ok(page.says("the only password"), "it has not ended yet");
  pass(20_000);
  await page.sees(COVERED);
  assert.ok(!document.body.innerHTML.includes("the only password"));
  await page.click("Show it again");
  await page.sees("the only password");
  await someTurns();
  assert.ok(page.says("the only password"), "someone is reading it");

  // The server is back, and says what the clock knew already. That is the same end.
  isOut = true;
  isSilent = false;
  page.comeBack();
  await page.sees("I cannot sign in");
  await someTurns();
  assert.ok(page.says("the only password"), "one end covers once");
});

test("it is covered once for each end of a session, and not while someone reads it", async () => {
  const OUT = { state: "signed_out" };
  const inMinutes = (minutes: number) => ({
    ...ANNA,
    expires_at: new Date(Date.now() + minutes * 60_000).toISOString(),
  });
  let session: object = inMinutes(5);
  let asked = 0;
  const answers = {
    "GET session": () => {
      asked += 1;
      return session;
    },
    "POST extensions": () => NEW_PHONE,
  };
  const page = open("/", server(answers));
  const hears = async (next: object) => {
    session = next;
    const before = asked;
    page.comeBack();
    await until("it asks", () => asked > before);
    await someTurns();
  };
  const isClear = () => page.says("the only password");
  await addExtension(page);
  await page.sees("the only password");
  await hears(OUT);
  assert.ok(page.says(COVERED));
  await page.click("Show it again");
  await hears(OUT);
  assert.ok(isClear(), "someone is reading it");
  await hears(inMinutes(6));
  assert.ok(isClear(), "the session goes on, or there is a new one");
  await hears(OUT);
  assert.ok(page.says(COVERED), "that is another end");
  // One more end while it is covered.
  await hears(inMinutes(7));
  await hears(OUT);
  await page.click("Show it again");
  await hears(OUT);
  assert.ok(isClear(), "someone is reading it");
});

test("whoever comes next can remove what is covered without seeing it", async () => {
  let session: object = ANNA;
  const answers = { "GET session": () => session, "POST accounts": () => INVITATION };
  const page = open("/account", server(answers));
  await page.click("Invite another person");
  await page.confirm();
  await page.click("Make a setup code");
  await page.sees("the-setup-code");
  session = { state: "signed_out" };
  page.comeBack();
  await page.sees(COVERED);
  const isUnseen = () => !document.body.innerHTML.includes("the-setup-code");
  await page.click("Remove it without showing it");
  await page.sees("nobody can see it again");
  assert.match(words(page.dialog()), /^Remove this without showing it\?/);
  // The second half of a double click comes to whatever is there by then.
  for (const button of page.dialog()?.querySelectorAll("button") ?? []) {
    button.dispatchEvent(Object.assign(new Event("click", { bubbles: true }), { detail: 2 }));
  }
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.ok(page.has("Keep it"), "it still asks");
  assert.ok(isUnseen() && asksFirst(), "nothing is removed yet");
  await page.click("Keep it");
  await page.sees(COVERED);
  await page.click("Remove it without showing it");
  await page.click("Remove it for good");
  await until("it is gone", () => !page.dialog());
  assert.ok(isUnseen() && !asksFirst());
  await focusOn("H1");
  assert.ok(page.has("Sign in"));
});

test("a desk phone's password waits as well", async () => {
  const adding = held(() => ({ device: NEW_PHONE.device, applied: false }));
  const page = open("/extensions/101", server({ "POST extensions/101/devices": adding.answer }));
  await page.click("Add a desk phone");
  await page.click("Activity");
  await page.sees("Nothing has happened yet");
  adding.release();
  await page.sees("the only password");
  await tryToLoseIt(page);
  assert.ok(page.says("the only password"));
  // This comes first, because the rest may be below the edge of a small screen.
  const text = page.dialog()?.textContent ?? "";
  const about = text.indexOf("call engine");
  assert.ok(about > 0 && about < text.indexOf("Username"));
});

test("a new desk phone is ready only when the call engine takes it", async () => {
  const left = { row: "extension 101", rule: "Left out: its number is not valid." };
  const nameless = { ...left, row: 'extension "4f1d7c0a92be4e35a8d6b3097c21e5f8"' };
  const shown = { row: "device d2222", rule: "Shown without its name, which is not valid." };
  const since = "2026-01-31T09:30:00Z";
  const change = { ...FINE, pending_changes: true };
  const waiting = { ...change, pending: { since, reason: "No.", state: "not_applied" } };
  const unsaved = { ...change, pending: { since, reason: "No.", state: "not_saved" } };
  const gone = { ...FINE, engine: "unreachable" };
  const READY = "The call engine is ready for this phone.";
  const NOT_YET = "This phone cannot sign in yet";
  const UNKNOWN = "This page does not know yet whether the phone can sign in.";
  const never = () => new Promise(() => {});
  const without = (field: string) => () => ({ ...FINE, [field]: undefined });
  const cases: [string, boolean, () => unknown, string][] = [
    ["all is well", true, () => FINE, READY],
    ["only its name is not right", true, () => ({ ...FINE, problems: [shown] }), READY],
    // The answer came before the engine had taken it, and then it did.
    ["the server has done it later", false, () => FINE, READY],
    ["only the disk does not have it", false, () => unsaved, READY],
    ["there is an older copy", true, () => ({ ...FINE, older_copy: { since } }), READY],
    // The change is in use, but without this extension.
    ["it was left out", true, () => ({ ...FINE, problems: [left] }), NOT_YET],
    ["it waits", false, () => waiting, NOT_YET],
    // The engine refused it, and nothing waits.
    ["it was refused", false, () => ({ ...FINE, problems: [left] }), NOT_YET],
    // It can be in use by now.
    ["it was slow, and nobody knows more", false, never, UNKNOWN],
    ["the engine is gone, maybe for a moment", true, () => gone, UNKNOWN],
    ["nobody knows", true, never, UNKNOWN],
    ["the server does not answer", true, () => NO_ANSWER, UNKNOWN],
    // It may be the one that this phone belongs to.
    ["one without a number was left out", true, () => ({ ...FINE, problems: [nameless] }), UNKNOWN],
    // The server may have been updated since the page was opened.
    ["it does not say whether changes wait", true, without("pending_changes"), UNKNOWN],
    ["it does not say what was left out", true, without("problems"), UNKNOWN],
    ["it does not say why", true, () => ({ ...FINE, problems: [{ row: left.row }] }), UNKNOWN],
    ["it says something new", true, () => ({ ...FINE, engine: "new" }), UNKNOWN],
    ["it says nothing that is known here", true, () => ({}), UNKNOWN],
    ["it says nothing at all", true, () => null, UNKNOWN],
  ];
  for (const [when, applied, status, says] of cases) {
    const added = { device: NEW_PHONE.device, applied };
    let isAdded = false;
    let looks = 0;
    const page = open(
      "/extensions/101",
      server({
        "GET status": () => {
          if (!isAdded) return FINE;
          looks += 1;
          return status();
        },
        "POST extensions/101/devices": () => {
          isAdded = true;
          return added;
        },
      }),
    );
    await page.click("Add a desk phone");
    await page.sees("the only password");
    const said = () => words(page.dialog());
    // The page has asked, and so has the dialog.
    await until(when, () => looks > 1 && said().includes(says));
    for (const other of [READY, NOT_YET, UNKNOWN].filter((text) => text !== says)) {
      assert.ok(!said().includes(other), `${when}: ${other}`);
    }
    assert.ok(page.says("the only password"), when);
    assert.ok(!page.says("This page has a fault"), when);
  }
});

test("an invitation waits", async () => {
  const making = held(() => INVITATION);
  const page = open("/account", server({ "POST accounts": making.answer }));
  await page.click("Invite another person");
  await page.confirm();
  await page.click("Make a setup code");
  await until("it is on its way", () => page.changes.length > 0);
  await page.click("Cancel");
  assert.ok(page.dialog());
  making.release();
  await page.sees("the-setup-code");
  assert.ok(page.says("change your password. That cancels it, unless it has been used."));
  assert.ok(page.says('So look at "People who can sign in" as well.'));
  const titles = [...document.querySelectorAll("h2")].map((title) => words(title));
  assert.ok(titles.includes("People who can sign in"), "that is on the same page");
  await tryToLoseIt(page);
  assert.ok(page.says("the-setup-code"));
});

test("new recovery codes wait, and are closed only after they were saved", async () => {
  const finishing = held(() => CODES);
  const page = open(
    "/account",
    server({
      "POST account/authenticator/start": () => SCAN,
      "POST account/authenticator/finish": finishing.answer,
    }),
  );
  await page.click("Replace authenticator");
  await page.confirm();
  await page.click("Continue");
  await page.sees("Scan this with an authenticator app");
  page.type("Code from your authenticator", "654321");
  await page.click("Continue");
  await until("it is on its way", () => page.changes.length === 2);
  await page.click("Cancel");
  page.escape();
  finishing.release();
  await page.sees("first-code");
  await tryToLoseIt(page);
  await page.click("Finish");
  await page.sees("Save the codes first");
  page.field("I have saved these codes").click();
  await page.click("Finish");
  await until("they are gone", () => !page.says("first-code"));
});

/** Whether the browser would ask before the page is closed or loaded again. */
const asksFirst = () => !dispatchEvent(new Event("beforeunload", { cancelable: true }));

async function newCodes(): Promise<Page> {
  const page = open(
    "/account",
    server({
      "POST account/authenticator/start": () => SCAN,
      "POST account/authenticator/finish": () => CODES,
    }),
  );
  await page.click("Replace authenticator");
  await page.confirm();
  await page.click("Continue");
  await page.sees("Scan this with an authenticator app");
  page.type("Code from your authenticator", "654321");
  await page.click("Continue");
  await page.sees("first-code");
  return page;
}

test("the browser asks before it closes a page with something that is shown once", async () => {
  let page = await newCodes();
  assert.ok(asksFirst(), "the codes are not saved");
  page.field("I have saved these codes").click();
  await until("they are saved", () => !asksFirst());

  page = open("/", server({ "POST extensions": () => NEW_PHONE }));
  await page.sees("Reception");
  assert.ok(!asksFirst(), "there is nothing to lose");
  await addExtension(page);
  await page.sees("the only password");
  assert.ok(asksFirst(), "a password is there");
  await page.click("I have entered or saved them");
  await until("it is saved", () => !asksFirst());

  const invitation = { setup_code: "the-setup-code", expires_at: "2026-02-01T09:30:00Z" };
  page = open("/account", server({ "POST accounts": () => invitation }));
  await page.click("Invite another person");
  await page.confirm();
  await page.click("Make a setup code");
  await page.sees("the-setup-code");
  assert.ok(asksFirst(), "a setup code is there");
  await page.click("I have passed it on or saved it");
  await until("it is passed on", () => !asksFirst());
});

test("recovery codes can be saved as a file, and printed", async (t) => {
  hurry(t);
  let printed = 0;
  Object.assign(globalThis, {
    print() {
      printed += 1;
    },
  });
  t.after(() => Reflect.deleteProperty(globalThis, "print"));
  const page = await newCodes();
  await page.click("Print");
  assert.equal(printed, 1);
  // Whoever finds the paper in a year has to know what it is.
  assert.ok(page.says("Recovery codes for anna at https://pbx.example. Each works once."));

  const files: { name: string; address: string; file: ReturnType<typeof resolveObjectURL> }[] = [];
  const create = document.createElement.bind(document);
  t.mock.method(document, "createElement", (tag: string) => {
    const element = create(tag);
    if (tag === "a") {
      element.click = () => {
        const { download: name, href: address } = element as HTMLAnchorElement;
        files.push({ name, address, file: resolveObjectURL(address) });
      };
    }
    return element;
  });
  await page.click("Download");
  const [saved] = files;
  assert.equal(files.length, 1);
  assert.equal(saved?.name, "rusterisk-recovery-codes.txt");
  const lines = (await saved?.file?.text())?.split("\n") ?? [];
  assert.equal(lines[0], "Recovery codes for anna at https://pbx.example");
  assert.ok(lines.includes("first-code") && lines.includes("second-code"));
  // The browser would keep it for as long as the page is open.
  await until("it is let go", () => resolveObjectURL(saved?.address ?? "") === undefined);
});

const IN_CLIPBOARD = "It is in the clipboard at least until something else is copied.";

test("only what was copied last is said to be in the clipboard", async (t) => {
  hurry(t);
  const writeText = async () => {};
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  t.after(() => Reflect.deleteProperty(navigator, "clipboard"));

  const page = open("/", server({ "POST extensions": () => NEW_PHONE }));
  await addExtension(page);
  const copied = () =>
    [...document.querySelectorAll("dialog .secret")]
      .filter((line) => words(line).includes(IN_CLIPBOARD))
      .map((line) => words(line.querySelector("output")));
  await page.click("Copy username");
  await until("the first is there", () => String(copied()) === "d2222");
  await page.click("Copy password");
  await until("only the second is there", () => String(copied()) === "the only password");
});

test("copying says whether it worked", async (t) => {
  const later: (() => void)[] = [];
  const { setTimeout } = globalThis;
  t.mock.method(globalThis, "setTimeout", (act: () => void, wait = 0) =>
    wait === 4000 ? later.push(act) : setTimeout(act, wait),
  );
  const copied: string[] = [];
  let isAllowed = true;
  const writeText = async (text: string) => {
    if (!isAllowed) throw new Error("not allowed");
    copied.push(text);
  };
  Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
  t.after(() => Reflect.deleteProperty(navigator, "clipboard"));

  const page = await newCodes();
  await page.click("Copy");
  await until("it says so", () => page.has("Copied"));
  assert.match(copied[0] ?? "", /^Recovery codes for anna.*\nfirst-code\nsecond-code\n$/s);
  // A screen reader hears it as well.
  const said = () => [...document.querySelectorAll('dialog [role="status"]')].map(words);
  assert.ok(said().includes("Copied"));
  for (const act of later.splice(0)) act();
  await until("it can be done again", () => page.has("Copy") && !said().includes("Copied"));
  assert.ok(page.says(IN_CLIPBOARD), "that is still so");

  isAllowed = false;
  await page.click("Copy");
  await until("it says so", () => page.has("Select it and copy by hand"));
  assert.equal(copied.length, 1);
  assert.ok(page.says("first-code"));
});

async function setUp(page: Page): Promise<void> {
  await page.sees("Setup code");
  page.type("Setup code", "abc");
  page.type("Choose a name", "Anna");
  page.type("Choose a password", "correct horse battery");
  await page.click("Continue");
  await page.sees("Scan this with an authenticator app");
  page.type("Code from your authenticator", "654321");
  await page.click("Continue");
}

test("the recovery codes of a new account wait", async () => {
  let state: object = { state: "signed_out" };
  const answers = server({
    "GET session": () => state,
    "POST setup/start": () => SCAN,
    "POST setup/finish": () => {
      state = ANNA;
      return CODES;
    },
  });
  // The page that Back leads to.
  open("/", answers);
  const page = open("/setup", answers);
  await setUp(page);
  await page.sees("first-code");
  await tryToLoseIt(page);
  assert.ok(page.says("first-code"));
  page.field("I have saved these codes").click();
  await page.click("Finish");
  await until("the list", () => page.says("Reception") && !page.dialog());
});

test("someone whose recovery codes were lost on the way learns how to get new ones", async () => {
  for (const before of ["setup", "signed_out"]) {
    let tries = 0;
    let state = before;
    const page = open(
      "/setup",
      server({
        "GET session": () => ({ state }),
        "POST setup/start": () => SCAN,
        "POST setup/finish": () => {
          tries += 1;
          state = "signed_out";
          return tries === 1 ? NO_ANSWER : new Refused(403, "enrolment_ended");
        },
      }),
    );
    await setUp(page);
    await page.sees("this page cannot tell whether that worked");
    await page.click("Continue");
    await page.sees("choose Replace authenticator on the page Account");
    assert.ok(page.has("Sign in"), before);
    page.close();
  }

  const replacing = open(
    "/account",
    server({
      "POST account/authenticator/start": () => SCAN,
      // The server gives up in the middle of the first one, and may have done it.
      "POST account/authenticator/finish": () =>
        replacing.changes.length === 2
          ? new Refused(503, "too_slow")
          : new Refused(403, "enrolment_ended"),
    }),
  );
  await replacing.click("Replace authenticator");
  await replacing.confirm();
  await replacing.click("Continue");
  await replacing.sees("Scan this with an authenticator app");
  replacing.type("Code from your authenticator", "654321");
  await replacing.click("Continue");
  await replacing.sees("this page cannot tell whether that worked");
  await replacing.click("Continue");
  await replacing.sees("nobody has seen the new recovery codes, so do this once more");
});

test("a lost answer says what to do about the password that nobody saw", async () => {
  // The server says the second one when it gives up in the middle of something.
  for (const lost of [NO_ANSWER, new Refused(503, "too_slow")]) {
    const list = open("/", server({ "POST extensions": () => lost }));
    await addExtension(list);
    await list.sees("remove that phone and add a desk phone");
    await list.click("Cancel");
    await until("the dialog is closed", () => !list.dialog());
    const page = open("/extensions/101", server({ "POST extensions/101/devices": () => lost }));
    await page.click("Add a desk phone");
    await page.sees("this page cannot tell whether a phone was added");
  }
});

test("the end of a session is not taken for a lost answer", async () => {
  const page = open("/", server({ "POST extensions": () => SIGNED_OUT }));
  await addExtension(page);
  await page.sees("You were signed out");
  assert.ok(!page.dialog());
});
