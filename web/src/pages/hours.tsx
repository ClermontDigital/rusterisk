import { useState } from "react";
import type { Hours, OurNumber } from "../api.ts";
import { serverNow } from "../clock.ts";
import { apart } from "../extensions.ts";
import {
  daysInOrder,
  hoursInOrder,
  isOver,
  MOST_HOURS,
  numbersBy,
  specialWords,
  weekWords,
  zoneName,
} from "../hours.ts";
import { lineApi } from "../line-api.ts";
import { shownNumber } from "../our-numbers.ts";
import { sentenceList } from "../sentence.ts";
import { Button, LoadState } from "../ui/form.tsx";
import { useLoad } from "../ui/hooks.ts";
import { EditHours, RemoveHours, SpecialDays } from "../ui/hours-dialogs.tsx";
import { Link, PageTitle } from "../ui/navigation.tsx";

type Open = { dialog: "add" } | { dialog: "change" | "days" | "remove"; hours: Hours };

/** The next days that differ. The dialog has all of them. */
const NEXT_DAYS = 3;
/** With more of them, a sentence helps nobody. */
const SOME_NUMBERS = 5;
/** Whether somebody is there changes with the clock, so a page that stays open asks again. */
const ASKS_EVERY = 60_000;

export function HoursPage() {
  const loaded = useLoad(lineApi.hours, true, ASKS_EVERY);
  const numbers = useLoad(lineApi.numbers);
  const [open, setOpen] = useState<Open | null>(null);
  const { data } = loaded;
  const all = hoursInOrder(data?.items ?? []);
  const zone = data?.zone ?? "UTC";
  // As they are now, or as they were when they have gone since the dialog was opened.
  const current = (old: Hours) => all.find(({ id }) => id === old.id) ?? old;
  const props = { zone, onChanged: loaded.reload, onClose: () => setOpen(null) };
  const add = (
    <Button look="main" onClick={() => setOpen({ dialog: "add" })}>
      Add hours
    </Button>
  );
  return (
    <>
      <p className="back">
        <Link href="/numbers">Numbers</Link>
      </p>
      <div className="page-top">
        <PageTitle title="Opening hours" />
        {data !== null && all.length < MOST_HOURS && add}
      </div>
      <p>
        They say when somebody is there. At all other times, calls to a number can go somewhere
        else. You choose that for each number on the page <Link href="/numbers">Numbers</Link>.
      </p>
      <LoadState loaded={loaded} />
      <LoadState loaded={numbers} />
      {data !== null && all.length === 0 && (
        <div className="empty">
          <h2>Add the first hours</h2>
          <p>Until then, calls to a number go the same way day and night.</p>
        </div>
      )}
      {all.length >= MOST_HOURS && (
        <p>There are {all.length} of them, and that is the most that there can be.</p>
      )}
      <ul className="rows">
        {all.map((hours) => (
          <HoursRow
            key={hours.id}
            {...{ hours, zone }}
            numbers={numbers.data}
            onOpen={(dialog) => setOpen({ dialog, hours })}
          />
        ))}
      </ul>
      {open?.dialog === "add" && <EditHours {...props} hours={null} />}
      {open?.dialog === "change" && <EditHours {...props} hours={current(open.hours)} />}
      {open?.dialog === "days" && <SpecialDays {...props} hours={current(open.hours)} />}
      {open?.dialog === "remove" && <RemoveHours {...props} hours={current(open.hours)} />}
    </>
  );
}

interface RowProps {
  hours: Hours;
  zone: string;
  numbers: OurNumber[] | null;
  onOpen: (dialog: "change" | "days" | "remove") => void;
}

function HoursRow({ hours, zone, numbers, onOpen }: RowProps) {
  const name = apart(hours.name);
  const now = serverNow();
  const coming = daysInOrder(hours.special).filter((day) => !isOver(day, hours.zone ?? zone, now));
  return (
    <li>
      <div>
        <h2 dir="auto">{hours.name}</h2>
        <p>
          <strong>{hours.is_open ? "Open now." : "Closed now."}</strong> {weekWords(hours.week)}
        </p>
        {hours.zone !== null && <p>The clocks in {zoneName(hours.zone)} count.</p>}
        {coming.slice(0, NEXT_DAYS).map((day) => (
          <p key={day.date}>{specialWords(day)}.</p>
        ))}
        {coming.length > NEXT_DAYS && (
          <p>{coming.length - NEXT_DAYS} more days differ after that.</p>
        )}
        {numbers !== null && <p>{usedBy(numbersBy(hours, numbers))}</p>}
      </div>
      <div className="buttons">
        <Button aria-label={`Change the hours ${name}`} onClick={() => onOpen("change")}>
          Change
        </Button>
        <Button aria-label={`Days that differ in the hours ${name}`} onClick={() => onOpen("days")}>
          Days that differ
        </Button>
        <Button aria-label={`Remove the hours ${name}`} onClick={() => onOpen("remove")}>
          Remove
        </Button>
      </div>
    </li>
  );
}

function usedBy(numbers: OurNumber[]): string {
  if (numbers.length === 0) return "No number goes by them yet.";
  if (numbers.length > SOME_NUMBERS) return `${numbers.length} numbers go by them.`;
  const all = sentenceList(numbers.map(({ number }) => shownNumber(number)));
  return `${all} ${numbers.length === 1 ? "goes" : "go"} by them.`;
}
