// Which page belongs to which address. The server knows the same addresses, see
// docs/ARCHITECTURE.md.

export type Route =
  | { page: "extensions" }
  | { page: "extension"; number: string }
  | { page: "groups" }
  | { page: "activity" }
  | { page: "account" }
  | { page: "setup" }
  | { page: "pair" }
  | { page: "voicemail" }
  | { page: "unknown" };

export function parseRoute(path: string): Route {
  switch (path) {
    case "/":
      return { page: "extensions" };
    case "/groups":
      return { page: "groups" };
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
  const number = /^\/extensions\/([1-9][0-9]{1,5})$/.exec(path)?.[1];
  return number === undefined ? { page: "unknown" } : { page: "extension", number };
}

export function extensionPath(number: string): string {
  return `/extensions/${encodeURIComponent(number)}`;
}

/** What a pairing QR code says. The code is after the "#", so that no server ever logs it. */
export function pairingAddress(site: string, code: string): string {
  return `${site}/pair#code=${encodeURIComponent(code)}`;
}
