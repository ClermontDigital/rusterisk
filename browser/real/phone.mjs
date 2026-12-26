// Makes two pages of another system phones in Chrome, with the real server, the real front and the
// real call engine. What only a real browser shows is tried here: that the engine lets the page in,
// that the two agree on the sound and its keys, and that each person hears the other.
//
//   npm ci --ignore-scripts && npm test
//
// It needs what the job "A phone in a real browser" in .github/workflows/test.yml does before: the
// script of the phone built in ../dist, a certificate in keys/ for the stand-in below, and the
// engine, the front and a server without any account, started with that job's settings for Docker
// Compose.
//
// The microphone is made up by Chrome, which beeps into it. No call leaves the machine: the site
// has two extensions and no line.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHmac } from "node:crypto";
import { readFileSync } from "node:fs";
import { createServer } from "node:https";
import { setTimeout as pause } from "node:timers/promises";

import { chromium } from "playwright-core";

/** Our server, as the server of the other system reaches it. */
const API = "http://localhost:8080";
/** Where the pages of the other system are from. Chrome is told that this name is this machine. */
const OFFICE = "https://office.test:9443";
const PASSWORD = "seven green bottles hanging";
const SECOND = 1_000;
const PEOPLE = { 101: "Alice", 102: "Ben" };

const here = (name) => new URL(name, import.meta.url);
const compose = (...options) =>
  execFileSync("docker", ["compose", ...options], { encoding: "utf8" });

/** What a browser keeps for the administrator who sets the office up. */
const cookies = new Map();

/** Asks our server: as that administrator, or with the secret of the other system. */
async function ask(method, path, body, secret) {
  const headers = { "Content-Type": "application/json" };
  if (secret) {
    headers.Authorization = `Bearer ${secret}`;
  } else {
    headers.Origin = API;
    if (cookies.size > 0) {
      headers.Cookie = [...cookies].map(([name, value]) => `${name}=${value}`).join("; ");
    }
  }
  const text = body === undefined ? undefined : JSON.stringify(body);
  const answer = await fetch(API + path, { method, headers, body: text });
  if (!secret) {
    for (const cookie of answer.headers.getSetCookie()) {
      const [pair = ""] = cookie.split(";");
      const at = pair.indexOf("=");
      cookies.set(pair.slice(0, at).trim(), pair.slice(at + 1).trim());
    }
  }
  const said = await answer.text();
  let json = null;
  try {
    json = said ? JSON.parse(said) : null;
  } catch {
    json = said;
  }
  return { status: answer.status, json };
}

/** The same, and it has to go well. */
async function must(status, method, path, body, secret) {
  const answer = await ask(method, path, body, secret);
  const what = `${method} ${path}: ${answer.status} ${JSON.stringify(answer.json)}`;
  assert.equal(answer.status, status, what);
  return answer.json;
}

/** What an authenticator app shows in this half minute of all time (RFC 6238). */
function digits(secret, step) {
  const letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  const known = [...secret.toUpperCase()].filter((letter) => letters.includes(letter));
  const bits = known.map((letter) => letters.indexOf(letter).toString(2).padStart(5, "0"));
  const bytes = bits.join("").match(/.{8}/g) ?? [];
  const time = Buffer.alloc(8);
  time.writeBigUInt64BE(BigInt(step));
  const key = Buffer.from(bytes.map((byte) => Number.parseInt(byte, 2)));
  const hash = createHmac("sha1", key).update(time).digest();
  const number = hash.readUInt32BE((hash.at(-1) ?? 0) & 15) & 0x7fffffff;
  return String(number % 1_000_000).padStart(6, "0");
}

let lastStep = 0;

/** A code that was not used yet. The server takes that of this half minute and of the next. */
async function code(secret) {
  const now = () => Math.floor(Date.now() / 30_000);
  const step = Math.max(now(), lastStep + 1);
  while (step > now() + 1) await pause(SECOND);
  lastStep = step;
  return digits(secret, step);
}

/**
 * What an administrator does once: an account, the address of the pages of the other system, and
 * a connection for its server. Then that server makes its two people, and lets them call with a
 * page. Gives the secret of the connection.
 */
async function office() {
  const setup = compose("exec", "-T", "server", "cat", "/data/setup-code").trim();
  const start = { code: setup, name: "anna", password: PASSWORD };
  const started = await must(200, "POST", "/api/v1/setup/start", start);
  const key = started.totp_secret;
  const finish = { enrolment: started.enrolment, totp: await code(key) };
  await must(201, "POST", "/api/v1/setup/finish", finish);
  const confirm = async () => ({ password: PASSWORD, totp: await code(key) });

  // The engine has to be there, or nothing below would reach it.
  let status = null;
  for (let tries = 0; tries < 120 && status?.engine !== "connected"; tries += 1) {
    if (tries > 0) await pause(SECOND / 2);
    status = await must(200, "GET", "/api/v1/status");
  }
  assert.equal(status?.engine, "connected", JSON.stringify(status));

  const allowed = await must(201, "POST", "/api/v1/origins", {
    origin: OFFICE,
    confirm: await confirm(),
  });
  assert.equal(allowed.applied, true, "the address of the pages reaches the engine");
  const added = await must(201, "POST", "/api/v1/connections", {
    name: "Platform",
    rights: ["people"],
    first_number: "101",
    last_number: "102",
    confirm: await confirm(),
  });
  const secret = added.secret;

  for (const [number, name] of Object.entries(PEOPLE)) {
    const made = await must(201, "POST", "/api/v1/extensions", { number, name }, secret);
    assert.equal(made.applied, true, `${number} reaches the engine`);
    const page = `/api/v1/extensions/${number}/browser`;
    const can = await must(200, "PUT", page, undefined, secret);
    assert.equal(can.applied, true, `the page of ${number} reaches the engine`);
  }
  return secret;
}

const PAGE = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8"><title>Phone</title><link rel="icon" href="/icon"></head>
<body>
<button id="start" type="button">Start</button>
<pre id="state"></pre>
<script type="module" src="/page.js"></script>
</body>
</html>
`;

/**
 * The stand-in for the other system. Its server holds the secret, and gives its own pages a ticket
 * for the person who asks. Its pages hold nothing, and may talk to nobody but it and the engine.
 */
function otherSystem(secret) {
  const script = "text/javascript; charset=utf-8";
  const files = new Map([
    ["/", ["text/html; charset=utf-8", PAGE]],
    ["/page.js", [script, readFileSync(here("page.js"))]],
    // Chrome asks for one, and would complain about none.
    ["/icon", ["image/svg+xml", '<svg xmlns="http://www.w3.org/2000/svg"/>']],
  ]);
  for (const name of ["index.js", "phone.js", "sip.js"]) {
    files.set(`/phone/${name}`, [script, readFileSync(here(`../dist/${name}`))]);
  }
  const policy =
    "default-src 'none'; script-src 'self'; img-src 'self'; " +
    "connect-src 'self' wss://phone.test:8443; " +
    "base-uri 'none'; form-action 'none'; frame-ancestors 'none'";
  const keys = {
    key: readFileSync(here("keys/office.key")),
    cert: readFileSync(here("keys/office.crt")),
  };

  const answer = async (request, response) => {
    const url = new URL(request.url ?? "/", OFFICE);
    const file = files.get(url.pathname);
    if (request.method === "GET" && file) {
      const [kind, content] = file;
      const head = { "Content-Type": kind, "Content-Security-Policy": policy };
      response.writeHead(200, { ...head, "Cache-Control": "no-store" }).end(content);
      return;
    }
    if (request.method !== "POST" || url.pathname !== "/ticket") {
      response.writeHead(404).end();
      return;
    }
    // Only its own pages get one. A real system also knows from its session who asks.
    const person = url.searchParams.get("as") ?? "";
    const isOwn = request.headers.origin === OFFICE;
    if (!isOwn || request.headers["sec-fetch-site"] !== "same-origin" || !(person in PEOPLE)) {
      response.writeHead(403).end();
      return;
    }
    const ticket = await ask(
      "POST",
      `/api/v1/extensions/${person}/browser/tickets`,
      undefined,
      secret,
    );
    const head = { "Content-Type": "application/json", "Cache-Control": "no-store" };
    response.writeHead(ticket.status, head).end(JSON.stringify(ticket.json));
  };
  const server = createServer(keys, (request, response) => {
    answer(request, response).catch((error) => {
      console.error(error);
      response.writeHead(500).end();
    });
  });
  return new Promise((resolve) => server.listen(9443, "127.0.0.1", () => resolve(server)));
}

/** What the browser had to say against the pages. Nobody would see it there. */
const complaints = [];

/** One person with a page, which is their phone once they have pressed its button. */
async function open(browser, number) {
  const context = await browser.newContext({ ignoreHTTPSErrors: true });
  const page = await context.newPage();
  page.setDefaultTimeout(15 * SECOND);
  const complain = (what) => complaints.push(`${number}: ${what}`);
  page.on("console", (message) => {
    if (["error", "warning"].includes(message.type())) complain(message.text());
  });
  page.on("pageerror", (error) => complain(error.stack ?? error.message));
  page.on("requestfailed", (request) => {
    const why = request.failure()?.errorText;
    // The page itself does that when it goes.
    if (why !== "net::ERR_ABORTED") complain(`${request.method()} ${request.url()}: ${why}`);
  });
  page.on("response", (response) => {
    if (response.status() < 400) return;
    complain(`${response.request().method()} ${response.url()}: ${response.status()}`);
  });
  await page.goto(`${OFFICE}/?as=${number}`);
  await page.click("#start");
  const state = await until(
    page,
    (now) => now.status === "ready",
    `the page of ${number} is a phone`,
  );
  assert.equal(state.extension, number);
  assert.equal(state.name, PEOPLE[number]);
  assert.equal(state.needs_click, false);
  return page;
}

/** What the phone of a page says about itself. */
const stateOf = (page) => page.evaluate(() => JSON.parse(JSON.stringify(window.phone.state)));

/** Waits until the phone of a page says this, and gives what it says then. */
async function until(page, isSo, what, within = 15 * SECOND) {
  const end = Date.now() + within;
  let last = null;
  while (Date.now() < end) {
    last = await stateOf(page);
    if (isSo(last)) return last;
    await pause(SECOND / 10);
  }
  return assert.fail(`${what}. It says: ${JSON.stringify(last)}`);
}

/** The one call of a page, once it is in this state. */
async function call(page, state, what) {
  const found = await until(page, (now) => now.calls[0]?.state === state, what);
  return found.calls[0];
}

/** How much sound a page has sent and got on all of its calls, as the browser counts it. */
function sound(page) {
  return page.evaluate(async () => {
    const found = { sent: 0, got: 0, energy: 0, kind: "" };
    for (const peer of window.peers) {
      if (peer.connectionState === "closed") continue;
      const stats = await peer.getStats();
      for (const one of stats.values()) {
        if (one.kind !== "audio") continue;
        if (one.type === "outbound-rtp") found.sent += one.packetsSent ?? 0;
        if (one.type !== "inbound-rtp") continue;
        found.got += one.packetsReceived ?? 0;
        found.energy += one.totalAudioEnergy ?? 0;
        found.kind = stats.get(one.codecId)?.mimeType ?? found.kind;
      }
    }
    return found;
  });
}

/**
 * Waits until a page has sent and got two more seconds of sound than before, and what it got was
 * more than silence. A second is 50 packets.
 */
async function hears(page, who, before = { sent: 0, got: 0, energy: 0 }) {
  const end = Date.now() + 20 * SECOND;
  let now = before;
  while (Date.now() < end) {
    now = await sound(page);
    const isMore = now.sent >= before.sent + 100 && now.got >= before.got + 100;
    if (isMore && now.energy > before.energy) {
      assert.match(now.kind, /^audio\/PCM[AU]$/i, `${who} gets ${now.kind}`);
      return now;
    }
    await pause(SECOND / 4);
  }
  return assert.fail(`${who} does not hear the other: ${JSON.stringify({ before, now })}`);
}

/** For whoever reads the log of a run that failed: how far the sound of each call of a page came. */
function soundOf(page) {
  return page.evaluate(() =>
    window.peers.map((peer) => ({
      connection: peer.connectionState,
      way: peer.iceConnectionState,
      signalling: peer.signalingState,
      ours: peer.localDescription?.sdp ?? null,
      theirs: peer.remoteDescription?.sdp ?? null,
    })),
  );
}

const failed = [];

/** One thing after the other. What fails is said at once, and the rest is still tried. */
async function step(name, act) {
  try {
    await act();
    console.log(`ok: ${name}`);
  } catch (error) {
    failed.push(name);
    console.log(`FAILED: ${name}\n${error?.stack ?? error}`);
  }
}

async function run(browser) {
  let alice = null;
  let ben = null;

  await step("two pages become phones", async () => {
    alice = await open(browser, "101");
    ben = await open(browser, "102");
  });
  if (!alice || !ben) return [alice, ben];

  await step("one calls the other, who answers, and each hears the other", async () => {
    const dialled = await alice.evaluate(() => window.phone.call("102"));
    assert.equal(dialled.type, "call");
    const rings = await call(ben, "ringing", "the page of 102 rings");
    assert.deepEqual([rings.direction, rings.number, rings.name], ["in", "101", "Alice"]);
    await call(alice, "ringing", "101 hears that it rings");
    await ben.evaluate((id) => window.phone.answer(id), rings.id);
    const hers = await call(alice, "talking", "101 talks");
    const his = await call(ben, "talking", "102 talks");
    assert.equal(hers.id, dialled.id);
    // The name of the call in the phone system, which the engine says to each of them.
    assert.ok(hers.record && his.record, `${hers.record} and ${his.record}`);
    await hears(alice, "101");
    await hears(ben, "102");
  });

  await step("a call that is held comes back with its sound", async () => {
    const hers = await call(alice, "talking", "101 talks");
    await alice.evaluate((id) => window.phone.hold(id, true), hers.id);
    await call(alice, "held", "101 holds the call");
    await alice.evaluate((id) => window.phone.hold(id, false), hers.id);
    await call(alice, "talking", "101 talks again");
    await hears(alice, "101, after holding", await sound(alice));
    await hears(ben, "102, after being held", await sound(ben));
  });

  await step("whoever hangs up ends the call for both", async () => {
    const hers = await call(alice, "talking", "101 talks");
    await alice.evaluate((id) => window.phone.hangUp(id), hers.id);
    const his = await call(ben, "ended", "the call of 102 is over");
    assert.equal(his.why, "ended");
    assert.equal((await call(alice, "ended", "the call of 101 is over")).why, "hung_up");
  });

  await step("a call that is not wanted is over for the caller", async () => {
    await until(ben, (now) => now.calls.length === 0, "102 has no call any more");
    await until(alice, (now) => now.calls.length === 0, "101 has no call any more");
    await ben.evaluate(() => window.phone.call("101"));
    const rings = await call(alice, "ringing", "the page of 101 rings");
    assert.deepEqual([rings.direction, rings.number, rings.name], ["in", "102", "Ben"]);
    await alice.evaluate((id) => window.phone.hangUp(id), rings.id);
    const his = await call(ben, "ended", "the call of 102 is over");
    assert.equal(his.why, "busy");
  });

  await step("a page dials no number for help in an emergency", async () => {
    const before = await sound(alice);
    assert.deepEqual(await alice.evaluate(() => window.phone.call("000")), { type: "emergency" });
    await pause(SECOND);
    const state = await stateOf(alice);
    assert.deepEqual(
      state.calls.filter((one) => one.state !== "ended"),
      [],
    );
    assert.equal((await sound(alice)).sent, before.sent);
  });

  await step("a newer page of the same person takes the place of the older one", async () => {
    const newer = await open(browser, "101");
    await until(alice, (now) => now.status === "elsewhere", "the older page of 101 says so");
    await alice.context().close();
    alice = newer;
    await ben.evaluate(() => window.phone.call("101"));
    await call(alice, "ringing", "the newer page of 101 rings");
  });

  await step("a page that is closed ends its call", async () => {
    const rings = await call(alice, "ringing", "the page of 101 rings");
    await alice.evaluate((id) => window.phone.answer(id), rings.id);
    await call(ben, "talking", "102 talks");
    // As a person who goes to another address, or loads the page again.
    await alice.goto("about:blank");
    await alice.context().close();
    alice = null;
    await call(ben, "ended", "the call of 102 is over");
  });

  return [alice, ben];
}

const secret = await office();
const other = await otherSystem(secret);
const browser = await chromium.launch({
  channel: "chrome",
  args: [
    // A made-up microphone, and nobody is asked whether the page may use it.
    "--use-fake-device-for-media-stream",
    "--use-fake-ui-for-media-stream",
    "--mute-audio",
    // The two names are this machine, and their certificates were made for this run.
    "--host-resolver-rules=MAP office.test 127.0.0.1, MAP phone.test 127.0.0.1",
    "--ignore-certificate-errors",
    // The engine is on this machine too, and Chrome would not look for a way to it otherwise.
    "--allow-loopback-in-peer-connection",
  ],
});
try {
  const pages = await run(browser);
  if (failed.length > 0) {
    for (const page of pages) {
      if (!page || page.isClosed()) continue;
      const said = await stateOf(page).catch((error) => String(error));
      console.log("What a page says:", JSON.stringify(said));
      const sound = await soundOf(page).catch((error) => String(error));
      console.log("The sound of its calls:", JSON.stringify(sound, null, 1));
    }
  }
} finally {
  await browser.close();
  other.close();
}
if (complaints.length > 0) {
  console.log(`The browser complained:\n${complaints.join("\n")}`);
}
assert.deepEqual(failed, [], "these steps failed");
assert.deepEqual(complaints, [], "the browser complained");
console.log("A page of another system is a phone in a real browser.");
