// The connections of other systems, where their pages are from, and what the page of an extension
// says about them.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Extension } from "../src/api.ts";
import type { Connection, PageOrigin } from "../src/system-api.ts";
import {
  NO_ANSWER,
  open,
  type Page,
  RECEPTION,
  Refused,
  type Server,
  server,
  until,
  words,
} from "./page.ts";

const WEBSITE: Connection = {
  id: 1,
  name: "Website",
  rights: ["people"],
  first_number: "200",
  last_number: "299",
  networks: ["203.0.113.20"],
  has_secret: true,
  extensions: 2,
  created_at: "2026-01-31T09:30:00Z",
  last_used_at: null,
};
const OLD: Connection = {
  ...WEBSITE,
  id: 2,
  name: "Bookings",
  rights: ["calls", "people"],
  first_number: null,
  last_number: null,
  networks: [],
  has_secret: false,
  extensions: 0,
};
const PAGES: PageOrigin = {
  origin: "https://office.example.com",
  created_at: "2026-01-31T09:30:00Z",
};
const SECRET = `rsk_${"a1".repeat(32)}`;
const [PHONE] = RECEPTION.devices;
assert.ok(PHONE);
const IN_BROWSER = { ...PHONE, username: "w7777", kind: "browser" as const };
const OWN: Extension = { ...RECEPTION, connection: 1 };

const site = (connections: Connection[], more: Server = {}): Server =>
  server({
    "GET connections": () => connections,
    "GET origins": () => [PAGES],
    ...more,
  });

type Bodies = Record<string, unknown>[];

/** Says that a confirmation is missing until it is there. */
const asking = (sent: Bodies, answer: unknown) => (body: Record<string, unknown>) => {
  sent.push(body);
  return "confirm" in body ? answer : new Refused(403, "confirm_needed");
};

async function confirm(page: Page, act: string): Promise<void> {
  await page.confirm();
  await page.click(act);
}

/** What was sent the second time, which has to be the same as the first time. */
function onlyOne([first, second, ...more]: Bodies): unknown {
  const { confirm: _, ...body } = second ?? {};
  assert.deepEqual(body, first);
  assert.deepEqual(more, []);
  return first;
}

const rows = () =>
  [...document.querySelectorAll("main ul.rows > li > div:first-child")].map((row) =>
    [...row.children].map(words),
  );

test("each connection says what it may do, and each address is there", async () => {
  const page = open("/systems", site([WEBSITE, OLD]));
  await page.sees("https://office.example.com");
  const [bookings, website, address] = rows();
  assert.deepEqual(bookings?.slice(0, 5), [
    "Bookings",
    "Its secret does not work any more, because the data of this server was brought back from " +
      "a copy. Make a new one, and enter it in the other system.",
    'It can add extensions for its people and let them call in a browser. It also has "calls", ' +
      "which opens nothing in this version.",
    "It can give out no numbers, so it has only the extensions that are handed over to it.",
    "No extension is its own.",
  ]);
  assert.equal(bookings?.[5], "Its requests can come from anywhere.");
  assert.deepEqual(website?.slice(0, 5), [
    "Website",
    "It can add extensions for its people and let them call in a browser.",
    "It can give out the numbers 200 to 299.",
    "2 extensions are its own.",
    "Its requests come only from 203.0.113.20.",
  ]);
  assert.match(website?.[5] ?? "", /^Added .+\. Never used\.$/);
  assert.equal(address?.[0], "https://office.example.com");
  assert.ok(page.has("Remove the connection Website"));
  assert.ok(page.has("Make a new secret for the connection Bookings"));
});

test("without any, the page says how to begin", async () => {
  const page = open("/systems", server());
  await page.sees("No other system is connected");
  assert.ok(page.says("There is no address yet."));
  assert.ok(page.has("Add connection"));
  assert.ok(page.has("Add an address of pages"));
});

test("a new connection is confirmed, and its secret is shown once", async () => {
  const sent: Bodies = [];
  const answer = asking(sent, { id: 3, secret: SECRET });
  const page = open("/systems", site([], { "POST connections": answer }));
  await page.click("Add connection");
  await until("the form", () => page.dialog());
  page.type("Name", " Website ");
  page.type("First number", "200");
  page.type("Last number", "299");
  page.type("Networks that its requests come from", "203.0.113.20\n203.0.113.21");
  await page.click("Add connection");
  await page.sees("Whoever has its secret can let the people of its extensions make and take");
  assert.ok(page.says("200 to 299"));
  assert.ok(page.says("203.0.113.20, 203.0.113.21"));
  assert.ok(!page.says(SECRET));
  await confirm(page, "Add connection");
  await page.sees(SECRET);
  assert.ok(page.says("The secret is shown once. If you lose it, make a new one."));
  assert.deepEqual(onlyOne(sent), {
    name: "Website",
    rights: ["people"],
    first_number: "200",
    last_number: "299",
    networks: ["203.0.113.20", "203.0.113.21"],
  });
  // Nothing but the button takes it away.
  page.escape();
  assert.ok(page.says(SECRET));
  await page.click("I have entered or saved it");
  await page.sees("The connection Website was added.");
  assert.ok(!page.says(SECRET));
});

test("a connection that fetches voicemail says so before it is confirmed, and names its networks", async () => {
  const sent: Bodies = [];
  const answer = asking(sent, { id: 3, secret: SECRET });
  const page = open("/systems", site([], { "POST connections": answer }));
  await page.click("Add connection");
  await until("the form", () => page.dialog());
  page.type("Name", "Website");
  assert.ok(page.says("Leave it empty if the address can change"));
  page.tick("Its people hear their voicemail there");
  await page.sees("The secret works only from these.");
  assert.ok(page.field("Networks that its requests come from").hasAttribute("required"));
  page.type("Networks that its requests come from", "203.0.113.20");
  await page.click("Add connection");
  await page.sees("They can also listen to the voicemail of those extensions,");
  await confirm(page, "Add connection");
  await page.sees(SECRET);
  assert.deepEqual(onlyOne(sent), {
    name: "Website",
    rights: ["people", "messages"],
    first_number: null,
    last_number: null,
    networks: ["203.0.113.20"],
  });
});

test("the list says which connection fetches voicemail, and the server's word about its networks is shown", async () => {
  const hears = { ...WEBSITE, rights: ["people", "messages"] };
  const refusal = new Refused(400, "messages_need_networks", null, { field: "networks" });
  const page = open("/systems", site([hears], { "POST connections": () => refusal }));
  await page.sees("https://office.example.com");
  const [website] = rows();
  assert.equal(
    website?.[1],
    "It can add extensions for its people and let them call in a browser. It can fetch the " +
      "voicemail of those people, so that they hear it there.",
  );
  await page.click("Add connection");
  await until("the form", () => page.dialog());
  page.type("Name", "Other");
  await page.click("Add connection");
  await page.sees("Enter the networks that its requests come from.");
  assert.equal(
    page.field("Networks that its requests come from").getAttribute("aria-invalid"),
    "true",
  );
});

test("what is wrong with a new connection shows at its field, before any code is typed", async () => {
  let refusal = new Refused(400, "invalid_network", null, { field: "networks" });
  const page = open("/systems", site([], { "POST connections": () => refusal }));
  await page.click("Add connection");
  await until("the form", () => page.dialog());
  page.type("Name", "Website");
  page.type("Networks that its requests come from", "office");
  await page.click("Add connection");
  await page.sees("One of these is not a network.");
  assert.equal(
    page.field("Networks that its requests come from").getAttribute("aria-invalid"),
    "true",
  );
  refusal = new Refused(400, "invalid_range", null, { field: "last_number" });
  page.type("First number", "200");
  await page.click("Add connection");
  await page.sees("Enter the first and the last number, or leave both empty.");
  assert.equal(page.field("Last number").getAttribute("aria-invalid"), "true");
  refusal = new Refused(409, "connection_exists", null, { field: "name" });
  await page.click("Add connection");
  await page.sees("Another connection has this name already.");
  assert.ok(!page.says("Show that it is you"));
});

test("a lost answer about a new connection says what to do about its secret", async () => {
  const lost = (body: Record<string, unknown>) =>
    "confirm" in body ? NO_ANSWER : new Refused(403, "confirm_needed");
  const page = open("/systems", site([], { "POST connections": lost }));
  await page.click("Add connection");
  await until("the form", () => page.dialog());
  page.type("Name", "Website");
  await page.click("Add connection");
  await page.sees("Show that it is you");
  await confirm(page, "Add connection");
  await page.sees("this page cannot tell whether the connection was added");
  assert.ok(page.says("nobody has seen its secret. Make a new secret for it."));
});

test("a new secret leaves the one before for a day, unless somebody may have it", async () => {
  const sent: Bodies = [];
  const answer = asking(sent, { secret: SECRET, applied: true });
  const page = open("/systems", site([WEBSITE], { "POST connections/1/secret": answer }));
  await page.click("Make a new secret for the connection Website");
  await page.sees("The secret that it has now goes on working for 24 hours");
  page.tick("Somebody may have the secret who should not have it");
  await page.sees("The secret that it has now stops working at once.");
  await page.click("Make a new secret");
  await page.sees("Show that it is you");
  assert.ok(page.says("Each page in a browser of its extensions is cut off"));
  await confirm(page, "Make a new secret");
  await page.sees(SECRET);
  assert.deepEqual(onlyOne(sent), { stolen: true });
  await page.click("I have entered or saved it");
  await page.sees("The connection Website has a new secret.");
});

test("removing a connection says what happens to its extensions", async () => {
  const page = open(
    "/systems",
    site([WEBSITE], { "DELETE connections/1": () => ({ applied: true }) }),
  );
  await page.click("Remove the connection Website");
  await page.sees("Its secret stops working at once");
  assert.ok(page.says("2 extensions are its own. They stay, with their numbers"));
  await page.click("Remove connection");
  await page.sees("The connection Website was removed.");
  assert.deepEqual(page.changes, ["DELETE connections/1"]);
});

test("an address of pages is added and removed with a confirmation", async () => {
  const sent: Bodies = [];
  const done = { applied: true };
  const page = open(
    "/systems",
    site([], { "POST origins": asking(sent, done), "DELETE origins": asking(sent, done) }),
  );
  await page.click("Add an address of pages");
  await until("the form", () => page.dialog());
  page.type("Address", " https://shop.example.com ");
  await page.click("Add address");
  await page.sees("Let pages from https://shop.example.com be phones?");
  await confirm(page, "Add address");
  await page.sees("Pages from https://shop.example.com can be phones now.");
  assert.deepEqual(onlyOne(sent.splice(0)), { origin: "https://shop.example.com" });

  await page.click("Remove the address https://office.example.com");
  await page.sees("No page from there can come in any more.");
  await page.click("Remove address");
  await page.sees("Show that it is you");
  await confirm(page, "Remove address");
  await page.sees("Pages from https://office.example.com cannot be phones any more.");
  assert.deepEqual(onlyOne(sent), { origin: "https://office.example.com" });
});

test("an address that is no address shows at its field", async () => {
  const refusal = new Refused(400, "invalid_origin", null, { field: "origin" });
  const page = open("/systems", site([], { "POST origins": () => refusal }));
  await page.click("Add an address of pages");
  await until("the form", () => page.dialog());
  page.type("Address", "office.example.com/phone");
  await page.click("Add address");
  await page.sees("Enter the address as it stands in the browser");
  assert.equal(page.field("Address").getAttribute("aria-invalid"), "true");
});

test("a site without other systems says nothing about them at an extension", async () => {
  const page = open("/extensions/101", server());
  await page.sees("When nobody answers");
  await page.sees("Calls to the outside");
  await new Promise((resolve) => setTimeout(resolve, 20));
  assert.ok(!page.says("Calls in a browser"));
  assert.ok(!page.says("other system"));
});

test("whoever hands an extension to a system that fetches voicemail reads that first", async () => {
  const hears = { ...WEBSITE, rights: ["people", "messages"] };
  const answer = asking([], { applied: true });
  const page = open(
    "/extensions/101",
    site([hears, OLD], {
      "GET extensions": () => [RECEPTION],
      "PUT extensions/101/connection": (body) => answer(body),
    }),
  );
  await page.sees("This extension belongs to no other system.");
  await page.click("Hand it over to another system");
  await until("the form", () => page.dialog());
  assert.ok(!page.says("fetch the voicemail"));
  page.choose("Connection", "Website");
  await page.sees("That system can then fetch the voicemail of 101, so say so to its person.");
  await page.click("Hand it over");
  await page.sees("Hand 101 over to the connection Website?");
  assert.ok(page.says("They can also fetch the voicemail of 101: the messages that are there now"));
});

test("an extension is handed over with a confirmation", async () => {
  const sent: Bodies = [];
  let extension = RECEPTION;
  const answer = asking(sent, { applied: true });
  const page = open(
    "/extensions/101",
    site([WEBSITE, OLD], {
      "GET extensions": () => [extension],
      "PUT extensions/101/connection": (body) => {
        if ("confirm" in body) extension = OWN;
        return answer(body);
      },
    }),
  );
  await page.sees("This extension belongs to no other system.");
  assert.ok(page.says("Nobody has said that its person calls with a page in a browser."));
  assert.ok(!page.has("Let its person call in a browser"));
  await page.click("Hand it over to another system");
  await until("the form", () => page.dialog());
  page.choose("Connection", "Website");
  await page.click("Hand it over");
  await page.sees("Hand 101 over to the connection Website?");
  assert.ok(page.says("Whoever has the secret of that connection can then let somebody make"));
  assert.ok(!page.says("fetch the voicemail"));
  await confirm(page, "Hand it over");
  await page.sees("Extension 101 belongs to the connection Website now.");
  assert.deepEqual(onlyOne(sent), { connection: 1 });
  await page.sees("This extension belongs to the connection Website.");
  assert.ok(page.has("Let its person call in a browser"));
  assert.ok(page.has("Take it back"));
});

test("its person is let in to call in a browser, and it is taken back without a code", async () => {
  const sent: Bodies = [];
  let extension = OWN;
  const page = open(
    "/extensions/101",
    site([WEBSITE], {
      "GET extensions": () => [extension],
      "PUT extensions/101/browser": (body) => {
        sent.push(body);
        extension = { ...OWN, devices: [PHONE, IN_BROWSER] };
        return { applied: true };
      },
      "PUT extensions/101/connection": (body) => {
        sent.push(body);
        extension = RECEPTION;
        return { applied: true };
      },
    }),
  );
  await page.click("Let its person call in a browser");
  await page.sees("The person of 101 can call with a page in a browser now.");
  await page.sees("Its person can call with a page in a browser.");
  assert.ok(page.says("Page in a browser"));
  assert.ok(!page.has("Let its person call in a browser"));
  await page.click("Take it back");
  await page.sees("It belongs to the connection Website now.");
  assert.ok(page.says("The page in a browser of 101 goes, and a call on it ends."));
  await page.click("Take it back");
  await page.sees("Extension 101 belongs to no other system any more.");
  assert.deepEqual(sent, [{}, { connection: null }]);
});

test("letting somebody call in a browser needs a confirmation where calls can cost money", async () => {
  const sent: Bodies = [];
  const answer = asking(sent, { applied: true });
  const page = open(
    "/extensions/101",
    site([WEBSITE], {
      "GET extensions": () => [OWN],
      "PUT extensions/101/browser": answer,
    }),
  );
  await page.click("Let its person call in a browser");
  await page.sees("Let the person of 101 call in a browser?");
  assert.ok(page.says("People outside can be called from 101, and that can cost money."));
  await confirm(page, "Let them call in a browser");
  await page.sees("The person of 101 can call with a page in a browser now.");
  assert.deepEqual(onlyOne(sent), {});
});
