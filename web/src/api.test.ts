import assert from "node:assert/strict";
import { afterEach, test } from "node:test";

import {
  type ApiError,
  api,
  BUSY,
  knowsAllEndings,
  linkApi,
  NOT_BEGUN,
  onSignedOut,
  readError,
  UNEXPECTED,
  UNREACHABLE,
} from "./api.ts";
import { serverIsAhead } from "./clock.ts";

const realFetch = globalThis.fetch;
afterEach(() => {
  globalThis.fetch = realFetch;
  onSignedOut(() => {});
});

/** Answers every request with this, and keeps what was asked. */
function answer(status: number, body: string, headers: Record<string, string> = {}) {
  const asked: { path: string; init: RequestInit; headers: Record<string, string> }[] = [];
  globalThis.fetch = async (path, init = {}) => {
    asked.push({ path: String(path), init, headers: init.headers as Record<string, string> });
    return new Response(body === "" ? null : body, { status, headers });
  };
  return asked;
}

test("every change says that it is JSON, even without a body", async () => {
  const asked = answer(200, '{"applied":true}');
  await api.deleteExtension("101");
  await api.renameExtension("101", "Front desk");
  assert.deepEqual(
    asked.map(({ path, init, headers }) => [init.method, path, headers["Content-Type"], init.body]),
    [
      ["DELETE", "/api/v1/extensions/101", "application/json", undefined],
      ["PATCH", "/api/v1/extensions/101", "application/json", '{"name":"Front desk"}'],
    ],
  );
});

test("what the page asks by itself is marked, so that it does not keep a session going", async () => {
  const marked = async (ask: () => Promise<unknown>) => {
    const asked = answer(200, '{"state":"signed_out"}');
    await ask();
    return asked[0]?.headers["X-Rusterisk-Background"] === "1";
  };
  assert.equal(await marked(() => api.session()), true);
  assert.equal(await marked(() => api.status(true)), true);
  assert.equal(await marked(() => api.extensions(true)), true);
  assert.equal(await marked(() => api.accounts(true)), true);
  assert.equal(await marked(() => api.audit(null, null, true)), true);
  assert.equal(await marked(() => api.status(false)), false);
  assert.equal(await marked(() => api.extensions(false)), false);
  assert.equal(
    await marked(() => api.addExtension("101", "Front desk", undefined, undefined, null)),
    false,
  );
});

test("nobody waits as long for the status as for anything else", async (t) => {
  const limits: number[] = [];
  t.mock.method(AbortSignal, "timeout", (milliseconds: number) => {
    limits.push(milliseconds);
    return new AbortController().signal;
  });
  answer(200, "{}");
  await api.status(true);
  await api.accounts(true);
  // The server itself waits 5 seconds for its database.
  assert.deepEqual(limits, [6_000, 30_000]);
});

test("a change that was refused while the pages are shut was not made", async () => {
  for (const code of ["update_on_trial", "data_waits"]) {
    answer(503, `{"error":{"code":"${code}","message":"Not now."}}`, { "Retry-After": "60" });
    await assert.rejects(api.deleteExtension("101"), (error: ApiError) => error.code === code);
    assert.ok(knowsAllEndings(), code);
  }
});

test("a name cannot lead to another address", async () => {
  const asked = answer(204, "");
  await api.removeAccount("../session", { password: "p", totp: "123456" });
  assert.equal(asked[0]?.path, "/api/v1/accounts/..%2Fsession");
});

test("an answer of 401 says that nobody is signed in", async () => {
  let signedOut = 0;
  onSignedOut(() => {
    signedOut += 1;
  });
  const body = '{"error":{"code":"unauthorized","message":"Sign in first."}}';
  answer(401, body);
  await assert.rejects(api.accounts(false), (error: ApiError) => error.code === "unauthorized");
  assert.equal(signedOut, 1);
  answer(403, '{"error":{"code":"confirm_failed","message":"Wrong."}}');
  await assert.rejects(api.accounts(false));
  assert.equal(signedOut, 1);
});

test("the server's time is learned from every answer", async () => {
  answer(200, "[]", { Date: new Date(Date.now() + 600_000).toUTCString() });
  await api.accounts(false);
  assert.ok(Math.abs(serverIsAhead() - 600_000) < 2_000);
});

test("an answer from before a laptop slept says nothing about the server's time", async (t) => {
  const began = Date.now();
  let now = began;
  t.mock.method(Date, "now", () => now);
  /** The server's clock is right, and this one jumps while the answer is on its way. */
  const askAndJump = async (by: number) => {
    globalThis.fetch = async () => {
      const written = new Date(now).toUTCString();
      now += by;
      return new Response("[]", { headers: { Date: written } });
    };
    await api.accounts(false);
  };
  await askAndJump(0);
  assert.ok(Math.abs(serverIsAhead()) <= 500);
  for (const by of [3_600_000, 10_001, -3_600_000, -2_000]) {
    await askAndJump(by);
    assert.ok(Math.abs(serverIsAhead()) <= 500, `after a jump of ${by} ms`);
  }
  // A slow answer still counts, or a slow network would leave a wrong clock wrong.
  now = began - 600_000;
  globalThis.fetch = async () => {
    now += 10_000;
    return new Response("[]", { headers: { Date: new Date(began).toUTCString() } });
  };
  await api.accounts(false);
  assert.ok(Math.abs(serverIsAhead() - 595_000) <= 500);
});

test("no answer is an error of its own", async () => {
  globalThis.fetch = async () => {
    throw new TypeError("network");
  };
  await assert.rejects(api.accounts(false), (error: ApiError) => error.code === UNREACHABLE);
});

test("a server that is busy for a moment is asked again, also to change something", async (t) => {
  const { setTimeout } = globalThis;
  const waits: number[] = [];
  t.mock.method(globalThis, "setTimeout", (act: () => void, wait = 0) => {
    waits.push(wait);
    return setTimeout(act, 0);
  });
  let signedOut = 0;
  onSignedOut(() => {
    signedOut += 1;
  });
  const busy = `{"error":{"code":"${BUSY}","message":"Try again in a moment."}}`;
  for (const [times, ask, refusal] of [
    [2, () => api.accounts(true), null],
    [2, () => api.deleteExtension("101"), null],
    [3, () => api.accounts(true), BUSY],
    [3, () => api.deleteExtension("101"), NOT_BEGUN],
  ] as const) {
    let asked = 0;
    waits.length = 0;
    globalThis.fetch = async () => {
      asked += 1;
      return asked <= times ? new Response(busy, { status: 429 }) : new Response("{}");
    };
    if (refusal === null) await ask();
    else await assert.rejects(ask, (error: ApiError) => error.code === refusal);
    assert.equal(asked, 3);
    assert.deepEqual(waits, [1000, 1000]);
    assert.ok(knowsAllEndings(), "the server has not begun with it");
  }
  // Nobody sits in front of a page that does nothing for so long. The page says it instead.
  let asked = answer(429, busy, { "Retry-After": "3" });
  await assert.rejects(api.accounts(true), (error: ApiError) => error.retryAfter === 3);
  assert.equal(asked.length, 1);
  asked = answer(429, busy, { "Retry-After": "2" });
  waits.length = 0;
  await assert.rejects(api.accounts(true));
  assert.deepEqual([asked.length, waits], [2, [2000]]);
  // This one is about wrong tries, and asking again does not help.
  asked = answer(429, '{"error":{"code":"too_many_attempts","message":"Wait."}}');
  await assert.rejects(api.accounts(true));
  assert.equal(asked.length, 1);
  assert.equal(signedOut, 0);
});

test("errors from a proxy get a code as well", () => {
  const page = "<html>Bad gateway</html>";
  assert.equal(readError(502, page, null).code, UNREACHABLE);
  assert.equal(readError(418, page, null).code, UNEXPECTED);
  assert.equal(readError(403, '{"error":"no"}', null).code, UNEXPECTED);
});

test("how long to wait comes from the header", () => {
  const body = '{"error":{"code":"too_many_attempts","message":"Wait."}}';
  assert.equal(readError(429, body, "14").retryAfter, 14);
  assert.equal(readError(429, body, null).retryAfter, null);
});

test("a recording is asked for in a way that keeps it out of the cache", async () => {
  const { signal } = new AbortController();
  for (const ask of [() => api.recording("v1", signal), () => linkApi.recording("k", signal)]) {
    const asked = answer(200, "sound");
    assert.equal(await (await ask()).text(), "sound");
    assert.equal(asked[0]?.init.cache, "no-store");
  }
});

test("the key of a link goes into a header and nowhere else, and never beside a session", async () => {
  let signedOut = 0;
  onSignedOut(() => {
    signedOut += 1;
  });
  const { signal } = new AbortController();
  const calls = [
    () => linkApi.message("the-key"),
    () => linkApi.recording("the-key", signal),
    () => linkApi.markHeard("the-key"),
    () => linkApi.renew("the-key"),
    () => linkApi.confirmAddress("the-key"),
  ];
  for (const call of calls) {
    const asked = answer(401, '{"error":{"code":"unauthorized","message":"No."}}');
    await assert.rejects(call());
    const [{ path, init, headers } = assert.fail()] = asked;
    assert.equal(headers.Authorization, "Bearer the-key");
    assert.equal(init.credentials, "omit");
    assert.doesNotMatch(path + String(init.body), /the-key/);
  }
  assert.equal(signedOut, 0, "a link says nothing about who is signed in");
});

const CONFIRM = { password: "p", totp: "123456" };

/** Loses the answer of a change, then loads something, and says if the page knows how it ended. */
async function knowsAfter(change: () => Promise<unknown>, load?: () => Promise<unknown>) {
  answer(204, "");
  await api.signIn("anna", CONFIRM);
  assert.equal(knowsAllEndings(), true);
  globalThis.fetch = async () => {
    throw new TypeError("network");
  };
  await assert.rejects(change());
  assert.equal(knowsAllEndings(), false);
  answer(200, "[]");
  await load?.();
  return knowsAllEndings();
}

test("a lost change is known again only when what shows it was loaded", async () => {
  const { signal } = new AbortController();
  const list = () => api.extensions(true);
  const voicemail = (number: string) => () => api.voicemail(number, true);
  const others = [
    () => api.status(true),
    () => api.accounts(true),
    () => api.audit(null, null, true),
    () => api.extensionsUnseen(signal),
    () => api.recording("v1", signal),
  ];

  for (const change of [
    () => api.addExtension("101", "Anna", undefined, undefined, null),
    () => api.renameExtension("101", "Anna"),
    () => api.deleteExtension("101"),
    () => api.addDeskPhone("101", undefined, null),
    () => api.removePhone("d1"),
    () => api.newPerson("101", "Ben", null),
  ]) {
    assert.equal(await knowsAfter(change, list), true, String(change));
    for (const load of [...others, voicemail("101")]) {
      assert.equal(await knowsAfter(change, load), false, `${change} ${load}`);
    }
  }
  for (const change of [
    () => api.changeVoicemail("101", { on: false }),
    () => api.markHeard("101", "v1"),
    () => api.deleteMessage("101", "v1"),
  ]) {
    assert.equal(await knowsAfter(change, voicemail("101")), true, String(change));
    for (const load of [...others, list, voicemail("102")]) {
      assert.equal(await knowsAfter(change, load), false, `${change} ${load}`);
    }
  }
  for (const change of [
    () => api.changePassword("new", CONFIRM),
    () => api.finishAuthenticator("e", "123456"),
    () => api.removeAccount("ben", CONFIRM),
    () => api.sendTestMail("101"),
  ]) {
    for (const load of [...others, list, voicemail("101")]) {
      assert.equal(await knowsAfter(change, load), false, `${change} ${load}`);
    }
  }
});

test("a list that was asked for before a change was lost does not show it", async () => {
  let release = (_: Response) => {};
  const lose = async () => {
    answer(204, "");
    await api.signIn("anna", CONFIRM);
    globalThis.fetch = () =>
      new Promise((resolve) => {
        release = resolve;
      });
    const loading = api.extensions(true);
    globalThis.fetch = async () => {
      throw new TypeError("network");
    };
    await assert.rejects(api.renameExtension("101", "Anna"));
    release(new Response("[]"));
    await loading;
  };
  await lose();
  assert.equal(knowsAllEndings(), false);
});

test("a mail that the mail server refused was not sent for certain", async () => {
  answer(204, "");
  await api.signIn("anna", CONFIRM);
  answer(502, '{"error":{"code":"mail_failed","message":"No."}}');
  await assert.rejects(api.sendTestMail("101"));
  assert.equal(knowsAllEndings(), true);
});
