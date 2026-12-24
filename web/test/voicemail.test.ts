// The voicemail of an extension, as whoever looks after the phones sees it.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Extension, Message, Voicemail } from "../src/api.ts";
import {
  FINE,
  focusOn,
  held,
  hurry,
  MESSAGE,
  NO_ANSWER,
  nameOf,
  open,
  type Page,
  RECEPTION,
  Refused,
  server,
  until,
  VOICEMAIL,
  words,
} from "./page.ts";

const KITCHEN: Message = {
  ...MESSAGE,
  id: "v2",
  from: { number: "102", name: "Kitchen" },
  heard: true,
};
const MAILED: Voicemail = { ...VOICEMAIL, mail_to: "desk@example.com", mail_confirmed: true };
const SOUND = new Blob(["sound"], { type: "audio/wav" });
const players = () =>
  [...document.querySelectorAll("audio")].filter((player) => !player.hidden) as HTMLAudioElement[];
const row = (title: string) =>
  [...document.querySelectorAll(".rows li")].find((row) => words(row).startsWith(title));

/** A server that keeps what it is told, so that the page shows what is really there. */
function mailbox(start: Partial<Voicemail>, answers: Parameters<typeof server>[0] = {}) {
  const box = { now: { ...VOICEMAIL, ...start }, applied: true, sent: [] as object[] };
  const remove = (id: string) => () => {
    box.now = { ...box.now, messages: box.now.messages.filter((message) => message.id !== id) };
  };
  return {
    box,
    answers: server({
      "GET extensions/101/voicemail": () => box.now,
      "PATCH extensions/101/voicemail": (change) => {
        box.sent.push(change);
        box.now = { ...box.now, ...change };
        if ("mail_to" in change) box.now.mail_confirmed = false;
        return { applied: box.applied };
      },
      "POST extensions/101/voicemail/test-mail": () => undefined,
      "GET voicemail/v1/audio": () => SOUND,
      "GET voicemail/v2/audio": () => SOUND,
      "PUT voicemail/v1/heard": () => {
        box.now = { ...box.now, messages: box.now.messages.map((m) => ({ ...m, heard: true })) };
      },
      "DELETE voicemail/v1": remove("v1"),
      ...answers,
    }),
  };
}

const openPage = (answers: ReturnType<typeof server>) => open("/extensions/101", answers);
const button = (page: Page, start: string) =>
  [...(page.dialog() ?? document.body).querySelectorAll("button")].find((button) =>
    nameOf(button).startsWith(start),
  );
async function press(page: Page, start: string): Promise<void> {
  await until(`"${start}" can be pressed`, () => button(page, start));
  button(page, start)?.focus();
  button(page, start)?.click();
}

test("each message says who, when, how long, whether it is new and when it goes", async () => {
  const page = openPage(mailbox({ messages: [MESSAGE, KITCHEN] }).answers);
  await page.sees("2 messages, 1 of them new");
  assert.match(words(row("0412345678")), /New.*2026.*42 seconds, not heard yet\. Will be deleted/);
  assert.match(
    words(row("Kitchen (102)")),
    /42 seconds, heard\. Will be deleted on .*2026 at the latest\./,
  );
  assert.doesNotMatch(words(row("Kitchen (102)")), /New/);
  assert.ok(page.says("A caller from outside can make any number appear here."));
});

test("the page says who else can see and hear the messages", async () => {
  const page = openPage(mailbox({ messages: [MESSAGE], can_play: false }).answers);
  await page.sees(
    "Everyone who can sign in here sees who left messages, and when, but only people with a " +
      "mobile phone of 101 can hear them.",
  );
});

test("where the site does not allow it, nothing can be played", async () => {
  const known = openPage(mailbox({ messages: [MESSAGE], can_play: false }).answers);
  await known.sees("1 new message");
  assert.ok(!button(known, "Play"));
  known.close();

  // A server that does not say it in advance.
  const refusal = { "GET voicemail/v1/audio": () => new Refused(403, "not_allowed") };
  const page = openPage(mailbox({ messages: [MESSAGE, KITCHEN] }, refusal).answers);
  // A new page begins at its title, and that must not come after the press.
  await until("the title has the focus", () => words(document.activeElement) === "101 Reception");
  await press(page, "Play the message from 0412345678");
  await page.sees("This site does not let people who sign in here play messages.");
  assert.ok(page.says("but only people with a mobile phone of 101 can hear them"));
  assert.ok(!button(page, "Play"));
  await focusOn("P");
});

test("a message stays new when someone plays it here, until they say otherwise", async () => {
  const { answers } = mailbox({ messages: [MESSAGE], can_play: true });
  const page = openPage(answers);
  await press(page, "Play the message from 0412345678");
  await until("the player", () => players().length === 1);
  await until("the choice", () => page.has("Mark as heard"));
  assert.deepEqual(page.changes, []);
  assert.ok(page.says("1 new message"));
  await page.click("Mark as heard");
  await until("it is not new any more", () => !words(row("0412345678")).includes("New"));
  assert.deepEqual(page.changes, ["PUT voicemail/v1/heard"]);
  await until("the focus is where the button was", () => words(document.activeElement) === "Heard");
});

test("a message that cannot be played now can be tried again at once", async () => {
  let isHeld = true;
  const answers = {
    "GET voicemail/v1/audio": () => (isHeld ? new Refused(503, "database_held", 60) : SOUND),
  };
  const page = openPage(mailbox({ messages: [MESSAGE], can_play: true }, answers).answers);
  await press(page, "Play the message from 0412345678");
  await page.sees("The server could not do this, because another program holds its database");
  isHeld = false;
  await press(page, "Play the message from 0412345678");
  await until("the player", () => players().length === 1);
});

test("only one recording is there at a time", async () => {
  const page = openPage(mailbox({ messages: [MESSAGE, KITCHEN], can_play: true }).answers);
  await press(page, "Play the message from 0412345678");
  await until("the first", () => players().length === 1);
  const [first] = players();
  await press(page, "Play the message from Kitchen");
  await until("the second", () => players().length === 1 && players()[0] !== first);
  assert.equal(first?.paused, true);
  assert.equal(first?.getAttribute("src"), null);
});

test("before a message is deleted, the page says what is gone and what stays", async () => {
  const page = openPage(mailbox({ messages: [MESSAGE] }).answers);
  await press(page, "Delete the message from 0412345678");
  await until("the question", () => page.dialog());
  const question = words(page.dialog());
  assert.match(question, /0412345678/);
  assert.match(question, /Nobody has heard this message yet/);
  assert.match(question, /gone for good/);
  assert.match(question, /that copy stays in the email account/);
  assert.deepEqual(page.changes, []);
  await page.click("Delete message");
  await page.sees("The message from 0412345678 was deleted.");
  await page.sees("No messages");
  await focusOn("H2");
});

test("a message that was not deleted is not said to be", async () => {
  const refusal = { "DELETE voicemail/v1": () => new Refused(500, "internal") };
  const page = openPage(mailbox({ messages: [{ ...MESSAGE, heard: true }] }, refusal).answers);
  await press(page, "Delete the message from 0412345678");
  await page.click("Delete message");
  await page.sees("Something went wrong on the server");
  assert.ok(!page.says("was deleted") && !page.says("Nobody has heard"));
});

test("voicemail is switched off only after a question, and on again at once", async () => {
  const { box, answers } = mailbox({ messages: [MESSAGE] });
  const page = openPage(answers);
  await page.click("Switch off taking messages");
  await page.sees("Links to listen that were sent by email before stop working for good.");
  await page.sees("Messages that are here stay");
  assert.deepEqual(box.sent, []);
  await page.click("Stop taking messages");
  await page.sees("Off. Callers cannot leave a message. Those that are here can still be heard.");
  assert.ok(page.says("Taking messages is switched off."));
  await page.click("Switch on taking messages");
  await page.sees("Callers can leave a message from now on.");
  assert.deepEqual(box.sent, [{ on: false }, { on: true }]);
});

test("a change that the call engine may not use yet is neither done nor lost", async () => {
  const { box, answers } = mailbox({ on: false });
  box.applied = false;
  const page = openPage(answers);
  await page.click("Switch on taking messages");
  await page.sees(
    "This is saved. If the call engine does not use this, the notices at the top of the page say why.",
  );
  assert.ok(!page.says("Callers can leave a message from now on."));
});

test("an address gets no message before it is confirmed, and the page says so", async () => {
  const { box, answers } = mailbox({ mail_link: true });
  const page = openPage(answers);
  await page.click("Set an email address");
  await until("the form", () => page.dialog());
  page.type("Email address", "desk@example.com");
  page.field("Attach the recording").click();
  await page.click("Save");
  await page.sees("No message is sent to desk@example.com yet. Send a test email");
  assert.deepEqual(box.sent, [
    { mail_to: "desk@example.com", mail_recording: true, mail_link: true },
  ]);
  await until("the state of the address", () =>
    words(row("Email about new messages")).includes("desk@example.com, which is not confirmed yet"),
  );
  await page.click("Send test email");
  await page.sees("A test email was sent to desk@example.com.");
  assert.ok(page.says("Open the link in it to confirm the address."));
  // Someone presses the link meanwhile, and the person comes back to this page.
  box.now = { ...box.now, mail_confirmed: true };
  page.comeBack();
  await until("the new state", () => words(row("Email about")).includes("which is confirmed"));
  assert.match(words(row("Email about")), /has the recording attached and has a link to listen/);
});

test("a change of the address says who hears of it and what ends", async () => {
  const { box, answers } = mailbox({ ...MAILED, mail_link: true });
  const page = openPage(answers);
  await page.click("Change email");
  await until("the form", () => page.dialog());
  const ends = "Links to listen that were sent by email before stop working for good.";
  assert.ok(!page.says(ends), "nothing ends as long as the address stays");
  page.type("Email address", "");
  await page.sees("desk@example.com gets an email that says it was changed.");
  assert.ok(page.says(ends));
  await page.click("Save");
  await page.sees("No email is sent about new messages any more.");
  assert.deepEqual(box.sent, [{ mail_to: null, mail_recording: false, mail_link: true }]);
});

test("to change what a mail contains leaves the address and its state alone", async () => {
  const { box, answers } = mailbox({ ...MAILED, mail_link: true });
  const page = openPage(answers);
  await page.click("Change email");
  await until("the form", () => page.dialog());
  await page.sees("Without this, links that were sent before stop working for good as well.");
  page.field("Put in a link to listen").click();
  await page.click("Save");
  await page.sees("has neither the recording nor a link to it");
  // Or the server would take it for a new address, which nobody has confirmed.
  assert.deepEqual(box.sent, [{ mail_recording: false, mail_link: false }]);
});

test("an address that the server refuses is an error of the address", async () => {
  const refusal = {
    "PATCH extensions/101/voicemail": () => new Refused(400, "invalid_mail_address"),
  };
  const page = openPage(mailbox({}, refusal).answers);
  await page.click("Set an email address");
  await until("the form", () => page.dialog());
  page.type("Email address", "desk@example");
  await page.click("Save");
  await page.sees("The server does not take this address.");
  assert.equal(page.field("Email address").getAttribute("aria-invalid"), "true");
});

test("a test mail that did not go out says why and what to do", async (t) => {
  let why = new Refused(502, "mail_failed");
  const refusal = { "POST extensions/101/voicemail/test-mail": () => why };
  const page = openPage(mailbox(MAILED, refusal).answers);
  await page.click("Send test email");
  await page.sees("The email was NOT sent");
  assert.ok(!page.says("A test email was sent"));
  why = new Refused(429, "too_many_attempts");
  await page.click("Send test email");
  await page.sees("Too many emails were asked for");

  hurry(t);
  why = new Refused(429, "too_many_requests", 1);
  const other = openPage(mailbox(MAILED, refusal).answers);
  await other.click("Send test email");
  await other.sees("This was not done, because too many requests came from your network");
});

test("where the server cannot send mail, the page says who can change that", async () => {
  const status = { "GET status": () => ({ ...FINE, mail: "not_configured" }) };
  const page = openPage(mailbox({}, status).answers);
  await page.sees("This server cannot send email yet. Ask whoever runs the server");
});

test("where the call engine takes no messages yet, the page says so", async () => {
  const off = { ...FINE.voicemail, state: "off" };
  const status = { "GET status": () => ({ ...FINE, voicemail: off }) };
  const page = openPage(mailbox({ on: false }, status).answers);
  await page.sees("The call engine does not take messages yet, so callers cannot leave any.");
  await page.click("Switch on taking messages");
  await page.sees("Callers can leave a message once the call engine takes messages.");
  await page.sees("Callers can leave a message when nobody answers, once the call engine takes");
  assert.ok(!page.says("from now on"));
});

test("whether callers can leave a message is not said before it is known", async () => {
  const never = held(() => {});
  const page = openPage(mailbox({ on: false }, { "GET status": never.answer }).answers);
  await page.click("Switch on taking messages");
  const notKnown = "This page does not know yet whether callers can leave a message.";
  await page.sees(`Taking messages is switched on. ${notKnown}`);
  await page.sees(`On. ${notKnown}`);
  assert.ok(!page.says("Callers can leave a message"));
});

test("a mailbox that is nearly full is seen before callers are turned away", async () => {
  const list = { "GET extensions": () => [{ ...RECEPTION, nearly_full: true }] };
  const page = open("/", mailbox({ nearly_full: true }, list).answers);
  await page.sees("Voicemail is nearly full");
  await page.click("101 Reception 1 desk phone Voicemail is nearly full");
  await page.sees(
    "This mailbox is nearly full. When it is, callers cannot leave a message for 101.",
  );
});

const TWO_PHONES: Extension = {
  ...RECEPTION,
  devices: [
    ...RECEPTION.devices,
    {
      username: "d2222",
      kind: "mobile",
      name: "Pixel",
      platform: "android",
      created_at: "2026-01-31T09:30:00Z",
    },
  ],
};

test("a number goes to a new person only when someone types it", async () => {
  let extension = TWO_PHONES;
  const page = openPage(
    mailbox(
      { ...MAILED, messages: [MESSAGE] },
      {
        "GET extensions": () => [extension],
        "POST extensions/101/new-person": ({ name }) => {
          extension = { ...RECEPTION, name: String(name) };
          return { applied: true };
        },
      },
    ).answers,
  );
  await page.click("New person");
  await until("the question", () => page.dialog());
  // What is lost comes first, for the eyes as well as for a screen reader.
  await focusOn("H2");
  const question = words(page.dialog());
  assert.match(question, /Gone for good.*1 new message.*desk@example\.com.*mobile phone.*Stays/);
  assert.match(question, /Calls that are going on there end .*, except to emergency services/);
  assert.match(question, /Stays.*The number 101.*desk phone.*email account/);
  page.type("Name of the new person", "Ben");
  const yes = "Delete all this and change the name";
  for (const typed of ["1", "102"]) {
    page.type("Type 101 to show that you mean it", typed);
    await page.click(yes);
    await page.sees("This is not the number of the extension, so nothing was changed.");
    assert.deepEqual(page.changes, []);
  }
  page.type("Type 101 to show that you mean it", "101");
  await page.click(yes);
  await page.sees("101 is now for Ben, with an empty mailbox.");
  assert.deepEqual(page.changes, ["POST extensions/101/new-person"]);
});

test("a number that did not change hands is not said to have", async () => {
  let answer: unknown = new Refused(503, "sign_in_off");
  let status = FINE;
  const page = openPage(
    mailbox(
      {},
      {
        "GET extensions": () => [TWO_PHONES],
        "GET status": () => status,
        "POST extensions/101/new-person": () => answer,
      },
    ).answers,
  );
  await page.click("New person");
  await until("the question", () => page.dialog());
  page.type("Name of the new person", "Ben");
  page.type("Type 101 to show that you mean it", "101");
  await page.click("Delete all this and change the name");
  await page.sees("Nothing was changed. 101 is still for Reception.");
  answer = NO_ANSWER;
  await page.click("Delete all this and change the name");
  await page.sees("see whether it was done before you try again");
  assert.ok(!page.says("is still for"));
  // The call engine does not have it yet, so the phone of the person before may still work.
  answer = { applied: false };
  status = { ...FINE, pending_changes: true };
  await page.click("Delete all this and change the name");
  await page.sees("A removed phone may still work");
  assert.ok(page.says("the removal of the mobile phone of 101"));
  assert.ok(!page.says("is now for Ben"));
});

test("whoever only renames an extension is told what that leaves behind", async () => {
  const page = openPage(server());
  await page.click("Rename");
  await page.sees("they can hear the messages that were left for Reception");
});

test("a new name that the call engine may not use yet is not called done", async () => {
  const HOW = "If the call engine does not use this, the notices at the top of the page say why.";
  for (const applied of [true, false]) {
    const page = openPage(
      server({
        "PATCH extensions/101": () => ({ applied }),
        "POST extensions/101/new-person": () => ({ applied }),
      }),
    );
    await page.click("Rename");
    page.type("Name", "Front desk");
    await page.click("Rename");
    await page.sees("Extension 101 is now called Front desk.");
    assert.equal(page.says(HOW), !applied);
    // Without a mobile phone, nothing of the person before is left that could still ring.
    await page.click("New person");
    await until("the question", () => page.dialog());
    page.type("Name of the new person", "Ben");
    page.type("Type 101 to show that you mean it", "101");
    await page.click("Delete all this and change the name");
    await page.sees("101 is now for Ben, with an empty mailbox.");
    assert.equal(page.says(HOW), !applied);
  }
});
