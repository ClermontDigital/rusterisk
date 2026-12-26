import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { test } from "node:test";

import { ApiError } from "./api.ts";
import { clockHint, explain, explainWith, isStillThere, waitAfter } from "./errors.ts";
import { explainLines } from "./line-errors.ts";
import { explainSystems } from "./systems.ts";

explainWith(explainLines);
explainWith(explainSystems);

const explained = (code: string, retryAfter: number | null = null) =>
  explain(new ApiError(code, "The server's own words.", 400, retryAfter));

/** Errors that a person cannot cause with these pages. */
const NOT_FOR_PEOPLE = [
  "method_not_allowed",
  "forbidden",
  "invalid_code",
  "call_not_found",
  "too_large",
  "no_such_part",
  "not_json",
  "bad_request",
  "invalid_device_name",
  "invalid_username",
  "invalid_id",
  "invalid_call_id",
  "invalid_key_hash",
  "invalid_full_number",
  "invalid_country",
  "invalid_digest",
  "invalid_sum",
  "invalid_model",
  "invalid_platform",
  "invalid_provider",
  "invalid_push_token",
  "invalid_environment",
  "invalid_query",
  "invalid_json",
  "invalid_body",
  "gui_off",
  "admin_token_ended",
  // Only the connection of another system gets these, and it does not read these pages.
  "invalid_rights",
  "secret_and_cookie",
  "no_right",
  "no_browser",
  "not_in_range",
  "engine_unreachable",
  "ticket_refused",
  "too_many_tickets",
];

test("every error that the server can give to these pages has words of its own", () => {
  const folders = ["server/src/api", "server/src/types", "crates/types/src"];
  const source = folders
    .map((folder) => new URL(`../../${folder}/`, import.meta.url))
    .flatMap((folder) => readdirSync(folder).map((file) => new URL(file, folder)))
    .concat(new URL("../../server/src/types.rs", import.meta.url))
    .filter((file) => file.pathname.endsWith(".rs"))
    .map((file) => readFileSync(file, "utf8"))
    .join("\n");
  const codes = [
    ...source.matchAll(/StatusCode::[A-Z_]+,\s*"([a-z_]+)"/g),
    ...source.matchAll(/\bcode: "([a-z_]+)"/g),
    ...source.matchAll(/StatusCode::[A-Z_]+ => \(\s*"([a-z_]+)",/g),
  ].map((match) => match[1] ?? "");
  assert.ok(codes.length > 25, `only ${codes.length} found`);
  const missing = codes.filter(
    (code) => !NOT_FOR_PEOPLE.includes(code) && explained(code).startsWith("The server's own"),
  );
  assert.deepEqual(missing, []);
});

test("an error that is newer than this page still says something", () => {
  assert.match(explained("brand_new"), /^The server's own words\. Load the page again/);
});

test("what is gone already is not said to be still there", () => {
  const refused = (code: string, status: number) => isStillThere(new ApiError(code, "", status));
  assert.ok(refused("sign_in_off", 503));
  assert.ok(refused("database_held", 503));
  assert.ok(refused("update_on_trial", 503));
  assert.ok(refused("data_waits", 503));
  assert.ok(!refused("not_found", 404));
  assert.ok(!refused("message_not_found", 404));
});

test("while the pages are shut, nothing says that phones or calls work", () => {
  for (const code of ["update_on_trial", "data_waits"]) {
    assert.match(explained(code), /^Nothing was changed\. .* This does not stop /);
    assert.doesNotMatch(explained(code), /carry on|phones do|work/);
  }
});

test("a fault in the page is not blamed on the person", () => {
  assert.match(explain(new TypeError("x is undefined")), /^This page has a fault/);
});

test("too many tries say how long to wait", () => {
  assert.match(explained("too_many_attempts", 14), /Wait 14 seconds/);
  assert.match(explained("too_many_attempts"), /Wait 60 seconds/);
  assert.equal(waitAfter(new ApiError("too_many_attempts", "", 429, 14)), 14_000);
  assert.equal(waitAfter(new ApiError("wrong_code", "")), 0);
});

test("a held database stops nobody from trying again at once", () => {
  assert.equal(waitAfter(new ApiError("database_held", "", 503, 60)), 0);
  assert.match(
    explained("database_held", 60),
    /Nothing was changed, and this does not affect calls\. Try again in a minute\./,
  );
});

test("a wrong clock is mentioned only when it is wrong enough to matter", () => {
  assert.equal(clockHint(20_000), "");
  assert.match(clockHint(-180_000), /3 minutes apart|180 seconds apart/);
});
