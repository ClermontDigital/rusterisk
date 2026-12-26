import { useState } from "react";
import { api, type Hours, type OurNumber, type PhoneLine } from "../api.ts";
import type { Places } from "../groups.ts";
import { lineApi } from "../line-api.ts";
import {
  AT_ONCE,
  goesTo,
  goesWhenClosed,
  lineName,
  MOST_NUMBERS,
  searchNumbers,
} from "../numbers.ts";
import { shownNumber } from "../our-numbers.ts";
import { whoShows } from "../outside.ts";
import { Button, Field, LoadState } from "../ui/form.tsx";
import { useLoad } from "../ui/hooks.ts";
import { Link, PageTitle } from "../ui/navigation.tsx";
import { AddNumbers, ChangeNumbers, NameNumber, RemoveNumbers } from "../ui/number-dialogs.tsx";
import { NotUsed, SettingsMissing } from "./lines.tsx";

type Open =
  | { dialog: "add" }
  | { dialog: "name"; number: OurNumber }
  | { dialog: "change" | "remove"; numbers: OurNumber[] };

/** With more than this, somebody looks for a number faster than through all of them. */
const MANY = 12;

export function NumbersPage() {
  const loaded = useLoad(lineApi.numbers);
  const lines = useLoad(lineApi.lines);
  const people = useLoad(api.extensions);
  const groups = useLoad(api.groups);
  const times = useLoad(lineApi.hours);
  const [open, setOpen] = useState<Open | null>(null);
  const [query, setQuery] = useState("");
  /** Null: nobody chooses several. */
  const [chosen, setChosen] = useState<string[] | null>(null);
  const close = () => setOpen(null);
  const { data, reload } = loaded;
  const numbers = data ?? [];
  const list = lines.data;
  const all = list?.items ?? [];
  const places: Places = { extensions: people.data ?? [], groups: groups.data ?? [] };
  // Without them, a list of choices would lack what is chosen now.
  const isKnown =
    list !== null && people.data !== null && groups.data !== null && times.data !== null;
  const hours = times.data?.items ?? [];
  const missing = list?.settings_missing ?? [];
  const isFull = numbers.length >= MOST_NUMBERS;
  const canAdd = data !== null && isKnown && all.length > 0 && missing.length === 0 && !isFull;
  const found = searchNumbers(numbers, query, places, all, hours);
  // Somebody else can have removed one of them.
  const several = numbers.filter(({ number }) => chosen?.includes(number));
  const changed = () => {
    setChosen(null);
    reload();
  };
  return (
    <>
      <div className="page-top">
        <PageTitle title="Numbers" />
        {canAdd && (
          <Button look="main" onClick={() => setOpen({ dialog: "add" })}>
            Add numbers
          </Button>
        )}
      </div>
      <p>
        People outside call you at these numbers. Here you say where those calls go. While you are
        closed, they can go somewhere else: <Link href="/hours">Opening hours</Link>.
      </p>
      <LoadState loaded={loaded} />
      <LoadState loaded={lines} />
      <LoadState loaded={people} />
      <LoadState loaded={groups} />
      <LoadState loaded={times} />
      {list !== null && (
        <>
          <NotUsed list={list} what="Numbers" />
          <SettingsMissing missing={missing} />
          {all.length === 0 && missing.length === 0 && (
            <div className="empty">
              <h2>Add a line first</h2>
              <p>
                Numbers belong to a line, and the first one comes with it.{" "}
                <Link href="/lines">Go to the lines</Link>.
              </p>
            </div>
          )}
        </>
      )}
      {isFull && <p>There are {numbers.length} numbers, and that is the most that there can be.</p>}

      {numbers.length > MANY && (
        <Field
          label="Search by number, name or where calls go"
          type="search"
          required={false}
          value={query}
          onChange={setQuery}
        />
      )}
      {isKnown && numbers.length > 1 && (
        <Several
          chosen={chosen}
          several={several}
          found={found}
          onChoose={setChosen}
          onOpen={(dialog) => setOpen({ dialog, numbers: several })}
        />
      )}
      {numbers.length > 0 && found.length === 0 && (
        <p>Nothing matches. Check the spelling, or search for less.</p>
      )}
      {found.length > 0 && (
        <ul className="rows">
          {found.map((number) => (
            <NumberRow
              key={number.number}
              number={number}
              lines={all}
              {...{ places, hours }}
              isChosen={chosen?.includes(number.number) ?? null}
              onChoose={(isIn) =>
                setChosen((chosen) =>
                  isIn
                    ? [...(chosen ?? []), number.number]
                    : (chosen ?? []).filter((other) => other !== number.number),
                )
              }
              onOpen={isKnown ? setOpen : null}
            />
          ))}
        </ul>
      )}

      {open?.dialog === "add" && (
        <AddNumbers lines={all} {...{ places, hours }} onChanged={reload} onClose={close} />
      )}
      {open?.dialog === "name" && (
        <NameNumber number={open.number} onChanged={reload} onClose={close} />
      )}
      {open?.dialog === "change" && (
        <ChangeNumbers
          numbers={open.numbers}
          lines={all}
          {...{ places, hours }}
          onChanged={changed}
          onClose={close}
        />
      )}
      {open?.dialog === "remove" && (
        <RemoveNumbers numbers={open.numbers} onChanged={changed} onClose={close} />
      )}
    </>
  );
}

interface SeveralProps {
  chosen: string[] | null;
  several: OurNumber[];
  /** Those that are shown. */
  found: OurNumber[];
  onChoose: (chosen: string[] | null) => void;
  onOpen: (dialog: "change" | "remove") => void;
}

/** A block of numbers is changed at once, and not a hundred times. */
function Several({ chosen, several, found, onChoose, onOpen }: SeveralProps) {
  if (chosen === null) {
    return (
      <div className="buttons">
        <Button onClick={() => onChoose([])}>Choose several</Button>
      </div>
    );
  }
  const count = several.length;
  const isRight = count > 0 && count <= AT_ONCE;
  const hasMain = several.some(({ is_main }) => is_main);
  const shown = found.map(({ number }) => number);
  return (
    <>
      <p role="status">
        {count === 0 ? "None chosen yet." : `${count} chosen.`}
        {count > AT_ONCE && ` The most at once is ${AT_ONCE}.`}
        {hasMain && " The main number of a line is with them, so they cannot be removed."}
      </p>
      <div className="buttons">
        {isRight && <Button onClick={() => onOpen("change")}>Change</Button>}
        {isRight && !hasMain && <Button onClick={() => onOpen("remove")}>Remove</Button>}
        <Button onClick={() => onChoose([...new Set([...chosen, ...shown])])}>
          Choose all that are shown
        </Button>
        <Button onClick={() => onChoose(null)}>Stop choosing</Button>
      </div>
    </>
  );
}

interface RowProps {
  number: OurNumber;
  lines: PhoneLine[];
  places: Places;
  hours: Hours[];
  /** Null while nobody chooses several. */
  isChosen: boolean | null;
  onChoose: (isIn: boolean) => void;
  /** Null while something is missing that a dialog needs. */
  onOpen: ((open: Open) => void) | null;
}

function NumberRow({ number, lines, places, hours, isChosen, onChoose, onOpen }: RowProps) {
  const shown = shownNumber(number.number);
  const where = lineName(number.line, lines);
  const shows = whoShows(number, places.extensions);
  const closed = goesWhenClosed(number.when_closed, hours, places);
  const what = (
    <>
      {shown}
      {number.name !== null && (
        <>
          , <span dir="auto">{number.name}</span>
        </>
      )}
    </>
  );
  return (
    <li>
      <div>
        {isChosen === null ? (
          <h2>{what}</h2>
        ) : (
          <label className="check">
            <input
              type="checkbox"
              checked={isChosen}
              onChange={(event) => onChoose(event.target.checked)}
            />
            <strong>{what}</strong>
          </label>
        )}
        <p>Calls go {goesTo(number.target, places)}.</p>
        {closed !== null && <p>{closed}</p>}
        {number.is_main && <p>It is the main number of {where}.</p>}
        {!number.is_main && lines.length > 1 && <p>It is on {where}.</p>}
        {shows !== null && <p>{shows}</p>}
      </div>
      {isChosen === null && onOpen !== null && (
        <div className="buttons">
          <Button
            aria-label={`Change ${shown}`}
            onClick={() => onOpen({ dialog: "change", numbers: [number] })}
          >
            Change
          </Button>
          <Button
            aria-label={`Name of ${shown}`}
            onClick={() => onOpen({ dialog: "name", number })}
          >
            Name
          </Button>
          {!number.is_main && (
            <Button
              aria-label={`Remove ${shown}`}
              onClick={() => onOpen({ dialog: "remove", numbers: [number] })}
            >
              Remove
            </Button>
          )}
        </div>
      )}
    </li>
  );
}
