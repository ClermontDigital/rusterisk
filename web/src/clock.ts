// The clock of this computer can be wrong. Everything that ends at a certain time ends by the
// server's clock, so the page counts by that one too.

let ahead = 0;

/** Of an answer that took longer, nobody knows when the server wrote it. */
const MOST_ON_THE_WAY = 10_000;

/** How wrong one answer can leave `serverNow`: half of that way, and what the header leaves out. */
export const MOST_WRONG = MOST_ON_THE_WAY / 2 + 1_000;

/** Learns the server's time from the `Date` of an answer. */
export function learnServerTime(date: string | null, sent: number, received: number): void {
  const time = date === null ? Number.NaN : Date.parse(date);
  const took = received - sent;
  // The computer may have slept meanwhile, or somebody has set its clock, also back.
  if (Number.isNaN(time) || took < 0 || took > MOST_ON_THE_WAY) return;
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
