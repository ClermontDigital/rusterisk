// Which page belongs to which address. The server knows the same addresses, see
// docs/ARCHITECTURE.md.

export type Route =
  | { page: "extensions" }
  | { page: "extension"; number: string }
  | { page: "groups" }
  | { page: "lines" }
  | { page: "add-line" }
  | { page: "line"; id: number }
  | { page: "numbers" }
  | { page: "hours" }
  | { page: "offices" }
  | { page: "emergency" }
  | { page: "systems" }
  | { page: "activity" }
  | { page: "account" }
  | { page: "setup" }
  | { page: "pair" }
  | { page: "voicemail" }
  | { page: "unknown" };

/** The addresses of the pages about phone lines. */
export type LineRoute = Extract<
  Route,
  { page: "lines" | "line" | "add-line" | "numbers" | "hours" | "offices" | "emergency" }
>;

export const ADD_LINE = "/lines/add";

export function parseRoute(path: string): Route {
  switch (path) {
    case "/":
      return { page: "extensions" };
    case "/groups":
      return { page: "groups" };
    case "/lines":
      return { page: "lines" };
    case ADD_LINE:
      return { page: "add-line" };
    case "/numbers":
      return { page: "numbers" };
    case "/hours":
      return { page: "hours" };
    case "/offices":
      return { page: "offices" };
    case "/emergency":
      return { page: "emergency" };
    case "/systems":
      return { page: "systems" };
    case "/activity":
      return { page: "activity" };
    case "/account":
      return { page: "account" };
    case "/setup":
      return { page: "setup" };
    case "/pair":
      return { page: "pair" };
    case "/voicemail":
      return { page: "voicemail" };
  }
  const line = /^\/lines\/([1-9][0-9]{0,9})$/.exec(path)?.[1];
  if (line !== undefined) return { page: "line", id: Number(line) };
  const number = /^\/extensions\/([1-9][0-9]{1,5})$/.exec(path)?.[1];
  return number === undefined ? { page: "unknown" } : { page: "extension", number };
}

export function extensionPath(number: string): string {
  return `/extensions/${encodeURIComponent(number)}`;
}

export function linePath(id: number): string {
  return `/lines/${id}`;
}

/** What a pairing QR code says. The code is after the "#", so that no server ever logs it. */
export function pairingAddress(site: string, code: string): string {
  return `${site}/pair#code=${encodeURIComponent(code)}`;
}
