// What every page has to say about calls for help, also before anybody has signed in.

import type { OfficeEmergency, Status } from "./api.ts";
import { apart } from "./extensions.ts";
import { sentenceList } from "./sentence.ts";

/** For when nobody knows how the phone system is. Never say then that calls work. */
export const CANNOT_TELL =
  "This page cannot tell whether calls work. Try a call to another extension.";

/** For someone who may be elsewhere, with a phone in their hand that can call for help. */
export const NOT_FROM_DESKS = "Do not count on the office's desk phones in an emergency.";

/** Nobody is signed in, the page is loading, or the call engine has not said. */
const NOT_KNOWN = "This page does not know whether these phones can call emergency services.";

/** Such as "Head office", or "Head office and office 7" with one that the server does not know. */
export function officeNames(offices: OfficeEmergency[]): string {
  return sentenceList(
    offices.map(({ office, name }) =>
      typeof name === "string" ? apart(name) : `office ${office}`,
    ),
  );
}

/**
 * The first words of a page while a call to emergency services would go wrong, and while nobody
 * knows whether it would.
 */
export function emergencyWarning(status: Status | null): string | null {
  if (!Array.isArray(status?.emergency)) return NOT_KNOWN;
  const offices = status.emergency;
  const isReached = ["line_answers", "other_office"];
  const without = offices.filter(({ state }) => !isReached.includes(state));
  if (offices.length > 0 && without.length === 0) {
    const isNobodyThere = status.engine_status?.phones === 0;
    return isNobodyThere
      ? "No phone is signed in, so these phones might not reach emergency services."
      : null;
  }
  const phones =
    without.length === offices.length ? "These phones" : `The phones of ${officeNames(without)}`;
  const hasLine = without.length > 0 && without.every(({ state }) => state === "no_line_answers");
  return hasLine
    ? `${phones} might not reach emergency services, because no phone line answers.`
    : `${phones} cannot call emergency services.`;
}
