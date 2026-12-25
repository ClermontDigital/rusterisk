// Changing what is there: a line, the order of the lines, the limits, and an office.

import { useState } from "react";

import { api, type Limits, type LineList, type Office, type PhoneLine } from "../api.ts";
import { apart } from "../extensions.ts";
import {
  AREA_CODES,
  count,
  differences,
  errorAt,
  errorElsewhere,
  FIELDS,
  formOf,
  type LineForm,
  naming,
  othersOf,
  saidOf,
  settingsIn,
  whatCanBeCalled,
} from "../lines.ts";
import { onlyNew } from "../only-new.ts";
import { shownNumber } from "../our-numbers.ts";
import { useSite, WHILE_UNUSED } from "../site.ts";
import { ConfirmStep, useTwoSteps } from "./confirm.tsx";
import { CloseButton, Dialog } from "./dialog.tsx";
import { Button, Field, FormError, NAME_RULE, Select, Submit } from "./form.tsx";
import { useAction } from "./hooks.ts";
import {
  LimitFields,
  MinutesOfLine,
  OfficeField,
  PROVIDER_FIELDS,
  ProviderFields,
} from "./line-form.tsx";
import { closeAndFocusTitle } from "./navigation.tsx";
import { MeansForHelp, MeansIt, useLastRoute } from "./route-dialogs.tsx";

interface Props {
  onChanged: () => void;
  onClose: () => void;
}

interface NameProps extends Props {
  title: string;
  name: string;
  /** Whether it can go without one. */
  isOptional?: boolean;
  save: (name: string) => Promise<{ applied: boolean }>;
}

/** A name costs nothing and changes no call, so nobody has to confirm it. */
export function Rename({ title, name: before, isOptional, save, onChanged, onClose }: NameProps) {
  const site = useSite();
  const [name, setName] = useState(before);
  const action = useAction(async () => {
    const { applied } = await save(name.trim());
    site.refreshStatus();
    const done = name.trim() ? `The new name is ${apart(name.trim())}.` : "It has no name now.";
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
    onChanged();
    onClose();
  });
  const error = errorAt(action.error, "name");
  return (
    <Dialog title={title} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <Field
          label="Name"
          hint={isOptional ? `${NAME_RULE} It can be empty.` : NAME_RULE}
          required={!isOptional}
          value={name}
          onChange={setName}
          error={error}
          autoCapitalize="words"
          maxLength={60}
        />
        <FormError error={error ? null : action.error} />
        <div className="buttons">
          <Submit action={action} busy={isOptional ? "Saving" : "Renaming"}>
            {isOptional ? "Save the name" : "Rename"}
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

export function RenameLine({ line, ...props }: Props & { line: PhoneLine }) {
  return (
    <Rename
      {...props}
      title={`Rename the line ${apart(line.name)}`}
      name={line.name}
      save={(name) => api.renameLine(line.id, name)}
    />
  );
}

export function RenameOffice({ office, ...props }: Props & { office: Office }) {
  return (
    <Rename
      {...props}
      title={`Rename the office ${apart(office.name)}`}
      name={office.name}
      save={(name) => api.renameOffice(office.id, name)}
    />
  );
}

interface LineProps extends Props {
  line: PhoneLine;
  list: LineList;
  offices: Office[];
}

export function ChangeLine({ line, list, offices, onChanged, onClose }: LineProps) {
  const site = useSite();
  // What it was when this was opened, so that only what is new here is sent.
  const [before] = useState(() => settingsIn(formOf(line), ""));
  const [form, setForm] = useState<LineForm>(() => formOf(line));
  const [password, setPassword] = useState("");
  const change = (change: Partial<LineForm>) => setForm((form) => ({ ...form, ...change }));
  const changed = onlyNew(settingsIn(form, password), before);
  const last = useLastRoute();
  const steps = useTwoSteps(async (confirm) => {
    if (Object.keys(changed).length === 0) return onClose();
    const answer = await last.ask((without) =>
      naming(
        "networks",
        changed.networks ?? [],
        api.changeLine(line.id, { ...changed, ...without }, confirm),
      ),
    );
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`The line ${apart(line.name)} was changed.`, answer));
  });
  const { error, busy } = steps.first;
  const isElsewhere = errorElsewhere(error, [...PROVIDER_FIELDS, "office", "minutes_a_day"]);
  return (
    <>
      <Dialog title={`Change the line ${apart(line.name)}`} onClose={onClose} busy={busy}>
        <form onSubmit={steps.first.submit}>
          <p>
            If you go to another provider and keep the number, change here all that its letter says.
            The port of this phone system for the line stays the same.
          </p>
          <OfficeField
            offices={offices}
            value={form.office}
            onChange={(office) => change({ office })}
            error={errorAt(error, "office")}
          />
          <ProviderFields
            {...{ form, error, password, line }}
            onChange={change}
            onPassword={setPassword}
          />
          <MinutesOfLine
            value={form.minutes ?? ""}
            onChange={(minutes) => change({ minutes })}
            most={null}
            error={errorAt(error, "minutes_a_day")}
          />
          <FormError error={isElsewhere} />
          <MeansIt last={last} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Change line
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep
        steps={steps}
        title={`Change the line ${apart(line.name)}?`}
        act="Change line"
        busy="Changing"
      >
        <dl className="which">
          {differences(changed, before, offices).map((one) => (
            <Changed key={one.name} {...one} />
          ))}
        </dl>
        {changed.sign_in === null && <p>The password of this line is deleted here.</p>}
        {list.lines === "used" && <p>This can end the calls that are on this line now.</p>}
        <MeansForHelp {...{ steps, list }} />
      </ConfirmStep>
    </>
  );
}

function Changed({ name, from, to }: { name: string; from: string; to: string }) {
  return (
    <>
      <dt>{name}</dt>
      <dd>
        {to} <span className="hint">(before: {from})</span>
      </dd>
    </>
  );
}

export function RemoveLine({ line, list, offices, onChanged, onClose }: LineProps) {
  const site = useSite();
  const last = useLastRoute();
  const steps = useTwoSteps(async (confirm) => {
    const answer = await last.ask((without) => api.removeLine(line.id, without, confirm));
    site.refreshStatus();
    onChanged();
    site.say(...saidOf(`The line ${apart(line.name)} was removed.`, answer));
  });
  const office = offices.find(({ id }) => id === line.office);
  // The server says it itself, but only about an office with somebody who is rung.
  const isLast = othersOf(line, list).length === 0 && last.offices.length === 0;
  const what = (
    <>
      <p>
        Calls on this line end, and nobody reaches you at {shownNumber(line.main_number)} any more.
        Tell the provider as well, or it goes on sending a bill.
      </p>
      {isLast && (
        <p>
          <strong>
            {office ? apart(office.name) : "Its office"} has no other line for calls to 000.
          </strong>
        </p>
      )}
    </>
  );
  const title = `Remove the line ${apart(line.name)}?`;
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          {what}
          <FormError
            error={steps.first.error}
            notRemoved={`The line ${apart(line.name)} was NOT removed.`}
          />
          <MeansIt last={last} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Remove line
            </Submit>
            <CloseButton>Keep it</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={title} act="Remove line" busy="Removing">
        {what}
        <MeansForHelp {...{ steps, list }} />
      </ConfirmStep>
    </>
  );
}

export function OrderLines({ list, onChanged, onClose }: Props & { list: LineList }) {
  const site = useSite();
  const { items } = list;
  const [order, setOrder] = useState(() => items.map(({ id }) => id));
  const steps = useTwoSteps(async (confirm) => {
    const answer = await api.orderLines(order, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf("The order of the lines was changed.", answer));
  });
  const nameOf = (id: number) => apart(items.find((line) => line.id === id)?.name ?? `${id}`);
  const move = (from: number, to: number) => {
    const id = order[from];
    if (id === undefined || to < 0 || to >= order.length) return;
    const others = order.filter((other) => other !== id);
    setOrder([...others.slice(0, to), id, ...others.slice(to)]);
  };
  return (
    <>
      <Dialog title="Order of the lines" onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          <p>
            A call to the outside tries the first line first. If that is full or does not answer, it
            tries the next one.
          </p>
          <ol className="rows">
            {order.map((id, place) => (
              <li key={id}>
                <div>
                  {place + 1}. <strong dir="auto">{nameOf(id)}</strong>
                </div>
                <div className="buttons">
                  <Button
                    aria-label={`Move ${nameOf(id)} up`}
                    aria-disabled={place === 0}
                    onClick={() => move(place, place - 1)}
                  >
                    Up
                  </Button>
                  <Button
                    aria-label={`Move ${nameOf(id)} down`}
                    aria-disabled={place === order.length - 1}
                    onClick={() => move(place, place + 1)}
                  >
                    Down
                  </Button>
                </div>
              </li>
            ))}
          </ol>
          <p role="status" className="hidden">
            {order.map((id, place) => `${place + 1}. ${nameOf(id)}`).join(", ")}
          </p>
          <FormError error={steps.first.error} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Save the order
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title="Save the order?" act="Save the order" busy="Saving">
        <ol className="numbered">
          {order.map((id) => (
            <li key={id} dir="auto">
              {nameOf(id)}
            </li>
          ))}
        </ol>
        <MeansForHelp {...{ steps, list }} />
      </ConfirmStep>
    </>
  );
}

export function ChangeLimits({
  limits,
  most,
  onChanged,
  onClose,
}: Props & { limits: Limits; most: number | null }) {
  const site = useSite();
  const [all, setAll] = useState(String(limits.minutes_a_day));
  const [one, setOne] = useState(String(limits.extension_minutes_a_day));
  const [allowed, setAllowed] = useState(limits.allowed);
  const steps = useTwoSteps(async (confirm) => {
    const now = { minutes_a_day: Number(all), extension_minutes_a_day: Number(one), allowed };
    const answer = await api.changeLimits(now, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf("The limits for calls to the outside were changed.", answer));
  });
  const { error } = steps.first;
  const errors = {
    all: errorAt(error, "minutes_a_day"),
    one: errorAt(error, "extension_minutes_a_day"),
    allowed: errorAt(error, "allowed"),
  };
  const isElsewhere = Object.values(errors).every((one) => one === null) ? error : null;
  return (
    <>
      <Dialog title="Limits for calls to the outside" onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          <LimitFields
            {...{ all, one, allowed, errors }}
            // Whoever lowers something can do that also when it stays above that.
            most={null}
            onAll={setAll}
            onOne={setOne}
            onAllowed={setAllowed}
          />
          {most !== null && (
            <p className="hint">This machine allows {count(most)} minutes a day at the most.</p>
          )}
          <FormError error={isElsewhere} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Change the limits
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title="Change the limits?" act="Change the limits" busy="Changing">
        <dl className="which">
          <Changed
            name={FIELDS.site_minutes_a_day ?? ""}
            from={count(limits.minutes_a_day)}
            to={count(Number(all))}
          />
          <Changed
            name={FIELDS.extension_minutes_a_day ?? ""}
            from={count(limits.extension_minutes_a_day)}
            to={count(Number(one))}
          />
        </dl>
        <p>{whatCanBeCalled(allowed)}</p>
      </ConfirmStep>
    </>
  );
}

export function ChangeAreaCode({ office, onChanged, onClose }: Props & { office: Office }) {
  const site = useSite();
  const [code, setCode] = useState(office.area_code ?? "");
  const steps = useTwoSteps(async (confirm) => {
    const answer = await api.changeAreaCode(office.id, code || null, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`The area code of ${apart(office.name)} was changed.`, answer));
  });
  const error = errorAt(steps.first.error, "area_code");
  const title = `Area code of ${apart(office.name)}`;
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          <AreaCodeField value={code} onChange={setCode} error={error} />
          <FormError error={error ? null : steps.first.error} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Change the area code
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={title} act="Change the area code" busy="Changing">
        <dl className="which">
          <Changed name="Area code" from={office.area_code ?? "nothing"} to={code || "nothing"} />
        </dl>
      </ConfirmStep>
    </>
  );
}

interface AreaCodeProps {
  value: string;
  onChange: (code: string) => void;
  error: unknown;
}

export function AreaCodeField({ value, onChange, error }: AreaCodeProps) {
  return (
    <Select
      label="Area code of the office"
      hint="For numbers with eight digits, which people dial without it."
      value={value}
      onChange={onChange}
      error={error}
      required
    >
      <option value="">Choose one</option>
      {Object.entries(AREA_CODES).map(([code, name]) => (
        <option key={code} value={code}>
          {name}
        </option>
      ))}
    </Select>
  );
}
