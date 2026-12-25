// What the pages work out about calls to 000. Nothing here can say that such a call gets through.

import type { ApiError, Office, PhoneLine, Without } from "./api.ts";
import { apart } from "./extensions.ts";
import { sentenceList } from "./sentence.ts";

/** An office for which nobody is chosen any more, as the server says it. */
export interface NoRoute {
  id: number;
  name: string;
  /** Whose number emergency services see from then on. Null: there is no line at all. */
  shown: { id: number; name: string } | null;
}

/** As the engine tries them within an office: first those with somebody who is rung. */
export function inOrderForHelp(lines: PhoneLine[]): PhoneLine[] {
  const isLater = ({ callback }: PhoneLine) => Number(callback === null);
  return [...lines].sort((a, b) => isLater(a) - isLater(b) || a.place - b.place);
}

export function linesOf({ id }: Office, lines: PhoneLine[]): PhoneLine[] {
  return inOrderForHelp(lines.filter(({ office }) => office === id));
}

/** The line that a call to 000 tries first when the office has none of its own. */
export function lineElsewhere({ id }: Office, lines: PhoneLine[]): PhoneLine | undefined {
  return inOrderForHelp(lines.filter(({ office }) => office !== id))[0];
}

const isNoRoute = (one: unknown): one is NoRoute =>
  typeof one === "object" && one !== null && "name" in one && "shown" in one;

/** What stands in "last_route", and in what has to be confirmed. */
export function withoutRoute(offices: unknown): NoRoute[] {
  return Array.isArray(offices) ? offices.filter(isNoRoute) : [];
}

/** What it means for whoever calls 000 in such an office. */
export function whatThen({ id, name, shown }: NoRoute): string {
  const office = apart(name);
  if (shown === null) {
    return `${office} then has no phone line for calls to 000. In an emergency, call from a mobile phone.`;
  }
  if (shown.id === id) {
    return (
      `${office} then still has a phone line, but nobody is chosen there who is rung when ` +
      "emergency services call back."
    );
  }
  return (
    `${office} then has no phone line of its own. Whoever calls 000 there shows a number of ` +
    `${apart(shown.name)}, and emergency services may go to that address.`
  );
}

/** Before somebody confirms a change: what it means for calls to 000. */
export function meansForHelp({ details }: ApiError): { offices: NoRoute[]; lines: string[] } {
  const { offices, lines } = (details.emergency ?? {}) as Record<string, unknown>;
  const names = Array.isArray(lines) ? lines.map((name) => apart(String(name))) : [];
  return { offices: withoutRoute(offices), lines: names };
}

export function tryAgain(lines: string[]): string {
  return (
    `This can change where calls to 000 over ${sentenceList(lines)} arrive. What somebody has ` +
    "tried before does not count any more. Never try it by calling 000."
  );
}

/** What is sent with a change once somebody has said that it is meant so. */
export function saying(isMeant: boolean): Without {
  return isMeant ? { without_emergency: true } : {};
}
