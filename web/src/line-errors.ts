// What to tell people when something about phone lines did not work. These words come with the pages
// for lines, so that nobody else has to wait for them.

import type { ApiError } from "./api.ts";
import { apart } from "./extensions.ts";
import { shownNumber } from "./our-numbers.ts";
import { sentenceList } from "./sentence.ts";

const TEXTS: Record<string, string> = {
  no_area_code: "The office has no area code yet. Choose the one that people leave out there.",
  invalid_office: "This office is not there any more. Load the page again and choose another.",
  invalid_callback:
    "This extension is not there any more. Choose another that can be rung when emergency " +
    "services call back.",
  invalid_host:
    "This is not the name or address of a server. It is such as sip.provider.example or " +
    "203.0.113.20. For a box of the provider in your office, it has to be the address of the box.",
  invalid_networks: "Enter 1 to 50 addresses of the provider. None can stand for a whole country.",
  too_many_private:
    "The box of a provider in your office has 4 addresses at most. Enter those, and not the whole " +
    "network of the office.",
  invalid_user:
    "This name has 1 to 128 letters, digits and signs, and no spaces or quotes. Change it, or " +
    "leave it empty.",
  invalid_port: "A port is a number from 1 to 65535. Change it, or leave it empty.",
  invalid_calls: "A line takes 1 to 100 calls at once. Change it and try again.",
  invalid_minutes: "Enter whole minutes, such as 500. A line needs at least 1.",
  invalid_choice: "This page and the server do not fit together. Load the page again.",
  invalid_limit:
    "Somebody else has added or removed a line meanwhile, so the limits do not fit any more. Load " +
    "the page again.",
  invalid_order:
    "Somebody else has added or removed a line meanwhile. Close this, open it again and choose " +
    "the order anew.",
  invalid_secret: "A password has 1 to 128 characters, all in one line.",
  password_needed:
    "Enter the password as well. The saved one counts only for the server that it was entered for, " +
    "and only while it can be read.",
  lines_full: "There are as many lines as there can be. Remove one that is no longer used first.",
  numbers_full:
    "There are as many numbers as there can be. Remove one that is no longer used first.",

  // These mean something else at another field.
  "invalid_user sign_in.user":
    "This user name has 1 to 128 letters, digits and signs, and no spaces or quotes. Enter it as " +
    "it stands in the provider's letter.",
  "invalid_number main_number":
    "This cannot be the main number of a line. Enter it as you dial it, such as 07 5550 1234. It " +
    "is a landline or a mobile number, because people cannot see a call from a 13, 1300, 1800 or " +
    "190 number.",
  "number_exists main_number": "Another line has this number already. Enter a different one.",
  invalid_numbers: "Enter 1 to 100 numbers at once.",
  too_many_numbers: "This is more than 100 numbers. Enter the first 100, and then the others.",
  invalid_line: "This line is not there any more. Load the page again and choose another.",
  invalid_name: "Use up to 40 letters, digits, spaces, dots, apostrophes and hyphens.",
  line_unanswered:
    "The server did not answer in time, so this page cannot tell whether the line was added. Look " +
    "at the lines before you try again.",
};

export function explainLines({ code, details }: ApiError): string | null {
  if (code === "setting_missing") {
    const { settings } = details;
    const names = Array.isArray(settings) ? sentenceList(settings.map(String)) : "a setting";
    return `Nothing was changed. Whoever runs the server has to set ${names} there first.`;
  }
  if (code === "too_many_minutes") {
    return (
      `This machine allows ${details.most ?? "fewer"} minutes a day at the most. Enter ` +
      "less, or ask whoever runs the server to raise RUSTERISK_MOST_MINUTES_A_DAY."
    );
  }
  if (code === "last_route") {
    return (
      "Nothing was changed, because this is about calls to 000. Read what is below, and tick the " +
      "box if you mean it."
    );
  }
  if (code === "invalid_network") {
    return (
      `${details.value ?? "One of these"} is not an address of a provider. It is such as ` +
      "203.0.113.20 or 203.0.113.0/24."
    );
  }
  if (code === "private_network") {
    return (
      `${details.value ?? "This"} is an address inside an office. If the provider has put ` +
      "a box there, say so below. If not, look for the right one in its letter."
    );
  }
  const value = typeof details.value === "string" ? shownNumber(details.value) : "One of these";
  if (code === "invalid_block") {
    return (
      `"${value}" is not a block of numbers. The second number has to be higher, and as long as ` +
      "the first one. It can also be only its last digits."
    );
  }
  if (details.field === "shows") {
    return (
      "People who are called cannot see this number. Somebody may have changed or removed it " +
      "meanwhile. Choose another one, or load the page again."
    );
  }
  if (code === "number_not_found") return `${value} is not there any more. Load the page again.`;
  switch (`${code} ${details.field}`) {
    case "invalid_number numbers.number":
      return `${value} cannot be a number of yours. Enter it as you dial it, such as 07 5550 1234.`;
    case "number_exists numbers.number":
      return `${value} is there already. Take it out, or look for it in the list.`;
    case "invalid_numbers numbers.number":
      return `${value} is in here twice. Take one of them out.`;
  }
  if (code === "in_use" && isMainNumber(details.used_by)) {
    return (
      "A main number is with them, and it stays as long as its line. Choose another main number " +
      "for that line first."
    );
  }
  const showing = code === "in_use" ? whoShowsIt(details.used_by) : [];
  if (showing.length > 0) {
    const more =
      typeof details.more === "number" && details.more > 0 ? [`${details.more} more`] : [];
    return (
      `Nothing was changed. People who are called by ${sentenceList([...showing, ...more])} see a ` +
      "number that nobody could see after this. Choose another one on the page of that extension " +
      "first."
    );
  }
  if (code === "breaks_rule" && String(details.rule).startsWith("Messages can only go")) {
    return (
      "This extension takes no messages, so calls cannot go straight to its voicemail. Switch " +
      "that on first, or choose something else."
    );
  }
  return TEXTS[`${code} ${details.field}`] ?? TEXTS[code] ?? null;
}

function whoShowsIt(uses: unknown): string[] {
  const all = Array.isArray(uses) ? uses.filter((use) => use?.why === "shown") : [];
  return all.map(({ id, name }) => `${id} ${apart(String(name))}`);
}

function isMainNumber(uses: unknown): boolean {
  return Array.isArray(uses) && uses.some((use) => use?.why === "main_number");
}
