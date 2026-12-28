import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { AuditEntry } from "./api.ts";
import { byDay, describe, outOfPlace, timeOf } from "./audit.ts";
import { dateAndTime } from "./time.ts";

const ENTRY: AuditEntry = {
  id: 1,
  at: "2026-01-31T09:30:00Z",
  refused: false,
  action: "rename_extension",
  who: { kind: "account", name: "anna" },
  address: "192.0.2.1",
  extension: "101",
  device: null,
  account: null,
  number: null,
};
const text = (entry: Partial<AuditEntry>) => describe({ ...ENTRY, ...entry }).text;

test("every action that the server records has a sentence, and no other", () => {
  const source = readFileSync(new URL("../../server/src/db/audit.rs", import.meta.url), "utf8");
  const names = (type: string) => {
    const start = source.indexOf(`impl ${type} {`);
    const body = source.slice(start, source.indexOf("\n}\n", start));
    return [...body.matchAll(/=> "([a-z_]+)"/g)].map((match) => match[1] ?? "");
  };
  const changes = names("Action");
  const refusals = names("Refusal");
  const calls = names("Outcome");
  assert.ok(changes.length >= 15 && refusals.length >= 6 && calls.length >= 4);
  for (const action of changes) assert.doesNotMatch(text({ action }), /something else/, action);
  for (const action of refusals) {
    assert.doesNotMatch(text({ action, refused: true }), /^Something was refused/, action);
  }
  for (const action of calls) assert.equal(describe({ ...ENTRY, action }).kind, "emergency");

  const here = readFileSync(new URL("audit.ts", import.meta.url), "utf8");
  const sentences = [...here.matchAll(/case "([a-z]+(?:_[a-z]+)+)":/g)].map(([, name]) => name);
  const recorded = [...changes, ...refusals, ...calls];
  assert.ok(sentences.length >= 25);
  assert.deepEqual(
    sentences.filter((name) => name === undefined || !recorded.includes(name)),
    [],
  );
});

test("a change says who did what", () => {
  assert.equal(text({}), "anna renamed extension 101");
  assert.equal(
    text({ action: "delete_device", device: "d1" }),
    "anna removed the phone d1 from extension 101",
  );
  assert.equal(
    text({ action: "delete_device", device: "d1", who: { kind: "device", name: "d1" } }),
    "The phone d1 signed out of extension 101",
  );
  assert.equal(
    text({ action: "reset_account", account: "ben", who: { kind: "command", name: null } }),
    "Someone at the server reset the account ben",
  );
  assert.equal(text({ action: "delete_account", account: "ben" }), "anna removed the account ben");
  assert.equal(text({ action: "sign_in", account: "anna", extension: null }), "anna signed in");
  assert.equal(
    text({ action: "delete_account", account: "anna" }),
    "anna removed their own account",
  );
});

test("a change to a group or to where calls go says which one", () => {
  const group = { extension: null, group: "Orders", group_id: 7 };
  assert.equal(text({ ...group, action: "add_group" }), "anna added the group Orders");
  assert.equal(text({ ...group, action: "change_group" }), "anna changed the group Orders");
  assert.equal(text({ ...group, action: "remove_group" }), "anna removed the group Orders");
  assert.equal(
    text({ action: "change_unanswered" }),
    "anna changed what happens when nobody answers extension 101",
  );
});

test("a refused sign-in is not blamed on the account that was tried", () => {
  const who = { kind: "unknown", name: null };
  const refused = { action: "sign_in", refused: true, who, extension: null };
  assert.equal(
    text({ ...refused, account: "anna" }),
    "Someone tried to sign in as anna and failed",
  );
  assert.equal(text(refused), "Someone tried to sign in with a name that has no account");
  assert.equal(describe({ ...ENTRY, ...refused }).kind, "refused");
  // The owner may have mistyped the code, or someone else knows the password.
  assert.match(
    text({ ...refused, action: "second_factor", account: "anna" }),
    /^Someone gave the right password for anna but a wrong code\. If it was not the owner/,
  );
});

test("a right secret from somewhere else names its connection", () => {
  const who = { kind: "connection", name: "Platform" };
  const entry = { action: "connection_elsewhere", refused: true, who, extension: null };
  assert.match(text(entry), /^The right secret of Platform came from an address that is in none/);
});

test("an emergency call says whether it was answered", () => {
  const call = { who: { kind: "device", name: "d1" }, number: "000", address: null };
  assert.equal(
    text({ ...call, action: "emergency_call_failed" }),
    "Extension 101 called 000. No phone line was tried, so the call did not reach emergency " +
      "services",
  );
  assert.equal(
    text({ ...call, action: "emergency_call", extension: null, device: "d1" }),
    "The phone d1 called 000, and the call was answered",
  );
  assert.equal(
    text({ ...call, action: "emergency_call_tried" }),
    "Extension 101 called 000. A phone line was tried. If it was answered, another entry says " +
      "so, or an entry counts it. Without either, it is not known here if it was answered",
  );
  assert.equal(
    text({
      ...call,
      who: { kind: "unknown", name: null },
      action: "emergency_call_failed",
      extension: null,
    }),
    "An unknown phone called 000. No phone line was tried, so the call did not reach emergency " +
      "services",
  );
  // The phone can be one that has signed in, so it is not called unknown.
  const unread = describe({ ...ENTRY, action: "emergency_call_unread", extension: null });
  assert.equal(unread.kind, "emergency");
  assert.equal(
    unread.text,
    "Somebody called an emergency number. The server could not read who it was, or whether the " +
      "call was answered",
  );
  // The server is newer than this page. It is still one.
  const other = describe({ ...ENTRY, action: "emergency_call_new", extension: null });
  assert.equal(other.kind, "emergency");
  assert.equal(
    other.text,
    "An unknown phone called an emergency number. It is not known here if the call was answered",
  );
});

const PHONE = { kind: "device", name: "d1" };
const NOBODY = { kind: "unknown", name: null };
const CALL: AuditEntry = {
  ...ENTRY,
  at: "2026-01-31T09:38:00Z",
  action: "emergency_call_failed",
  who: PHONE,
  number: "000",
  call: { at: "2026-01-31T09:30:00Z", more: 0, more_tried: 0 },
};
/** What the page adds to a call when so many others have no entry. */
const added = (more: number, more_tried: number, who: AuditEntry["who"] = PHONE) =>
  describe({ ...CALL, who, call: { at: ENTRY.at, more, more_tried } }).notes;

test("calls that have no entry of their own are counted, for a phone or for all strangers", () => {
  assert.deepEqual(added(0, 0), []);
  assert.deepEqual(added(1, 0), ["1 more call from this phone has no entry of its own."]);
  assert.deepEqual(added(1, 1), [
    "1 more call from this phone has no entry of its own. A phone line was tried for it.",
  ]);
  assert.deepEqual(added(6, 0), ["6 more calls from this phone have no entry of their own."]);
  assert.deepEqual(added(6, 2), [
    "6 more calls from this phone have no entry of their own. For 2 of them a phone line was " +
      "tried.",
  ]);
  assert.deepEqual(added(6, 6), [
    "6 more calls from this phone have no entry of their own. For 6 of them a phone line was " +
      "tried.",
  ]);
  // The entry has one address, and these calls may have come from others.
  const OTHERS =
    "Phones that have not signed in are counted together, so others may have called as well.";
  assert.deepEqual(added(1, 0, NOBODY), [`1 more call has no entry of its own. ${OTHERS}`]);
  assert.deepEqual(added(6, 2, NOBODY), [
    `6 more calls have no entry of their own. For 2 of them a phone line was tried. ${OTHERS}`,
  ]);
});

/** The same for answered calls whose entry was left out. */
const connected = (more_connected: number, more: number, changes: Partial<AuditEntry> = {}) =>
  describe({
    ...CALL,
    action: "emergency_call_tried",
    call: { at: ENTRY.at, more, more_tried: more, more_connected },
    ...changes,
  }).notes;

test("answered calls without that entry are counted, whatever else is", () => {
  assert.deepEqual(connected(0, 0), []);
  assert.deepEqual(connected(1, 0), [
    "At least 1 call from this phone was answered and has no entry that says so. It can be this " +
      "call or another one.",
  ]);
  // They are no part of the others, and can be more.
  assert.deepEqual(connected(5, 1), [
    "1 more call from this phone has no entry of its own. A phone line was tried for it.",
    "At least 5 calls from this phone were answered and have no entry that says so. This call " +
      "can be one of them.",
  ]);
  // Those can be the calls of others.
  assert.deepEqual(connected(1, 0, { who: NOBODY }), [
    "At least 1 call from a phone that has not signed in was answered and has no entry that says " +
      "so. It can be this call or another one.",
  ]);
  assert.deepEqual(connected(2, 0, { who: NOBODY }), [
    "At least 2 calls from phones that have not signed in were answered and have no entry that " +
      "says so. This call can be one of them.",
  ]);
  // What this entry says about its own call stays true.
  for (const action of ["emergency_call", "emergency_call_failed"]) {
    assert.deepEqual(connected(1, 0, { action }), [
      "At least 1 call from this phone was answered and has no entry that says so.",
    ]);
    assert.deepEqual(connected(2, 0, { action }), [
      "At least 2 calls from this phone were answered and have no entry that says so.",
    ]);
  }
});

test("the page never says that nobody answered when a line was tried", () => {
  const tried = { ...CALL, action: "emergency_call_tried" };
  const counts = [
    { more: 0, more_tried: 0 },
    { more: 6, more_tried: 2, more_connected: 0 },
    { more: 0, more_tried: 0, more_connected: 1 },
  ];
  for (const count of counts) {
    const { text, notes } = describe({ ...tried, call: { at: ENTRY.at, ...count } });
    assert.doesNotMatch(
      [text, ...notes].join(" "),
      /not connect|nobody answered|not answered|did not reach/i,
    );
  }
});

test("a time that cannot be right is only what the clock said", () => {
  const time = "2031-03-03T09:30:00Z";
  const wrong = { clock_wrong: true, at: time };
  const SAYS =
    "It is not known when this was, because the clock was wrong then or is wrong now. The clock " +
    `said ${dateAndTime(time)}.`;
  const call = { at: time, more: 0, more_tried: 0 };
  assert.deepEqual(describe({ ...CALL, ...wrong, call }).notes, [SAYS]);
  assert.deepEqual(describe({ ...CALL, ...wrong, call: null }).notes, [SAYS]);
  assert.deepEqual(describe({ ...ENTRY, ...wrong }).notes, [SAYS]);
  assert.deepEqual(describe({ ...ENTRY, ...wrong, refused: true, action: "sign_in" }).notes, [
    SAYS,
  ]);
  assert.deepEqual(describe({ ...CALL, clock_wrong: false }).notes, []);
});

test("a call has the time when it was made, or the page says that nobody knows it", () => {
  const LATER = "The time shown is when this was written down. The call can have been earlier.";
  assert.equal(timeOf(CALL), "2026-01-31T09:30:00Z");
  assert.deepEqual(describe(CALL).notes, []);
  const unknown = { ...CALL, call: { at: null, more: 6, more_tried: 0 } };
  assert.equal(timeOf(unknown), CALL.at);
  assert.deepEqual(describe(unknown).notes, [
    LATER,
    "6 more calls from this phone have no entry of their own.",
  ]);
  // The server could not read it, or it is from before the server knew more.
  const { call: _, ...older } = CALL;
  for (const entry of [{ ...CALL, call: null }, older]) {
    assert.equal(timeOf(entry), CALL.at);
    assert.deepEqual(describe(entry).notes, [LATER]);
  }
  // Whatever else is in the record was written down at once.
  assert.deepEqual(describe({ ...ENTRY, call: null }).notes, []);
  assert.deepEqual(describe({ ...ENTRY, refused: true, action: "sign_in", call: null }).notes, []);
});

test("a call is out of place when it stands below what was written down before it", () => {
  /** By the calendar of this computer, as the page counts the days. */
  const at = (day: number, hour: number) => new Date(2026, 0, day, hour).toISOString();
  const change = (id: number, day: number, hour = 12) => ({ ...ENTRY, id, at: at(day, hour) });
  const call = (id: number, day: number, hour = 12) => ({
    ...CALL,
    id,
    at: at(31, 12),
    call: { at: at(day, hour), more: 0, more_tried: 0 },
  });
  const wrong = (entry: AuditEntry) => ({ ...entry, clock_wrong: true });
  const found = (...entries: AuditEntry[]) => outOfPlace(byDay(entries));
  const ids = (...entries: AuditEntry[]) => found(...entries).map(({ id }) => id);
  assert.deepEqual(ids(), []);
  assert.deepEqual(ids(call(3, 31), change(2, 30), call(1, 20)), []);
  assert.deepEqual(ids(call(3, 28), change(2, 31), change(1, 31)), [3]);
  // From the top, as on the page.
  assert.deepEqual(ids(call(4, 20), change(3, 31), call(2, 21), call(1, 30)), [2, 4]);
  assert.deepEqual(ids(call(2, 30, 23), change(1, 31, 0)), [2]);
  // Within a day, the time changes nothing.
  assert.deepEqual(ids(call(2, 31, 0), change(1, 31, 23)), []);
  // The same with a time that is wrong.
  const under = "Time not known";
  assert.deepEqual(ids(wrong(call(2, 31)), change(1, 31)), []);
  assert.deepEqual(ids(change(3, 31), wrong(call(2, 31)), change(1, 30)), []);
  assert.deepEqual(found(change(3, 31), wrong(call(2, 31)), change(1, 31)), [{ id: 2, under }]);
  assert.deepEqual(found(change(3, 20), wrong(call(2, 31)), change(1, 31)), [{ id: 2, under }]);
  // Only calls to emergency numbers are worth a sentence.
  assert.deepEqual(ids(change(2, 20), change(1, 31)), []);
});

test("nobody is said to have called who has only been named", () => {
  const named = { ...CALL, who: NOBODY };
  assert.match(describe(named).text, /^Somebody who gave the name of extension 101 called 000\./);
  assert.match(
    describe({ ...named, extension: null, device: "d1" }).text,
    /^Somebody who gave the name of the phone d1 called 000\./,
  );
});

test("the record says what was done with voicemail, and by whom", () => {
  assert.equal(
    text({ action: "play_voicemail" }),
    "anna played a voicemail message of extension 101",
  );
  assert.equal(
    text({ action: "mark_voicemail", who: { kind: "mail-link", name: null } }),
    "Someone with a link from an email marked a voicemail message of extension 101 as heard",
  );
  const unknown = { who: { kind: "unknown", name: null }, extension: null };
  assert.match(
    text({ ...unknown, action: "voicemail_link", refused: true }),
    /^Someone tried a link to voicemail/,
  );
  for (const action of ["delete_voicemail", "change_voicemail", "confirm_mail", "new_person"]) {
    assert.doesNotMatch(text({ action }), /something else/, action);
  }
});

test("an action that is newer than this page still says something", () => {
  assert.equal(text({ action: "set_schedule" }), "anna did something else: set schedule");
});
