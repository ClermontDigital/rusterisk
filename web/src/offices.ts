// What the pages work out about offices, and about where the desk phones stand.

import { ApiError, type Extension, type Office, type PhoneLine } from "./api.ts";
import { apart, inOrder } from "./extensions.ts";
import { extensionName } from "./groups.ts";
import { sentenceList } from "./sentence.ts";

/** The server's limits: offices in a site, and phones that one change can be about. */
export const MOST_OFFICES = 10;
export const PHONES_AT_ONCE = 200;

/** For a phone of which nobody can say it yet. */
export const NOT_KNOWN = "not_known";

export interface DeskPhone {
  username: string;
  /** Such as "101 Reception". */
  whose: string;
  office: number | null;
}

export function deskPhones(extensions: Extension[]): DeskPhone[] {
  return inOrder(extensions).flatMap((extension) =>
    extension.devices
      .filter(({ kind }) => kind === "desk")
      .map(({ username, office = null }) => ({
        username,
        whose: extensionName(extension.number, [extension]),
        office,
      })),
  );
}

export function phoneWords({ whose, username }: DeskPhone): string {
  return `${whose}, ${username}`;
}

/** At most ten of them, because a sentence with two hundred helps nobody. */
export function somePhones(phones: DeskPhone[]): string {
  const [some, more] = [phones.slice(0, 10), phones.length - 10];
  return sentenceList([...some.map(phoneWords), ...(more > 0 ? [`${more} more`] : [])]);
}

export function officeName(id: number | null, offices: Office[]): string {
  if (id === null) return "no office";
  return apart(offices.find((office) => office.id === id)?.name ?? "an office that is gone");
}

/** The first one that keeps the site from having another office. */
export function withoutAreaCode(offices: Office[]): Office | undefined {
  return offices.find(({ area_code }) => area_code === null);
}

/** Which phones count as being there without anybody saying so. */
export function whereItsPhonesAre({ networks }: Office, hasOthers: boolean): string | null {
  if (networks.length > 0) return `Phones that call from ${sentenceList(networks)} are here.`;
  return hasOthers ? "Nobody has said which networks are here." : null;
}

export function saidToStandHere({ desk_phones: count }: Office): string {
  if (count === 0) return "No desk phone is said to stand here.";
  return `${count} desk ${count === 1 ? "phone is" : "phones are"} said to stand here.`;
}

/** What it means for calls that an office has no line. Null if it has one. */
export function withoutLine(office: Office, lines: PhoneLine[]): string | null {
  if (lines.some((line) => line.office === office.id)) return null;
  if (lines.length === 0) return "It has no phone line.";
  return (
    "It has no phone line of its own. Calls to 000 from here show a number of another office, and " +
    "emergency services may go to the address of that one."
  );
}

/**
 * The same words stand for networks of a provider, where they mean something else. So this says
 * that it is about those of an office, and which one it was.
 */
export async function aboutNetworks<T>(sent: string[], answer: Promise<T>): Promise<T> {
  try {
    return await answer;
  } catch (error) {
    if (!(error instanceof ApiError) || error.details.field !== "networks") throw error;
    const { code, message, status, retryAfter } = error;
    const details = { ...error.details, value: sent[Number(error.details.at)], of_office: true };
    throw new ApiError(code, message, status, retryAfter, details);
  }
}
