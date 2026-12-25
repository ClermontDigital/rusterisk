// What an extension can do outside: who sees which number, and for how long it can call.

import { useState } from "react";
import { type ApiError, api, type Extension, type Limits, type LineList } from "../api.ts";
import { apart, exactPhoneName } from "../extensions.ts";
import { lineApi } from "../line-api.ts";
import { callsIn, count, errorAt, errorElsewhere, FIELDS, saidOf } from "../lines.ts";
import { shownNumber } from "../our-numbers.ts";
import {
  callsOutside,
  formOf,
  type HowLong,
  howLong,
  MAIN_NUMBER,
  numbersToShow,
  type OutsideForm,
  toSend,
} from "../outside.ts";
import { useSite } from "../site.ts";
import { ConfirmStep, useTwoSteps } from "./confirm.tsx";
import { CloseButton, Dialog } from "./dialog.tsx";
import { Button, Field, FormError, LoadState, Select, Submit } from "./form.tsx";
import { useLoad } from "./hooks.ts";
import { closeAndFocusTitle } from "./navigation.tsx";
import { MeansForHelp } from "./route-dialogs.tsx";

interface Props {
  extension: Extension;
  onChanged: () => void;
}

/** On the page of an extension. */
export function OutsideOf({ extension, onChanged }: Props) {
  const lines = useLoad(lineApi.lines);
  const limits = useLoad(lineApi.limits);
  const [isOpen, setOpen] = useState(false);
  const list = lines.data;
  // There are none until there is a line.
  const isLoaded = list !== null && (list.items.length === 0 || limits.data !== null);
  return (
    <>
      <h2>Calls to the outside</h2>
      <LoadState loaded={lines} />
      {list !== null && list.items.length > 0 && <LoadState loaded={limits} />}
      {isLoaded && (
        <>
          <p>{callsOutside(extension, limits.data).join(" ")}</p>
          {list.lines === "not_used_yet" && (
            <p className="hint">This version of Rusterisk makes no calls on phone lines yet.</p>
          )}
          <div className="buttons">
            <Button onClick={() => setOpen(true)}>Change calls to the outside</Button>
          </div>
        </>
      )}
      {isOpen && isLoaded && (
        <ChangeOutside
          extension={extension}
          list={list}
          limits={limits.data}
          onChanged={onChanged}
          onClose={() => setOpen(false)}
        />
      )}
    </>
  );
}

interface ChooseProps {
  value: boolean;
  onChange: (value: boolean) => void;
}

/** For a new extension, which calls nobody outside unless somebody says so. */
export function ChooseOutside({ value, onChange }: ChooseProps) {
  const limits = useLoad(lineApi.limits);
  // There are none until there is a line, and then there is nothing to choose.
  if (limits.data === null) return limits.error === null ? null : <LoadState loaded={limits} />;
  return (
    <Select
      label="How long it can call people outside"
      hint="Minutes of its own, and the number that people see, are on its page."
      value={value ? "as_everybody" : "nobody"}
      onChange={(how_long) => onChange(how_long === "as_everybody")}
    >
      <option value="nobody">{HOW_LONG.nobody}</option>
      <option value="as_everybody">{asEverybody(limits.data)}</option>
    </Select>
  );
}

interface ChangeProps extends Props {
  list: LineList;
  limits: Limits | null;
  onClose: () => void;
}

const HOW_LONG: Record<HowLong, string> = {
  as_everybody: "As long as everybody",
  nobody: "Not at all, only emergency services",
  own: "For minutes of its own",
};

const asEverybody = ({ extension_minutes_a_day: minutes }: Limits) =>
  `${HOW_LONG.as_everybody}, ${count(minutes)} minutes in 24 hours`;

function ChangeOutside({ extension, list, limits, onChanged, onClose }: ChangeProps) {
  const site = useSite();
  const numbers = useLoad(lineApi.numbers);
  const [form, setForm] = useState<OutsideForm>(() => formOf(extension));
  const put = (change: Partial<OutsideForm>) => setForm((form) => ({ ...form, ...change }));
  const who = `${extension.number} ${apart(extension.name)}`;
  const before = toSend(formOf(extension));
  const after = toSend(form);
  const isOther = after.shows !== before.shows;
  const isLonger = after.minutes_a_day !== before.minutes_a_day;
  const steps = useTwoSteps(async (confirm) => {
    if (!isOther && !isLonger) return onClose();
    const answer = await api.changeOutside(extension.number, after, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`Calls of ${who} to the outside were changed.`, answer));
  });
  const { error, busy } = steps.first;
  const title = `Calls of ${who} to the outside`;
  const shown = (number: string | null) => (number === null ? MAIN_NUMBER : shownNumber(number));
  const choices = numbersToShow(numbers.data ?? [], list);
  // Whoever opens this must not lose what is chosen now, only because it is not in the list.
  const isKnown = form.shows === "" || choices.some(({ number }) => number === form.shows);
  const most = list.most_minutes_a_day;
  const own = Number(form.minutes);
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={busy}>
        <form onSubmit={steps.first.submit}>
          <LoadState loaded={numbers} />
          <Select
            label="What people see who are called"
            hint="Only a landline or a mobile number can be shown."
            value={form.shows}
            onChange={(shows) => put({ shows })}
            error={errorAt(error, "shows")}
          >
            <option value="">The main number of the line</option>
            {!isKnown && <option value={form.shows}>{shownNumber(form.shows)}</option>}
            {choices.map(({ number, name }) => (
              <option key={number} value={number}>
                {shownNumber(number)} {name}
              </option>
            ))}
          </Select>
          <Select
            label="How long it can call people outside"
            value={form.how_long}
            onChange={(how_long) => put({ how_long: how_long as HowLong })}
          >
            {Object.entries(HOW_LONG).map(([value, label]) => (
              <option key={value} value={value}>
                {value === "as_everybody" && limits !== null ? asEverybody(limits) : label}
              </option>
            ))}
          </Select>
          {form.how_long === "own" && (
            <Field
              label="Minutes in 24 hours"
              type="number"
              inputMode="numeric"
              min={1}
              max={most ?? undefined}
              className="short"
              hint={own > 0 && Number.isInteger(own) ? callsIn(own) : undefined}
              value={form.minutes}
              onChange={(minutes) => put({ minutes })}
              error={errorAt(error, "minutes_a_day")}
            />
          )}
          <p className="hint">None of this is a limit for calls to emergency services.</p>
          <FormError error={errorElsewhere(error, shownFields(form))} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Save
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={title} act="Save" busy="Saving">
        <dl className="which">
          {isOther && (
            <>
              <dt>{FIELDS.shows}</dt>
              <dd>
                {shown(after.shows)} <span className="hint">(before: {shown(before.shows)})</span>
              </dd>
            </>
          )}
          {isLonger && (
            <>
              <dt>{FIELDS.own_minutes_a_day}</dt>
              <dd>
                {howLong(after.minutes_a_day, limits)}{" "}
                <span className="hint">(before: {howLong(before.minutes_a_day, limits)})</span>
              </dd>
            </>
          )}
        </dl>
        <MeansForHelp {...{ steps, list }} />
        {steps.needed && <NewCallers needed={steps.needed} extension={extension} />}
      </ConfirmStep>
    </>
  );
}

/** These show an error themselves. */
const shownFields = ({ how_long }: OutsideForm) =>
  how_long === "own" ? ["shows", "minutes_a_day"] : ["shows"];

/** Until now nobody had to look at these phones, because none of them could cost money. */
function NewCallers({ needed, extension }: { needed: ApiError; extension: Extension }) {
  const { devices, number } = extension;
  if (needed.details.can_call_outside === undefined) return null;
  if (devices.length === 0) return null;
  return (
    <>
      <p>
        <strong>
          Until now, nobody outside could be called from {number} but emergency services.
        </strong>{" "}
        Look through its phones first, and remove any that you do not know:
      </p>
      <ul className="listed">
        {devices.map((device) => (
          <li key={device.username}>{exactPhoneName(device)}</li>
        ))}
      </ul>
    </>
  );
}
