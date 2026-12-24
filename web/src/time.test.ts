import assert from "node:assert/strict";
import { test } from "node:test";

import { calendarDay, clockTime, day, duration, playingTime, shortTime, timeLeft } from "./time.ts";

test("durations are never less than they are", () => {
  assert.equal(duration(0), "1 second");
  assert.equal(duration(1_001), "2 seconds");
  assert.equal(duration(60_000), "60 seconds");
  assert.equal(duration(120_000), "2 minutes");
  assert.equal(duration(121_000), "3 minutes");
  assert.equal(duration(3 * 3_600_000), "3 hours");
});

test("time left counts down and ends", () => {
  const now = Date.parse("2026-01-31T09:20:00Z");
  assert.equal(timeLeft("2026-01-31T09:30:00Z", now), "10:00");
  assert.equal(timeLeft("2026-01-31T09:20:05Z", now), "0:05");
  assert.equal(timeLeft("2026-01-31T09:20:00Z", now), null);
  assert.equal(timeLeft("2026-01-31T09:10:00Z", now), null);
  assert.equal(timeLeft("not a time", now), null);
});

test("a time that is not near has its date", () => {
  const near = new Date(Date.now() - 3_600_000).toISOString();
  assert.equal(shortTime(near), clockTime(near));
  assert.match(shortTime("2026-01-31T09:30:00Z", "UTC"), /31.*9:30/);
});

test("days are those of the calendar, not of 24 hours", () => {
  const at = (day: number, hour: number) => new Date(2026, 0, day, hour).getTime();
  const iso = (time: number) => new Date(time).toISOString();
  assert.equal(day(iso(at(31, 0)), at(31, 23)), "Today");
  assert.equal(day(iso(at(30, 23)), at(31, 1)), "Yesterday");
  assert.match(day(iso(at(29, 23)), at(31, 1)), /2026/);
});

test("a day without a time stays the same day in every time zone", () => {
  assert.match(calendarDay("2027-03-24"), /24/);
  assert.match(calendarDay("2027-03-01"), /March/);
});

test("the length of a recording is in minutes and seconds", () => {
  assert.equal(playingTime(42), "42 seconds");
  assert.equal(playingTime(61), "1 minute 1 second");
  assert.equal(playingTime(120), "2 minutes");
  assert.equal(playingTime(0.4), "1 second");
});
