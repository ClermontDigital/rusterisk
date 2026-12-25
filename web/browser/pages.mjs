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

async function step(name, act) {
  const began = Date.now();
  await act();
  assert.deepEqual(complaints, [], `${name}: the browser complains`);
  const kept = await page.evaluate(() => localStorage.length + sessionStorage.length);
  assert.equal(kept, 0, `${name}: something is in the browser's storage`);
  console.log(`ok ${name}, ${((Date.now() - began) / SECOND).toFixed(1)} s`);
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
    const notices = () => page.locator(".notice h2").allInnerTexts();
    await sees("The server cannot wake iPhones yet", 20);
    const before = await notices();
    // The server finds that an engine goes back to something older when it has done so twice.
    compose("restart", "engine");
    compose("stop", "engine");
    await sees("Calls may not work", 25);
    compose("start", "engine");
    await isGone("Calls may not work", 25);
    // It uses every change again, so nothing is left to say about that.
    for (let tries = 0; String(await notices()) !== String(before); tries += 1) {
      assert.ok(tries < 50, `still there: ${await notices()}, and not only ${before}`);
      await page.waitForTimeout(SECOND / 2);
    }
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
