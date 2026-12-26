// What people see of the state of the phone system, with answers that a real server gave.

import assert from "node:assert/strict";
import { test } from "node:test";

import { readError, type Status } from "../src/api.ts";
import { isUnderstood } from "../src/engine.ts";
import { notices } from "../src/notices.ts";
import { REAL } from "./answers.ts";
import { ANNA, FINE, focusOn, open, Refused, server, until, words } from "./page.ts";

type Name = keyof (typeof REAL)["GET status"];

const real = (name: Name) => REAL["GET status"][name] as Status;
/** The names of phones count all that the server's answers have, so a new answer moves them. */
const second = (place: number) => real("second_places").second_places?.[place]?.username;
const removed = (place: number) => real("previous").removed_phones?.[place]?.username;

const NONE = "These phones cannot call emergency services.";
const UNKNOWN = "This page does not know whether these phones can call emergency services.";
const isWarned = () => document.querySelector(".no-line") !== null;
const TRY = "Try the last change again";

const EXPECTED: Record<Name, { ids: string[]; says: string[]; first?: string }> = {
  fine: { ids: [], says: [] },
  second_places: {
    ids: ["second-places"],
    says: [
      "3 desk phones sign in from two places",
      `2 phones, all from the network addresses 198.51.100.7 and 203.0.113.9: ${second(0)} of extension 101`,
      `The phone ${second(2)} of extension 103, from the network addresses 192.0.2.20 and 2001:db8::7`,
    ],
  },
  busy: {
    ids: ["other-office", "warnings", "not-ready"],
    says: [
      "No phone line of office 2 answers.",
      "A phone line of Office answers, but something is still missing there.",
      "It refuses new calls, but not those for help",
    ],
    first: "The phones of office 3 and office 4 cannot call emergency services.",
  },
  not_known_yet: {
    ids: ["engine", "pending"],
    says: ["It is not known yet whether calls work"],
    first: UNKNOWN,
  },
  unreachable: {
    ids: ["engine", "pending"],
    says: ["Calls may not work", "Changes since"],
    first: UNKNOWN,
  },
  silent: {
    ids: ["engine", "pending"],
    says: ["The call engine does not answer the server."],
    first: UNKNOWN,
  },
  wrong_user: {
    ids: ["engine", "pending"],
    says: ["Changes do not reach the phones", "the server runs as the wrong user"],
    first: UNKNOWN,
  },
  other_version: {
    ids: ["engine", "warnings", "pending"],
    says: ["update both to the same release", "The engine has no site yet"],
  },
  other_database: {
    ids: ["engine", "pending"],
    says: ["The call engine has other phones than these pages"],
  },
  nonsense: {
    ids: ["engine", "pending"],
    says: ["Something went wrong. The server's log has the details. Ask whoever runs the server"],
    first: UNKNOWN,
  },
  unsaved: {
    ids: ["warnings", "not-saved"],
    says: [
      "All changes work, but the call engine has not saved them yet",
      "The engine cannot write to its disk, and tries again every 10 seconds.",
    ],
  },
  line_password: {
    // This server also has a mail server that does not answer.
    ids: ["line-passwords", "mail"],
    says: ["The password of a phone line has to be entered again", "Reception"],
  },
  callback_without_phone: {
    ids: ["calls-back", "mail"],
    says: ["The extension for calls back from emergency services has no phone", "Reception"],
  },
  // Then nothing stands above the name of the page any more.
  line_untried: {
    ids: ["not-ready", "mail"],
    says: ["Do not count on calls to 000 yet", "A phone line of Office answers, but something"],
    first: "Rusterisk",
  },
  line_tried: { ids: ["mail"], says: [], first: "Rusterisk" },
  older_copy: {
    ids: ["older-copy"],
    says: ["Phones and accounts that were removed may work again"],
  },
  left_out: {
    ids: ["problems"],
    says: [
      "Extension 103 does not work",
      "Extension 103: None of its phones can make or take calls. This engine does not like it.",
    ],
  },
  not_taken: {
    ids: ["pending", "problems"],
    says: [
      "because of extension 104: This engine does not like it. The server does not try this again",
      "Extension 103 does not work",
    ],
  },
  held: {
    ids: ["pending"],
    says: ["Another program holds the server's database, for example to copy it."],
  },
  previous: {
    ids: ["still-signed-in", "set-aside", "warnings"],
    says: [
      "2 phones that were removed can still make calls",
      `Extension 102: the phone ${removed(0)}`,
      `The phone ${removed(1)}. It is not known any more whose it was`,
      "The last change does not work",
      "a phone that was added last does not work, and one that was removed last may work again.",
    ],
  },
  emergency_only: {
    ids: ["set-aside", "warnings"],
    says: [
      "Phones may not work",
      "Nobody can make or take calls in the app or in a browser.",
      "Desk phones may work, but one that was added or changed last does not. In an emergency",
      "The engine has failed with a site of the server, and goes on without it. Its revision:",
    ],
  },
  goes_back: {
    ids: ["set-aside"],
    says: [
      "The last change does not work",
      "and one that was removed last may work again. The call engine has taken the last change",
      "The server tries again at",
    ],
  },
  failing: {
    ids: ["journal", "settings", "push-failing", "voicemail-full", "mail"],
    says: ["correct RUSTERISK_WS_URL and", "The disk of the server is nearly full"],
  },
  unreadable: {
    ids: ["voicemail-unreadable"],
    says: ["Voicemail messages may be missing here"],
  },
  no_voicemail: {
    ids: ["voicemail-off"],
    says: ["Callers cannot leave messages", "log of the call engine"],
  },
};

for (const name of Object.keys(EXPECTED) as Name[]) {
  const { ids, says, first = NONE } = EXPECTED[name];
  test(`the pages show what the server says when it is "${name}"`, async () => {
    const status = real(name);
    assert.ok(isUnderstood(status));
    assert.deepEqual(
      notices(status, true, [], new Set()).map(({ id }) => id),
      ids,
    );
    const page = open("/", server({ "GET status": () => status }));
    await page.sees("Reception");
    // The engine may only be gone for a moment.
    await page.later();
    for (const text of says) await page.sees(text);
    // That a call for help would go wrong is said first, whatever else there is.
    const all = words(document.body).replace(/^Skip to the page/, "");
    assert.ok(all.startsWith(first), all);
    assert.equal(page.has(TRY), status.set_aside !== null);
    assert.equal(page.says("Call engine 0.1.0"), status.engine_status !== null);
  });
}

test("the pages can show every real answer", async () => {
  const sessions = REAL["GET session"];
  const answers = server({
    "GET extensions": () => REAL["GET extensions"],
    "GET extensions/101/voicemail": () => REAL["GET extensions/101/voicemail"],
    "GET audit": () => REAL["GET audit"],
    // It would have ended long ago.
    "GET session": () => ({ ...sessions.signed_in, expires_at: ANNA.expires_at }),
    "GET accounts": () => REAL["GET accounts"],
    "GET voicemail-link": () => REAL["GET voicemail-link"],
  });
  const pages: [string, ...string[]][] = [
    ["/", "Reception"],
    ["/extensions/101", "Sam’s iPhone", "0299990000"],
    ["/account", "anna"],
    ["/voicemail#key=k", "Voicemail for Reception (101)", "0299990000"],
    [
      "/activity",
      "added extension 101 with the desk phone",
      "Extension 101 called 000, and the call was answered",
      "A phone line was tried. If it was answered, another entry says so, or an entry counts it.",
      "3 more calls from this phone have no entry of their own. For 1 of them a phone line",
      "An unknown phone called 000. No phone line was tried",
      "Somebody called an emergency number. The server could not read who it was",
      "The time shown is when this was written down. The call can have been earlier.",
      "At least 1 call from this phone was answered and has no entry that says so.",
      "It is not known when this was, because the clock was wrong then or is wrong now.",
    ],
  ];
  for (const [path, ...texts] of pages) {
    const page = open(path, answers);
    for (const text of texts) await page.sees(text);
  }
  for (const [state, text] of [
    ["off", "Nobody can sign in for now"],
    ["setup", "Set up"],
    ["signed_out", "Sign in"],
  ] as const) {
    const page = open("/", server({ "GET session": () => sessions[state] }));
    await page.sees(text);
  }
  const error = readError(404, JSON.stringify(REAL.error), null);
  assert.equal(error.code, "not_found");
});

test("an older copy of the data is shown on every page, and no page can end that", async () => {
  const older = real("older_copy").older_copy;
  const NOTICE = "Phones and accounts that were removed may work again";
  for (const path of ["/", "/extensions/101", "/activity", "/account", "/x"]) {
    const page = open(path, server({ "GET status": () => ({ ...FINE, older_copy: older }) }));
    await page.sees(NOTICE);
    const notice = document.querySelector(".notice");
    assert.match(words(notice), /The person who looks after the machine/);
    assert.match(words(notice), /Look through the phones and the accounts now, and remove/);
    assert.equal(notice?.querySelectorAll("a, button, input").length, 0, path);
    await page.later();
    assert.ok(page.says(NOTICE), path);
  }
});

test("someone can have the last change tried again, after hearing what it can do", async () => {
  let status = real("previous");
  let answer: unknown = new Refused(503, "database_error");
  const page = open(
    "/",
    server({ "GET status": () => status, "POST engine/try-again": () => answer }),
  );
  await page.click(TRY);
  await page.sees("all calls that are going on end, also those to emergency services");
  assert.deepEqual(page.changes, [], "one press is not enough");
  await page.click("Not now");
  await until("it is closed", () => !page.dialog());
  assert.deepEqual(page.changes, []);

  await page.click(TRY);
  await page.click("Try it now");
  await page.sees("The server says database_error.");
  answer = { applied: false };
  await page.click("Try it now");
  await page.sees("The call engine has not said yet that it uses the last change.");
  assert.ok(!page.says("The call engine uses the last change now."));
  // Each time that the engine is told can end all calls, so nobody presses again and again.
  assert.ok(!page.has("Try it now"));
  await until("the focus is where the button was", () =>
    words(document.activeElement).startsWith("To try it once more, close this"),
  );
  await page.click("Close");
  await until("it is closed", () => !page.dialog());

  await page.click(TRY);
  answer = { applied: true };
  status = FINE;
  await page.click("Try it now");
  await page.sees("The call engine uses the last change now.");
  await until("the notice is gone", () => !page.says("The last change does not work"));
  await focusOn("H1");
  assert.ok(!page.dialog());
  assert.equal(page.changes.filter((change) => change === "POST engine/try-again").length, 3);
  status = { ...FINE, journal: "failing" };
  await page.later();
  await page.sees("The page Activity may miss");
  await until("the old message is gone", () => !page.says("The call engine uses the last change"));
});

test("nobody can end the calls of others without knowing of them, or a call for help", async () => {
  const calls = (legs: number, emergency_legs: number): Status => {
    const { engine_status: said, ...others } = real("previous");
    assert.ok(said);
    return { ...others, engine_status: { ...said, legs, emergency_legs } };
  };
  let answer: unknown = calls(2, 0);
  const page = open("/", server({ "GET status": () => answer }));
  const says = (text: string) =>
    until(`the question says "${text}"`, () => words(page.dialog()).includes(text));
  await page.click(TRY);
  await says("Somebody is on the phone now. 2 phones and phone lines are in calls.");
  assert.ok(page.has("Try it now"));
  // Someone was about to press it.
  [...document.querySelectorAll("button")].find((one) => words(one) === "Try it now")?.focus();
  answer = calls(0, 2);
  await page.later();
  await says("Somebody is in a call to emergency services now.");
  assert.ok(!page.says("Nobody is on the phone now."));
  assert.ok(!page.has("Try it now"));
  assert.ok(page.has("Not now"));
  await until("the focus is where the button was", () =>
    words(document.activeElement).startsWith("Somebody needs help."),
  );
  answer = calls(2, 1);
  await page.later();
  await says("call to emergency services now. Others are on the phone as well.");

  answer = new Refused(502, "bad_gateway");
  await page.later();
  await page.later();
  await says("This page does not know whether anybody is on the phone.");
  answer = calls(0, 0);
  await page.later();
  await says("Nobody is on the phone now.");
  assert.ok(page.has("Try it now"));
  assert.deepEqual(page.changes, []);
});

test("the question goes on when what it is about has gone meanwhile", async () => {
  let status = real("previous");
  const page = open("/", server({ "GET status": () => status }));
  await page.click(TRY);
  await until("the question", () => page.dialog());
  status = FINE;
  await page.later();
  await until("the notice is gone", () => !page.says("The last change does not work"));
  assert.ok(page.dialog(), "nothing closes under someone's fingers");
  await page.click("Not now");
  await until("it is closed", () => !page.dialog());
  await focusOn("H1");
});

/** Each notice, and whether what it says can be seen. */
const shownNotices = () =>
  [...document.querySelectorAll(".notice")].map((notice) => {
    const details = notice.querySelector("details");
    const how = details === null ? "never folds" : details.open ? "open" : "folded";
    return `${words(notice.querySelector("h2"))}: ${how}`;
  });
const titleOf = (title: string) =>
  [...document.querySelectorAll("summary")].find((summary) => words(summary) === title);
const JOURNAL = "The page Activity may miss calls to emergency services";
const MAIL = "Email from the server may not arrive";
const OLDER = "Phones and accounts that were removed may work again";
const HELP = "Emergency services may send help to the wrong address";

test("the first notice is open, and the others until somebody closes them again", async () => {
  const FULL = "Callers may not be able to leave messages";
  const voicemail = { state: "full", bytes: 0, limit: 2_000_000_000 } as const;
  const some: Status = { ...FINE, journal: "failing", voicemail, mail: "failing" };
  let status = some;
  const page = open("/", server({ "GET status": () => status }));
  await page.sees(MAIL);
  assert.deepEqual(shownNotices(), [`${JOURNAL}: open`, `${FULL}: folded`, `${MAIL}: folded`]);
  titleOf(MAIL)?.click();
  await until("it is open", () => shownNotices()[2] === `${MAIL}: open`);
  await page.later();
  assert.deepEqual(shownNotices(), [`${JOURNAL}: open`, `${FULL}: folded`, `${MAIL}: open`]);

  // Nothing folds under the eyes of somebody because a worse one comes.
  status = { ...some, older_copy: real("older_copy").older_copy };
  await page.later();
  await page.sees(OLDER);
  const below = [`${FULL}: folded`, `${MAIL}: open`];
  assert.deepEqual(shownNotices(), [`${OLDER}: open`, `${JOURNAL}: open`, ...below]);
  titleOf(JOURNAL)?.click();
  await until("it is folded", () => shownNotices()[1] === `${JOURNAL}: folded`);
  await page.later();
  assert.deepEqual(shownNotices(), [`${OLDER}: open`, `${JOURNAL}: folded`, ...below]);
  // Now it is the worst again.
  status = some;
  await page.later();
  await until("it opens", () => shownNotices()[0] === `${JOURNAL}: open`);
});

test("what the call engine warns of never folds, because it can be that nobody can call 000", async () => {
  const NO_WAY_IN =
    "No desk phone can connect, and none can call 000: RUSTERISK_LOCAL_NETS names no IPv4 network.";
  const status: Status = {
    ...FINE,
    emergency: [
      { office: 1, state: "line_answers", ready: true },
      { office: 2, state: "other_office", ready: false },
    ],
    older_copy: real("older_copy").older_copy,
    engine_status: {
      version: "0.1.0",
      legs: 0,
      emergency_legs: 0,
      phones: 0,
      warnings: [NO_WAY_IN],
    },
  };
  const page = open("/", server({ "GET status": () => status }));
  await page.sees(NO_WAY_IN);
  assert.deepEqual(shownNotices(), [
    `${HELP}: never folds`,
    `${OLDER}: folded`,
    "The call engine warns: never folds",
  ]);
});

test("the focus is not lost when a notice goes whose title has it, or does not fold any more", async () => {
  let status: Status = { ...FINE, journal: "failing", mail: "failing" };
  let answers = true;
  const page = open(
    "/",
    server({ "GET status": () => (answers ? status : new Refused(502, "bad_gateway")) }),
  );
  const focus = (title: string) => {
    titleOf(title)?.focus();
    assert.equal(words(document.activeElement), title);
  };
  await page.sees(MAIL);
  focus(MAIL);
  status = { ...FINE, journal: "failing" };
  await page.later();
  await until("the notice is gone", () => !page.says(MAIL));
  await focusOn("H1");

  // Without a server there is nobody to try it, so the button is not there.
  const ASIDE = "The last change does not work";
  status = real("previous");
  await page.later();
  await page.sees(ASIDE);
  answers = false;
  await page.later();
  await page.later();
  await until("it can fold", () => titleOf(ASIDE));
  focus(ASIDE);
  answers = true;
  await page.later();
  await until("it cannot fold", () => !titleOf(ASIDE));
  await focusOn("H1");
});

test("what is about help, a removed phone or a button never folds", async () => {
  const status: Status = {
    ...real("previous"),
    emergency: [
      { office: 1, state: "line_answers", ready: true },
      { office: 2, state: "other_office", ready: false },
    ],
    removed_phones: [{ username: "d1", extension: "101" }],
    journal: "failing",
  };
  const page = open("/", server({ "GET status": () => status }));
  await page.sees("The last change does not work");
  assert.deepEqual(shownNotices().slice(0, 3), [
    `${HELP}: never folds`,
    "A phone that was removed can still make calls: never folds",
    "The last change does not work: never folds",
  ]);
  assert.equal(shownNotices().at(-1)?.split(": ")[1], "folded");
  // Nothing else has the colour of the first words of the page.
  assert.deepEqual(
    [...document.querySelectorAll(".notice.help h2")].map((title) => words(title)),
    [HELP],
  );
});

test("a list that changes all the time is not read out each time", async () => {
  const phone = { username: "d1", extension: "101", address: "192.0.2.7" };
  const second_places = [{ ...phone, also_at: "198.51.100.4" }];
  const said = REAL["GET status"].busy.engine_status;
  const status = { ...FINE, engine_status: said, second_places };
  const page = open("/", server({ "GET status": () => status }));
  await page.sees("A desk phone signs in from two places");
  const lists = [...document.querySelectorAll(".notice ul")];
  // The list of what the engine warns of is read out as before.
  assert.deepEqual(
    lists.map((list) => list.getAttribute("aria-live")),
    [null, "off"],
  );
});

test("a screen reader hears a new notice, and not all of them again", async () => {
  let status = real("previous");
  const page = open("/", server({ "GET status": () => status }));
  await page.sees("The last change does not work");
  const list = document.querySelector(".notices");
  assert.equal(list?.getAttribute("role"), null, "an alert is read as a whole");
  assert.equal(list?.getAttribute("aria-live"), "polite");
  const known = document.querySelector(".notice");
  status = { ...status, journal: "failing" };
  await page.later();
  await page.sees("The page Activity may miss calls to emergency services");
  assert.ok(document.querySelector(".notice") === known, "the others stay as they are");
});

test("the first warning comes back when the server stops answering", async () => {
  const emergency: Status["emergency"] = [{ office: 1, state: "line_answers", ready: true }];
  let answers = true;
  const page = open(
    "/",
    server({
      "GET status": () => (answers ? { ...FINE, emergency } : new Refused(502, "bad_gateway")),
    }),
  );
  await page.sees("Reception");
  await until("the warning is gone", () => !isWarned());
  answers = false;
  await page.later();
  await page.later();
  await page.sees("The Rusterisk server does not answer");
  assert.ok(page.says(UNKNOWN));
});

test("only a phone line that answers takes the first warning away", async () => {
  const says = async (emergency: Status["emergency"], text: string) => {
    const page = open("/", server({ "GET status": () => ({ ...FINE, emergency }) }));
    await page.sees("Reception");
    await page.sees(text);
  };
  await says(
    [{ office: 1, state: "no_line_answers", ready: false }],
    "because no phone line answers.",
  );
  await says(null, UNKNOWN);
  await says([], NONE);
  const one = { office: 1, state: "line_answers", ready: true } as const;
  await says(
    [one, { office: 2, state: "no_route", ready: false }],
    "The phones of office 2 cannot call",
  );
  await says(
    [one, { office: 2, state: "other_office", ready: false }],
    "help to the wrong address",
  );
  assert.ok(!isWarned());
  await says([one], "Reception");
  await until("the warning is gone", () => !isWarned());
});

test("an engine that is gone for a moment is no reason for an alarm", async () => {
  const emergency: Status["emergency"] = [{ office: 1, state: "line_answers", ready: true }];
  const well = { ...FINE, emergency };
  // While nothing waits, the server knows that no phone was removed in vain.
  const nothing = { pending_changes: false, pending: null, removed_phones: [] };
  const gone: Status = { ...real("unreachable"), ...nothing };
  const wrong: Status = { ...gone, engine_trouble: { kind: "another_server", reason: "No." } };
  let status: Status = well;
  let answers = true;
  const page = open(
    "/",
    server({ "GET status": () => (answers ? status : new Refused(502, "bad_gateway")) }),
  );
  await page.sees("Reception");
  await until("the warning is gone", () => !isWarned());
  const look = async () => {
    page.comeBack();
    await new Promise((resolve) => setTimeout(resolve, 20));
  };
  const saysNothing = () => !isWarned() && document.querySelector(".notice") === null;
  for (status of [gone, gone, wrong]) {
    await look();
    assert.ok(saysNothing());
  }
  status = well;
  await page.later();
  assert.ok(saysNothing());

  status = gone;
  await look();
  assert.ok(saysNothing(), "a new moment");
  await page.later();
  await page.sees("Calls may not work");
  assert.ok(page.says(UNKNOWN));

  // What was good news before the server itself was gone is too old to be shown for a moment.
  status = well;
  await page.later();
  await until("all is well again", saysNothing);
  answers = false;
  await page.later();
  await page.later();
  answers = true;
  status = gone;
  await look();
  await page.sees(UNKNOWN);
});

test("the page looks again soon when the engine is gone, and forgets nothing", async (t) => {
  const real = globalThis.setTimeout;
  const waits: number[] = [];
  t.mock.method(globalThis, "setTimeout", (act: () => void, wait = 0) => {
    waits.push(wait);
    return real(act, wait);
  });
  let status: Status = FINE;
  const page = open(
    "/extensions/101",
    server({
      "GET status": () => status,
      "DELETE devices/d1111": () => {
        status = { ...FINE, engine: "unreachable" };
        return { applied: false };
      },
    }),
  );
  await page.sees("Pair a mobile phone");
  document.querySelector<HTMLElement>('[aria-label^="Remove the desk phone"]')?.click();
  await until("the question", () => page.dialog());
  waits.length = 0;
  await page.click("Remove phone");
  const NOTICE = "A removed phone may still work";
  await page.sees(NOTICE);
  await until("the next look", () => waits.includes(3_000));
  assert.ok(!waits.includes(15_000));
  assert.ok(!page.says("It is not known yet whether calls work"));
  await page.later();
  await page.sees("It is not known yet whether calls work");
  assert.ok(page.says(NOTICE));
  status = FINE;
  await page.later();
  await until("it is done", () => !page.says(NOTICE));
});
