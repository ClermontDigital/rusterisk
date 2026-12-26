// When somebody is there: what people type, and how the pages say it.

import { ApiError, type DayName, type Hours, type Opening, type OurNumber } from "./api.ts";
import { apart } from "./extensions.ts";
import { sentenceList } from "./sentence.ts";
import { calendarDay } from "./time.ts";

/** The server's limits. */
export const MOST_HOURS = 50;
export const MOST_OPENINGS = 3;
export const MOST_DAYS = 50;

export const DAYS: { day: DayName; name: string }[] = [
  { day: "monday", name: "Monday" },
  { day: "tuesday", name: "Tuesday" },
  { day: "wednesday", name: "Wednesday" },
  { day: "thursday", name: "Thursday" },
  { day: "friday", name: "Friday" },
  { day: "saturday", name: "Saturday" },
  { day: "sunday", name: "Sunday" },
];

export type WeekTexts = Record<DayName, string>;

/** For new ones, because most offices are open then. */
export const USUAL: Opening[] = [{ from: "09:00", to: "17:00" }];

/** Where the clocks can differ in Australia. Any other zone that is chosen already stays. */
export const ZONES: Record<string, string> = {
  "Australia/Sydney": "Sydney, Melbourne and Canberra",
  "Australia/Hobart": "Hobart",
  "Australia/Brisbane": "Brisbane",
  "Australia/Adelaide": "Adelaide",
  "Australia/Darwin": "Darwin",
  "Australia/Perth": "Perth",
  "Pacific/Auckland": "Auckland",
};

export function zoneName(zone: string): string {
  return ZONES[zone] ?? zone;
}

const MIDNIGHT = "midnight";
const END = "24:00";

/** Such as "8:30 am". The end of a day and its beginning are both midnight. */
export function timeWords(time: string): string {
  const [hours = 0, minutes = 0] = time.split(":").map(Number);
  if (hours % 24 === 0 && minutes === 0) return MIDNIGHT;
  const half = hours < 12 ? "am" : "pm";
  return `${hours % 12 || 12}:${String(minutes).padStart(2, "0")} ${half}`;
}

/** What a field of the form has. Nothing means closed, and it can be read again. */
export function openingsText(openings: Opening[]): string {
  return inOrder(openings)
    .map(({ from, to }) => `${timeWords(from)} to ${timeWords(to)}`)
    .join(", ");
}

/** The same in a sentence. */
function openingsWords(openings: Opening[]): string {
  const [first] = openings;
  if (openings.length === 1 && first?.from === "00:00" && first.to === END) return "all day";
  return sentenceList(
    inOrder(openings).map(({ from, to }) => `${timeWords(from)} to ${timeWords(to)}`),
  );
}

const inOrder = (openings: Opening[]) =>
  [...openings].sort((a, b) => (a.from < b.from ? -1 : a.from > b.from ? 1 : 0));

/**
 * What somebody has typed for one day, such as "8:30 am to 12 pm, 1 pm to 5 pm" or "08:30-17:00".
 * Nothing, or "closed": nobody is there. `field` is where it stands.
 */
export function openingsIn(text: string, field: string): Opening[] {
  const wrong = (code: string, value: string) =>
    new ApiError(code, "This page cannot read it.", 0, null, { field, value });
  const all = text.trim();
  if (/^(closed)?$/i.test(all)) return [];
  if (/^(all day|24 hours)$/i.test(all)) return [{ from: "00:00", to: END }];
  const openings: Opening[] = [];
  for (const part of all.split(/\s*(?:[,;\n]|\band\b)\s*/i).filter(Boolean)) {
    const [from = "", to = "", more] = part.split(/\s*(?:\bto\b|\buntil\b|[-\u2013\u2014])\s*/i);
    const opening = { from: timeIn(from), to: timeIn(to) };
    if (opening.from === null || opening.to === null || more !== undefined) {
      throw wrong("unread_times", part);
    }
    const read = { from: opening.from, to: opening.to === "00:00" ? END : opening.to };
    if (read.from >= read.to) throw wrong("ends_too_early", part);
    if (openings.some((other) => read.from < other.to && other.from < read.to)) {
      throw wrong("open_twice", part);
    }
    openings.push(read);
  }
  if (openings.length > MOST_OPENINGS) throw wrong("too_many_openings", all);
  return inOrder(openings);
}

/**
 * As the server writes it. "9" alone is nothing, because nobody can know which half of the day it
 * is about.
 */
function timeIn(text: string): string | null {
  const typed = text.trim().toLowerCase();
  if (typed === MIDNIGHT) return "00:00";
  if (typed === "noon" || typed === "midday") return "12:00";
  const parts = /^([0-9]{1,2})(?:[:.]([0-9]{2}))?\s*(?:([ap])\.?\s?m\.?)?$/.exec(typed);
  const [, hours, minutes = "00", half] = parts ?? [];
  if (hours === undefined || (half === undefined && parts?.[2] === undefined)) return null;
  let hour = Number(hours);
  if (half !== undefined) {
    if (hour < 1 || hour > 12) return null;
    hour = (hour % 12) + (half === "p" ? 12 : 0);
  }
  const isRight = Number(minutes) < 60 && (hour < 24 || (hour === 24 && minutes === "00"));
  return isRight ? `${String(hour).padStart(2, "0")}:${minutes}` : null;
}

export function weekTexts(week: Hours["week"]): WeekTexts {
  const texts = DAYS.map(({ day }) => [day, openingsText(week.filter((it) => it.day === day))]);
  return Object.fromEntries(texts) as WeekTexts;
}

export function weekIn(texts: WeekTexts): Hours["week"] {
  return DAYS.flatMap(({ day }) => openingsIn(texts[day], day).map((it) => ({ day, ...it })));
}

/** Such as "Open Monday to Friday 9:00 am to 5:00 pm. Closed on Saturday and Sunday." */
export function weekWords(week: Hours["week"]): string {
  const days = DAYS.map(({ day, name }) => {
    const openings = week.filter((it) => it.day === day);
    return { name, open: openings.length === 0 ? null : openingsWords(openings) };
  });
  // Days that follow one another and are alike are said together.
  const groups: { names: string[]; open: string | null }[] = [];
  for (const { name, open } of days) {
    const last = groups.at(-1);
    if (last?.open === open) last.names.push(name);
    else groups.push({ names: [name], open });
  }
  const spans = ({ names }: { names: string[] }) =>
    names.length > 2 ? [`${names[0]} to ${names.at(-1)}`] : names;
  const open = groups.filter((group) => group.open !== null);
  const closed = groups.filter((group) => group.open === null);
  if (open.length === 0) return "Closed on every day of the week.";
  if (open.length === 1 && closed.length === 0) return `Open every day, ${open[0]?.open}.`;
  const said = open.map((group) => `${sentenceList(spans(group))} ${group.open}`).join("; ");
  const rest = closed.length === 0 ? "" : ` Closed on ${sentenceList(closed.flatMap(spans))}.`;
  return `Open ${said}.${rest}`;
}

type Special = Hours["special"][number];

/** Such as "25 December 2026, Christmas Day: closed". */
export function specialWords({ date, name, open }: Special): string {
  const what = name === null ? "" : `, ${apart(name)}`;
  return `${calendarDay(date)}${what}: ${open.length === 0 ? "closed" : openingsWords(open)}`;
}

export function daysInOrder(special: Special[]): Special[] {
  return [...special].sort((a, b) => (a.date < b.date ? -1 : 1));
}

/** Whether a day is over where these hours count. */
export function isOver({ date }: Special, zone: string, now: number): boolean {
  return date < today(zone, now);
}

/** Such as "2026-12-25". A zone that this browser does not know counts as its own. */
export function today(zone: string, now: number): string {
  const parts = { year: "numeric", month: "2-digit", day: "2-digit" } as const;
  const format = (timeZone?: string) =>
    new Intl.DateTimeFormat("en-CA", { ...parts, timeZone }).formatToParts(new Date(now));
  let all: Intl.DateTimeFormatPart[];
  try {
    all = format(zone);
  } catch {
    all = format();
  }
  const part = (type: string) => all.find((it) => it.type === type)?.value ?? "";
  return `${part("year")}-${part("month")}-${part("day")}`;
}

/** By name as people look for it. */
export function hoursInOrder(hours: Hours[]): Hours[] {
  return [...hours].sort((a, b) => a.name.localeCompare(b.name));
}

export function hoursName(id: number, hours: Hours[]): string {
  const found = hours.find((one) => one.id === id);
  return found ? `the hours ${apart(found.name)}` : "hours that are gone";
}

export function numbersBy({ id }: Hours, numbers: OurNumber[]): OurNumber[] {
  return numbers.filter(({ when_closed }) => when_closed?.hours === id);
}
