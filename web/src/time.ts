// Times and durations in words.

const SECOND = 1000;
const MINUTE = 60 * SECOND;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

function count(amount: number, unit: string): string {
  return `${amount} ${unit}${amount === 1 ? "" : "s"}`;
}

/** Such as "2 minutes". Never "0 seconds", and never less than it is. */
export function duration(milliseconds: number): string {
  const seconds = Math.max(1, Math.ceil(milliseconds / SECOND));
  if (seconds < 90) return count(seconds, "second");
  const minutes = Math.ceil(milliseconds / MINUTE);
  if (minutes < 90) return count(minutes, "minute");
  return count(Math.ceil(milliseconds / HOUR), "hour");
}

/** Such as "9:05", for something that counts down. Null when the time is over. */
export function timeLeft(until: string, now: number): string | null {
  const seconds = Math.ceil((Date.parse(until) - now) / SECOND);
  if (Number.isNaN(seconds) || seconds <= 0) return null;
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** The time of day in the way this browser writes it. */
export function clockTime(at: string, zone?: string): string {
  return new Intl.DateTimeFormat(undefined, {
    hour: "numeric",
    minute: "2-digit",
    ...(zone === undefined ? {} : { timeZone: zone }),
  }).format(new Date(at));
}

/** The same, with the date when it is not within half a day from now. */
export function shortTime(at: string, zone?: string): string {
  const isNear = Math.abs(Date.parse(at) - Date.now()) < DAY / 2;
  return new Intl.DateTimeFormat(undefined, {
    day: isNear ? undefined : "numeric",
    month: isNear ? undefined : "long",
    hour: "numeric",
    minute: "2-digit",
    timeZone: zone,
  }).format(new Date(at));
}

export function date(at: string): string {
  return new Intl.DateTimeFormat(undefined, { dateStyle: "medium" }).format(new Date(at));
}

export function dateAndTime(at: string): string {
  return new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" }).format(
    new Date(at),
  );
}

/** Such as "24 March 2027", for a day that comes without a time. It is the same day everywhere. */
export function calendarDay(day: string): string {
  return new Intl.DateTimeFormat(undefined, { dateStyle: "long", timeZone: "UTC" }).format(
    new Date(`${day}T00:00:00Z`),
  );
}

/** Such as "1 minute 5 seconds", for how long a recording is. */
export function playingTime(seconds: number): string {
  const whole = Math.max(1, Math.round(seconds));
  const minutes = Math.floor(whole / 60);
  const rest = whole % 60;
  if (minutes === 0) return count(whole, "second");
  return `${count(minutes, "minute")}${rest === 0 ? "" : ` ${count(rest, "second")}`}`;
}

/** When the day of that moment began, by the calendar of this computer. */
export function startOfDay(time: number): number {
  return new Date(time).setHours(0, 0, 0, 0);
}

/** How many days there are from one moment to a later one, by the calendar of this computer. */
export function daysBetween(one: number, later: number): number {
  // Rounded, because a day with a clock change has 23 or 25 hours.
  return Math.round((startOfDay(later) - startOfDay(one)) / DAY);
}

/** "Today", "Yesterday" or the date, by the calendar of this computer. */
export function day(at: string, now: number): string {
  const days = daysBetween(Date.parse(at), now);
  if (days === 0) return "Today";
  if (days === 1) return "Yesterday";
  return new Intl.DateTimeFormat(undefined, { dateStyle: "full" }).format(new Date(at));
}
