import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { type TestContext, test } from "node:test";

import type { Platform, SecondPlace, ServiceState, Status } from "./api.ts";
import { emergencyWarning } from "./emergency.ts";
import {
  APPS,
  goneForAMoment,
  isAboutAside,
  isUnderstood,
  SMALL_PROBLEMS,
  smallProblem,
  takesPhone,
  triesAgain,
} from "./engine.ts";
import { mobilePlatforms, notices, TROUBLES, whoIsCalling } from "./notices.ts";
import { stillWaiting } from "./removals.ts";

const NO_PUSH: Status["push"] = { apns: "not_configured", fcm: "not_configured" };
/** Better than any version is yet: it has a phone line. */
const FINE: Status = {
  engine: "connected",
  engine_trouble: null,
  engine_status: { version: "0.1.0", legs: 0, emergency_legs: 0, phones: 9, warnings: [] },
  emergency: [{ office: 1, state: "line_answers", ready: true }],
  pending_changes: false,
  pending: null,
  set_aside: null,
  older_copy: null,
  removed_phones: [],
  journal: "ready",
  push: { apns: "ready", fcm: "ready" },
  mail: "ready",
  voicemail: { state: "ready", bytes: 12_000_000, limit: 2_000_000_000 },
  ignored_settings: [],
  problems: [],
};
const SINCE = "2026-01-31T09:30:00Z";
const waits = (reason: string): Status => ({
  ...FINE,
  pending_changes: true,
  pending: { since: SINCE, reason, state: "not_applied" },
});
const WAITING = waits("The call engine is being told now.");
/** What the server says when it cannot work with the engine, and a change waits for that. */
const troubled = (kind: string, reason: string, engine: Status["engine"] = "unreachable") => ({
  ...waits(reason),
  engine,
  engine_trouble: { kind, reason },
});
const DOWN = troubled("unreachable", "The call engine cannot be reached.");
/** The engine has the changes, and only its disk has not. */
const UNSAVED: Status = {
  ...FINE,
  pending_changes: true,
  pending: { since: SINCE, reason: "It cannot save them.", state: "not_saved" },
};
const ASIDE: Status = {
  ...waits("The call engine has failed with the last change at every start."),
  set_aside: { since: SINCE, in_use: "previous", again_at: null },
};
const NOT_TAKEN = "The call engine refused the changes, because of extension 103: No.";
const NONE: ReadonlySet<Platform> = new Set();
const ids = (...args: Parameters<typeof notices>) => notices(...args).map(({ id }) => id);

/** What is said from the day on that apps can connect. After the test it is as it was. */
function connectApps(t: TestContext): void {
  const before = APPS.canConnect;
  t.after(() => {
    APPS.canConnect = before;
  });
  APPS.canConnect = true;
}

test("nothing is said when all is well, or when nothing is known yet", () => {
  assert.deepEqual(ids(FINE, true, [], NONE), []);
  assert.deepEqual(ids(null, true, [], NONE), []);
});

test("each problem has its own notice", () => {
  assert.deepEqual(ids({ ...DOWN, pending_changes: false, pending: null }, true, [], NONE), [
    "engine",
  ]);
  assert.deepEqual(ids(WAITING, true, [], NONE), ["pending"]);
  assert.deepEqual(ids(DOWN, true, [{ what: "the desk phone d1", at: 1 }], NONE), [
    "engine",
    "removals",
  ]);
  assert.deepEqual(ids({ ...FINE, journal: "failing" }, true, [], NONE), ["journal"]);
});

test("what the server does not say, or says in new words, is never taken for good news", () => {
  // Without "engine_status" there is no "emergency" either, and that is said.
  const rightWhenNull = ["engine_trouble", "engine_status", "pending", "set_aside", "older_copy"];
  for (const field of Object.keys(FINE)) {
    for (const value of [undefined, null, "new"]) {
      if (value === null && rightWhenNull.includes(field)) continue;
      const status = { ...FINE, [field]: value } as Status;
      const isSaid = ids(status, true, [], NONE).length > 0 || emergencyWarning(status) !== null;
      assert.ok(isSaid, `${field}: ${value}`);
      // That nobody knows about emergency calls says nothing about a new phone.
      const isReady = field === "emergency" && value === null;
      assert.equal(takesPhone(status, "101", "d1"), isReady, `${field}: ${value}`);
    }
  }
  const again_at = "soon";
  for (const change of [
    { engine_status: { ...FINE.engine_status, version: undefined } },
    { engine_status: { ...FINE.engine_status, legs: undefined } },
    { engine_status: { ...FINE.engine_status, emergency_legs: "1" } },
    { engine_status: { ...FINE.engine_status, warnings: undefined } },
    { engine_status: { ...FINE.engine_status, warnings: [null] } },
    { engine_status: { ...FINE.engine_status, warnings: [{ text: "It is short of memory." }] } },
    { removed_phones: [null] },
    { removed_phones: [{ extension: "101" }] },
    { removed_phones: [{ username: "d1" }] },
    { removed_phones: [{ username: "d1", extension: 101 }] },
    { second_places: "new" },
    { second_places: [null] },
    { second_places: [{ username: "d1", extension: "101", address: "192.0.2.7" }] },
    { second_places: [{ username: "d1", address: "192.0.2.7", also_at: "192.0.2.9" }] },
    { engine_trouble: { kind: "silent" } },
    { engine_trouble: { reason: "No." } },
    { pending: { reason: "", state: "not_applied" } },
    { pending: { since: "today", reason: "", state: "not_applied" } },
    { pending: { since: SINCE, reason: "" } },
    { pending: { since: SINCE, reason: "", state: "new" } },
    { older_copy: {} },
    { older_copy: { since: "today" } },
    { set_aside: { since: SINCE, in_use: "previous" } },
    { set_aside: { since: SINCE, in_use: "previous", again_at } },
    { problems: [null] },
    { problems: [{ row: "extension 101" }] },
    { problems: [{ rule: "Its number is not valid." }] },
  ]) {
    const status = { ...FINE, ...change } as unknown as Status;
    assert.ok(!isUnderstood(status), JSON.stringify(change));
  }
  const [unreadable] = notices({ ...FINE, engine: "new" } as unknown as Status, true, [], NONE);
  assert.equal(unreadable?.id, "unreadable");
  assert.match(unreadable?.text ?? "", /^This page cannot tell whether calls work\. .*load the/);
});

test("every state that the server can name is known here", () => {
  const states: [string, string, (state: string) => object][] = [
    ["api/admin.rs", "fn emergency(", (state) => ({ emergency: [{ office: 1, state }] })],
    ["engine.rs", "fn kind(", (kind) => ({ engine_trouble: { kind, reason: "" } })],
    ["engine/aside.rs", "impl InUse", (in_use) => ({ set_aside: { ...ASIDE.set_aside, in_use } })],
    ["voicemail/keeper.rs", "impl VoicemailState", (state) => ({ voicemail: { state } })],
    ["push/mod.rs", "impl PushState", (state) => ({ push: { apns: state, fcm: state } })],
  ];
  for (const [file, start, change] of states) {
    const source = readFileSync(new URL(`../../server/src/${file}`, import.meta.url), "utf8");
    const from = source.indexOf(start);
    const end = file === "engine.rs" ? "\n    }\n" : "\n}\n";
    const part = source.slice(from, source.indexOf(end, from));
    const names = [...part.matchAll(/=> "([a-z_]+)"/g)].map((match) => match[1] ?? "");
    assert.ok(from >= 0 && names.length >= 2, file);
    for (const name of names) {
      assert.ok(isUnderstood({ ...FINE, ...change(name) } as Status), `${file}: ${name}`);
    }
  }
});

test("the pages have words for every trouble that the server can name", () => {
  const source = readFileSync(new URL("../../server/src/engine.rs", import.meta.url), "utf8");
  const from = source.indexOf("fn kind(");
  const part = source.slice(from, source.indexOf("\n    }\n", from));
  const kinds = [...part.matchAll(/=> "([a-z_]+)"/g)].map((match) => match[1] ?? "");
  assert.deepEqual(kinds.filter((kind) => kind !== "unknown").sort(), Object.keys(TROUBLES).sort());
});

test("a restart is only the advice when the engine does not answer", (t) => {
  connectApps(t);
  const kinds = [...Object.keys(TROUBLES), "unknown", "newer_than_this_page"];
  for (const kind of kinds) {
    for (const engine of ["unreachable", "connected"] as const) {
      const status = troubled(kind, "It is so.", engine);
      const [notice, pending] = notices(status, true, [], NONE);
      const text = notice?.text ?? "";
      assert.equal(notice?.id, "engine", kind);
      if (["unreachable", "silent"].includes(kind)) {
        assert.equal(notice?.title, "Calls may not work");
        assert.match(text, /Try a call to another extension/);
        assert.match(text, /check that the engine is running|start the engine again can help/);
      } else {
        assert.match(text, /Do not start the call engine again|without an update does not help/);
        assert.doesNotMatch(text, /check that the engine is running|again can help/);
      }
      // The server wakes phones as long as it is connected.
      assert.equal(/may not ring while its app is closed/.test(text), engine === "unreachable");
      assert.match(pending?.text ?? "", /The notice about the call engine says why\.$/);
      // It is as bad when nothing waits for it.
      const alone: Status = { ...status, pending_changes: false, pending: null };
      assert.deepEqual(notices(alone, true, [], NONE), [notice]);
      assert.ok(!takesPhone(alone, "101", "d1"));
      // With a removed phone there is no notice about waiting changes that could say it.
      assert.deepEqual(notices(status, true, [{ what: "d1", at: 1 }], NONE)[0], notice);
    }
  }
});

test("a trouble that these pages do not know is shown in the words of the server", () => {
  const [notice] = notices(troubled("newer", "The moon is in the way."), true, [], NONE);
  assert.match(notice?.text ?? "", /^This page cannot tell whether calls work\./);
  assert.match(notice?.text ?? "", /The moon is in the way\. Ask whoever runs the server/);
});

test("an engine that is gone for a reason that nobody knows yet is neither well nor broken", () => {
  const status: Status = { ...FINE, engine: "unreachable" };
  const [notice, ...others] = notices(status, true, [], NONE);
  assert.deepEqual(others, []);
  assert.equal(notice?.title, "It is not known yet whether calls work");
  assert.doesNotMatch(notice?.text ?? "", /running|start/);
  assert.ok(!takesPhone(status, "101", "d1"));
});

test("the engine may be gone for a moment, and not for longer", (t) => {
  let now = 1000;
  t.mock.method(performance, "now", () => now);
  const isMoment = goneForAMoment();
  const look = (at: number, status: Status) => {
    now = at;
    return isMoment(status);
  };
  const another = troubled("another_server", "No.");
  assert.ok(!look(1000, FINE));
  assert.ok(look(2000, DOWN));
  assert.ok(look(2400, DOWN), "twice in the same moment is not a second look");
  assert.ok(look(4400, another), "it can seem so for 2 seconds more");
  assert.ok(!look(4600, another));
  assert.ok(!look(9000, FINE));
  assert.ok(look(9500, DOWN), "a new moment");
  assert.ok(!look(12_500, DOWN));
  // These two are connected, so nothing of it is over in a moment.
  assert.ok(!goneForAMoment()(troubled("other_database", "No.", "connected")));
});

test("nobody is told that calls go on when the engine may have stopped", () => {
  const [engine] = notices(DOWN, true, [], NONE);
  assert.match(
    engine?.text ?? "",
    /If the engine still runs, calls go on\. .*Try a call to another extension/,
  );
  assert.match(engine?.text ?? "", /Changes are saved, and wait/);
});

test("the reason for waiting is said whether the engine is there or not", () => {
  const waiting = waits("The database could not be read.");
  for (const status of [waiting, { ...DOWN, pending: waiting.pending }]) {
    const last = notices(status, true, [], NONE).at(-1);
    assert.match(last?.text ?? "", /be read\. The server keeps trying\.$/);
  }
  assert.doesNotMatch(notices(DOWN, true, [], NONE).at(-1)?.text ?? "", /cannot be reached/);
});

test("the reasons that these pages know are those of the server", () => {
  const source = readFileSync(new URL("../../server/src/engine.rs", import.meta.url), "utf8");
  // A long text goes on in the next line there.
  const joined = source.replace(/\\\n\s*/g, "");
  const from = joined.indexOf("fn reason(");
  const reasons = joined.slice(from, joined.indexOf("\n}\n", from));
  const all = [...reasons.matchAll(/"([^"]+)"/g)];
  const aside = [...reasons.matchAll(/Self::(?:SetAside|GoesBack)\([^)]*\) => \{\s*"([^"]+)"/g)];
  assert.equal(aside.length, 4);
  for (const [, reason = ""] of aside) assert.ok(isAboutAside(reason), reason);
  assert.equal(all.filter(([, reason = ""]) => isAboutAside(reason)).length, 4, "no other is");
  assert.ok(reasons.includes('"The call engine refused the changes, because of {row}: {rule}"'));
});

test("a page says that the server keeps trying only when it does", () => {
  const goes_back = { since: SINCE, in_use: "previous", again_at: SINCE } as const;
  const cases: [Status, boolean][] = [
    [WAITING, true],
    [DOWN, true],
    [UNSAVED, true],
    [waits("The call engine refused the changes, because of site: It is busy."), true],
    [waits(NOT_TAKEN), false],
    [ASIDE, false],
    [{ ...ASIDE, set_aside: goes_back }, true],
  ];
  for (const [status, tries] of cases) {
    assert.equal(triesAgain(status), tries, status.pending?.reason);
    for (const removals of [[], [{ what: "the desk phone d1", at: 1 }]]) {
      for (const { text } of notices(status, true, removals, NONE)) {
        if (!tries) assert.doesNotMatch(text, /keeps trying/);
      }
    }
  }
  const refused = notices(waits(NOT_TAKEN), true, [], NONE).at(-1)?.text ?? "";
  assert.match(refused, /because of extension 103: No\. The server does not try this again/);
  assert.match(refused, /look at its log, .* are of the same release\.$/);
});

test("the reason is said beside a removed phone and a change that was set aside", () => {
  const removals = [{ what: "the desk phone d1", at: 1 }];
  const waiting = waits(NOT_TAKEN);
  assert.match(notices(waiting, true, removals, NONE).at(-1)?.text ?? "", /extension 103: No\./);
  // This reason is about something else than what was set aside.
  const both = { ...waiting, set_aside: ASIDE.set_aside };
  assert.deepEqual(ids(both, true, [], NONE), ["set-aside", "pending"]);
  assert.match(notices(both, true, [], NONE)[1]?.text ?? "", /extension 103: No\./);
  const [, removal] = notices(ASIDE, true, removals, NONE);
  assert.match(removal?.text ?? "", /The notice about the last change says why/);
  assert.doesNotMatch(removal?.text ?? "", /at every start/, "said once is enough");
});

test("what the call engine warns of is shown in its own words", () => {
  const warnings = ["The engine is short of memory. It refuses new calls.", "Another."];
  const engine_status = { version: "0.1.0", legs: 0, emergency_legs: 0, phones: 9, warnings };
  const status = { ...FINE, engine_status };
  const [notice, ...others] = notices(status, true, [], NONE);
  assert.deepEqual(others, []);
  assert.equal(notice?.title, "The call engine warns");
  assert.deepEqual(notice?.items, warnings);
});

test("whoever can end all calls hears whether somebody is in one", () => {
  const says = (legs: number, emergency_legs: number) =>
    whoIsCalling({
      ...FINE,
      engine_status: { version: "0.1.0", legs, emergency_legs, phones: 9, warnings: [] },
    });
  assert.equal(says(0, 0), "Nobody is on the phone now.");
  assert.equal(says(1, 0), "Somebody is on the phone now.");
  const three = "3 phones and phone lines are in calls.";
  assert.equal(says(3, 0), `Somebody is on the phone now. ${three}`);
  // The engine counts calls to emergency services apart from all others.
  const forHelp = "Somebody is in a call to emergency services now.";
  assert.equal(says(0, 1), forHelp);
  assert.equal(says(0, 2), forHelp);
  assert.equal(says(1, 2), `${forHelp} Others are on the phone as well.`);
  const nobodyKnows = "This page does not know whether anybody is on the phone.";
  const newer = { ...FINE, engine: "new" } as unknown as Status;
  for (const status of [null, { ...FINE, engine_status: null }, newer]) {
    assert.equal(whoIsCalling(status), nobodyKnows);
  }
});

test("nobody is told that calls work when the server does not answer", () => {
  const [server, ...others] = notices(FINE, false, [], NONE);
  assert.deepEqual(others, []);
  assert.match(
    server?.text ?? "",
    /^This page cannot tell whether calls work\. Try a call to another extension\. /,
  );
  // An error is an answer too, such as while another program holds the database.
  assert.match(server?.title ?? "", /does not answer as it should$/);
  assert.match(server?.text ?? "", /check that it is running and to look at its log\.$/);
  // What is known to have been wrong before is still said, because it may still be so.
  const [again, ...before] = notices(ASIDE, false, [], NONE);
  assert.equal(
    again?.text,
    `${server?.text} What stands below was so when the server last answered, and may have changed.`,
  );
  assert.deepEqual(
    before.map(({ id }) => id),
    ["set-aside"],
  );
  assert.equal(before[0]?.canTryAgain, false, "nobody would hear it");
});

test("a waiting change says since when, and warns about removed phones", () => {
  const [pending] = notices(WAITING, true, [], NONE, "UTC");
  assert.match(pending?.title ?? "", /^Changes since .*9:30.* do not work yet$/);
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
    /removal of the desk phone d1, the desk phone d2 and the phones of 104 yet\. .*may still be/,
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
  assert.deepEqual(stillWaiting(removals, UNSAVED, 200), [], "only the disk does not have it");
  assert.equal(stillWaiting(removals, { ...UNSAVED, engine: "unreachable" }, 200), removals);
  const unsaid = { ...FINE, pending_changes: undefined } as unknown as Status;
  assert.equal(stillWaiting(removals, unsaid, 200), removals, "nobody says whether it waits");
});

test("lines whose password is lost are named, with what that can lead to", () => {
  const lost = (...names: string[]): Status => ({
    ...FINE,
    line_password: names.map((name, id) => ({ id, name })),
  });
  assert.deepEqual(ids(lost(), true, [], NONE), []);
  assert.deepEqual(ids({ ...FINE, line_password: null }, true, [], NONE), []);
  const [notice, ...others] = notices(lost("Reception", "Sales"), true, [], NONE);
  assert.deepEqual(others, []);
  assert.equal(notice?.title, "The password of a phone line has to be entered again");
  assert.deepEqual(notice?.items, ["\u2068Reception\u2069", "\u2068Sales\u2069"]);
  assert.match(notice?.text ?? "", /The call engine goes on with the password that it has/);
  assert.match(notice?.text ?? "", /calls to emergency services may not get through\.$/);
  const unreadable = { ...FINE, line_password: [{ id: 1 }] } as unknown as Status;
  assert.ok(!isUnderstood(unreadable));
});

test("an extension for calls back that has no phone is named, with its line", () => {
  const without = (...numbers: string[]): Status => ({
    ...FINE,
    callback_without_phone: numbers.map((extension, id) => ({ id, name: "Reception", extension })),
  });
  assert.deepEqual(ids(without(), true, [], NONE), []);
  assert.deepEqual(ids({ ...FINE, callback_without_phone: null }, true, [], NONE), []);
  const [notice, ...others] = notices(without("102"), true, [], NONE);
  assert.deepEqual(others, []);
  assert.equal(notice?.title, "The extension for calls back from emergency services has no phone");
  assert.deepEqual(notice?.items, ["\u2068Reception\u2069: extension 102"]);
  const unreadable = { ...FINE, callback_without_phone: "102" } as unknown as Status;
  assert.ok(!isUnderstood(unreadable));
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
  const [two] = shown("RUSTERISK_WS_URL", "RUSTERISK_VOICEMAIL_DAYS");
  assert.equal(two?.title, "Some settings of the server are not valid");
  assert.match(two?.text ?? "", /RUSTERISK_WS_URL and RUSTERISK_VOICEMAIL_DAYS and start/);
  assert.match(two?.text ?? "", /paired\. Until then, messages are deleted after 90 days\.$/);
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
  // Every one that the server can do without, so that nobody has to guess what is missing.
  const config = readFileSync(new URL("../../server/src/config.rs", import.meta.url), "utf8");
  const from = config.indexOf("fn a_bad_setting_that_calls_do_not_need_counts_as_not_set");
  const list = config.slice(from, config.indexOf("] {", from));
  const names = new Set([...list.matchAll(/"(RUSTERISK_[A-Z_]+)"/g)].map(([, name = ""]) => name));
  assert.ok(from >= 0 && names.size >= 12);
  for (const name of names) {
    assert.doesNotMatch(shown(name)[0]?.text ?? "", /Its log says what is wrong\.$/, name);
  }
  // One that is newer than this page.
  assert.match(shown("RUSTERISK_NEW")[0]?.text ?? "", /Its log says what is wrong\.$/);
});

test("nobody is told to count on an app before one can connect, or that it rings", (t) => {
  connectApps(t);
  const paired = new Set<Platform>(["ios"]);
  for (const state of ["failing", "not_configured"] as const) {
    const status: Status = { ...FINE, push: { apns: state, fcm: "ready" } };
    const notice = () => notices(status, true, [], paired)[0];
    APPS.canConnect = true;
    assert.match(
      notice()?.text ?? "",
      /, count only on phones where the app is open, and on desk phones\.$/,
    );
    APPS.canConnect = false;
    assert.match(notice()?.text ?? "", /, count only on desk phones\.$/);
    const title = {
      failing: "The server may not be able to wake iPhones",
      not_configured: "The server cannot wake iPhones yet",
    }[state];
    assert.equal(notice()?.title, title);
  }
  // Here it could be read as if it rang at all other times.
  const rule = "Not woken: its token is not valid.";
  const small: Status = { ...DOWN, problems: [{ row: "extension 101", rule }] };
  const said = () => JSON.stringify(notices(small, true, [], paired));
  assert.match(said(), /The server cannot wake it\./);
  assert.doesNotMatch(said(), /\bring/);
  APPS.canConnect = true;
  assert.match(said(), /It does not ring while its app is closed\./);
});

test("a kind of phone that cannot be woken is named, with the settings to look at", (t) => {
  connectApps(t);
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

type Offices = NonNullable<Status["emergency"]>;

test("a call to emergency services that would go wrong is said before everything else", () => {
  const said = (...states: Offices[number]["state"][]) =>
    emergencyWarning({
      ...FINE,
      emergency: states.map((state, i) => ({ office: i + 1, state, ready: false })),
    });
  const NONE_AT_ALL = "These phones cannot call emergency services.";
  assert.equal(said("no_route"), NONE_AT_ALL);
  assert.equal(
    said("no_line_answers"),
    "These phones might not reach emergency services, because no phone line answers.",
  );
  assert.equal(
    said("line_answers", "no_route", "other_office"),
    "The phones of office 2 cannot call emergency services.",
  );
  assert.equal(
    said("line_answers", "no_line_answers", "no_line_answers"),
    "The phones of office 2 and office 3 might not reach emergency services, because no phone line answers.",
  );
  // The worse of the two, because it is not better for the others.
  assert.match(said("no_route", "no_line_answers") ?? "", /^These phones cannot/);
  assert.equal(said("line_answers", "other_office"), null);
  // It has no site yet.
  assert.equal(said(), NONE_AT_ALL);
  // Nobody is signed in, or the engine has not said.
  const unknown = "This page does not know whether these phones can call emergency services.";
  assert.equal(emergencyWarning(null), unknown);
  assert.equal(emergencyWarning({ ...FINE, emergency: null }), unknown);
  // A line answers, and there is nobody who could call over it.
  assert.ok(FINE.engine_status);
  const engine_status = { ...FINE.engine_status, phones: 0 };
  assert.match(emergencyWarning({ ...FINE, engine_status }) ?? "", /^No phone is signed in, so/);
});

test("an office whose emergency calls show the address of another one is named", () => {
  const emergency: Offices = [
    { office: 1, state: "line_answers", ready: true },
    { office: 2, state: "other_office", ready: false },
  ];
  const [address, ...others] = notices({ ...FINE, emergency }, true, [], NONE);
  assert.deepEqual(others, []);
  assert.equal(address?.title, "Emergency services may send help to the wrong address");
  assert.match(address?.text ?? "", /^No phone line of office 2 answers\. .*say where they are\.$/);
});

test("offices are called by their names, where the server knows them", () => {
  const emergency: Offices = [
    { office: 1, name: "Brisbane", state: "line_answers", ready: true },
    { office: 2, name: "Perth", state: "no_route", ready: false },
    { office: 3, name: null, state: "no_route", ready: false },
  ];
  assert.equal(
    emergencyWarning({ ...FINE, emergency }),
    "The phones of \u2068Perth\u2069 and office 3 cannot call emergency services.",
  );
});

test("a line that answers is not enough to count on it for calls to 000", () => {
  const said = (ready: unknown) => {
    const office = { office: 1, name: "Brisbane", state: "line_answers", ready };
    return notices({ ...FINE, emergency: [office] } as Status, true, [], NONE);
  };
  assert.deepEqual(said(true), []);
  // An answer that this page cannot read is no good news.
  for (const ready of [false, undefined, null, "new"]) {
    const [notice, ...others] = said(ready);
    assert.deepEqual(others, []);
    assert.equal(notice?.title, "Do not count on calls to 000 yet");
    assert.match(notice?.text ?? "", /^A phone line of \u2068Brisbane\u2069 answers, but some/);
    assert.match(notice?.text ?? "", /Never try it by calling 000\.$/);
  }
});

test("removed phones that are signed in come first, each with its extension", () => {
  const removed_phones = [
    { username: "d1", extension: "102" },
    { username: "d2", extension: null },
  ];
  const [phones, ...others] = notices({ ...ASIDE, removed_phones }, true, [], NONE);
  assert.deepEqual(
    others.map(({ id }) => id),
    ["set-aside"],
  );
  assert.equal(phones?.title, "2 phones that were removed can still make calls");
  assert.deepEqual(phones?.items, [
    "Extension 102: the phone d1",
    "The phone d2. It is not known any more whose it was",
  ]);
  const one = { ...WAITING, removed_phones: removed_phones.slice(0, 1) };
  assert.equal(
    notices(one, true, [], NONE)[0]?.title,
    "A phone that was removed can still make calls",
  );
  // The engine has let it go. It only has not said so yet.
  assert.deepEqual(ids({ ...UNSAVED, removed_phones }, true, [], NONE), ["not-saved"]);
});

test("a change that was set aside says what works, and what happens next", () => {
  const [previous, ...others] = notices(ASIDE, true, [], NONE, "UTC");
  assert.deepEqual(others, [], "the reason for waiting would say it again");
  assert.equal(previous?.title, "The last change does not work");
  assert.match(previous?.text ?? "", /^Since .*9:30.* phones and calls work as before it/);
  // All of the older change is in use, with every phone that was there then.
  const older = "a phone that was added last does not work, and one that was removed last may work";
  assert.ok(previous?.text.includes(`${older} again. `), previous?.text);
  assert.match(previous?.text ?? "", /until someone changes something here, or tries again/);
  assert.equal(previous?.canTryAgain, true);

  const again_at = "2026-01-31T10:40:00Z";
  const back: Status = { ...ASIDE, set_aside: { since: SINCE, in_use: "previous", again_at } };
  const [relapse] = notices(back, true, [], NONE, "UTC");
  assert.ok(relapse?.text.includes(`${older} again. `), relapse?.text);
  assert.match(relapse?.text ?? "", /disk may be full or broken/);
  assert.match(relapse?.text ?? "", /The server tries again at .*10:40/);

  const in_use = "emergency_only";
  const down: Status = { ...ASIDE, set_aside: { since: SINCE, in_use, again_at: null } };
  const [rest] = notices(down, true, [], NONE, "UTC");
  // Many people read only the title, and here it is not only the last change.
  assert.equal(rest?.title, "Phones may not work");
  // Desk phones may work or not, and nobody may count on either.
  const part =
    " the call engine works with only a part of what was set before. Nobody can make or take " +
    "calls in the app or in a browser. Desk phones may work, but one that was added or changed " +
    "last does not";
  const help = ". In an emergency, call from a mobile phone. ";
  assert.ok(rest?.text.includes(part + help), rest?.text);
  assert.match(rest?.text ?? "", /It can stay like this until someone changes something here/);
  assert.equal(rest?.canTryAgain, true);
  // The disk may have taken only a part of the last change.
  const less: Status = { ...ASIDE, set_aside: { since: SINCE, in_use, again_at } };
  const [worst] = notices(less, true, [], NONE, "UTC");
  const both = `${part}, and one that was removed last may work again${help}`;
  assert.ok(worst?.text.includes(both), worst?.text);
  for (const notice of [previous, relapse, rest, worst]) {
    assert.doesNotMatch(JSON.stringify(notice), /[Nn]o phone works|cannot sign in/);
  }
});

test("changes that only the disk does not have are not said to be waiting", () => {
  const [notice, ...others] = notices(UNSAVED, true, [], NONE);
  assert.deepEqual(others, []);
  assert.equal(notice?.title, "All changes work, but the call engine has not saved them yet");
  assert.match(notice?.text ?? "", /^Phones that were removed cannot sign in any more\./);
  assert.match(notice?.text ?? "", /goes away by itself\. Do not start the engine again before/);
  assert.doesNotMatch(notice?.text ?? "", /do not work yet|waiting|may still/);
  assert.ok(takesPhone(UNSAVED, "101", "d1"));
  // The engine may have started again since then, without them.
  const { engine, engine_trouble } = DOWN;
  const gone = notices({ ...UNSAVED, engine, engine_trouble }, true, [], NONE);
  assert.deepEqual(
    gone.map(({ id }) => id),
    ["engine", "not-saved"],
  );
  assert.doesNotMatch(gone[1]?.text ?? "", /cannot sign in/);
  assert.match(gone[1]?.text ?? "", /removed may work again until the server reaches/);
  // A phone that was removed since this was asked for is not in it.
  const removals = [{ what: "the desk phone d1", at: 1 }];
  const [removal] = notices(UNSAVED, true, removals, NONE);
  assert.doesNotMatch(removal?.text ?? "", /It cannot save them|waiting since/);
});

test("an older copy of the data is for whoever looks after the machine", () => {
  const older = { ...FINE, older_copy: { since: SINCE } };
  const [notice, ...others] = notices(older, true, [], NONE, "UTC");
  assert.deepEqual(others, []);
  assert.equal(notice?.title, "Phones and accounts that were removed may work again");
  assert.match(notice?.text ?? "", /^Since .*9:30.* an older copy of its data/);
  assert.match(notice?.text ?? "", /The person who looks after the machine .* has to deal with/);
  // Only the people in the office know which of the phones was stolen.
  assert.match(
    notice?.text ?? "",
    /\. Look through the phones and the accounts now, and remove what should not be there\. /,
  );
  assert.equal(notice?.canTryAgain, undefined);
  assert.match(notice?.text ?? "", /Nobody can end this notice on these pages\.$/);
  // It says nothing about the engine, so calls and new phones are as they were.
  assert.ok(takesPhone(older, "101", "d1"));
});

test("what is not right in the database is named in plain words", () => {
  const shown = (...problems: Status["problems"]) => {
    const [notice, ...others] = notices({ ...FINE, problems }, true, [], NONE);
    assert.deepEqual(others, []);
    return notice;
  };
  const problem = { row: "extension 101", rule: "Its number is not valid." };
  const one = shown(problem);
  assert.equal(one?.title, "Extension 101 does not work");
  assert.deepEqual(one?.items, [
    "Extension 101: None of its phones can make or take calls. Its number is not valid.",
  ]);
  assert.doesNotMatch(one?.text ?? "", /another phone/);
  const phone = { row: "device d1", rule: "An app needs a connection key." };
  assert.match(shown(phone)?.text ?? "", /another phone can be added to the same extension\.$/);
  const all = shown(problem, ...Array.from({ length: 12 }, () => phone));
  assert.equal(all?.title, "Some extensions or phones do not work");
  assert.equal(
    all?.items?.[1],
    "The phone d1: It cannot make or take calls. An app needs a connection key.",
  );
  assert.equal(all?.items?.at(-1), "3 more, which are in the server's log");
  // It would take the messages, the passwords and the paired phones with it.
  for (const notice of [one, all, shown(phone)]) {
    assert.match(notice?.text ?? "", /Do not delete it to add it again/);
    assert.doesNotMatch(notice?.text ?? "", /[Rr]emove/);
  }
});

test("a problem that does not keep a phone from calling is not made worse than it is", (t) => {
  connectApps(t);
  const source = ["db.rs", "db/groups.rs"]
    .map((file) => readFileSync(new URL(`../../server/src/${file}`, import.meta.url), "utf8"))
    .join("\n");
  for (const [start, says] of Object.entries(SMALL_PROBLEMS)) {
    const meaning = says();
    const from = source.indexOf(`"${start}`);
    assert.ok(from >= 0, start);
    const rule = source.slice(from + 1, source.indexOf('"', from + 1));
    const small = { row: "extension 101", rule };
    assert.equal(smallProblem(small), meaning);
    const [notice] = notices({ ...FINE, problems: [small] }, true, [], NONE);
    assert.equal(notice?.title, "Extension 101 does not work as it should");
    assert.match(notice?.text ?? "", /^This does not keep any phone from making calls\./);
    assert.deepEqual(notice?.items, [`Extension 101: ${meaning}`]);
    assert.ok(takesPhone({ ...FINE, problems: [small] }, "101", "d1"));
  }
  // In every rule that "then" can break, the phones stay.
  const rule = "This leads in a circle.";
  for (const [row, name] of [
    ["then of extension 101", "Extension 101"],
    ["then of group Orders", "Group Orders"],
  ] as const) {
    const status: Status = { ...FINE, problems: [{ row, rule }] };
    const [notice] = notices(status, true, [], NONE);
    assert.equal(notice?.title, `${name} does not work as it should`);
    assert.match(notice?.text ?? "", /^This does not keep any phone from making calls\./);
    const [item = ""] = notice?.items ?? [];
    assert.ok(item.startsWith(`${name}: Calls that nobody takes there do not go on `), item);
    assert.ok(item.endsWith(rule), item);
    assert.equal(takesPhone(status, "101", "d1"), true);
  }
  // Nor does what an extension can do outside, or that callers leave it no message.
  for (const [row, says] of [
    ["shown by extension 101", "People who are called from there see the main number of the line"],
    ["minutes of extension 101", "It cannot call people outside for as long as somebody has set."],
    ["messages of extension 101", "Callers that nobody takes there leave no message."],
  ] as const) {
    const status: Status = { ...FINE, problems: [{ row, rule }] };
    const [notice] = notices(status, true, [], NONE);
    assert.equal(notice?.title, "Extension 101 does not work as it should");
    assert.ok(notice?.items?.[0]?.startsWith(`Extension 101: ${says}`), notice?.items?.[0]);
    assert.equal(takesPhone(status, "101", "d1"), true);
  }
  // One of our numbers takes no phone with it either, and is written as people write it.
  const number = { row: "number +61755501235", rule: "Calls to it ring the extension." };
  const [ours] = notices({ ...FINE, problems: [number] }, true, [], NONE);
  // No line breaks inside a number.
  const written = "Number 07\u00a05550\u00a01235";
  assert.equal(ours?.title, `${written} does not work as it should`);
  assert.deepEqual(ours?.items, [
    `${written}: Calls to it do not go where they should. Calls to it ring the extension.`,
  ]);
  const other = { ...number, row: "number +61755501236" };
  const [some] = notices({ ...FINE, problems: [number, other] }, true, [], NONE);
  assert.equal(some?.title, "Some numbers do not work as they should");
  assert.equal(takesPhone({ ...FINE, problems: [number] }, "101", "d1"), true);
  // Nor do hours, and calls go on without them.
  const hours = { row: "hours Office", rule: "Left out: its time zone is not known." };
  const [closed] = notices({ ...FINE, problems: [hours] }, true, [], NONE);
  assert.equal(closed?.title, "Some opening hours do not work as they should");
  assert.deepEqual(closed?.items, [
    "Opening hours Office: Calls go as if somebody was always there. Left out: its time zone is " +
      "not known.",
  ]);
  const left = { row: "device d1", rule: "Left out: its password is not valid." };
  assert.equal(smallProblem(left), null);
  assert.ok(!takesPhone({ ...FINE, problems: [left] }, "101", "d1"));
  assert.ok(takesPhone({ ...FINE, problems: [left] }, "101", "d2"));
  // What is still there is not said to be gone because something else is.
  const both: Status = { ...FINE, problems: [{ row: "then of group Orders", rule }, left] };
  const [gone, small] = notices(both, true, [], NONE);
  assert.deepEqual([gone?.id, small?.id], ["problems", "small-problems"]);
  assert.equal(gone?.items?.length, 1);
  assert.match(gone?.items?.[0] ?? "", /^The phone d1: It cannot make or take calls/);
  assert.ok(!takesPhone(WAITING, "101", "d1"));
});

test("an extension that the server cannot name is not shown by its ID", () => {
  const rule = "Left out: its number is not valid.";
  const id = "4f1d7c0a92be4e35a8d6b3097c21e5f8";
  for (const row of [`extension "${id}"`, `extension ${id}`]) {
    const status: Status = { ...FINE, problems: [{ row, rule }] };
    const [notice] = notices(status, true, [], NONE);
    assert.equal(notice?.title, "An extension whose number is not known does not work");
    assert.doesNotMatch(JSON.stringify(notice), /4f1d/);
    // It may be the one that this phone belongs to.
    assert.equal(takesPhone(status, "101", "d1"), null);
  }
});

test("voicemail that takes no messages says why and what to do", () => {
  const off: Status = { ...FINE, voicemail: { state: "off", bytes: 0, limit: 1 } };
  const [folder] = notices(off, true, [], NONE);
  assert.equal(folder?.title, "Callers cannot leave messages");
  assert.match(
    folder?.text ?? "",
    /cannot use its folder .* log of the call engine\. This does not/,
  );
  const limit = 2_000_000_000;
  const full = (bytes: number): Status => ({ ...FINE, voicemail: { state: "full", bytes, limit } });
  const [messages] = notices(full(limit), true, [], NONE);
  // Not all of them, because a small mailbox may go beyond the limit.
  assert.equal(messages?.title, "Callers may not be able to leave messages");
  assert.match(messages?.text ?? "", /may take 2.?000 MB, and they do\. Only .* less than 20 MB/);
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
  const [files, mail] = notices(unreadable, true, [], NONE);
  assert.match(files?.text ?? "", /That does not mean that they were deleted\. Ask whoever runs/);
  assert.match(mail?.text ?? "", /warnings for whoever runs the server\. The messages themselves/);
  assert.deepEqual(ids(unreadable, false, [], NONE), ["server"], "may be over by now");
});

test("a site without mail is not asked to set it up on every page", () => {
  assert.deepEqual(ids({ ...FINE, mail: "not_configured" }, true, [], NONE), []);
});

test("what several settings have in common is said once", () => {
  const ignored_settings = ["RUSTERISK_SMTP_SERVER", "RUSTERISK_SMTP_USER"];
  const [settings] = notices({ ...FINE, ignored_settings }, true, [], NONE);
  assert.equal(settings?.text.match(/the server sends no email/g)?.length, 1);
});

const OFFICE = "192.0.2.7";
const ELSEWHERE = "198.51.100.4";
const inTwo = (username: string, extension: string, address = OFFICE, also_at = ELSEWHERE) => ({
  username,
  extension,
  address,
  also_at,
});
const hint = (...second_places: SecondPlace[]) =>
  notices({ ...FINE, second_places }, true, [], NONE);

test("a desk phone that signs in from two places is named, with what the office can do", () => {
  const [notice, ...others] = hint(inTwo("d1", "101"));
  assert.deepEqual(others, []);
  assert.deepEqual(notice, {
    id: "second-places",
    title: "A desk phone signs in from two places. Are both yours?",
    text:
      "A password in two phones lets only one of them ring at a time. If both are yours, add a " +
      "desk phone for one of them, and enter the new username and password in it. This notice " +
      "then goes away after a day. If you do not know the other phone, somebody else can make " +
      "and take calls with your extension. Add a desk phone to it, enter the new username and " +
      "password in your phone, and then remove the one with the username that is named here.",
    items: [`The phone d1 of extension 101, from the network addresses ${OFFICE} and ${ELSEWHERE}`],
    areRestless: true,
  });
});

test("phones between the same two addresses are named together, whichever comes first", () => {
  const third = "2001:db8::5";
  const now = [inTwo("d9", "1002"), inTwo("d2", "102", third), inTwo("d1", "101")];
  const [notice] = hint(...now);
  assert.equal(notice?.title, "3 desk phones sign in from two places. Are they all yours?");
  assert.deepEqual(notice?.items, [
    `2 phones, all from the network addresses ${OFFICE} and ${ELSEWHERE}: d1 of extension 101 ` +
      "and d9 of extension 1002",
    `The phone d2 of extension 102, from the network addresses ${ELSEWHERE} and ${third}`,
  ]);
  // Each of them has moved to its other address, and nothing is new for whoever hears it.
  const later = now.map((phone) => ({
    ...phone,
    address: phone.also_at,
    also_at: phone.address,
  }));
  assert.deepEqual(hint(...later.reverse()), [notice]);
  const two = hint(inTwo("d2", "101"), inTwo("d1", "101"));
  assert.deepEqual(two, hint(inTwo("d1", "101"), inTwo("d2", "101")));
});

test("there can be more phones in two places than the engine names", () => {
  const phones = Array.from({ length: 20 }, (_, at) =>
    inTwo(`d${at}`, `${101 + at}`, `192.0.2.${at}`),
  );
  const [all] = hint(...phones);
  const TWO = "desk phones sign in from two places. Are they all yours?";
  assert.equal(all?.title, `At least 20 ${TWO}`);
  assert.equal(all?.items?.length, 20, "nowhere else can anybody see the others");
  assert.equal(hint(...phones.slice(1))[0]?.title, `19 ${TWO}`);
  const more = Array.from({ length: 5 }, (_, at) => inTwo(`e${at}`, "999", `192.0.2.${100 + at}`));
  const [tooMany] = hint(...more, ...phones);
  assert.equal(tooMany?.title, `At least 25 ${TWO}`);
  assert.equal(tooMany?.items?.length, 21);
  assert.deepEqual(tooMany?.items?.slice(0, 20), all?.items);
  assert.equal(tooMany?.items?.at(-1), "5 more");
  // The number is a limit of the engine.
  const limits = readFileSync(new URL("../../crates/types/src/limits.rs", import.meta.url), "utf8");
  assert.match(limits, /SECOND_PLACES_TOLD: usize = 20;/);
});

test("two places are a hint, after all that is wrong, and only while that is known", () => {
  const second_places = [inTwo("d1", "101")];
  const status: Status = { ...FINE, journal: "failing", mail: "failing", second_places };
  assert.deepEqual(ids(status, true, [], NONE), ["journal", "mail", "second-places"]);
  assert.deepEqual(ids({ ...FINE, second_places }, false, [], NONE), ["server"]);
  for (const second_places of [null, []]) {
    assert.deepEqual(ids({ ...FINE, second_places }, true, [], NONE), []);
  }
});
