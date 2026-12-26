// Opens the built pages in Chrome, with the real server and the real call engine. What only a real
// browser does is tried here: the policy, cookies, dialogs, the focus, and how wide things are.
//
//   npm ci --ignore-scripts && npm test
//
// It needs what the job "Pages in a real browser" in .github/workflows/test.yml starts before, with
// its settings for Docker Compose: a server without any account, at SITE, and the engine. It stops
// and starts both of them, and shuts the pages for a while as an update on trial does.

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHmac } from "node:crypto";
import { mkdirSync } from "node:fs";
import { setTimeout as pause } from "node:timers/promises";

import { chromium } from "playwright-core";

const SITE = "http://localhost:8080";
/** For a person to look at. */
const PICTURES = new URL("pictures/", import.meta.url).pathname;
const PASSWORD = "seven green bottles hanging";
const TOTP = "Code from your authenticator";
const SECOND = 1_000;

const docker = (...options) => execFileSync("docker", options, { encoding: "utf8" });
const compose = (...options) => docker("compose", ...options);

/** Does something in the folder of whoever tries an update. The server's image is there already. */
const inTrial = (command, ...options) => {
  const how = ["--rm", "--pull", "never", "--network", "none", "--user", "0"];
  const folder = ["--volume", "rusterisk_trial:/trial"];
  docker("run", ...how, ...folder, "--entrypoint", command, "rusterisk-server", ...options);
};

mkdirSync(PICTURES, { recursive: true });
const browser = await chromium.launch({ channel: "chrome" });
const context = await browser.newContext({
  locale: "en-AU",
  timezoneId: "Australia/Brisbane",
  // To read what was copied. With such a list, Chrome refuses all that is not in it, also copying.
  permissions: ["clipboard-read", "clipboard-write"],
});
const page = await context.newPage();
page.setDefaultTimeout(10 * SECOND);

/** What the browser had to say against the pages. Nobody would see it there. */
const complaints = [];
const complain = (what) => complaints.push(what);
/** While the server is stopped on purpose, requests fail. Nothing else may go wrong then. */
let isServerAway = false;
/** While the pages are shut on purpose, the server answers everything with 503, and only that. */
let isShut = false;
/** What the server refuses here on purpose. */
const REFUSED = [
  // Closing the dialog cancels its code, and that is gone when a phone has used it.
  /^DELETE .*\/pairing: 404$/,
  // A link with a key that nobody was given.
  /^GET .*\/voicemail-link: 403$/,
];
page.on("console", (message) => {
  // The answers below say the same of a request, and which one it was.
  const isKnown = message.text().startsWith("Failed to load resource");
  if (["error", "warning"].includes(message.type()) && !isKnown) complain(message.text());
});
page.on("pageerror", (error) => complain(error.stack ?? error.message));
page.on("requestfailed", (request) => {
  const why = request.failure()?.errorText;
  // The page itself does that when it does not need an answer any more.
  if (isServerAway || why === "net::ERR_ABORTED") return;
  complain(`${request.method()} ${request.url()}: ${why}`);
});
page.on("response", (response) => {
  if (isServerAway || response.status() < 400) return;
  if (isShut && response.status() === 503) return;
  const what = `${response.request().method()} ${response.url()}: ${response.status()}`;
  if (!REFUSED.some((known) => known.test(what))) complain(what);
});

/** Chrome calls some of its commands experimental, so another version may not have them. */
class NotTried extends Error {}

async function askChrome(session, command) {
  try {
    return await session.send(command);
  } catch (error) {
    if (!String(error).includes("wasn't found")) throw error;
    throw new NotTried(`this Chrome has no ${command}`);
  }
}

const secondsSince = (time) => ((Date.now() - time) / SECOND).toFixed(1);

async function step(name, act) {
  const began = Date.now();
  let lack = "";
  try {
    await act();
  } catch (error) {
    if (!(error instanceof NotTried)) throw error;
    lack = error.message;
  }
  assert.deepEqual(complaints, [], `${name}: the browser complains`);
  const kept = await page.evaluate(() => localStorage.length + sessionStorage.length);
  assert.equal(kept, 0, `${name}: something is in the browser's storage`);
  if (lack === "") console.log(`ok ${name}, ${secondsSince(began)} s`);
  // GitHub shows such a line on the page of the run.
  else console.log(`::warning title=Not tried::NOT TRIED ${name}: ${lack}`);
}

const button = (name) => page.getByRole("button", { name, exact: true });
const press = (name) => button(name).click();
const fill = (label, text) => page.getByLabel(label, { exact: true }).fill(text);
const first = (text) => page.getByText(text).first();
const sees = (text, seconds = 10) => first(text).waitFor({ timeout: seconds * SECOND });
const isGone = (text, seconds) =>
  first(text).waitFor({ state: "hidden", timeout: seconds * SECOND });
const title = (name) => page.getByRole("heading", { level: 1, name, exact: true }).waitFor();
const dialog = (name) => page.getByRole("dialog", { name, exact: true });
/** What the server really says, for a step that changes a part of it. */
const answerOf = (path) => page.evaluate(async (path) => (await fetch(path)).json(), path);

const notices = () => page.locator(".notice h2").allInnerTexts();
/** It is there from the first iPhone on, because this site has no way to wake one. */
const IPHONES = "The server cannot wake iPhones yet";

/** Waits until nothing is left to say but what was said before. */
async function saysOnly(before) {
  for (let tries = 0; String(await notices()) !== String(before); tries += 1) {
    assert.ok(tries < 50, `still there: ${await notices()}, and not only ${before}`);
    await page.waitForTimeout(SECOND / 2);
  }
}

/** What an authenticator app shows, or will show in the next half minute (RFC 6238). */
function digits(secret, later = 0) {
  const letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
  const bits = [...secret].map((letter) => letters.indexOf(letter).toString(2).padStart(5, "0"));
  const bytes = bits.join("").match(/.{8}/g) ?? [];
  const time = Buffer.alloc(8);
  time.writeBigUInt64BE(BigInt(Math.floor(Date.now() / 30_000) + later));
  const key = Buffer.from(bytes.map((byte) => Number.parseInt(byte, 2)));
  const hash = createHmac("sha1", key).update(time).digest();
  const number = hash.readUInt32BE((hash.at(-1) ?? 0) & 15) & 0x7fffffff;
  return String(number % 1_000_000).padStart(6, "0");
}

/** The width and the height are those of a drawing, and not of an empty box. */
async function isDrawn(name) {
  const box = await page.getByRole("img", { name }).boundingBox();
  assert.ok(box && box.width > 100 && box.height > 100, `${name}: ${JSON.stringify(box)}`);
}

/** The words of what has the focus. */
const focused = () =>
  page.evaluate(() => {
    const element = document.activeElement;
    return element === document.body ? "nothing" : (element?.textContent ?? "nothing");
  });

async function hasFocus(words) {
  for (let tries = 0; (await focused()) !== words; tries += 1) {
    assert.ok(tries < 20, `the focus is on "${await focused()}", and not on "${words}"`);
    await page.waitForTimeout(50);
  }
}

/** Is above everything else, keeps the focus, and does not go away by accident. */
async function stays(name) {
  await dialog(name).waitFor();
  const isOnTop = () =>
    page.evaluate(() => {
      const element = document.elementFromPoint(innerWidth / 2, innerHeight / 2);
      return Boolean(element?.closest("dialog:modal"));
    });
  for (let tries = 0; tries < 3; tries += 1) await page.keyboard.press("Escape");
  await page.mouse.click(3, 3);
  assert.ok(await dialog(name).isVisible(), `${name} is still there`);
  assert.ok(await isOnTop(), `${name} is above the page`);
  for (let tries = 0; tries < 12; tries += 1) {
    await page.keyboard.press("Tab");
    const isOutside = await page.evaluate(() => {
      const element = document.activeElement ?? document.body;
      // From the last button it goes to the browser's own, and then to the first again.
      return element !== document.body && element.closest("dialog") === null;
    });
    assert.ok(!isOutside, `the focus left ${name}`);
  }
}

/**
 * Nothing sticks out to the right, so nobody has to scroll sideways. The words about emergency
 * calls come before all others.
 */
async function fits(name) {
  const { hasDialog, isTooWide, isFirst, out } = await page.evaluate(() => {
    const dialog = document.querySelector("dialog");
    const root = dialog ?? document.querySelector("main");
    const { right } = root.getBoundingClientRect();
    const edge = right - Number.parseFloat(getComputedStyle(root).paddingRight) + 1;
    const parts = [...root.querySelectorAll("*")];
    const top = document.elementFromPoint(innerWidth / 2, 1);
    return {
      hasDialog: dialog !== null,
      isTooWide: document.documentElement.scrollWidth > innerWidth,
      isFirst: Boolean(top?.closest("aside.no-line")),
      out: parts
        .filter((part) => part.getBoundingClientRect().right > edge)
        .map((part) => `${part.tagName} ${part.textContent.slice(0, 40)}`),
    };
  });
  await page.screenshot({
    path: `${PICTURES}${name}.png`,
    animations: "disabled",
    fullPage: !hasDialog,
  });
  assert.ok(!isTooWide, `${name} is too wide`);
  assert.deepEqual(out, [], `${name}: this sticks out`);
  // A dialog is above everything.
  assert.ok(isFirst || hasDialog, `${name}: the band is first`);
}

/** Silence, in the form in which the server keeps a message. */
function recording(seconds) {
  const samples = Buffer.alloc(seconds * 16_000);
  const head = Buffer.alloc(44);
  head.write("RIFF", 0);
  head.writeUInt32LE(36 + samples.length, 4);
  head.write("WAVEfmt ", 8);
  head.writeUInt32LE(16, 16);
  // Plain samples in one channel, 8000 in a second, with 2 bytes each.
  head.writeUInt16LE(1, 20);
  head.writeUInt16LE(1, 22);
  head.writeUInt32LE(8_000, 24);
  head.writeUInt32LE(16_000, 28);
  head.writeUInt16LE(2, 32);
  head.writeUInt16LE(16, 34);
  head.write("data", 36);
  head.writeUInt32LE(samples.length, 40);
  return Buffer.concat([head, samples]);
}

async function run() {
  let secret = "";

  await step("the first account", async () => {
    const answer = await page.goto(SITE);
    const policy = answer?.headers()["content-security-policy"] ?? "no policy";
    assert.match(policy, /^default-src 'none'; /);
    await title("Set up Rusterisk");
    await fill("Setup code", compose("exec", "-T", "server", "cat", "/data/setup-code").trim());
    await fill("Choose a name", "anna");
    await fill("Choose a password", PASSWORD);
    await press("Continue");
    await isDrawn("QR code for your authenticator app");
    await page.getByText("I cannot scan it").click();
    secret = (await page.locator(".key").innerText()).replaceAll(" ", "");
    await fill(TOTP, digits(secret));
    await press("Continue");
    await stays("Save your recovery codes");
    await page.getByLabel("I have saved these codes").check();
    await press("Finish");
    await title("Extensions");
  });

  await step("signing out and in", async () => {
    await press("Sign out");
    await sees("You are signed out.");
    await fill("Name", "anna");
    await fill("Password", PASSWORD);
    // The one of this half minute may have been used already.
    await fill(TOTP, digits(secret, 1));
    await press("Sign in");
    await title("Extensions");
    const cookies = await context.cookies();
    assert.ok(cookies.length > 0);
    for (const { name, httpOnly, secure, sameSite } of cookies) {
      assert.match(name, /^__Host-/);
      assert.ok(httpOnly && secure && sameSite === "Strict", name);
    }
    await page.reload();
    await title("Extensions");
  });

  await step("an extension and a desk phone", async () => {
    await press("Add extension");
    await fill("Number", "101");
    await fill("Name", "Reception");
    await dialog("Add extension").getByRole("button", { name: "Add extension" }).click();
    await stays("Set up the phone for 101");
    await sees("The call engine is ready for this phone.");
    await press("Copy password");
    await button("Copied").waitFor();
    const password = await page.getByLabel("Password", { exact: true }).innerText();
    assert.equal(await page.evaluate(() => navigator.clipboard.readText()), password);
    await press("I have entered or saved them");
    await sees("Extension 101 was added.");
    await hasFocus("Add extension");
    await page.getByRole("link", { name: /^101/ }).click();
    await title("101 Reception");
    await press("Add a desk phone");
    await sees("The password is shown once.");
    await sees("The call engine is ready for this phone.");
    await press("I have entered or saved them");
    await hasFocus("Add a desk phone");
  });

  /** Shows a code, and gives what the QR code says. */
  const showCode = async () => {
    await press("Pair a mobile phone");
    const answer = page.waitForResponse((response) => response.url().endsWith("/pairing"));
    await press("Show the code");
    const { code } = await (await answer).json();
    await isDrawn("QR code that pairs a phone with extension 101");
    return code;
  };
  /** What the app does with a code. */
  const pair = async (code) => {
    const answer = await fetch(`${SITE}/api/v1/pair`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ code, device_name: "Anna's iPhone", platform: "ios" }),
    });
    return answer.status;
  };

  await step("a code works while it is shown, and not after Escape", async () => {
    const closed = await showCode();
    await page.keyboard.press("Escape");
    await page.getByRole("dialog").waitFor({ state: "hidden" });
    await hasFocus("Pair a mobile phone");
    assert.equal(await pair(closed), 403);
    assert.equal(await pair(await showCode()), 201);
    await dialog("The phone is paired").waitFor();
    await sees("belongs to 101 now");
    await press("Close");
    await hasFocus("Pair a mobile phone");
    await sees("Anna's iPhone");
  });

  await step("the engine is gone, and comes back", async () => {
    await sees(IPHONES, 20);
    const before = await notices();
    // The server finds that an engine goes back to something older when it has done so twice.
    compose("restart", "engine");
    compose("stop", "engine");
    await sees("Calls may not work", 25);
    compose("start", "engine");
    await isGone("Calls may not work", 25);
    // It uses every change again, so nothing is left to say about that.
    await saysOnly(before);
  });

  await step("a password is shown while the engine is gone, until it is back", async () => {
    const chrome = await context.newCDPSession(page);
    /** What Chrome tells a screen reader about the page. */
    const told = async () => (await askChrome(chrome, "Accessibility.getFullAXTree")).nodes;
    const find = (nodes, words) =>
      nodes.find(({ ignored, name }) => !ignored && String(name?.value).startsWith(words));
    /** Which part of the page has these words, of those that are read out when they change. */
    const partWith = async (words) => {
      const nodes = await told();
      let node = find(nodes, words);
      while (node && node.role?.value !== "status") {
        const { parentId } = node;
        node = nodes.find(({ nodeId }) => nodeId === parentId);
      }
      assert.ok(node, `a screen reader does not say "${words}" when that changes`);
      return node.backendDOMNodeId;
    };
    const GONE = "Calls may not work";
    const NOT_YET = "This phone cannot sign in yet";
    const READY = "The call engine is ready for this phone.";

    // If Chrome cannot do it, nothing has been stopped yet.
    await told();
    const before = await notices();
    compose("stop", "engine");
    await sees(GONE, 25);
    assert.ok(find(await told(), GONE), "a screen reader finds the notice");
    await press("Add a desk phone");
    await sees(NOT_YET, 20);
    const part = await partWith(NOT_YET);
    await sees(GONE);
    assert.ok(!find(await told(), GONE), "what is behind the dialog is out of reach");
    compose("start", "engine");
    await sees(READY, 40);
    // A new part with new words would not be a change of it, and may be read out by nobody.
    assert.equal(await partWith(READY), part);
    await press("I have entered or saved them");
    await saysOnly(before);
  });

  const LAST = "The Rusterisk server does not answer as it should";
  /** The one after it is due 15 seconds later. */
  const isLook = (response) => response.url().endsWith("/status");
  const nextLook = () => page.waitForResponse(isLook, { timeout: 20 * SECOND });

  await step("the server is silent, and comes back", async () => {
    await nextLook();
    isServerAway = true;
    compose("pause", "server");
    // The page notices it 18 to 20 seconds after the last good news.
    await sees(LAST, 24).finally(() => compose("unpause", "server"));
    await isGone(LAST, 15);
    isServerAway = false;
  });

  await step("a laptop wakes, with a silent server and then without a network", async () => {
    const chrome = await browser.newBrowserCDPSession();
    /** The processes that draw the pages now. Chrome begins and ends some whenever it likes. */
    const drawing = async () => {
      const { processInfo } = await askChrome(chrome, "SystemInfo.getProcessInfo");
      const ids = processInfo.filter(({ type }) => type === "renderer").map(({ id }) => id);
      if (ids.length === 0) throw new NotTried("this Chrome does not say what draws the pages");
      return ids;
    };
    const tell = (ids, signal) => {
      for (const id of ids) {
        try {
          process.kill(id, signal);
        } catch (error) {
          // It has ended meanwhile. The others still have to hear it.
          if (error.code !== "ESRCH") throw error;
        }
      }
    };
    /** Everything in the pages stands still, and nothing tells them. Gives the time of waking. */
    const sleep = async () => {
      await page.evaluate(() => {
        globalThis.ticks = 0;
      });
      const ids = await drawing();
      try {
        tell(ids, "SIGSTOP");
        // After 18 seconds, what the page knew is too old.
        await pause(20 * SECOND);
      } finally {
        tell(ids, "SIGCONT");
      }
      const woke = Date.now();
      const ticks = await page.evaluate(() => globalThis.ticks);
      // Awake, it would have counted to 200.
      assert.ok(ticks < 50, `the page did not stand still, and counted to ${ticks}`);
      return woke;
    };

    // If Chrome cannot do it, nothing has been stopped yet.
    await drawing();
    await page.evaluate(() => {
      setInterval(() => {
        globalThis.ticks += 1;
      }, 100);
    });
    await sees(IPHONES);
    await nextLook();
    isServerAway = true;
    compose("pause", "server");
    let silent = "";
    try {
      const woke = await sleep();
      await sees(LAST, 7);
      silent = secondsSince(woke);
      assert.ok(!(await notices()).includes(IPHONES), "what was so before is gone");
    } finally {
      compose("unpause", "server");
    }
    // The server has 3 seconds to answer, or each laptop that wakes would give an alarm.
    assert.ok(Number(silent) > 2, `the page says after ${silent} s that nobody answers`);
    await isGone(LAST, 15);

    await context.setOffline(true);
    await sleep();
    await sees(LAST, 4);
    // A laptop needs a while to find its network again.
    await pause(2 * SECOND);
    await context.setOffline(false);
    const back = Date.now();
    await isGone(LAST, 6);
    isServerAway = false;
    console.log(`   Awake for ${silent} s, the page says that the server does not answer.`);
    console.log(`   With the network back for ${secondsSince(back)} s, it does not any more.`);
  });

  await step("the pages are shut while an update is tried, and open again", async () => {
    const rename = dialog("Rename extension 101");
    await nextLook();
    isShut = true;
    try {
      inTrial("touch", "/trial/trial");
      await sees(LAST, 20);
      await press("Rename");
      await fill("Name", "Front desk");
      await rename.getByRole("button", { name: "Rename" }).click();
      await rename.getByText("This does not stop phones or calls.").waitFor();
      // For whoever comes only now. The words are the server's.
      const other = await context.newPage();
      const answer = await other.goto(SITE);
      await other.close();
      assert.equal(answer?.status(), 503);
      const headers = answer.headers();
      assert.match(headers["retry-after"], /^\d+$/);
      assert.match(headers["content-type"], /^text\/plain;/);
      assert.match(headers["content-security-policy"], /^default-src 'none'; /);
    } finally {
      inTrial("rm", "-f", "/trial/trial");
    }
    await isGone(LAST, 20);
    isShut = false;
    await press("Cancel");
    // Nobody was signed out, and nothing was changed.
    await page.reload();
    await title("101 Reception");
  });

  await step("a message plays", async () => {
    const mailbox = "/api/v1/extensions/101/voicemail";
    const message = {
      id: "ab".repeat(16),
      left_at: "2026-01-31T09:30:00Z",
      seconds: 2,
      from: { number: "0299990000", name: null },
      heard: false,
      delete_on: "2026-05-01",
    };
    const json = { ...(await answerOf(mailbox)), can_play: true, messages: [message] };
    await page.route(`**${mailbox}`, (route) => route.fulfill({ json }));
    await page.route("**/api/v1/voicemail/*/audio", (route) =>
      route.fulfill({ contentType: "audio/wav", body: recording(message.seconds) }),
    );
    await page.reload();
    await page.getByRole("button", { name: /^Play the message from 0299990000,/ }).click();
    const played = () => page.evaluate(() => document.querySelector("audio")?.currentTime ?? 0);
    for (let tries = 0; (await played()) < 1; tries += 1) {
      assert.ok(tries < 100, `it has played for ${await played()} s`);
      await page.waitForTimeout(SECOND / 10);
    }
    await button("Mark as heard").waitFor();
    await page.unrouteAll({ behavior: "wait" });
    await page.reload();
    await title("101 Reception");
  });

  await step("a link from an email leaves no key behind", async () => {
    const link = `${SITE}/voicemail`;
    const address = () => page.evaluate(() => location.href);
    await page.goto(`${link}#key=${"ab".repeat(32)}`);
    await title("This link does not work any more");
    assert.equal(await address(), link);
    await page.goBack();
    await title("101 Reception");
    await page.goForward();
    await title("Open the link in the email again");
    assert.equal(await address(), link);
  });

  await step("the page Activity shows only the calls to emergency numbers", async () => {
    await page.goto(`${SITE}/activity`);
    await title("Activity");
    await sees("added extension");
    // The server has to know what this asks for, and here nobody has called one.
    await page.getByLabel("Show only calls to emergency numbers").check();
    await sees("There is no entry about a call to an emergency number.");
    assert.equal(await page.getByText("added extension").count(), 0);
  });

  await step("four notices on a narrow phone, light and dark", async () => {
    const height = 740;
    await page.setViewportSize({ width: 360, height });
    const real = await answerOf("/api/v1/status");
    const warnings = [
      "The engine is short of memory. It refuses new calls, but not those for help.",
    ];
    const json = {
      ...real,
      engine_status: { ...real.engine_status, warnings },
      journal: "failing",
      mail: "failing",
    };
    await page.route("**/api/v1/status", (route) => route.fulfill({ json }));
    for (const colorScheme of ["light", "dark"]) {
      await page.emulateMedia({ colorScheme });
      await page.goto(SITE);
      await title("Extensions");
      await sees(IPHONES);
      assert.equal((await notices()).length, 4, String(await notices()));
      // With others, the lines break elsewhere.
      await page.evaluate(async () => void (await document.fonts.ready));
      const [band, masthead, notice, words] = await page.evaluate(() =>
        ["aside.no-line", ".masthead", ".notice h2", "h1"].map((selector) => {
          const { top, bottom } = document.querySelector(selector).getBoundingClientRect();
          return { top: Math.round(top), bottom: Math.round(bottom) };
        }),
      );
      const places = JSON.stringify({ band, masthead, notice, words });
      assert.ok(band.bottom <= height / 4, `the band takes more than a quarter: ${places}`);
      assert.ok(masthead.top >= band.bottom && notice.top >= masthead.bottom, places);
      assert.ok(words.bottom <= height, `the title of the page is not to be seen: ${places}`);
      const heights = await page
        .locator(".notice summary")
        .evaluateAll((all) => all.map((one) => one.getBoundingClientRect().height));
      assert.ok(Math.min(...heights) >= 44, `too low for a finger: ${heights}`);
      await page.screenshot({ path: `${PICTURES}notices-at-first-${colorScheme}.png` });
      await fits(`notices-${colorScheme}`);
      console.log(`   In ${colorScheme}, the page itself begins at ${words.top} of ${height}.`);
      await page.setViewportSize({ width: 1280, height });
      await fits(`notices-wide-${colorScheme}`);
      await page.setViewportSize({ width: 360, height });
    }
    const states = () =>
      page.locator(".notice details").evaluateAll((all) => all.map((one) => one.open));
    // What the engine warns of is the first one, and cannot fold.
    assert.deepEqual(await states(), [false, false, false]);
    await page.getByText("Email from the server may not arrive").click();
    await sees("The server tries an email again for up to 24 hours.");
    await nextLook();
    assert.deepEqual(await states(), [false, false, true]);
    await page.unrouteAll({ behavior: "wait" });
  });

  await step("a narrow screen, light and dark", async () => {
    await page.setViewportSize({ width: 360, height: 740 });
    const open = async (path, words, name) => {
      await page.goto(`${SITE}${path}`);
      await sees(words);
      await fits(name);
    };
    for (const colorScheme of ["light", "dark"]) {
      await page.emulateMedia({ colorScheme });
      await open("/", "Reception", `extensions-${colorScheme}`);
      await open("/extensions/101", "Anna's iPhone", `extension-${colorScheme}`);
      await press("Add a desk phone");
      await sees("The call engine is ready for this phone.");
      await press("Copy password");
      await sees("It is in the clipboard at least until something else is copied.");
      await fits(`password-${colorScheme}`);
      await press("I have entered or saved them");
      await open("/groups", "A call to a group rings everybody", `groups-${colorScheme}`);
      await open("/lines", "A line leads to a phone provider.", `lines-${colorScheme}`);
      await open("/numbers", "People outside call you at these numbers.", `numbers-${colorScheme}`);
      await open("/hours", "They say when somebody is there.", `hours-${colorScheme}`);
      await open("/offices", "The office that a phone is in decides", `offices-${colorScheme}`);
      await open("/emergency", "Never try it by calling 000.", `emergency-${colorScheme}`);
      await open("/systems", "No other system is connected", `systems-${colorScheme}`);
      await open("/activity", "added extension", `activity-${colorScheme}`);
      await open("/account", "Invite another person", `account-${colorScheme}`);
      await open("/pair", "Pair this phone in the app", `pair-${colorScheme}`);
      await open("/voicemail", "Open the link in the email again", `link-${colorScheme}`);
    }
    // The longest name that there can be, as one word.
    await page.goto(`${SITE}/extensions/101`);
    await press("Rename");
    await fill("Name", "W".repeat(40));
    await dialog("Rename extension 101").getByRole("button", { name: "Rename" }).click();
    await sees("Extension 101 is now called");
    await page.evaluate(() => scrollTo(0, 0));
    await fits("long-name");
    await page.goto(SITE);
    await press("Sign out");
    await sees("You are signed out.");
    for (const colorScheme of ["light", "dark"]) {
      await page.emulateMedia({ colorScheme });
      await fits(`sign-in-${colorScheme}`);
      await open("/setup", "Setup code", `setup-${colorScheme}`);
      await open("/", "I cannot sign in", `sign-in-again-${colorScheme}`);
    }
  });

  await step("what is shown once is covered after a sign-out, and can go unseen", async () => {
    await fill("Name", "anna");
    await fill("Password", PASSWORD);
    await fill(TOTP, digits(secret));
    await press("Sign in");
    await title("Extensions");
    await page.goto(`${SITE}/extensions/101`);
    await press("Add a desk phone");
    await sees("The password is shown once.");
    const password = await page.getByLabel("Password", { exact: true }).innerText();
    // From here on, the page hears that nobody is signed in any more.
    REFUSED.push(/^GET .*\/status: 401$/);
    // As another tab does it.
    const status = await page.evaluate(async () => {
      const headers = { "Content-Type": "application/json" };
      return (await fetch("/api/v1/session", { method: "DELETE", headers })).status;
    });
    assert.equal(status, 204);
    await sees("This is covered because", 20);
    assert.ok(!(await page.content()).includes(password), "the password is not in the page");
    await fits("covered");
    await stays("Set up a desk phone for 101");
    // The second click of the two comes to the question, and must not answer it.
    await button("Remove it without showing it").dblclick({ position: { x: 4, y: 20 } });
    await dialog("Remove this without showing it?").waitFor();
    await fits("removing");
    await press("Remove it for good");
    await page.getByRole("dialog").waitFor({ state: "hidden" });
    await hasFocus("Sign in");
  });
}

try {
  await run();
} catch (error) {
  console.error(error, complaints);
  await page.screenshot({ path: `${PICTURES}failed.png` }).catch(() => {});
  process.exitCode = 1;
} finally {
  await browser.close();
}
