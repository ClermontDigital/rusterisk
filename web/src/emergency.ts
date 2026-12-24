// What every page has to say about calls for help, also before anybody has signed in.

import type { Status } from "./api.ts";
import { sentenceList } from "./sentence.ts";

/** For when nobody knows how the phone system is. Never say then that calls work. */
export const CANNOT_TELL =
  "This page cannot tell whether calls work. Try a call to another extension.";

/** For someone who may be elsewhere, with a phone in their hand that can call for help. */
export const NOT_FROM_DESKS = "The office's desk phones cannot call emergency services.";

/**
 * The first words of a page while a call to emergency services would go wrong. Also while nobody
 * knows that it would not: because nobody is signed in, or because the engine has not said.
 */
export function emergencyWarning(status: Status | null): string | null {
  const offices = Array.isArray(status?.emergency) ? status.emergency : [];
  const isReached = ["line_answers", "other_office"];
  const without = offices.filter(({ state }) => !isReached.includes(state));
  if (offices.length > 0 && without.length === 0) return null;
  const names = sentenceList(without.map(({ office }) => String(office)));
  const phones =
    without.length === offices.length
      ? "These phones"
      : `The phones of ${without.length === 1 ? "office" : "offices"} ${names}`;
  const hasLine = without.length > 0 && without.every(({ state }) => state === "no_line_answers");
  return hasLine
    ? `${phones} might not reach emergency services, because no phone line answers.`
    : `${phones} cannot call emergency services.`;
}
