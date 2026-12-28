// What the pages say about our numbers in the public network, and what they work out for themselves.

import {
  ApiError,
  type Hours,
  type NumberTarget,
  type OurNumber,
  type PhoneLine,
  type WhenClosed,
} from "./api.ts";
import { apart, plain } from "./extensions.ts";
import { extensionName, fromChoice, type Places, targetName, toChoice } from "./groups.ts";
import { hoursName } from "./hours.ts";
import { shownNumber } from "./our-numbers.ts";

/** The server's limits. */
export const AT_ONCE = 100;
export const MOST_NUMBERS = 500;

/** Where calls go, after the words "Calls to it go". */
export function goesTo(target: NumberTarget, places: Places): string {
  switch (target.kind) {
    case "not_in_use":
      return "nowhere, because it is not in use";
    case "closed":
      return "nowhere, because the office is closed";
    case "messages":
      return `straight to the voicemail of ${extensionName(target.extension, places.extensions)}`;
    default:
      return `to ${targetName(target, places)}`;
  }
}

/** The same at all other times, or null if calls always go the same way. */
export function goesWhenClosed(
  closed: WhenClosed | null | undefined,
  hours: Hours[],
  places: Places,
): string | null {
  if (!closed) return null;
  return `Outside ${hoursName(closed.hours, hours)}, they go ${goesTo(closed.target, places)}.`;
}

/** What a list of choices calls it, because a choice can only be text. */
export function choiceOf(target: NumberTarget): string {
  switch (target.kind) {
    case "not_in_use":
    case "closed":
      return target.kind;
    case "messages":
      return `messages ${target.extension}`;
    default:
      return toChoice(target);
  }
}

export function targetOf(choice: string): NumberTarget | null {
  if (choice === "closed" || choice === "not_in_use") return { kind: choice };
  const [kind, extension = ""] = choice.split(" ");
  return kind === "messages" ? { kind, extension } : fromChoice(choice);
}

/**
 * What somebody has typed or copied out of a letter: numbers in lines or with commas, and blocks
 * such as "07 5550 1200 to 07 5550 1299" or "07 5550 1200 - 99". What each of them means is up to
 * the server, which knows the area code of the office.
 */
export function numbersIn(text: string): string[] {
  const parts = text.split(/[\n,;]+/).map((part) => part.trim());
  const all = new Map<string, string>();
  for (const part of parts.filter(Boolean)) {
    for (const number of block(part) ?? [part]) all.set(digitsOf(number), number);
    if (all.size > AT_ONCE) throw wrong("too_many_numbers");
  }
  return [...all.values()];
}

const digitsOf = (number: string) => number.replace(/[^0-9+]/g, "") || number;

/** For what these pages show before the server has read it. Any other form stays as it is. */
export function withCountry(number: string): string {
  return digitsOf(number).replace(
    /^(?:0(?=[2-478][0-9]{8}$)|(?=(?:1[38]00[0-9]{2}|13)[0-9]{4}$))/,
    "+61",
  );
}

/**
 * The new numbers as the server has read them, from its answer that it only lacks the confirmation.
 * Null if it does not say, as a server from before does not.
 */
export function numbersRead(needed: ApiError | null): string[] | null {
  const read = needed?.details.numbers;
  const isList = Array.isArray(read) && read.length > 0;
  return isList && read.every((one) => typeof one === "string") ? read : null;
}

const wrong = (code: string, value?: string) =>
  new ApiError(code, "This page cannot read it.", 0, null, { field: "numbers", value });

/** Every number of a block, or null if it is only one number. */
function block(part: string): string[] | null {
  // A hyphen without spaces can stand in the middle of one number.
  const [from = "", to, more] = part.split(/\s+to\s+|\s+-\s+|\s*[\u2013\u2014]\s*/i);
  if (to === undefined) return null;
  const first = digitsOf(from);
  const typed = digitsOf(to);
  // Often only the last digits are said again.
  const last = first.slice(0, Math.max(0, first.length - typed.length)) + typed;
  const start = /^(\+?[0-9]*?)([0-9]{1,9})$/.exec(first);
  const end = /^(\+?[0-9]*?)([0-9]{1,9})$/.exec(last);
  const isRight = start !== null && end !== null && more === undefined;
  if (!isRight || first.length !== last.length || start[1] !== end[1]) {
    throw wrong("invalid_block", part);
  }
  const digits = (start[2] ?? "").length;
  const [low, high] = [Number(start[2]), Number(end[2])];
  if (high < low) throw wrong("invalid_block", part);
  if (high - low >= AT_ONCE) throw wrong("too_many_numbers");
  return Array.from(
    { length: high - low + 1 },
    (_, step) => `${start[1]}${String(low + step).padStart(digits, "0")}`,
  );
}

/** Such as "07 5550 1234" or "3 numbers", in the middle of a sentence. */
export function theNumbers(numbers: string[]): string {
  return numbers.length === 1 ? shownNumber(numbers[0] ?? "") : `${numbers.length} numbers`;
}

/** What most of them have, or null if they differ. */
export function common<T>(numbers: OurNumber[], of: (number: OurNumber) => T): T | null {
  const [first, ...others] = numbers.map(of);
  return first !== undefined && others.every((other) => other === first) ? first : null;
}

export function lineName(id: number, lines: PhoneLine[]): string {
  const found = lines.find((line) => line.id === id);
  return found ? `the line ${apart(found.name)}` : "another line";
}

/** Every word has to be somewhere: in the number, its name, or where calls to it go. */
export function searchNumbers(
  numbers: OurNumber[],
  query: string,
  places: Places,
  lines: PhoneLine[],
  hours: Hours[] = [],
): OurNumber[] {
  const words = plain(query).split(/\s+/).filter(Boolean);
  return numbers.filter(({ number, name, target, when_closed, line }) => {
    const shown = shownNumber(number);
    const forms = [number, shown, digitsOf(shown), name ?? ""];
    const closed = goesWhenClosed(when_closed, hours, places) ?? "";
    const where = [goesTo(target, places), closed, lineName(line, lines)];
    const text = plain([...forms, ...where].join("\n"));
    return words.every((word) => text.includes(word));
  });
}

/** Those that people who are called can see. Nobody can see a call from a 13, 1300 or 1800 number. */
export function canBeShown({ number }: OurNumber): boolean {
  return !number.startsWith("+611");
}
