import { useState } from "react";
import { api, type LineList, type Office, type PhoneLine } from "../api.ts";
import { apart } from "../extensions.ts";
import { extensionName, type Places } from "../groups.ts";
import { lineElsewhere, linesOf } from "../help.ts";
import { lineApi } from "../line-api.ts";
import { ALL_IS_DONE, missingForHelp } from "../lines.ts";
import { shownNumber } from "../our-numbers.ts";
import { linePath } from "../route.ts";
import { Button, LoadState } from "../ui/form.tsx";
import { useLoad } from "../ui/hooks.ts";
import { Link, PageTitle } from "../ui/navigation.tsx";
import { ChooseCallback, RemoveCallback } from "../ui/route-dialogs.tsx";
import { NotUsed } from "./lines.tsx";

interface Open {
  dialog: "choose" | "remove";
  line: PhoneLine;
}

export function EmergencyPage() {
  const lines = useLoad(lineApi.lines);
  const offices = useLoad(lineApi.offices);
  const people = useLoad(api.extensions);
  const [open, setOpen] = useState<Open | null>(null);
  const { data: list, reload } = lines;
  const places: Places = { extensions: people.data ?? [], groups: [] };
  const all = offices.data ?? [];
  const props = open !== null &&
    list !== null && {
      line: open.line,
      list,
      extensions: places.extensions,
      onChanged: reload,
      onClose: () => setOpen(null),
    };
  return (
    <>
      <PageTitle title="Calls to 000" />
      <p>
        Here you see over which line each office calls 000, what is still missing for that, and who
        is rung when emergency services call back.
      </p>
      <LoadState loaded={lines} />
      <LoadState loaded={offices} />
      <LoadState loaded={people} />
      {list !== null && (
        <>
          <NotUsed list={list} what={null} />
          <p>
            <strong>Never try it by calling 000.</strong> No page can tell whether such a call gets
            through. Without power or internet these phones cannot call at all, so keep a mobile
            phone at hand.
          </p>
          {all.map((office) => (
            <OfficeForHelp
              key={office.id}
              office={office}
              list={list}
              offices={all}
              places={places}
              // Without them, the list of choices would lack what is chosen now.
              onOpen={people.data === null ? null : setOpen}
            />
          ))}
          {list.items.length > 0 && all.length > 0 && (
            <>
              <h2>Which address they see</h2>
              <p>
                Emergency services see the number of the line, and the street address that the
                provider has written down for it. Ask the provider which one that is. It has to be
                the address of the office where the phones are.
              </p>
            </>
          )}
        </>
      )}
      {props && open?.dialog === "choose" && <ChooseCallback {...props} />}
      {props && open?.dialog === "remove" && <RemoveCallback {...props} />}
    </>
  );
}

interface OfficeProps {
  office: Office;
  offices: Office[];
  list: LineList;
  places: Places;
  onOpen: ((open: Open) => void) | null;
}

function OfficeForHelp({ office, offices, list, places, onOpen }: OfficeProps) {
  const own = linesOf(office, list.items);
  const other = lineElsewhere(office, list.items);
  return (
    <>
      <h2 dir="auto">{office.name}</h2>
      {own.length === 0 && other === undefined && (
        <p>
          There is no phone line for calls to 000. In an emergency, call from a mobile phone.{" "}
          <Link href="/lines">Go to the lines</Link>
        </p>
      )}
      {own.length === 0 && other !== undefined && (
        <p>
          This office has no phone line of its own. Calls to 000 from here are to go over the line{" "}
          <Link href={linePath(other.id)}>{other.name}</Link> of{" "}
          {apart(offices.find(({ id }) => id === other.office)?.name ?? "another office")}.
          Emergency services then see {shownNumber(other.main_number)}, and may go to the address of
          that office.
        </p>
      )}
      {own.length > 1 && <p>A call to 000 tries these lines in this order.</p>}
      {own.length > 0 && (
        <ol className="rows">
          {own.map((line) => (
            <LineForHelp key={line.id} {...{ line, places, onOpen }} />
          ))}
        </ol>
      )}
    </>
  );
}

interface LineProps {
  line: PhoneLine;
  places: Places;
  onOpen: OfficeProps["onOpen"];
}

function LineForHelp({ line, places, onOpen }: LineProps) {
  // The page has said the first of these above, for all of them.
  const reasons = missingForHelp({
    ...line,
    emergency_missing: line.emergency_missing.filter((reason) => reason !== "not_used_yet"),
  });
  const { callback } = line;
  return (
    <li>
      <div>
        <h3 dir="auto">
          <Link href={linePath(line.id)}>{line.name}</Link>
        </h3>
        <p>It shows {shownNumber(line.main_number)}.</p>
        {callback !== null && (
          <p>{extensionName(callback, places.extensions)} is rung when they call back.</p>
        )}
        {reasons.map((reason) => (
          <p key={reason}>{reason}</p>
        ))}
        {line.emergency_missing.length === 0 && <p>{ALL_IS_DONE}</p>}
      </div>
      {onOpen !== null && (
        <div className="buttons">
          <Button
            aria-label={`${callback === null ? "Choose" : "Change"} who is rung for ${apart(line.name)}`}
            onClick={() => onOpen({ dialog: "choose", line })}
          >
            {callback === null ? "Choose who is rung" : "Change"}
          </Button>
          {callback !== null && (
            <Button
              aria-label={`Remove who is rung for ${apart(line.name)}`}
              onClick={() => onOpen({ dialog: "remove", line })}
            >
              Remove
            </Button>
          )}
        </div>
      )}
    </li>
  );
}
