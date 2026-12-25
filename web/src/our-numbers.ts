// What every page can say about our numbers in the public network. The rest is in numbers.ts, which
// comes only with the pages about phone lines.

import type { OurNumber } from "./api.ts";
import { sentenceList } from "./sentence.ts";

/** As people in Australia write it, such as "07 5550 1234". Any other number stays as it is. */
export function shownNumber(number: string): string {
  const landline = /^\+61([2378])([0-9]{4})([0-9]{4})$/.exec(number);
  const mobile = /^\+61(4[0-9]{2})([0-9]{3})([0-9]{3})$/.exec(number);
  const business = /^\+61(1[38]00)([0-9]{3})([0-9]{3})$/.exec(number);
  const parts = landline ?? mobile ?? business;
  if (parts === null) return number.replace(/^\+61(13[0-9]{4})$/, "$1");
  // With spaces at which no line ends.
  return `${business === null ? "0" : ""}${parts.slice(1).join("\u00a0")}`;
}

/** Which numbers lead to an extension, as a whole sentence. Null: none does. */
export function leadingTo(extension: string, numbers: OurNumber[]): string | null {
  const to = (kind: string) =>
    numbers
      .filter(
        ({ target }) =>
          target.kind === kind && "extension" in target && target.extension === extension,
      )
      .map(({ number }) => shownNumber(number));
  const rings = to("extension");
  const messages = to("messages");
  const parts = [
    rings.length > 0 && `Calls to ${some(rings)} from outside come here.`,
    messages.length > 0 && `Calls to ${some(messages)} go straight to the voicemail.`,
  ].filter(Boolean);
  return parts.length === 0 ? null : parts.join(" ");
}

/** A block of a hundred numbers would fill the page. */
function some(numbers: string[]): string {
  const [all, most] = [numbers.length, 5];
  return sentenceList(
    all <= most ? numbers : [...numbers.slice(0, most - 1), `${all - most + 1} more`],
  );
}
