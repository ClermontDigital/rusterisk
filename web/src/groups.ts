// What the pages say about groups, and about calls that nobody takes.

import type { ApiError, Extension, Group, Target } from "./api.ts";
import { apart } from "./extensions.ts";
import { shownNumber } from "./our-numbers.ts";
import { sentenceList } from "./sentence.ts";

/** The server's limits. */
export const MOST_MEMBERS = 32;
export const SECONDS = { least: 5, most: 120 };

/** Everybody and everything that a call can go to. */
export interface Places {
  extensions: Extension[];
  groups: Group[];
}

/** By name as people look for it, whatever the letters are like. */
export function groupsInOrder(groups: Group[]): Group[] {
  return [...groups].sort((a, b) => a.name.localeCompare(b.name));
}

/** Such as "102 Kitchen", in the middle of a sentence. */
export function extensionName(number: string, extensions: Extension[]): string {
  const found = extensions.find((extension) => extension.number === number);
  return found ? `${number} ${apart(found.name)}` : `extension ${number}`;
}

/** Where a call goes, in the middle of a sentence. */
export function targetName(target: Target, { extensions, groups }: Places): string {
  switch (target.kind) {
    case "extension":
      return extensionName(target.extension, extensions);
    case "group": {
      const found = groups.find(({ id }) => id === target.group);
      return found ? `the group ${apart(found.name)}` : "another group";
    }
    default:
      // A newer server can do more.
      return "somewhere that this page does not know";
  }
}

/** What happens to a call that nobody takes. */
export function afterRinging(seconds: number, next: Target | null, places: Places): string {
  const goesOn = next === null ? "ends" : `goes to ${targetName(next, places)}`;
  return `If nobody answers within ${seconds} seconds, the call ${goesOn}.`;
}

/** What a list of choices calls a target, because a choice can only be text. */
export function toChoice(target: Target | null): string {
  if (target === null) return "";
  return target.kind === "extension" ? `extension ${target.extension}` : `group ${target.group}`;
}

export function fromChoice(choice: string): Target | null {
  const [kind, name = ""] = choice.split(" ");
  if (kind === "extension") return { kind, extension: name };
  return kind === "group" ? { kind, group: Number(name) } : null;
}

/** What still needs something that somebody wants to remove. */
interface Use {
  kind: string;
  id: string | number;
  name: string;
  why: string;
}

const isUse = (one: unknown): one is Use =>
  typeof one === "object" && one !== null && "kind" in one && "name" in one && "why" in one;

/** Says what has to be changed first. */
export function whatNeedsIt({ details }: ApiError): string {
  const { used_by: all, more } = details;
  const uses = (Array.isArray(all) ? all : []).filter(isUse).map(({ kind, id, name, why }) => {
    const whose =
      kind === "number"
        ? shownNumber(String(id))
        : kind === "extension"
          ? `extension ${id}`
          : `the ${kind} ${apart(name)}`;
    if (why === "member") return `it is in ${whose}`;
    if (why === "next") return `calls that nobody takes at ${whose} go to it`;
    if (why === "target") return `calls to ${whose} go to it`;
    if (why === "hours") return `calls to ${whose} go by them`;
    if (why === "callback") return `it is rung when emergency services call back on ${whose}`;
    if (why === "line") return `${whose} is on it`;
    if (why === "office") return `${whose} is in it`;
    if (why === "desk_phone") return `a desk phone of ${whose} stands there`;
    return `${whose} uses it`;
  });
  if (typeof more === "number" && more > 0) uses.push(`${more} more need it`);
  if (uses.length === 0)
    return "Something else still needs this. Change that first, then try again.";
  return `This is still needed: ${sentenceList(uses)}. Change that first, then try again.`;
}
