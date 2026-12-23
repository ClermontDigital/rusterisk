import { useState } from "react";

import { type AuditEntry, type AuditPage, api } from "../api.ts";
import { describe } from "../audit.ts";
import { clockTime, dateAndTime, day } from "../time.ts";
import { Button, FormError, LoadState } from "../ui/form.tsx";
import { useAction, useLoad } from "../ui/hooks.ts";
import { WarningIcon } from "../ui/icons.tsx";
import { PageTitle } from "../ui/navigation.tsx";

const newest = (background: boolean, signal: AbortSignal) => api.audit(null, background, signal);

export function ActivityPage() {
  const [older, setOlder] = useState<AuditPage[]>([]);
  // With older entries below, newer ones on top would leave a gap between the two.
  const loaded = useLoad(newest, older.length === 0);
  const { data } = loaded;

  const entries = [data, ...older].flatMap((page) => page?.entries ?? []);
  const hasMore = (older.at(-1) ?? data)?.more ?? false;
  const loadOlder = useAction(async () => {
    const page = await api.audit(entries.at(-1)?.id ?? null);
    setOlder((older) => [...older, page]);
  });
  return (
    <>
      <PageTitle title="Activity" />
      <p>
        Who changed what, what was refused, and calls to emergency numbers. Nobody can change this
        record here.
      </p>
      <LoadState loaded={loaded} />
      {data !== null && entries.length === 0 && <p>Nothing has happened yet.</p>}
      {byDay(entries).map(({ name, entries }) => (
        <section key={name} className="day">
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

const MARKS = { change: null, refused: "Refused", emergency: "Emergency call" };

function Entry({ entry }: { entry: AuditEntry }) {
  const { kind, text } = describe(entry);
  return (
    <li className={kind}>
      <time dateTime={entry.at} title={dateAndTime(entry.at)}>
        {clockTime(entry.at)}
      </time>
      <p>
        {kind !== "change" && (
          <strong className="mark">
            <WarningIcon />
            {MARKS[kind]}:
          </strong>
        )}{" "}
        {text}
      </p>
      {entry.address !== null && <p className="hint">From {entry.address}</p>}
    </li>
  );
}

function byDay(entries: AuditEntry[]): { name: string; entries: AuditEntry[] }[] {
  const days: { name: string; entries: AuditEntry[] }[] = [];
  for (const entry of entries) {
    const name = day(entry.at, Date.now());
    const last = days.at(-1);
    if (last?.name === name) last.entries.push(entry);
    else days.push({ name, entries: [entry] });
  }
  return days;
}
