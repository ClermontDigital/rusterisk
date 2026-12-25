import { useState } from "react";

import { type ApiError, api, type Extension, type LineList, type Office } from "../api.ts";
import { draftOf, forgetDraft, keepDraft } from "../draft.ts";
import { ifUnanswered } from "../errors.ts";
import { apart, exactPhoneName, inOrder } from "../extensions.ts";
import { groupsInOrder, type Places } from "../groups.ts";
import {
  count,
  EMPTY_LINE,
  errorAt,
  errorElsewhere,
  KNOWN,
  KNOWS_US,
  type LineForm,
  NOBODY,
  naming,
  needsAreaCode,
  networksIn,
  newLine,
  saidOf,
  suggestMinutes,
  textForProvider,
  whatCanBeCalled,
} from "../lines.ts";
import { linePath } from "../route.ts";
import { useSite } from "../site.ts";
import { ConfirmStep, useTwoSteps } from "../ui/confirm.tsx";
import { Field, FormError, LoadState, NAME_RULE, Select, Submit } from "../ui/form.tsx";
import { useLoad } from "../ui/hooks.ts";
import { AreaCodeField } from "../ui/line-dialogs.tsx";
import {
  LimitFields,
  MinutesOfLine,
  OfficeField,
  PROVIDER_FIELDS,
  ProviderFields,
} from "../ui/line-form.tsx";
import { Link, navigate, PageTitle } from "../ui/navigation.tsx";
import { CopyButton } from "../ui/secret.tsx";
import { canAdd, NotUsed, WhyNoneCanBeAdded } from "./lines.tsx";

/** A page and not a dialog, because it takes long, and needs a letter that somebody has to find. */
export function AddLinePage() {
  const lines = useLoad(api.lines);
  const offices = useLoad(api.offices);
  const people = useLoad(api.extensions);
  const groups = useLoad(api.groups);
  const isAllThere = offices.data !== null && people.data !== null && groups.data !== null;
  return (
    <>
      <p className="back">
        <Link href="/lines">All lines</Link>
      </p>
      <PageTitle title="Add a line" />
      <LoadState loaded={lines} />
      {lines.data !== null && (
        <>
          <NotUsed list={lines.data} what="Lines" />
          <WhyNoneCanBeAdded list={lines.data} />
          {[offices, people, groups].map((loaded, at) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: these three never change places.
            <LoadState key={at} loaded={loaded} />
          ))}
          {isAllThere && canAdd(lines.data) && (
            <AddLine
              list={lines.data}
              offices={offices.data ?? []}
              places={{ extensions: people.data ?? [], groups: groups.data ?? [] }}
            />
          )}
        </>
      )}
    </>
  );
}

interface Props {
  list: LineList;
  offices: Office[];
  places: Places;
}

/** All that the form shows an error for at its own place. */
const SHOWN_AT_PLACE = [
  ...PROVIDER_FIELDS,
  "name",
  "office",
  "main_number",
  "area_code",
  "target",
  "callback",
  "minutes_a_day",
  "limits.minutes_a_day",
  "limits.extension_minutes_a_day",
  "limits.allowed",
];

function AddLine({ list, offices, places }: Props) {
  const site = useSite();
  const [typed, setTyped] = useState<LineForm>(() => draftOf(site.account) ?? EMPTY_LINE);
  // Not in the draft, so it is gone as soon as this page is left.
  const [password, setPassword] = useState("");
  const most = list.most_minutes_a_day ?? 0;
  const suggested = suggestMinutes(places.extensions.length, most);
  // Nobody has to choose while there is only one office.
  const form: LineForm = {
    ...typed,
    office: typed.office || (offices.length === 1 ? String(offices[0]?.id) : ""),
    minutes: typed.minutes ?? String(suggested.all),
    all_minutes: typed.all_minutes ?? String(suggested.all),
    one_minutes: typed.one_minutes ?? String(suggested.one),
  };
  const change = (change: Partial<LineForm>) => {
    const next = { ...typed, ...change };
    setTyped(next);
    keepDraft(site.account, next);
  };
  const isFirst = list.items.length === 0;
  const office = offices.find(({ id }) => String(id) === form.office);
  const asksAreaCode = needsAreaCode(form, office);
  const steps = useTwoSteps(async (confirm) => {
    const line = newLine(form, password, isFirst, asksAreaCode);
    const adding = naming("networks", line.networks, api.addLine(line, confirm));
    const added = await ifUnanswered("line_unanswered", adding);
    forgetDraft();
    site.refreshStatus();
    navigate(linePath(added.id));
    site.say(...saidOf(`The line ${apart(line.name)} was added.`, added));
  });
  const { error } = steps.first;
  return (
    <>
      <h2>Before you begin</h2>
      <p>
        The provider has to say how to connect. This text asks for all of it. Send it to the
        provider's support, and go on when you have the answer.
      </p>
      <div className="buttons">
        <CopyButton text={textForProvider(list.our_address, list.next_port ?? 0)}>
          Copy a text for the provider
        </CopyButton>
      </div>
      {list.our_address === null && (
        <p>
          The text leaves out the address of this phone system, because it is not set. Ask whoever
          runs the server to set RUSTERISK_EXTERNAL_ADDRESS.
        </p>
      )}
      <form onSubmit={steps.first.submit} className="page-form">
        <Field
          label="Name"
          hint={`What you call this line, such as Reception. ${NAME_RULE}`}
          value={form.name}
          onChange={(name) => change({ name })}
          error={errorAt(error, "name")}
          autoCapitalize="words"
          maxLength={60}
        />
        <OfficeField
          offices={offices}
          value={form.office}
          onChange={(office) => change({ office })}
          error={errorAt(error, "office")}
        />
        <fieldset>
          <legend>What the provider has told you</legend>
          <ProviderFields
            {...{ form, error, password }}
            line={null}
            onChange={change}
            onPassword={setPassword}
          />
        </fieldset>
        <fieldset>
          <legend>Your number</legend>
          <Field
            label="Main number"
            hint="The one that people see when you call them, as you dial it. A 13, 1300 or 1800 number cannot be it."
            value={form.main_number}
            onChange={(main_number) => change({ main_number })}
            error={errorAt(error, "main_number")}
            inputMode="tel"
            className="short"
            maxLength={24}
          />
          {(asksAreaCode || errorAt(error, "area_code") !== null) && (
            <AreaCodeField
              value={form.area_code}
              onChange={(area_code) => change({ area_code })}
              error={errorAt(error, "area_code")}
            />
          )}
          <TargetField
            places={places}
            value={form.target}
            onChange={(target) => change({ target })}
            error={errorAt(error, "target")}
          />
        </fieldset>
        <fieldset>
          <legend>Calls to 000</legend>
          <CallbackField
            extensions={places.extensions}
            value={form.callback}
            onChange={(callback) => change({ callback })}
            error={errorAt(error, "callback")}
          />
        </fieldset>
        <fieldset>
          <legend>Limits</legend>
          <MinutesOfLine
            value={form.minutes ?? ""}
            onChange={(minutes) => change({ minutes })}
            most={most}
            error={errorAt(error, "minutes_a_day")}
          />
          {isFirst && (
            <LimitFields
              all={form.all_minutes ?? ""}
              one={form.one_minutes ?? ""}
              allowed={form.allowed}
              onAll={(all_minutes) => change({ all_minutes })}
              onOne={(one_minutes) => change({ one_minutes })}
              onAllowed={(allowed) => change({ allowed })}
              most={most}
              errors={{
                all: errorAt(error, "limits.minutes_a_day"),
                one: errorAt(error, "limits.extension_minutes_a_day"),
                allowed: errorAt(error, "limits.allowed"),
              }}
            />
          )}
        </fieldset>
        <FormError error={errorElsewhere(error, SHOWN_AT_PLACE)} />
        <div className="buttons">
          <Submit action={steps.first} busy="Looking at it">
            Add line
          </Submit>
        </div>
      </form>
      <ConfirmStep
        steps={steps}
        title={`Add the line ${apart(form.name.trim())}?`}
        act="Add line"
        busy="Adding"
      >
        <dl className="which">
          <dt>Server</dt>
          <dd>{form.server.trim()}</dd>
          <dt>{KNOWN}</dt>
          <dd>
            {form.knows_us === "password"
              ? `By the user name ${apart(form.user.trim())} and the password you entered`
              : KNOWS_US.address}
          </dd>
          <dt>Addresses of the provider</dt>
          <dd>{networksIn(form.networks).join(", ")}</dd>
          <dt>Main number</dt>
          <dd>{form.main_number.trim()}</dd>
          <dt>Minutes a day on this line</dt>
          <dd>{count(Number(form.minutes))}</dd>
        </dl>
        {isFirst && steps.needed !== null && (
          <WhoCanCall needed={steps.needed} form={form} extensions={places.extensions} />
        )}
      </ConfirmStep>
    </>
  );
}

interface FieldProps {
  value: string;
  onChange: (value: string) => void;
  error: unknown;
}

function TargetField({ places, ...field }: FieldProps & { places: Places }) {
  const groups = groupsInOrder(places.groups);
  return (
    <Select label="Where calls to it go" {...field}>
      <option value="">Nobody has said it yet</option>
      <optgroup label="To an extension">
        {inOrder(places.extensions).map(({ number, name }) => (
          <option key={number} value={`extension ${number}`}>
            {number} {name}
          </option>
        ))}
      </optgroup>
      {groups.length > 0 && (
        <optgroup label="To a group">
          {groups.map(({ id, name }) => (
            <option key={id} value={`group ${id}`}>
              {name}
            </option>
          ))}
        </optgroup>
      )}
    </Select>
  );
}

/** Somebody has to decide it. "Nobody" is an answer, and leaving it out is not. */
function CallbackField({ extensions, ...field }: FieldProps & { extensions: Extension[] }) {
  return (
    <Select
      label="Who is rung when emergency services call back?"
      hint="They call the main number when a call to 000 was cut off. Choose a phone that somebody can always hear."
      required
      {...field}
    >
      <option value="">Choose one</option>
      {inOrder(extensions).map(({ number, name }) => (
        <option key={number} value={number}>
          {number} {name}
        </option>
      ))}
      <option value={NOBODY}>Nobody yet</option>
    </Select>
  );
}

interface WhoProps {
  needed: ApiError;
  form: LineForm;
  extensions: Extension[];
}

/** With the first line, every phone that anybody has ever added can cost money. */
function WhoCanCall({ needed, form, extensions }: WhoProps) {
  const { phones } = (needed.details.can_call_outside ?? {}) as { phones?: number };
  const all = inOrder(extensions).filter(({ devices }) => devices.length > 0);
  return (
    <>
      <p>
        This is the first line. As soon as lines are used, every phone here can call the outside
        {phones !== undefined && `, ${phones} in all`}. In 24 hours that is up to{" "}
        {count(Number(form.all_minutes))} minutes together, and {count(Number(form.one_minutes))}{" "}
        for each extension. {whatCanBeCalled(form.allowed)}
      </p>
      <details>
        <summary>Look for a phone that you do not know</summary>
        <ul className="listed">
          {all.flatMap(({ number, name, devices }) =>
            devices.map((device) => (
              <li key={device.username}>
                {number} {apart(name)}: {exactPhoneName(device)}
              </li>
            )),
          )}
        </ul>
      </details>
    </>
  );
}
