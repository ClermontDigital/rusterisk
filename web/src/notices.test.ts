import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";

import type { Platform, ServiceState, Status } from "./api.ts";
import { mobilePlatforms, NOT_REACHED, noPhoneLine, notices, REFUSED } from "./notices.ts";
import { stillWaiting } from "./removals.ts";

const NO_PUSH: Status["push"] = { apns: "not_configured", fcm: "not_configured" };
const FINE: Status = {
  asterisk: "connected",
  pending_changes: false,
  pending: null,
  push: { apns: "ready", fcm: "ready" },
  mail: "ready",
  voicemail: { state: "ready", bytes: 12_000_000, limit: 2_000_000_000 },
  ignored_settings: [],
};
const WAITING: Status = {
  ...FINE,
  pending_changes: true,
  pending: { since: "2026-01-31T09:30:00Z", reason: "The call engine is being told now." },
};
const DOWN: Status = {
  ...FINE,
  asterisk: "unreachable",
  pending_changes: true,
  pending: { since: "2026-01-31T09:30:00Z", reason: "The call engine cannot be reached." },
};
const NONE: ReadonlySet<Platform> = new Set();
const ids = (...args: Parameters<typeof notices>) => notices(...args).map(({ id }) => id);

test("nothing is said when all is well, or when nothing is known yet", () => {
  assert.deepEqual(ids(FINE, true, [], NONE), []);
  assert.deepEqual(ids(null, true, [], NONE), []);
});

test("each problem has its own notice", () => {
  assert.deepEqual(ids({ ...FINE, asterisk: "unreachable" }, true, [], NONE), ["asterisk"]);
  assert.deepEqual(ids(WAITING, true, [], NONE), ["pending"]);
  assert.deepEqual(ids(DOWN, true, [{ what: "the desk phone d1", at: 1 }], NONE), [
    "asterisk",
    "removals",
  ]);
});

test("an Asterisk that refuses the server is not restarted, and calls go on", () => {
  const refused = { ...DOWN, pending: { since: "2026-01-31T09:30:00Z", reason: REFUSED } };
  const [asterisk, pending] = notices(refused, true, [], NONE);
  assert.equal(asterisk?.title, "Changes do not reach the phones");
  assert.match(asterisk?.text ?? "", /Calls go on, but/);
  assert.match(asterisk?.text ?? "", /no second Rusterisk server/);
  assert.match(asterisk?.text ?? "", /Do not restart/);
  assert.doesNotMatch(asterisk?.text ?? "", /check that Asterisk is running/);
  assert.doesNotMatch(pending?.text ?? "", /let this server in/, "said once is enough");
  // With a removed phone there is no notice about waiting changes that could say it.
  const removals = [{ what: "the desk phone d1", at: 1 }];
  assert.deepEqual(notices(refused, true, removals, NONE)[0], asterisk);
  // Nobody knows if calls go on when the server does not answer.
  assert.doesNotMatch(notices(refused, false, [], NONE)[1]?.text ?? "", /Calls go on/);
});

test("the reason for waiting is said whether Asterisk is there or not", () => {
  const reason = "The files for Asterisk could not be written.";
  for (const status of [WAITING, DOWN]) {
    const pending = { since: "2026-01-31T09:30:00Z", reason };
    assert.match(notices({ ...status, pending }, true, [], NONE).at(-1)?.text ?? "", /written\./);
  }
  assert.doesNotMatch(notices(DOWN, true, [], NONE).at(-1)?.text ?? "", /cannot be reached/);
});

test("the reasons that these pages know are those of the server", () => {
  const source = readFileSync(new URL("../../server/src/engine.rs", import.meta.url), "utf8");
  for (const reason of [REFUSED, NOT_REACHED]) assert.ok(source.includes(`"${reason}"`), reason);
});

test("nobody is told that calls work when the server does not answer", () => {
  const [server, ...others] = notices(FINE, false, [], NONE);
  assert.deepEqual(others, []);
  assert.match(server?.text ?? "", /^This page cannot tell whether calls work\. Try a call\. /);
  // What is known to have been wrong before is still said, because it may still be so.
  const [again, asterisk] = notices({ ...FINE, asterisk: "unreachable" }, false, [], NONE);
  assert.deepEqual(again, server);
  assert.equal(asterisk?.title, "Calls may not work");
  assert.match(asterisk?.text ?? "", /^When the server last answered, it could not reach Asterisk/);
});

test("a waiting change says since when, and warns about removed phones", () => {
  const [pending] = notices(WAITING, true, [], NONE, "UTC");
  assert.match(pending?.title ?? "", /since .*9:30/);
  assert.match(pending?.text ?? "", /The call engine is being told now\./);
  assert.match(pending?.text ?? "", /a phone that was removed may still be able to sign in/);
});

test("removed phones that may still work are named, with the time since when", () => {
  const removals = ["the desk phone d1", "the desk phone d2", "the phones of 104"];
  const list = notices(
    WAITING,
    true,
    removals.map((what) => ({ what, at: 1 })),
    NONE,
    "UTC",
  );
  assert.equal(list.length, 1);
  assert.match(list[0]?.text ?? "", /waiting since .*9:30/);
  assert.match(
    list[0]?.text ?? "",
    /removing the desk phone d1, the desk phone d2 and the phones of 104\. .*may still be able/,
  );
});

test("a removed phone is watched until a later status says that it is done", () => {
  const removals = [{ what: "the desk phone d1", at: 100 }];
  assert.equal(stillWaiting(removals, WAITING, 200), removals, "still waiting");
  assert.equal(stillWaiting(removals, FINE, 50), removals, "asked before the phone was removed");
  assert.equal(stillWaiting(removals, FINE, 100), removals, "asked in the same moment");
  assert.deepEqual(stillWaiting(removals, FINE, 200), []);
  const later = { what: "the desk phone d2", at: 300 };
  assert.deepEqual(stillWaiting([...removals, later], FINE, 200), [later]);
});

test("a setting that the server cannot use is named, with what does not work without it", () => {
  const shown = (...ignored_settings: string[]) =>
    notices({ ...FINE, ignored_settings }, true, [], NONE);
  const [one, ...others] = shown("RUSTERISK_WS_URL");
  assert.deepEqual(others, []);
  assert.equal(one?.title, "A setting of the server is not valid");
  assert.match(
    one?.text ?? "",
    /^Ask whoever runs the server to correct RUSTERISK_WS_URL and .* no mobile phone can be paired\.$/,
  );
  const [two] = shown("RUSTERISK_WS_URL", "RUSTERISK_TRUSTED_PROXIES");
  assert.equal(two?.title, "Some settings of the server are not valid");
  assert.match(two?.text ?? "", /RUSTERISK_WS_URL and RUSTERISK_TRUSTED_PROXIES and start/);
  assert.match(
    two?.text ?? "",
    /paired\. Until then, one person's wrong password can make others wait\.$/,
  );
  // This one stops people who are signed in already, and they may be in a hurry.
  for (const names of [["RUSTERISK_URL"], ["RUSTERISK_WS_URL", "RUSTERISK_URL"]]) {
    const [url] = shown(...names);
    assert.equal(url?.title, "Nothing can be changed here for now");
    assert.match(url?.text ?? "", /^Ask whoever runs the server to correct RUSTERISK_/);
    assert.match(url?.text ?? "", /nothing can be changed here\. A lost phone cannot be removed/);
  }
  const [harmless] = shown("RUSTERISK_LOG", "RUSTERISK_APPLY_WAIT_MS");
  assert.match(harmless?.text ?? "", /This does not affect calls\.$/);
  assert.doesNotMatch(shown("RUSTERISK_LOG", "RUSTERISK_URL")[0]?.text ?? "", /not affect/);
  // One that is newer than this page.
  assert.match(shown("RUSTERISK_NEW")[0]?.text ?? "", /Its log says what is wrong\.$/);
});

test("a kind of phone that cannot be woken is named, with the settings to look at", () => {
  const shown = (apns: ServiceState, fcm: ServiceState, ...paired: Platform[]) =>
    notices({ ...FINE, push: { apns, fcm } }, true, [], new Set(paired));
  const [iphones, ...others] = shown("not_configured", "not_configured", "ios");
  assert.deepEqual(others, []);
  assert.equal(iphones?.title, "iPhones do not ring when the app is closed");
  assert.match(
    iphones?.text ?? "",
    /^Ask whoever runs the server to .*settings that begin with RUSTERISK_APNS_\. .*company/,
  );
  const [both, ...rest] = shown("not_configured", "not_configured", "android", "ios");
  assert.deepEqual(rest, []);
  assert.equal(both?.title, "iPhones and Android phones do not ring when the app is closed");
  assert.match(both?.text ?? "", /with RUSTERISK_APNS_ and RUSTERISK_FCM_\./);
  // It may be broken before the first phone is paired, and then the log says why.
  const [failing, missing] = shown("not_configured", "failing", "ios");
  assert.equal(failing?.title, "Android phones may not ring when the app is closed");
  assert.match(
    failing?.text ?? "",
    /^Ask whoever runs the server to .*in its log.*with RUSTERISK_FCM_\./,
  );
  assert.equal(missing?.title, iphones?.title);
});

test("nothing is said about waking phones that nobody has, or that can be woken", () => {
  const status = { ...FINE, push: NO_PUSH };
  assert.deepEqual(ids(status, true, [], NONE), []);
  const onlyApple: Status = { ...FINE, push: { apns: "ready", fcm: "not_configured" } };
  assert.deepEqual(ids(onlyApple, true, [], new Set<Platform>(["ios"])), []);
  assert.deepEqual(ids(status, false, [], new Set<Platform>(["ios"])), ["server"]);
});

test("the kinds of mobile phone are found among all phones", () => {
  const phone = { username: "d1", name: null, created_at: "2026-01-31T09:30:00Z" };
  const desk = { ...phone, kind: "desk" as const, platform: null };
  const iphone = { ...phone, kind: "mobile" as const, platform: "ios" as const };
  const extension = { number: "101", name: "Reception", nearly_full: false };
  assert.deepEqual(mobilePlatforms([]), new Set());
  assert.deepEqual(mobilePlatforms([{ ...extension, devices: [desk] }]), new Set());
  assert.deepEqual(
    mobilePlatforms([
      { ...extension, devices: [] },
      { ...extension, devices: [desk, iphone, iphone] },
    ]),
    new Set(["ios"]),
  );
});

test("there is no phone line yet, whatever the status", () => {
  assert.equal(noPhoneLine(null), true);
  assert.equal(noPhoneLine(FINE), true);
});

test("voicemail that takes no messages says why and what to do", () => {
  const limit = 2_000_000_000;
  const full = (bytes: number): Status => ({ ...FINE, voicemail: { state: "full", bytes, limit } });
  const [messages] = notices(full(limit), true, [], NONE);
  assert.equal(messages?.title, "Callers cannot leave messages");
  assert.match(messages?.text ?? "", /may take 2.?000 MB, and they do\. Delete messages/);
  assert.match(messages?.text ?? "", /RUSTERISK_VOICEMAIL_MB/);
  // There is room for messages, so to delete some would not help.
  const [disk] = notices(full(5), true, [], NONE);
  assert.match(disk?.text ?? "", /^The disk of the server is nearly full/);
  assert.doesNotMatch(disk?.text ?? "", /Delete/);
});

test("voicemail and mail that do not work are said, and what still works", () => {
  const unreadable: Status = {
    ...FINE,
    mail: "failing",
    voicemail: { state: "unreadable", bytes: 0, limit: 1 },
  };
  assert.deepEqual(ids(unreadable, true, [], NONE), ["voicemail-unreadable", "mail"]);
  for (const { text } of notices(unreadable, true, [], NONE)) {
    assert.match(text, /with \*97/);
    assert.match(text, /Ask whoever runs the server/);
  }
  assert.deepEqual(ids(unreadable, false, [], NONE), ["server"], "may be over by now");
});

test("a site without mail is not asked to set it up on every page", () => {
  assert.deepEqual(ids({ ...FINE, mail: "not_configured" }, true, [], NONE), []);
});

test("what several settings have in common is said once", () => {
  const ignored_settings = ["RUSTERISK_SMTP_SERVER", "RUSTERISK_SMTP_USER"];
  const [settings] = notices({ ...FINE, ignored_settings }, true, [], NONE);
  assert.equal(settings?.text.match(/no mail about new messages/g)?.length, 1);
});
