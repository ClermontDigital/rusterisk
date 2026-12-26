// What the pages about extensions work out for themselves.

import type { Device, Extension } from "./api.ts";
import { date } from "./time.ts";

/** The same letters with and without accents or capitals, so that "rene" finds "René". */
export function plain(text: string): string {
  return text.normalize("NFKD").replace(/\p{M}/gu, "").toLowerCase();
}

/**
 * Every word must be somewhere: in the number, the name, or the name or username of a phone.
 * Someone who has only a lost phone can so find whose it is.
 */
export function search(extensions: Extension[], query: string): Extension[] {
  const words = plain(query).split(/\s+/).filter(Boolean);
  return extensions.filter((extension) => {
    const phones = extension.devices.flatMap((device) => [device.name ?? "", device.username]);
    const text = plain([extension.number, extension.name, ...phones].join("\n"));
    return words.every((word) => text.includes(word));
  });
}

/** By number as people count, so that 99 comes before 100. */
export function inOrder(extensions: Extension[]): Extension[] {
  return [...extensions].sort((a, b) => Number(a.number) - Number(b.number));
}

/** The server refuses these. Here they are only skipped when a number is suggested. */
const EMERGENCY = new Set([106, 110, 111, 112, 117, 118, 119, 911, 933, 999]);

/** A free number to start from: the one after the highest, or "" when there is none. */
export function suggestNumber(extensions: Extension[]): string {
  const taken = extensions.map((extension) => Number(extension.number));
  let next = Math.max(100, ...taken) + 1;
  while (EMERGENCY.has(next)) next += 1;
  // Six digits that start with 13 are the number of a business in Australia.
  if (next >= 130_000 && next <= 139_999) next = 140_000;
  return next <= 999_999 ? String(next) : "";
}

export function phoneCount(devices: Device[]): string {
  const count = (kind: Device["kind"]) => devices.filter((device) => device.kind === kind).length;
  const [desk, mobile, browser] = [count("desk"), count("mobile"), count("browser")];
  const parts = [
    desk > 0 && `${desk} desk ${desk === 1 ? "phone" : "phones"}`,
    mobile > 0 && `${mobile} mobile ${mobile === 1 ? "phone" : "phones"}`,
    browser > 0 && "a page in a browser",
  ];
  return parts.filter(Boolean).join(", ") || "No phone";
}

/** Keeps a name that is written from right to left from turning the sentence around it. */
export function apart(name: string): string {
  return `\u2068${name}\u2069`;
}

/** What a phone is called, in the middle of a sentence. Two phones can have the same name. */
export function phoneName(device: Device): string {
  switch (device.kind) {
    case "desk":
      return `the desk phone ${device.username}`;
    case "mobile":
      return `the mobile phone ${apart(device.name ?? device.username)}`;
    case "browser":
      return `the page in a browser ${device.username}`;
  }
}

/**
 * Tells one phone from every other. A new phone often has the name of the lost one, and removing
 * the wrong one leaves the lost one working.
 */
export function exactPhoneName(device: Device): string {
  const added = `added ${date(device.created_at)}`;
  return device.kind === "mobile"
    ? `${phoneName(device)}, username ${device.username}, ${added}`
    : `${phoneName(device)}, ${added}`;
}

export function platformName(device: Device): string {
  switch (device.platform) {
    case "ios":
      return "iPhone";
    case "android":
      return "Android phone";
    case null:
      if (device.kind === "browser") return "Page in a browser";
      return device.kind === "desk" ? "Desk phone" : "Mobile phone";
  }
}
