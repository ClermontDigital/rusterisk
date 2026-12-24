import assert from "node:assert/strict";
import { test } from "node:test";

import type { Extension, Message, Voicemail } from "./api.ts";
import {
  caller,
  facts,
  fromCaller,
  messageCount,
  whatGoes,
  whatStays,
  whoElse,
} from "./voicemail.ts";

const MESSAGE: Message = {
  id: "v1",
  left_at: "2026-12-24T09:31:00Z",
  seconds: 42,
  from: { number: "0412345678", name: null },
  heard: false,
  delete_on: "2027-03-24",
};
const HEARD = { ...MESSAGE, heard: true };
const VOICEMAIL: Voicemail = {
  on: true,
  desk_listening: true,
  mail_to: null,
  mail_confirmed: false,
  mail_recording: false,
  mail_link: false,
  nearly_full: false,
  messages: [],
};
const MAILED = { ...VOICEMAIL, mail_to: "anna@example.com", mail_confirmed: true };
/** Without what keeps names apart, which cannot be seen. */
const plain = (text: string) => text.replace(/[\u2068\u2069]/g, "");

test("a caller has a name only when one of our phones called", () => {
  const from = (number: string | null, name: string | null) =>
    plain(caller({ ...MESSAGE, from: { number, name } }));
  assert.equal(from("0412345678", null), "0412345678");
  assert.equal(from("102", "Kitchen"), "Kitchen (102)");
  assert.equal(from(null, null), "Number withheld");
  assert.equal(
    fromCaller({ ...MESSAGE, from: { number: null, name: null } }),
    "from a withheld number",
  );
});

test("a message says how long it is, whether someone heard it and when it goes", () => {
  assert.match(
    facts(MESSAGE),
    /^42 seconds, not heard yet\. Will be deleted on .*24.* at the latest\.$/,
  );
  assert.match(facts(HEARD), /^42 seconds, heard\. /);
});

test("messages are counted, and the new ones among them", () => {
  assert.equal(messageCount([]), "No messages");
  assert.equal(messageCount([MESSAGE]), "1 new message");
  assert.equal(messageCount([HEARD]), "1 message");
  assert.equal(messageCount([MESSAGE, MESSAGE]), "2 new messages");
  assert.equal(messageCount([MESSAGE, HEARD, HEARD]), "3 messages, 1 of them new");
  assert.equal(messageCount([HEARD, HEARD]), "2 messages");
});

test("one sentence says who else sees and hears the messages", () => {
  const start = "Everyone who can sign in here sees who left messages, and when";
  const cases: [Partial<Voicemail>, string][] = [
    [{ can_play: false }, ", but only people with a phone of 101 can hear them."],
    [
      { can_play: false, desk_listening: false },
      ", but only people with a mobile phone of 101 can hear them.",
    ],
    [{ can_play: true }, ", and can play them, and so can people with a phone of 101."],
    [{}, ", and can play them if the site allows that, and so can people with a phone of 101."],
  ];
  for (const [settings, end] of cases) {
    assert.equal(whoElse("101", { ...VOICEMAIL, ...settings }), start + end);
  }
});

test("whoever reads the mail counts too, but only once mail goes out", () => {
  const says = (settings: Partial<Voicemail>) =>
    whoElse("101", { ...MAILED, can_play: false, ...settings });
  for (const sound of [{ mail_link: true }, { mail_recording: true }]) {
    assert.match(says(sound), /a phone of 101 or with the mail to anna@example\.com can hear them/);
    assert.doesNotMatch(says({ ...sound, mail_confirmed: false }), /anna/);
  }
  assert.match(says({}), /only people with a phone of 101 can hear them, and the mail to anna@/);
});

const phone = (username: string, kind: "desk" | "mobile") => ({
  username,
  kind,
  name: null,
  platform: null,
  created_at: "2026-01-31T09:30:00Z",
});
const ANNA: Extension = {
  number: "101",
  name: "Anna",
  devices: [phone("d1", "desk"), phone("d2", "mobile"), phone("d3", "mobile")],
  nearly_full: false,
};

test("before a number goes to a new person, all that is lost is named", () => {
  const goes = plain(whatGoes(ANNA, { ...MAILED, messages: [MESSAGE, HEARD] }).join("\n"));
  assert.match(goes, /2 messages, 1 of them new\. Nobody has heard/);
  assert.match(goes, /Greetings that Anna has recorded/);
  assert.match(goes, /anna@example\.com, and the links/);
  assert.match(goes, /All 2 mobile phones of Anna, and pairing codes/);
  // What is not known is named all the same.
  const unknown = whatGoes({ ...ANNA, devices: [] }, null).join("\n");
  assert.match(unknown, /All voicemail messages/);
  assert.match(unknown, /The mail address for voicemail, if there is one/);
  assert.match(unknown, /Pairing codes/);
});

test("what stays is named as well, and who can still use it", () => {
  const stays = whatStays(ANNA).join("\n");
  assert.match(stays, /The number 101/);
  assert.match(
    stays,
    /The desk phone, with its password\. Whoever knows that can use the number until/,
  );
  assert.match(stays, /sent by mail\. They stay in the mail account/);
  assert.doesNotMatch(whatStays({ ...ANNA, devices: [] }).join("\n"), /desk phone/);
});
