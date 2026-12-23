// The clock of this computer can be wrong. Everything that ends at a certain time ends by the
// server's clock, so the page counts by that one too.

let ahead = 0;

/** Learns the server's time from the `Date` of an answer. */
export function learnServerTime(date: string | null, sent: number, received: number): void {
  const time = date === null ? Number.NaN : Date.parse(date);
  if (Number.isNaN(time)) return;
  // The header has whole seconds, so on average half a second is missing.
  ahead = time + 500 - (sent + received) / 2;
}

/** How far the server's clock is ahead of this one, in milliseconds. */
export function serverIsAhead(): number {
  return ahead;
}

export function serverNow(): number {
  return Date.now() + ahead;
}
