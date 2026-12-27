// What the pages say about other systems: their connections, and where their pages are from.

import { ApiError } from "./api.ts";
import { apart } from "./extensions.ts";
import { sentenceList } from "./sentence.ts";
import type { Connection, PageOrigin } from "./system-api.ts";
import { dateAndTime } from "./time.ts";

/** The server's limits. */
export const MOST_CONNECTIONS = 20;
export const MOST_NETWORKS = 5;
export const MOST_ORIGINS = 10;
/** How long the secret before a new one goes on working, unless it was stolen. */
export const OLD_SECRET_HOURS = 24;

/** What a connection is for that these pages make. */
export const PEOPLE = "people";
/** With it, the other system fetches the voicemail of its people, so that they hear it there. */
export const MESSAGES = "messages";

/** By name as people look for it. */
export function connectionsInOrder(connections: Connection[]): Connection[] {
  return [...connections].sort((a, b) => a.name.localeCompare(b.name));
}

export function originsInOrder(origins: PageOrigin[]): PageOrigin[] {
  return [...origins].sort((a, b) => a.origin.localeCompare(b.origin));
}

/** What it may do. A right that these pages do not know opens nothing in this version. */
export function whatItMay({ rights }: Connection): string {
  const known = [PEOPLE, MESSAGES];
  const others = rights.filter((right) => !known.includes(right)).map((right) => `"${right}"`);
  const unused =
    others.length === 0
      ? ""
      : ` It also has ${sentenceList(others)}, which ${others.length === 1 ? "opens" : "open"} ` +
        "nothing in this version.";
  if (!rights.includes(PEOPLE)) {
    return `It cannot add people or let them call in a browser.${unused}`;
  }
  const hears = rights.includes(MESSAGES)
    ? " It can fetch the voicemail of those people, so that they hear it there."
    : "";
  return `It can add extensions for its people and let them call in a browser.${hears}${unused}`;
}

export function itsNumbers({ first_number: first, last_number: last }: Connection): string {
  if (first === null || last === null) {
    return "It can give out no numbers, so it has only the extensions that are handed over to it.";
  }
  if (first === last) return `It can give out the number ${first}.`;
  return `It can give out the numbers ${first} to ${last}.`;
}

export function whereItComesFrom({ networks }: Connection): string {
  if (networks.length === 0) return "Its requests can come from anywhere.";
  return `Its requests come only from ${sentenceList(networks)}.`;
}

export function itsExtensions({ extensions }: Connection): string {
  if (extensions === 0) return "No extension is its own.";
  return extensions === 1 ? "1 extension is its own." : `${extensions} extensions are its own.`;
}

export function lastUsed({ last_used_at: at, created_at }: Connection): string {
  const added = `Added ${dateAndTime(created_at)}.`;
  return at === null ? `${added} Never used.` : `${added} Last used ${dateAndTime(at)}.`;
}

/** Such as "the connection Website", in the middle of a sentence. */
export function connectionName(id: number, connections: Connection[]): string {
  const found = connections.find((connection) => connection.id === id);
  return found ? `the connection ${apart(found.name)}` : "a connection that is not there any more";
}

const TEXTS: Record<string, string> = {
  too_many_connections:
    "There are as many connections as there can be. Remove one that is not used any more.",
  connection_exists: "Another connection has this name already. Enter a different one.",
  invalid_range:
    "Enter the first and the last number, or leave both empty. Both have as many digits, and " +
    "the first is not the larger one.",
  too_many_networks: `A connection can name ${MOST_NETWORKS} networks at the most.`,
  messages_need_networks:
    "Enter the networks that its requests come from. A connection that can fetch voicemail " +
    "works only from the networks that it names, and neither can be changed later.",
  too_many_origins:
    "There are as many addresses of pages as there can be. Remove one that is not used any more.",
  origin_exists: "Pages from this address can be phones already.",
  invalid_origin:
    "Enter the address as it stands in the browser, up to the first single slash, such as " +
    "https://office.example.com. It begins with https:// and has small letters only.",

  // The rest is from these pages.
  network_of_connection:
    "One of these is not a network. A network is such as 203.0.113.20 or 203.0.113.0/24.",
  connection_unanswered:
    "The server did not answer in time, so this page cannot tell whether the connection was " +
    "added. If it is in the list now, nobody has seen its secret. Make a new secret for it.",
  secret_unanswered:
    "The server did not answer in time, so this page cannot tell whether a new secret was made. " +
    "If one was, nobody has seen it. Make another.",
};

export function explainSystems({ code }: ApiError): string | null {
  return TEXTS[code] ?? null;
}

/** The error, if it is about this field of a form. */
export function errorAt(error: unknown, field: string): unknown {
  return error instanceof ApiError && error.details.field === field ? error : null;
}
