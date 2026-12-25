import assert from "node:assert/strict";
import { test } from "node:test";

import { ApiError, type DayName, type Hours } from "./api.ts";
import {
  isOver,
  openingsIn,
  openingsText,
  specialWords,
  timeWords,
  today,
  weekIn,
  weekTexts,
  weekWords,
} from "./hours.ts";

const times = (text: string) =>
  openingsIn(text, "monday")
    .map(({ from, to }) => `${from}-${to}`)
    .join(" ");

/** The code and what it is about. */
function wrong(text: string): string {
  try {
    openingsIn(text, "monday");
  } catch (error) {
    assert.ok(error instanceof ApiError);
    assert.equal(error.details.field, "monday");
    return `${error.code} ${error.details.value}`;
  }
  return assert.fail(`"${text}" can be read`);
}

test("times can be typed as people write them", () => {
  for (const [text, expected] of [
    ["8:30 am to 5 pm", "08:30-17:00"],
    ["8.30am - 5pm", "08:30-17:00"],
    ["08:30-17:00", "08:30-17:00"],
    ["8:30 a.m. until 5 P.M.", "08:30-17:00"],
    ["9 am to 12 pm, 1 pm to 5 pm", "09:00-12:00 13:00-17:00"],
    ["1 pm to 5 pm and 9 am to noon", "09:00-12:00 13:00-17:00"],
    ["9 am \u2013 midday; 1 pm \u2013 5 pm", "09:00-12:00 13:00-17:00"],
    ["12 am to 6 am", "00:00-06:00"],
    ["midnight to 2 am", "00:00-02:00"],
    ["10 pm to midnight", "22:00-24:00"],
    ["22:00 to 24:00", "22:00-24:00"],
    ["22:00 to 00:00", "22:00-24:00"],
    ["all day", "00:00-24:00"],
    ["9 am to 12 pm, 12 pm to 5 pm", "09:00-12:00 12:00-17:00"],
    ["", ""],
    ["  ", ""],
    ["Closed", ""],
  ] as const) {
    assert.equal(times(text), expected, text);
  }
});

test("what can be meant in two ways is not guessed", () => {
  for (const [text, expected] of [
    ["9 to 5", "unread_times 9 to 5"],
    ["9 to 5 pm", "unread_times 9 to 5 pm"],
    ["8:30", "unread_times 8:30"],
    ["8 am to 9 am to 10 am", "unread_times 8 am to 9 am to 10 am"],
    ["13 pm to 14 pm", "unread_times 13 pm to 14 pm"],
    ["0 am to 5 am", "unread_times 0 am to 5 am"],
    ["08:60 to 17:00", "unread_times 08:60 to 17:00"],
    ["08:00 to 24:30", "unread_times 08:00 to 24:30"],
    ["08:00 to 25:00", "unread_times 08:00 to 25:00"],
    ["morning", "unread_times morning"],
    ["8:30 to 5:30", "ends_too_early 8:30 to 5:30"],
    ["10 pm to 2 am", "ends_too_early 10 pm to 2 am"],
    ["24:00 to 24:00", "ends_too_early 24:00 to 24:00"],
    ["8 am to 12 pm, 11 am to 5 pm", "open_twice 11 am to 5 pm"],
    [
      "1 am to 2 am, 3 am to 4 am, 5 am to 6 am, 7 am to 8 am",
      "too_many_openings 1 am to 2 am, 3 am to 4 am, 5 am to 6 am, 7 am to 8 am",
    ],
  ] as const) {
    assert.equal(wrong(text), expected);
  }
});

test("every time that is shown can be read again", () => {
  for (let minute = 0; minute < 24 * 60; minute += 1) {
    const two = (part: number) => String(part).padStart(2, "0");
    const from = `${two(Math.floor(minute / 60))}:${two(minute % 60)}`;
    const opening = { from, to: "24:00" };
    assert.deepEqual(openingsIn(openingsText([opening]), "monday"), [opening], from);
    if (minute === 0) continue;
    const other = { from: "00:00", to: from };
    assert.deepEqual(openingsIn(openingsText([other]), "monday"), [other], from);
  }
  assert.equal(timeWords("00:05"), "12:05 am");
  assert.equal(timeWords("12:00"), "12:00 pm");
});

const on = (days: DayName[], from: string, to: string): Hours["week"] =>
  days.map((day) => ({ day, from, to }));
const WORK: DayName[] = ["monday", "tuesday", "wednesday", "thursday", "friday"];
const ALL: DayName[] = [...WORK, "saturday", "sunday"];

test("a week is said in few words", () => {
  for (const [week, expected] of [
    [[], "Closed on every day of the week."],
    [on(ALL, "00:00", "24:00"), "Open every day, all day."],
    [
      on(WORK, "09:00", "17:00"),
      "Open Monday to Friday 9:00 am to 5:00 pm. Closed on Saturday and Sunday.",
    ],
    [
      [...on(WORK, "08:30", "17:00"), ...on(["saturday"], "09:00", "12:00")],
      "Open Monday to Friday 8:30 am to 5:00 pm; Saturday 9:00 am to 12:00 pm. Closed on Sunday.",
    ],
    [
      on(["wednesday"], "13:00", "17:00").concat(on(["wednesday"], "09:00", "12:00")),
      "Open Wednesday 9:00 am to 12:00 pm and 1:00 pm to 5:00 pm. " +
        "Closed on Monday, Tuesday and Thursday to Sunday.",
    ],
  ] as const) {
    assert.equal(weekWords([...week]), expected);
  }
});

test("a week stays the same through the form", () => {
  const week = [
    ...on(WORK, "08:30", "12:00"),
    ...on(["friday"], "13:00", "15:15"),
    ...on(["saturday"], "00:00", "24:00"),
  ];
  const inOrder = (all: Hours["week"]) => all.map((it) => JSON.stringify(it)).sort();
  assert.deepEqual(inOrder(weekIn(weekTexts(week))), inOrder(week));
  assert.equal(weekTexts(week).sunday, "");
});

test("a day that differs is named, and is over once it is another day there", () => {
  const day = { date: "2026-12-25", name: "Christmas Day", open: [] };
  assert.match(specialWords(day), /25.*2026.*Christmas Day.*: closed$/);
  const short = { ...day, name: null, open: [{ from: "09:00", to: "12:00" }] };
  assert.match(specialWords(short), /25.*2026: 9:00 am to 12:00 pm$/);
  // In Perth it is still the 25th, and in Sydney it is not.
  const night = Date.parse("2026-12-25T14:00:00Z");
  assert.equal(isOver(day, "Australia/Perth", night), false);
  assert.equal(isOver(day, "Australia/Sydney", night), true);
  assert.equal(today("Australia/Sydney", night), "2026-12-26");
  assert.match(today("Nowhere/Known", night), /^2026-12-2[56]$/);
});
