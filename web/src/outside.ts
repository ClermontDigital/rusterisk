// What the pages say about calls of one extension to the outside. It comes only with the pages about
// phone lines.

import type { Extension, Limits, LineList, OurNumber } from "./api.ts";
import { apart, inOrder } from "./extensions.ts";
import { count } from "./lines.ts";
import { canBeShown } from "./numbers.ts";
import { shownNumber } from "./our-numbers.ts";
import { sentenceList } from "./sentence.ts";

/** What somebody can choose about the minutes of an extension. */
export type HowLong = "as_everybody" | "nobody" | "own";

/** What it shows, as the server has it, and its minutes as somebody has typed them. */
export interface OutsideForm {
  /** Empty: the main number of the line. */
  shows: string;
  how_long: HowLong;
  minutes: string;
}

export const MAIN_NUMBER = "the main number of the line";

export function formOf({ shows, minutes_a_day: minutes }: Extension): OutsideForm {
  const own = minutes ?? null;
  return {
    shows: shows ?? "",
    how_long: own === null ? "as_everybody" : own === 0 ? "nobody" : "own",
    minutes: own === null || own === 0 ? "" : String(own),
  };
}

export function toSend({ shows, how_long, minutes }: OutsideForm) {
  const own = how_long === "own" ? Number(minutes) : 0;
  return { shows: shows || null, minutes_a_day: how_long === "as_everybody" ? null : own };
}

/** For how long it can call, in the middle of a sentence. */
export function howLong(minutes: number | null, limits: Limits | null): string {
  if (minutes === 0) return "nobody but emergency services";
  if (minutes !== null) return `${count(minutes)} minutes in 24 hours`;
  if (limits === null) return "as long as everybody";
  return `as long as everybody, ${count(limits.extension_minutes_a_day)} minutes in 24 hours`;
}

/** What it can do now, each as a whole sentence. */
export function callsOutside(
  { shows = null, minutes_a_day: minutes = null }: Extension,
  limits: Limits | null,
): string[] {
  const said: string[] = [];
  if (minutes === 0) {
    said.push("Nobody outside can be called from here but emergency services.");
  } else if (minutes !== null) {
    said.push(`People outside can be called from here for ${howLong(minutes, limits)}.`);
  } else if (limits !== null) {
    said.push(`People outside can be called from here ${howLong(null, limits)}.`);
  } else {
    said.push("Once there is a phone line, people outside can be called from here.");
  }
  if (shows !== null) {
    said.push(
      `They see ${shownNumber(shows)}. If another line has to take the call, they see the main ` +
        "number of that one.",
    );
  } else if (minutes !== 0) {
    said.push("They see the main number of the line.");
  }
  return said;
}

/** A provider can show none but the main number of a line, whatever it is told. */
export function numbersToShow(numbers: OurNumber[], { items }: LineList): OurNumber[] {
  return numbers.filter((number) => {
    const line = items.find(({ id }) => id === number.line);
    return canBeShown(number) && (number.is_main || line?.shown_in !== "nowhere");
  });
}

const MOST = 5;

/** Several extensions in the middle of a sentence. A hundred of them would fill the page. */
function some(all: Extension[], of: (extension: Extension) => string): string {
  const names = inOrder(all).map(of);
  const [first, more] = [names.slice(0, MOST - 1), names.length - MOST + 1];
  return sentenceList(more <= 1 ? names : [...first, `${more} more`]);
}

const nameOf = ({ number, name }: Extension) => `${number} ${apart(name)}`;

/** Whose calls show this number, as a whole sentence. Null: nobody has chosen it. */
export function whoShows({ shown_by }: OurNumber, extensions: Extension[]): string | null {
  const all = extensions.filter(({ number }) => shown_by?.includes(number));
  return all.length === 0 ? null : `People see it who are called by ${some(all, nameOf)}.`;
}

/** Who has other minutes than everybody, as a whole sentence. Null: nobody. */
export function ownMinutes(extensions: Extension[]): string | null {
  const own = extensions.filter(({ minutes_a_day }) => typeof minutes_a_day === "number");
  if (own.length === 0) return null;
  const list = some(own, (extension) => {
    const minutes = extension.minutes_a_day ?? 0;
    return `${nameOf(extension)} (${minutes === 0 ? "none" : count(minutes)})`;
  });
  return `With minutes of their own: ${list}.`;
}
