import { useState } from "react";
import { api, type LineList, type Office } from "../api.ts";
import { apart } from "../extensions.ts";
import { lineApi } from "../line-api.ts";
import {
  deskPhones,
  MOST_OFFICES,
  officeName,
  saidToStandHere,
  somePhones,
  whereItsPhonesAre,
  withoutAreaCode,
  withoutLine,
} from "../offices.ts";
import { linePath } from "../route.ts";
import { Button, LoadState } from "../ui/form.tsx";
import { useLoad } from "../ui/hooks.ts";
import { Link, PageTitle } from "../ui/navigation.tsx";
import {
  AddOffice,
  ChangeOffice,
  PlacePhones,
  RemoveOffice,
  RenameOffice,
} from "../ui/office-dialogs.tsx";

type Open =
  { dialog: "add" | "phones" } | { dialog: "change" | "rename" | "remove"; office: Office };

export function OfficesPage() {
  const offices = useLoad(lineApi.offices);
  const lines = useLoad(lineApi.lines);
  const people = useLoad(api.extensions);
  const [open, setOpen] = useState<Open | null>(null);
  const all = offices.data ?? [];
  const isOne = all.length === 1;
  const lacks = withoutAreaCode(all);
  const extensions = people.data ?? [];
  const phones = deskPhones(extensions);
  const nowhere = phones.filter(({ office }) => office === null);
  const list = lines.data;
  const props = {
    list,
    onChanged: () => {
      offices.reload();
      people.reload();
    },
    onClose: () => setOpen(null),
  };
  return (
    <>
      <p className="back">
        <Link href="/lines">Lines</Link>
      </p>
      <div className="page-top">
        <PageTitle title="Offices" />
        {all.length > 0 && all.length < MOST_OFFICES && lacks === undefined && (
          <Button look="main" onClick={() => setOpen({ dialog: "add" })}>
            Add office
          </Button>
        )}
      </div>
      <p>
        The office that a phone is in decides which line its calls take, and which address emergency
        services see when somebody calls 000 from it.
      </p>
      <LoadState loaded={offices} />
      <LoadState loaded={lines} />
      {lacks !== undefined && (
        <p>
          Before you can add another office, {apart(lacks.name)} needs an area code. Choose "Change"
          for that.
        </p>
      )}
      {all.length >= MOST_OFFICES && (
        <p>There are {all.length} offices, and that is the most that there can be.</p>
      )}
      <ul className="rows">
        {all.map((office) => (
          <OfficeRow key={office.id} {...{ office, isOne, list }} onOpen={setOpen} />
        ))}
      </ul>

      {all.length > 1 && (
        <>
          <h2>Where the desk phones stand</h2>
          <LoadState loaded={people} />
          <p>
            A phone that calls from a network of an office is in that office. For every other desk
            phone, say here where it stands. If nobody has, it counts as being in the office whose
            number its extension shows, and otherwise in {officeName(all[0]?.id ?? null, all)}.
          </p>
          {nowhere.length > 0 && (
            <p>
              <strong>Nobody has said it of {somePhones(nowhere)}.</strong>
            </p>
          )}
          {phones.length > 0 && (
            <div className="buttons">
              <Button onClick={() => setOpen({ dialog: "phones" })}>
                Say where desk phones stand
              </Button>
            </div>
          )}
        </>
      )}

      {open?.dialog === "add" && <AddOffice {...props} />}
      {open?.dialog === "change" && <ChangeOffice {...props} office={open.office} />}
      {open?.dialog === "rename" && <RenameOffice {...props} office={open.office} />}
      {open?.dialog === "remove" && <RemoveOffice {...props} office={open.office} />}
      {open?.dialog === "phones" && (
        <PlacePhones {...props} offices={all} extensions={extensions} />
      )}
    </>
  );
}

interface RowProps {
  office: Office;
  /** Then nothing has to be told apart. */
  isOne: boolean;
  list: LineList | null;
  onOpen: (open: Open) => void;
}

function OfficeRow({ office, isOne, list, onOpen }: RowProps) {
  const name = apart(office.name);
  const own = list?.items.filter((line) => line.office === office.id) ?? [];
  const lacks = list && withoutLine(office, list.items);
  const where = whereItsPhonesAre(office, !isOne);
  return (
    <li>
      <div>
        <h2 dir="auto">{office.name}</h2>
        <p>
          {office.area_code === null
            ? "Nobody has said its area code yet."
            : `Its area code is ${office.area_code}.`}
        </p>
        {own.length > 0 && (
          <p>
            {own.length === 1 ? "Its phone line: " : "Its phone lines: "}
            {own.map(({ id, name }, place) => (
              <span key={id}>
                {place > 0 && ", "}
                <Link href={linePath(id)}>{name}</Link>
              </span>
            ))}
          </p>
        )}
        {lacks && <p>{lacks}</p>}
        {where && <p>{where}</p>}
        {!isOne && <p>{saidToStandHere(office)}</p>}
      </div>
      <div className="buttons">
        <Button
          aria-label={`Change the office ${name}`}
          onClick={() => onOpen({ dialog: "change", office })}
        >
          Change
        </Button>
        <Button
          aria-label={`Rename the office ${name}`}
          onClick={() => onOpen({ dialog: "rename", office })}
        >
          Rename
        </Button>
        {!isOne && (
          <Button
            aria-label={`Remove the office ${name}`}
            onClick={() => onOpen({ dialog: "remove", office })}
          >
            Remove
          </Button>
        )}
      </div>
    </li>
  );
}
