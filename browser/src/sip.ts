// The little of SIP that a page needs (RFC 3261, and RFC 7118 for a WebSocket). A connection loses
// nothing and keeps the order, so nothing here is ever said twice.

/** A request or a reply. */
export interface Message {
  /** Of a request. */
  method?: string;
  uri?: string;
  /** Of a reply. */
  code?: number;
  reason?: string;
  /** In their order, with their names as they came. */
  headers: [string, string][];
  body: string;
}

/** What the engine is called in every address. Nobody can look that name up. */
export const OFFICE = "rusterisk.invalid";

/** What every branch begins with (RFC 3261, 8.1.1.7). */
export const COOKIE = "z9hG4bK";

/** The short names of headers (RFC 3261, 7.3.3). */
const SHORT: Record<string, string> = {
  v: "via",
  f: "from",
  t: "to",
  i: "call-id",
  m: "contact",
  l: "content-length",
  c: "content-type",
  k: "supported",
  r: "refer-to",
};

const known = (name: string): string => {
  const lower = name.trim().toLowerCase();
  return SHORT[lower] ?? lower;
};

/** Reads one message. Null: it is none that we could do anything with. */
export function parse(text: string): Message | null {
  const end = text.indexOf("\r\n\r\n");
  if (end < 0) return null;
  const [start = "", ...lines] = text.slice(0, end).split("\r\n");
  const headers: [string, string][] = [];
  for (const line of lines) {
    // A line that begins with a space goes on with the one before (RFC 3261, 7.3.1).
    const last = headers.at(-1);
    if (/^[ \t]/.test(line) && last) {
      last[1] = `${last[1]} ${line.trim()}`;
      continue;
    }
    const colon = line.indexOf(":");
    if (colon <= 0) return null;
    headers.push([line.slice(0, colon).trim(), line.slice(colon + 1).trim()]);
  }
  const message: Message = { headers, body: "" };
  const reply = /^SIP\/2\.0 ([1-6][0-9]{2})(?: (.*))?$/.exec(start);
  if (reply) {
    message.code = Number(reply[1]);
    message.reason = reply[2] ?? "";
  } else {
    const request = /^([A-Z]+) (\S+) SIP\/2\.0$/.exec(start);
    if (!request) return null;
    message.method = request[1] ?? "";
    message.uri = request[2] ?? "";
  }
  const rest = text.slice(end + 4);
  const length = header(message, "Content-Length");
  // Over a WebSocket the length is the rest of the frame, and the header only has to agree with it.
  message.body = length === undefined ? rest : bytes(rest, Number(length));
  for (const name of ["Via", "From", "To", "Call-ID", "CSeq"]) {
    if (header(message, name) === undefined) return null;
  }
  return message;
}

/** The first so many bytes of a text, as it is on the wire. */
function bytes(text: string, length: number): string {
  if (!Number.isInteger(length) || length < 0) return text;
  const all = new TextEncoder().encode(text);
  return all.length <= length ? text : new TextDecoder().decode(all.slice(0, length));
}

/** Writes one message, with the length of its body. */
export function write(message: Message): string {
  const start =
    message.code === undefined
      ? `${message.method} ${message.uri} SIP/2.0`
      : `SIP/2.0 ${message.code} ${message.reason ?? ""}`.trimEnd();
  const length = new TextEncoder().encode(message.body).length;
  const headers = message.headers.filter(([name]) => known(name) !== "content-length");
  const lines = [...headers, ["Content-Length", String(length)]].map(
    ([name, value]) => `${name}: ${value}`,
  );
  return `${start}\r\n${lines.join("\r\n")}\r\n\r\n${message.body}`;
}

/** The first header with this name, whatever its letters are like. */
export function header(message: Message, name: string): string | undefined {
  return headers(message, name)[0];
}

/** All headers with this name, in their order. */
export function headers(message: Message, name: string): string[] {
  const wanted = known(name);
  return message.headers.filter(([one]) => known(one) === wanted).map(([, value]) => value);
}

/** The address in a header such as `From`: what stands between `<` and `>`, or before the first `;`. */
export function addressOf(value: string): string {
  const inside = /<([^>]*)>/.exec(value);
  if (inside) return inside[1] ?? "";
  return (value.split(";")[0] ?? "").trim();
}

/** A parameter behind the address, such as the tag. Never one that is inside the address. */
export function parameterOf(value: string, name: string): string | undefined {
  const after = value.includes(">") ? value.slice(value.lastIndexOf(">") + 1) : value;
  for (const part of after.split(";").slice(1)) {
    const [key = "", ...rest] = part.split("=");
    if (key.trim().toLowerCase() === name) return rest.join("=").trim();
  }
  return undefined;
}

export const tagOf = (value: string): string | undefined => parameterOf(value, "tag");

/** Who an address is for: what stands before the `@`, without signs written as percent. */
export function userOf(address: string): string {
  const found = /^sips?:([^@;?]*)@/i.exec(address) ?? /^tel:([^;?]*)/i.exec(address);
  const user = found?.[1] ?? "";
  try {
    return decodeURIComponent(user);
  } catch {
    return user;
  }
}

/** Whether this is the address that the engine writes for a caller who hides their number. */
export const isHidden = (address: string): boolean =>
  /@anonymous\.invalid(?:[;?]|$)/i.test(address);

/** The name that people see, if a header such as `From` has one. */
export function nameOf(value: string): string | null {
  const quoted = /^\s*"((?:[^"\\]|\\.)*)"\s*</.exec(value);
  if (quoted) return (quoted[1] ?? "").replace(/\\(.)/g, "$1") || null;
  const plain = /^([^<"]*)</.exec(value);
  return plain?.[1]?.trim() || null;
}

/** The number and the method of `CSeq`. */
export function sequenceOf(message: Message): { number: number; method: string } | null {
  const found = /^(\d+)\s+([A-Z]+)$/.exec(header(message, "CSeq") ?? "");
  return found ? { number: Number(found[1]), method: found[2] ?? "" } : null;
}

/** The branch of the first `Via`, which names one exchange of a request and its replies. */
export function branchOf(message: Message): string | undefined {
  const via = header(message, "Via") ?? "";
  return /;\s*branch=([^;,\s]+)/i.exec(via)?.[1];
}

/** A number as people type it, as the engine wants it. Null: it is none. */
export function dialled(text: string): string | null {
  const number = text.replace(/[\s\-.()]/g, "");
  return /^\+?[0-9*#]+$/.test(number) && number.length <= 32 ? number : null;
}

/** The numbers for help in an emergency. `docs/ARCHITECTURE.md` has the same list. */
const EMERGENCY = [
  "000",
  "0000",
  "106",
  "110",
  "111",
  "112",
  "117",
  "118",
  "119",
  "911",
  "933",
  "999",
];

/** Whether a number is one for help in an emergency. A page never dials those. */
export function isEmergency(number: string): boolean {
  const national = number.startsWith("+61") ? number.slice(3) : number;
  return EMERGENCY.includes(national.endsWith("#") ? national.slice(0, -1) : national);
}

/** The address of a number at the engine. `#` cannot stand in an address as it is. */
export function addressFor(number: string): string {
  return `sip:${number.replace(/#/g, "%23")}@${OFFICE}`;
}

/** The reply to a request, with what every reply has to bring back (RFC 3261, 8.2.6.2). */
export function replyTo(
  request: Message,
  code: number,
  reason: string,
  tag: string | null,
  more: [string, string][] = [],
  body = "",
): Message {
  const kept = request.headers.filter(([name]) =>
    ["via", "from", "call-id", "cseq"].includes(known(name)),
  );
  const to = header(request, "To") ?? "";
  const withTag = tag !== null && tagOf(to) === undefined ? `${to};tag=${tag}` : to;
  return { code, reason, headers: [...kept, ["To", withTag], ...more], body };
}
