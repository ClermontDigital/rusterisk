// What people see of the state of the phone system, with answers that a real server gave.

import assert from "node:assert/strict";
import { test } from "node:test";

import type { Status } from "../src/api.ts";
import { isUnderstood } from "../src/engine.ts";
import { notices } from "../src/notices.ts";
import { REAL } from "./answers.ts";
import { ANNA, FINE, focusOn, open, Refused, server, until, words } from "./page.ts";

type Name = keyof (typeof REAL)["GET status"];

const real = (name: Name) => REAL["GET status"][name] as Status;

const EXPECTED: Record<Name, { ids: string[]; says: string[] }> = {
  fine: { ids: [], says: [] },
  unreachable: {
    ids: ["engine", "pending"],
    says: ["Calls may not work", "Changes are waiting since"],
  },
  previous: {
    ids: ["still-signed-in", "set-aside"],
    says: [
      "A phone that was removed can still make calls",
      `Extension 102: the phone ${real("previous").removed_phones?.[0]?.username}`,
      "The last change does not work",
      "one that was removed last may work again",
    ],
  },
  emergency_only: { ids: ["set-aside"], says: ["No phone works", "no phone is signed in"] },
  left_out: {
    ids: ["problems"],
    says: ["Extension 103 does not work as it should", "This engine does not like it."],
  },
};

for (const name of Object.keys(EXPECTED) as Name[]) {
  const { ids, says } = EXPECTED[name];
  test(`the pages show what the server says when it is "${name}"`, async () => {
    const status = real(name);
    assert.ok(isUnderstood(status));
    assert.deepEqual(
      notices(status, true, [], new Set()).map(({ id }) => id),
      ids,
    );
    const page = open("/", server({ "GET status": () => status }));
    await page.sees("Reception");
    for (const text of says) await page.sees(text);
    // No line is set up, and that is said first whatever else there is.
    const first = words(document.body).replace(/^Skip to the page/, "");
    assert.ok(first.startsWith("These phones cannot call emergency services."), first);
    assert.equal(page.has("Try again"), status.set_aside !== null);
  });
}

test("the pages can show every real answer", async () => {
  const answers = server({
    "GET extensions": () => REAL["GET extensions"],
    "GET extensions/101/voicemail": () => REAL["GET extensions/101/voicemail"],
    "GET audit": () => REAL["GET audit"],
    // It would have ended long ago.
    "GET session": () => ({ ...REAL["GET session"], expires_at: ANNA.expires_at }),
    "GET accounts": () => REAL["GET accounts"],
    "POST extensions/101/devices": () => REAL["POST extensions/101/devices"],
  });
  const list = open("/", answers);
  await list.sees("Reception");
  const extension = open("/extensions/101", answers);
  await extension.sees("Sam’s iPhone");
  await extension.sees("0299990000");
  const activity = open("/activity", answers);
  await activity.sees("added extension 101 with the desk phone");
  const account = open("/account", answers);
  await account.sees("anna");
});

test("someone can have the last change tried again", async () => {
  let status = real("previous");
  let answer: unknown = new Refused(503, "database_error");
  const page = open(
    "/",
    server({ "GET status": () => status, "POST engine/try-again": () => answer }),
  );
  await page.click("Try again");
  await page.sees("The server says database_error.");

  answer = { applied: false };
  await page.click("Try again");
  await page.sees("The call engine does not use the change yet");
  assert.ok(page.has("Try again"));
  assert.ok(!page.says("The call engine uses the last change now."));

  answer = { applied: true };
  status = FINE;
  await page.click("Try again");
  await page.sees("The call engine uses the last change now.");
  await until("the notice is gone", () => !page.says("The last change does not work"));
  await focusOn("H1");
  assert.equal(page.changes.filter((change) => change === "POST engine/try-again").length, 3);
});

test("only a phone line that answers takes the first warning away", async () => {
  const says = async (emergency: Status["emergency"], text: string) => {
    const page = open("/", server({ "GET status": () => ({ ...FINE, emergency }) }));
    await page.sees("Reception");
    await page.sees(text);
  };
  const isThere = () => document.querySelector(".no-line") !== null;
  await says([{ office: 1, state: "no_line_answers" }], "because no phone line answers.");
  await says(null, "These phones cannot call emergency services.");
  await says([], "These phones cannot call emergency services.");
  const one = { office: 1, state: "line_answers" } as const;
  await says([one, { office: 2, state: "no_route" }], "The phones of office 2 cannot call");
  await says([one, { office: 2, state: "other_office" }], "help to the wrong address");
  assert.ok(!isThere());
  await says([one], "Reception");
  await until("the warning is gone", () => !isThere());
});
