// What the pages about other systems ask the server for. It comes with them, so that nobody else has
// to wait for it.

import { type Applied, asked, type Confirmation, LIST, request, seg } from "./api.ts";

/** What another system signs in with, and what it may do then. */
export interface Connection {
  id: number;
  name: string;
  /** "people", "calls" and "messages". A server may know more. */
  rights: string[];
  /** The extension numbers that it can give out, both included. Null: none. */
  first_number: string | null;
  last_number: string | null;
  /** Where its requests come from. Empty: from anywhere. */
  networks: string[];
  /** False after the data was restored from a copy. It needs a new one then. */
  has_secret: boolean;
  /** How many extensions are its own. */
  extensions: number;
  created_at: string;
  /** To the minute. Null: never. */
  last_used_at: string | null;
}

export interface NewConnection {
  name: string;
  rights: string[];
  first_number: string | null;
  last_number: string | null;
  networks: string[];
}

/** The server cannot show the secret again. */
export interface AddedConnection {
  id: number;
  secret: string;
}

export interface NewSecret extends Applied {
  secret: string;
}

/** Where pages are from that can be phones. */
export interface PageOrigin {
  origin: string;
  created_at: string;
}

export const CONNECTIONS = "connections";
const ORIGINS = "origins";

export const systemApi = {
  connections: (background: boolean, signal?: AbortSignal) =>
    request<Connection[]>("GET", CONNECTIONS, { background, signal }),
  addConnection: (connection: NewConnection, confirm: Confirmation | null) =>
    asked<AddedConnection>("POST", CONNECTIONS, connection, confirm, CONNECTIONS),
  /** With `stolen`, the one before ends at once. */
  newSecret: (id: number, stolen: boolean, confirm: Confirmation | null) =>
    asked<NewSecret>("POST", `${CONNECTIONS}/${id}/secret`, { stolen }, confirm, CONNECTIONS),
  removeConnection: (id: number) =>
    request<Applied>("DELETE", `${CONNECTIONS}/${id}`, { shownBy: CONNECTIONS }),

  origins: (background: boolean, signal?: AbortSignal) =>
    request<PageOrigin[]>("GET", ORIGINS, { background, signal }),
  addOrigin: (origin: string, confirm: Confirmation | null) =>
    asked<Applied>("POST", ORIGINS, { origin }, confirm, ORIGINS),
  removeOrigin: (origin: string, confirm: Confirmation | null) =>
    asked<Applied>("DELETE", ORIGINS, { origin }, confirm, ORIGINS),

  /** Lets the person of an extension call with a page in a browser. */
  allowBrowser: (number: string, confirm: Confirmation | null) =>
    asked<Applied>("PUT", `extensions/${seg(number)}/browser`, {}, confirm, LIST),
  /** Null: it belongs to no connection any more. */
  handOver: (number: string, connection: number | null, confirm: Confirmation | null) =>
    asked<Applied>("PUT", `extensions/${seg(number)}/connection`, { connection }, confirm, LIST),
};
