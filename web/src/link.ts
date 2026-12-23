// A link from a mail, such as "/voicemail#key=...". What is after the "#" is never sent to a server
// or written to its log.

export interface MailLink {
  /** To play one message, or to say that the address is right. */
  use: "play" | "confirm";
  key: string;
}

/** Null when there is no key, or something that cannot be one, because the link was cut or changed. */
export function readLink(hash: string): MailLink | null {
  const parts = new URLSearchParams(hash.replace(/^#/, ""));
  const confirm = parts.get("confirm");
  const key = confirm ?? parts.get("key") ?? "";
  // It is sent in a header, which cannot carry everything.
  if (!/^[\x21-\x7e]{1,200}$/.test(key)) return null;
  return { use: confirm === null ? "play" : "confirm", key };
}
