import { useState } from "react";

import { api, type LineList, type Office, type PhoneLine } from "../api.ts";
import { apart } from "../extensions.ts";
import type { Places } from "../groups.ts";
import {
  callsTo,
  count,
  LEAST_MINUTES,
  NOBODY_CHOSEN,
  settingFor,
  whatCanBeCalled,
  whileNotUsed,
} from "../lines.ts";
import { ownMinutes } from "../outside.ts";
import { ADD_LINE, linePath } from "../route.ts";
import { Button, LoadState } from "../ui/form.tsx";
import { useLoad } from "../ui/hooks.ts";
import { WarningIcon } from "../ui/icons.tsx";
import { ChangeAreaCode, ChangeLimits, OrderLines, RenameOffice } from "../ui/line-dialogs.tsx";
import { Link, navigate, PageTitle } from "../ui/navigation.tsx";

type Open =
  | { dialog: "order" }
  | { dialog: "limits" }
  | { dialog: "rename-office" | "area-code"; office: Office };

export function LinesPage() {
  const lines = useLoad(api.lines);
  const limits = useLoad(api.limits);
  const offices = useLoad(api.offices);
  const people = useLoad(api.extensions);
  const groups = useLoad(api.groups);
  const [open, setOpen] = useState<Open | null>(null);
  const close = () => setOpen(null);
  const { data } = lines;
  const items = data?.items ?? [];
  const places: Places = { extensions: people.data ?? [], groups: groups.data ?? [] };
  const own = ownMinutes(places.extensions);
  return (
    <>
      <div className="page-top">
        <PageTitle title="Lines" />
        {data !== null && canAdd(data) && (
          <Button look="main" onClick={() => navigate(ADD_LINE)}>
            Add line
          </Button>
        )}
      </div>
      <p>
        A line leads to a phone provider. Calls to the outside go over it, and calls to your numbers
        come in on it.
      </p>
      <LoadState loaded={lines} />
      {data !== null && (
        <>
          <NotUsed list={data} what="Lines" />
          <WhyNoneCanBeAdded list={data} />
        </>
      )}
      {data !== null && items.length === 0 && canAdd(data) && (
        <div className="empty">
          <h2>Add the first line</h2>
          <p>
            You need the letter in which your provider says how to connect. The next page has a text
            that asks the provider for all of it.
          </p>
        </div>
      )}
      {items.length > 0 && (
        <>
          <ol className="rows">
            {items.map((line) => (
              <LineRow key={line.id} line={line} offices={offices.data ?? []} places={places} />
            ))}
          </ol>
          {items.length > 1 && (
            <div className="buttons">
              <Button onClick={() => setOpen({ dialog: "order" })}>Change the order</Button>
            </div>
          )}
        </>
      )}

      {items.length > 0 && (
        <>
          <h2>Limits for calls to the outside</h2>
          <LoadState loaded={limits} />
          {limits.data !== null && (
            <>
              <p>
                In 24 hours, everybody together can call for {count(limits.data.minutes_a_day)}{" "}
                minutes, and one extension for {count(limits.data.extension_minutes_a_day)}. Each
                call counts as at least {LEAST_MINUTES} minutes.{" "}
                {whatCanBeCalled(limits.data.allowed)}
              </p>
              {own !== null && <p>{own}</p>}
              <div className="buttons">
                <Button onClick={() => setOpen({ dialog: "limits" })}>Change the limits</Button>
              </div>
            </>
          )}
        </>
      )}

      <h2>{(offices.data?.length ?? 0) > 1 ? "Offices" : "Office"}</h2>
      <LoadState loaded={offices} />
      {offices.data !== null && (
        <ul className="rows">
          {offices.data.map((office) => (
            <li key={office.id}>
              <div>
                <h3 dir="auto">{office.name}</h3>
                <p>
                  {office.area_code === null
                    ? "Nobody has said its area code yet."
                    : `Its area code is ${office.area_code}.`}
                </p>
              </div>
              <div className="buttons">
                <Button
                  aria-label={`Rename the office ${apart(office.name)}`}
                  onClick={() => setOpen({ dialog: "rename-office", office })}
                >
                  Rename
                </Button>
                <Button
                  aria-label={`Change the area code of ${apart(office.name)}`}
                  onClick={() => setOpen({ dialog: "area-code", office })}
                >
                  Area code
                </Button>
              </div>
            </li>
          ))}
        </ul>
      )}

      {open?.dialog === "order" && data !== null && (
        <OrderLines list={data} onChanged={lines.reload} onClose={close} />
      )}
      {open?.dialog === "limits" && limits.data !== null && (
        <ChangeLimits
          limits={limits.data}
          most={data?.most_minutes_a_day ?? null}
          onChanged={limits.reload}
          onClose={close}
        />
      )}
      {open?.dialog === "rename-office" && (
        <RenameOffice office={open.office} onChanged={offices.reload} onClose={close} />
      )}
      {open?.dialog === "area-code" && (
        <ChangeAreaCode office={open.office} onChanged={offices.reload} onClose={close} />
      )}
    </>
  );
}

/** Without a word about what is missing, a page with a form would only end in a refusal. */
export function canAdd({ settings_missing, next_port }: LineList): boolean {
  return settings_missing.length === 0 && next_port !== null;
}

export function NotUsed({ list, what }: { list: LineList; what: "Lines" | "Numbers" | null }) {
  // Each line has a number, so where there are lines there are numbers too.
  const text = whileNotUsed(list.lines, list.items.length > 0, what);
  if (text === null) return null;
  return (
    <p className="error">
      <WarningIcon />
      <span>{text}</span>
    </p>
  );
}

export function WhyNoneCanBeAdded({ list }: { list: LineList }) {
  const { settings_missing: missing, next_port, items } = list;
  if (missing.length > 0) return <SettingsMissing missing={missing} />;
  if (next_port !== null) return null;
  return <p>There are {items.length} lines, and that is the most that there can be.</p>;
}

export function SettingsMissing({ missing }: { missing: string[] }) {
  if (missing.length === 0) return null;
  return (
    <div className="empty">
      <h2>{missing.length === 1 ? "A setting is missing" : "Settings are missing"}</h2>
      <p>
        Nothing can be added or raised here that can cost money, until whoever runs the server has
        set {missing.length === 1 ? "this" : "these"}:
      </p>
      <ul className="listed">
        {missing.map((name) => (
          <li key={name}>{settingFor(name)}</li>
        ))}
      </ul>
    </div>
  );
}

interface RowProps {
  line: PhoneLine;
  offices: Office[];
  places: Places;
}

function LineRow({ line, offices, places }: RowProps) {
  const office = offices.find(({ id }) => id === line.office);
  return (
    <li>
      <div>
        <h2 dir="auto">
          <Link href={linePath(line.id)}>{line.name}</Link>
        </h2>
        <p>{callsTo(line.main_number, line.target, places)}</p>
        <p>
          {offices.length > 1 && office && <>{apart(office.name)}, </>}
          <span className="mono">{line.server}</span>
          {line.state === "not_used_yet" && ", not in use yet"}
        </p>
        {line.callback === null && <p>{NOBODY_CHOSEN}</p>}
      </div>
    </li>
  );
}
