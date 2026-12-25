import { useCallback, useState } from "react";

import { type AuditEntry, type AuditPage, api, type Only } from "../api.ts";
import { describe, outOfPlace, timeOf } from "../audit.ts";
import { sentenceList } from "../sentence.ts";
import { clockTime, dateAndTime, day, startOfDay } from "../time.ts";
import { Button, FormError, LoadState } from "../ui/form.tsx";
import { useAction, useLoad } from "../ui/hooks.ts";
import { WarningIcon } from "../ui/icons.tsx";
import { focusTitle, PageTitle } from "../ui/navigation.tsx";

export function ActivityPage() {
  const [only, setOnly] = useState<Only>(null);
  return (
    <>
      <PageTitle title="Activity" />
      <p>
        Who changed what, what was refused, and calls to emergency numbers. Nobody can change this
        record here. A call can be missing, so a missing entry does not prove that nobody called.
      </p>
      <p>
        The times are those of the clock in the phone system. If it was wrong, an entry can stand
        under another day.
      </p>
      <details>
        <summary>Which calls can be missing</summary>
        <p>
          Most calls to an emergency number have an entry of their own here. If somebody calls again
          and again, most of the later calls are only counted: from the 21st call of a phone within
          ten minutes, and sooner if there are very many calls. An entry then says how many more
          calls have none.
        </p>
        <p>
          If the call engine breaks down or loses its power, some calls from the last 20 minutes can
          be missing. A call can also be missing if it never reached the call engine, or if the
          phone could not sign in.
        </p>
        <p>
          The newest 1,000 entries about emergency numbers are kept, and besides them the first and
          the last one of each phone.
        </p>
      </details>
      <label className="check">
        <input
          type="checkbox"
          checked={only !== null}
          onChange={(event) => setOnly(event.target.checked ? "emergencies" : null)}
        />
        Show only calls to emergency numbers
      </label>
      {/* Each begins anew, so that nothing of the other is taken for a part of it. */}
      <Entries key={only} only={only} />
    </>
  );
}

interface OlderPage extends AuditPage {
  /** The entry that stood last when this was asked for. */
  after: number | null;
}

/** Whether each page goes on where the one before it ends. If not, there is a gap between them. */
function areJoined(newest: AuditPage | null, older: OlderPage[]): boolean {
  let last = newest?.entries.at(-1)?.id ?? null;
  return older.every(({ after, entries }) => {
    const isJoined = after === last;
    last = entries.at(-1)?.id ?? last;
    return isJoined;
  });
}

function Entries({ only }: { only: Only }) {
  const [older, setOlder] = useState<OlderPage[]>([]);
  const newest = useCallback(
    (background: boolean, signal: AbortSignal) => api.audit(only, null, background, signal),
    [only],
  );
  // With older entries below, newer ones on top would leave a gap between the two.
  const loaded = useLoad(newest, older.length === 0);
  const { data } = loaded;
  // An answer can come after the list has begun again.
  if (!areJoined(data, older)) setOlder([]);

  const entries = [data, ...older].flatMap((page) => page?.entries ?? []);
  const hasMore = (older.at(-1) ?? data)?.more ?? false;
  const loadOlder = useAction(async () => {
    const after = entries.at(-1)?.id ?? null;
    const page = await api.audit(only, after);
    setOlder((older) => [...older, { ...page, after }]);
  });
  const showNewest = () => {
    setOlder([]);
    loaded.reload();
    // The button goes, and the list begins again below the title.
    focusTitle();
  };
  return (
    <>
      <LoadState loaded={loaded} />
      {older.length > 0 && (
        <>
          <p>While older activity is shown, newer activity does not appear here by itself.</p>
          <div className="buttons">
            <Button onClick={showNewest}>Show the newest</Button>
          </div>
        </>
      )}
      {data !== null && entries.length === 0 && (
        <p>
          {only === null
            ? "Nothing has happened yet."
            : "There is no entry about a call to an emergency number."}
        </p>
      )}
      <OutOfPlace calls={outOfPlace(entries)} />
      {byDay(entries).map(({ key, name, entries }) => (
        <section key={key} className="day">
          <h2>{name}</h2>
          <ul className="activity">
            {entries.map((entry) => (
              <Entry key={entry.id} entry={entry} />
            ))}
          </ul>
        </section>
      ))}
      <FormError error={loadOlder.error} />
      {hasMore && (
        <div className="buttons">
          <Button onClick={() => loadOlder.submit()} aria-disabled={loadOlder.busy}>
            Show older activity
          </Button>
        </div>
      )}
    </>
  );
}

/** What is new in the record has to be found, whatever its time says. */
function OutOfPlace({ calls }: { calls: AuditEntry[] }) {
  if (calls.length === 0) return null;
  const now = Date.now();
  const days = sentenceList([...new Set(calls.map((call) => day(timeOf(call), now)))]);
  const text =
    calls.length === 1
      ? `A new call to an emergency number may not be at the top. Look under ${days}. Its time ` +
        "may be wrong, or it was saved late."
      : `${calls.length} new calls to emergency numbers may not be at the top. Look under ` +
        `${days}. Their times may be wrong, or they were saved late.`;
  return (
    <p className="once">
      <WarningIcon />
      <span>{text}</span>
    </p>
  );
}

const MARKS = { change: null, refused: "Refused", emergency: "Emergency call" };

function Entry({ entry }: { entry: AuditEntry }) {
  const { kind, text, notes } = describe(entry);
  const at = timeOf(entry);
  return (
    <li className={kind}>
      {entry.clock_wrong ? (
        <span />
      ) : (
        <time dateTime={at} title={dateAndTime(at)}>
          {clockTime(at)}
        </time>
      )}
      <div>
        <p>
          {kind !== "change" && (
            <strong className="mark">
              <WarningIcon />
              {MARKS[kind]}:
            </strong>
          )}{" "}
          {text}
        </p>
        {notes.map((note) => (
          <p key={note}>{note}</p>
        ))}
      </div>
      {entry.address !== null && <p className="hint">From {entry.address}</p>}
    </li>
  );
}

interface Day {
  name: string;
  entries: AuditEntry[];
  /** What has a wrong time and was written down before one of these. */
  below: AuditEntry[];
}

/**
 * Each day once, the newest first. A call from just before midnight can be written down after it.
 * Within a day everything stays in the order of the record.
 *
 * What has a wrong time comes right below the day of what was written down after it. If it were at
 * the top, a clock that falls back would put all that is old above a new call for help.
 */
function byDay(entries: AuditEntry[]): { key: string; name: string; entries: AuditEntry[] }[] {
  const now = Date.now();
  const days = new Map<number, Day>();
  const first: AuditEntry[] = [];
  let below = first;
  for (const entry of entries) {
    if (entry.clock_wrong) {
      below.push(entry);
      continue;
    }
    const at = timeOf(entry);
    const start = startOfDay(Date.parse(at));
    const one: Day = days.get(start) ?? { name: day(at, now), entries: [], below: [] };
    days.set(start, one);
    one.entries.push(entry);
    below = one.below;
  }
  const name = "Time not known";
  const sorted = [...days].sort(([a], [b]) => b - a);
  const all = sorted.flatMap(([start, one]) => [
    { key: `${start}`, name: one.name, entries: one.entries },
    { key: `below ${start}`, name, entries: one.below },
  ]);
  return [{ key: "first", name, entries: first }, ...all].filter((one) => one.entries.length > 0);
}
