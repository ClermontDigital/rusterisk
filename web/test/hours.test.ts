// The hours at which somebody is there, and where calls to a number go at all other times.

import assert from "node:assert/strict";
import { test } from "node:test";

import {
  ApiError,
  type AuditEntry,
  type DayName,
  type Hours,
  type HoursPlan,
  type OurNumber,
} from "../src/api.ts";
import { describe } from "../src/audit.ts";
import { explain } from "../src/errors.ts";
import { REAL } from "./answers.ts";
import { LINE, list } from "./line.ts";
import { hurry, open, RECEPTION, Refused, type Server, server, until, words } from "./page.ts";

const KITCHEN = { ...RECEPTION, number: "102", name: "Kitchen", devices: [] };
const WORK: DayName[] = ["monday", "tuesday", "wednesday", "thursday", "friday"];
const OFFICE: Hours = {
  id: 4,
  name: "Office",
  zone: null,
  week: WORK.map((day) => ({ day, from: "08:30", to: "17:00" })),
  special: [],
  version: "read-1",
  is_open: true,
};
const SHOP: Hours = {
  ...OFFICE,
  id: 5,
  name: "Shop",
  zone: "Australia/Perth",
  special: [
    { date: "2120-12-25", name: "Christmas Day", open: [] },
    { date: "2020-01-01", name: null, open: [{ from: "09:00", to: "12:00" }] },
  ],
  is_open: false,
};
const MAIN: OurNumber = {
  number: "+61755501234",
  name: null,
  line: 7,
  is_main: true,
  target: { kind: "extension", extension: "101" },
  when_closed: { hours: 4, target: { kind: "extension", extension: "102" } },
};
const OTHER: OurNumber = { ...MAIN, number: "+61755501235", is_main: false, when_closed: null };

function site(hours: Hours[], more: Server = {}): Server {
  return server({
    "GET extensions": () => [RECEPTION, KITCHEN],
    "GET lines": () => list(LINE),
    "GET numbers": () => [MAIN, OTHER],
    "GET hours": () => ({ zone: "Australia/Brisbane", items: hours }),
    ...more,
  });
}

test("the first hours begin with what most offices have", async () => {
  const items: Hours[] = [];
  let sent: HoursPlan | null = null;
  const page = open(
    "/hours",
    site(items, {
      "POST hours": (body) => {
        sent = body as unknown as HoursPlan;
        items.push({ ...sent, id: 4, version: "read-1", is_open: true });
        return { id: 4, applied: true };
      },
    }),
  );
  await page.sees("Add the first hours");
  await page.click("Add hours");
  assert.equal(page.field("Monday").value, "9:00 am to 5:00 pm");
  page.type("Name", " Office ");
  page.type("Monday", "8:30 am to 12 pm, 1 pm to 5 pm");
  await page.click("Same as Monday until Friday");
  page.type("Saturday", "9am-noon");
  await page.sees(
    "Open Monday to Friday 8:30 am to 12:00 pm and 1:00 pm to 5:00 pm; Saturday 9:00 am to 12:00 " +
      "pm. Closed on Sunday.",
  );
  page.choose("Whose clocks count", "Perth");
  await page.click("Add hours");
  await page.sees("The hours Office were added.");
  const both = [
    { from: "08:30", to: "12:00" },
    { from: "13:00", to: "17:00" },
  ];
  const week = WORK.flatMap((day) => both.map((opening) => ({ day, ...opening })));
  assert.deepEqual(sent, {
    name: "Office",
    zone: "Australia/Perth",
    week: [...week, { day: "saturday", from: "09:00", to: "12:00" }],
    special: [],
  });
  await page.sees("Open now.");
});

test("each row says when it is open, whose clocks count and which numbers go by it", async () => {
  const page = open("/hours", site([SHOP, OFFICE]));
  await page.sees("07 5550 1234 goes by them.");
  const [office = "", shop = ""] = [...document.querySelectorAll(".rows li")].map(words);
  const week = "Open Monday to Friday 8:30 am to 5:00 pm. Closed on Saturday and Sunday.";
  assert.ok(office.startsWith(`OfficeOpen now. ${week}07`), office);
  assert.ok(shop.startsWith(`ShopClosed now. ${week}The clocks in Perth count.`), shop);
  assert.match(shop, /2120, Christmas Day: closed\.No number goes by them yet\./);
  assert.ok(!shop.includes("2020"), "that day is over");
});

test("a time that nobody can read stands at its day, and nothing is sent", async () => {
  const page = open("/hours", site([OFFICE]));
  await page.click("Change the hours Office");
  page.type("Tuesday", "9 to 5");
  await page.click("Change hours");
  await page.sees('"9 to 5" is not a time that this page can read.');
  assert.equal(document.activeElement, page.field("Tuesday"));
  page.type("Tuesday", "10 pm to 2 am");
  await page.click("Change hours");
  await page.sees('"10 pm to 2 am" ends before it begins.');
  page.type("Tuesday", "9 am to 1 pm, 12 pm to 5 pm");
  await page.click("Change hours");
  await page.sees('"12 pm to 5 pm" is open at a time that is in there already.');
  assert.deepEqual(page.changes, []);
});

test("a change keeps what the form does not show", async () => {
  let sent: unknown;
  const own = { ...SHOP, zone: "Australia/Broken_Hill" };
  const change = (body: unknown) => {
    sent = body;
    return { applied: false, version: "saved-1" };
  };
  const page = open("/hours", site([own], { "PUT hours/5": change }));
  await page.click("Change the hours Shop");
  const clocks = [...page.list("Whose clocks count").options].map(words);
  assert.equal(clocks[0], "Those of this phone system: Brisbane");
  assert.equal(clocks[1], "Australia/Broken_Hill");
  page.type("Name", "Workshop");
  page.type("Friday", "");
  await page.click("Change hours");
  await page.sees("The hours Workshop were changed. ");
  assert.deepEqual(sent, {
    name: "Workshop",
    zone: "Australia/Broken_Hill",
    week: OFFICE.week.slice(0, 4),
    special: SHOP.special,
    version: "read-1",
  });
});

test("days that differ are added one after the other, and go again", async () => {
  const sent: (HoursPlan & { version: string })[] = [];
  let items = [SHOP];
  const page = open(
    "/hours",
    site([], {
      "GET hours": () => ({ zone: "Australia/Brisbane", items }),
      "PUT hours/5": (body) => {
        const plan = body as unknown as HoursPlan & { version: string };
        sent.push(plan);
        const dates = plan.special.map(({ date }) => date);
        if (new Set(dates).size < dates.length) {
          return new Refused(400, "day_twice", null, { field: "special", at: 2 });
        }
        const version = `saved-${sent.length}`;
        items = [{ ...SHOP, ...plan, version }];
        return { applied: true, version };
      },
    }),
  );
  await page.click("Days that differ in the hours Shop");
  page.type("Date", "2120-12-25");
  await page.click("Add day");
  await page.sees("This day is in there already.");
  page.type("Date", "2120-12-24");
  page.type("Name", "Christmas Eve");
  page.type("When somebody is there", "9 to 12");
  await page.click("Add day");
  await page.sees('"9 to 12" is not a time that this page can read.');
  page.type("When somebody is there", "9 am to 12 pm");
  await page.click("Add day");
  await page.sees("was added.");
  assert.equal(page.field("Date").value, "");
  const eve = {
    date: "2120-12-24",
    name: "Christmas Eve",
    open: [{ from: "09:00", to: "12:00" }],
  };
  assert.deepEqual(sent.at(-1), {
    name: "Shop",
    zone: "Australia/Perth",
    week: SHOP.week,
    special: [...SHOP.special, eve],
    version: "read-1",
  });
  await page.click("Choose those that are over");
  await page.click("Remove the chosen day");
  await page.sees("was removed.");
  assert.deepEqual(sent.at(-1)?.special, [SHOP.special[0], eve]);
  // Each change says which hours it has read: those of the answer before.
  assert.equal(sent.at(-1)?.version, "saved-2");
  await until("nothing is over", () => !page.has("Choose those that are over"));
  await page.click("Close");
  await page.sees("Christmas Eve: 9:00 am to 12:00 pm.");
});

test("hours that a number needs stay, and the page says which number", async () => {
  const used_by = [{ kind: "number", id: "+61755501234", name: "", why: "hours" }];
  let items = [OFFICE];
  let answer: unknown = new Refused(409, "in_use", null, { used_by, more: 0 });
  const page = open(
    "/hours",
    site([], {
      "GET hours": () => ({ zone: "Australia/Brisbane", items }),
      "DELETE hours/4": () => answer,
    }),
  );
  await page.click("Remove the hours Office");
  await page.click("Remove hours");
  await page.sees(
    "The hours Office were NOT removed. This is still needed: calls to 07 5550 1234 go by them.",
  );
  items = [];
  answer = { applied: true };
  await page.click("Remove hours");
  await page.sees("The hours Office were removed.");
  await page.sees("Add the first hours");
});

/** Every change is refused until there is a confirmation. */
function changing(sent: unknown[]): Server {
  const change = (body: Record<string, unknown>) => {
    sent.push(body);
    const isSure = "confirm" in body;
    return isSure ? { applied: true, lines: "used" } : new Refused(403, "confirm_needed");
  };
  return { "PATCH numbers": change, "POST numbers": change };
}

test("a number says where calls go while nobody is there, and that can be changed", async () => {
  const sent: unknown[] = [];
  const page = open("/numbers", site([OFFICE, SHOP], changing(sent)));
  await page.sees("Outside the hours Office, they go to 102 Kitchen.");
  await page.click("Change 07\u00a05550\u00a01235");
  assert.equal(page.list("While you are closed").value, "");
  page.choose("While you are closed", "Somewhere else outside the hours Shop");
  page.choose("Where they go then", "Voicemail of 101 Reception");
  await page.click("Change");
  await page.sees("outside the hours Shop they go straight to the voicemail of 101 Reception");
  await page.confirm();
  await page.click("Change");
  await page.sees("07 5550 1235 was changed.");
  const when_closed = { hours: 5, target: { kind: "messages", extension: "101" } };
  assert.deepEqual(sent[0], { numbers: ["+61755501235"], when_closed });

  sent.length = 0;
  await page.click("Change 07\u00a05550\u00a01234");
  assert.equal(page.list("Where they go then").value, "extension 102");
  page.choose("While you are closed", "Calls go the same way");
  await page.click("Change");
  await page.sees("the same way");
  assert.deepEqual(sent, [{ numbers: ["+61755501234"], when_closed: null }]);
});

test("numbers that differ keep what each has until somebody chooses", async () => {
  const sent: unknown[] = [];
  const page = open("/numbers", site([OFFICE], changing(sent)));
  await page.click("Choose several");
  await page.click("Choose all that are shown");
  await page.click("Change");
  const list = page.list("While you are closed");
  assert.equal(words(list.selectedOptions[0]), "As it is now");
  page.choose("Where calls to them go", "102 Kitchen");
  await page.click("Change");
  await until("it is sent", () => sent.length === 1);
  assert.deepEqual(sent[0], {
    numbers: ["+61755501234", "+61755501235"],
    target: { kind: "extension", extension: "102" },
  });
});

test("new numbers can go by hours at once", async () => {
  const sent: unknown[] = [];
  const page = open("/numbers", site([OFFICE], changing(sent)));
  await page.click("Add numbers");
  page.type("Numbers", "07 5550 1240");
  page.choose("Where calls to them go", "101 Reception");
  page.choose("While you are closed", "Somewhere else outside the hours Office");
  page.choose("Where they go then", "102 Kitchen");
  await page.click("Add numbers");
  await until("it is sent", () => sent.length === 1);
  const [target, then] = ["101", "102"].map((extension) => ({ kind: "extension", extension }));
  const when_closed = { hours: 4, target: then };
  assert.deepEqual(sent[0], {
    line: 7,
    numbers: [{ number: "07 5550 1240", name: null, target, when_closed }],
  });
});

test("without hours, the form for a number says where they are made", async () => {
  const page = open("/numbers", site([]));
  await page.click("Change 07\u00a05550\u00a01235");
  await page.sees("To send calls somewhere else while you are closed, add opening hours first.");
});

test("a day that was added is not lost with the next one when the list cannot be read again", async () => {
  const sent: (HoursPlan & { version: string })[] = [];
  let reads = 0;
  const page = open(
    "/hours",
    site([], {
      "GET hours": () => {
        reads += 1;
        if (reads > 1) return new Refused(503, "database_held", null, {});
        return { zone: "Australia/Brisbane", items: [SHOP] };
      },
      "PUT hours/5": (body) => {
        sent.push(body as unknown as HoursPlan & { version: string });
        return { applied: true, version: `saved-${sent.length}` };
      },
    }),
  );
  await page.click("Days that differ in the hours Shop");
  for (const date of ["2120-12-24", "2120-12-26"]) {
    page.type("Date", date);
    await page.click("Add day");
    await until("it is in the list", () => page.field("Date").value === "");
  }
  assert.ok(reads > 1, "the list was asked for again");
  const dates = sent.map(({ special }) => special.map(({ date }) => date));
  const before = SHOP.special.map(({ date }) => date);
  assert.deepEqual(dates, [
    [...before, "2120-12-24"],
    [...before, "2120-12-24", "2120-12-26"],
  ]);
  assert.deepEqual(
    sent.map(({ version }) => version),
    ["read-1", "saved-1"],
  );
});

test("hours that somebody else has changed meanwhile are not written over", async () => {
  let items = [SHOP];
  const versions: string[] = [];
  const page = open(
    "/hours",
    site([], {
      "GET hours": () => ({ zone: "Australia/Brisbane", items }),
      "PUT hours/5": (body) => {
        versions.push((body as { version: string }).version);
        if (versions.length > 1) return { applied: true, version: "saved-1" };
        // In another window both days have just gone.
        items = [{ ...SHOP, special: [], version: "read-2" }];
        return new Refused(409, "changed_elsewhere", null, {});
      },
    }),
  );
  await page.click("Days that differ in the hours Shop");
  page.type("Date", "2120-12-24");
  await page.click("Add day");
  await page.sees("Somebody has changed these hours meanwhile, here or in another window.");
  // The dialog follows the list, and then the same change is one that has read the newest.
  await until("the days of before are gone", () => !page.has("Choose those that are over"));
  await page.click("Add day");
  await page.sees("was added.");
  assert.deepEqual(versions, ["read-1", "read-2"]);
});

test("a form that was filled before somebody else's change does not write over it", async () => {
  let items = [SHOP];
  const versions: string[] = [];
  const page = open(
    "/hours",
    site([], {
      "GET hours": () => ({ zone: "Australia/Brisbane", items }),
      "PUT hours/5": (body) => {
        versions.push((body as { version: string }).version);
        return new Refused(409, "changed_elsewhere", null, {});
      },
    }),
  );
  await page.click("Change the hours Shop");
  page.type("Friday", "");
  // In another window they get another name, and this page reads that when the person comes back.
  items = [{ ...SHOP, name: "Depot", version: "read-2" }];
  page.leave();
  page.comeBack();
  await page.sees("Depot");
  await page.click("Change hours");
  await page.sees("Somebody has changed these hours meanwhile, here or in another window.");
  assert.deepEqual(versions, ["read-1"]);
});

test("a page that stays open says closed once nobody is there any more", async (t) => {
  hurry(t);
  let isOpen = true;
  const page = open(
    "/hours",
    site([], {
      "GET hours": () => ({ zone: "Australia/Brisbane", items: [{ ...OFFICE, is_open: isOpen }] }),
    }),
  );
  await page.sees("Open now.");
  isOpen = false;
  await page.sees("Closed now.");
  page.close();
});

test("the pages read what the server really answers about hours", async () => {
  const page = open(
    "/hours",
    site([], {
      "GET hours": () => REAL["GET hours"],
      "GET numbers": () => REAL["GET numbers, one with hours"],
    }),
  );
  await page.sees("07 5550 1234 goes by them.");
  assert.ok(page.says("Open now."));

  const said = [];
  for (const { error } of REAL["errors about hours"]) {
    const { code, message, ...details } = error;
    const text = explain(new ApiError(code, message, 409, null, details));
    said.push(words({ textContent: text } as Element));
  }
  assert.deepEqual(said, [
    "Something else has this name already. Choose a different one.",
    "One of these times ends before it begins, or is in there twice. Enter it anew.",
    "This day is in there already. Remove it first if it has to change.",
    "Somebody has changed these hours meanwhile, here or in another window. Nothing was saved. " +
      "Look at them as they are now, and then make your change again.",
    "This is still needed: calls to 07 5550 1234 go by them. Change that first, then try again.",
  ]);

  const entries = REAL["audit entries of hours"] as AuditEntry[];
  const record = entries.map((entry) => {
    const { text, notes } = describe(entry);
    return words({ textContent: [text, ...notes].join(" ") } as Element);
  });
  assert.deepEqual(record, [
    "anna added the hours Office",
    "anna changed the hours Office",
    "anna changed 07 5550 1234 Where they go while closed: the same way, " +
      "now voicemail of extension 102, by the hours Office.",
    "anna removed the hours Office",
  ]);
});
