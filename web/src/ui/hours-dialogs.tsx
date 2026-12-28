// Adding, changing and removing the hours at which somebody is there.

import { useState } from "react";
import { ApiError, type Applied, type Hours, type HoursPlan } from "../api.ts";
import { serverNow } from "../clock.ts";
import { apart } from "../extensions.ts";
import {
  DAYS,
  daysInOrder,
  isOver,
  MOST_DAYS,
  openingsIn,
  specialWords,
  USUAL,
  type WeekTexts,
  weekIn,
  weekTexts,
  weekWords,
  ZONES,
  zoneName,
} from "../hours.ts";
import { lineApi } from "../line-api.ts";
import { errorAt, errorElsewhere } from "../lines.ts";
import { useSite, WHILE_UNUSED } from "../site.ts";
import { calendarDay } from "../time.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import { Button, Field, FormError, Select, Submit } from "./form.tsx";
import { useAction } from "./hooks.ts";
import { closeAndFocusTitle } from "./navigation.tsx";

interface Props {
  /** The time zone of the site. */
  zone: string;
  onChanged: () => void;
  onClose: () => void;
}

const planOf = ({ name, zone, week, special }: Hours): HoursPlan => ({ name, zone, week, special });

/** What to say when it is done, also when the engine does not use it yet. */
const said = (done: string, { applied }: Applied): [string, boolean] => [
  applied ? done : `${done} ${WHILE_UNUSED}`,
  applied,
];

const NEW: Hours["week"] = DAYS.slice(0, 5).flatMap(({ day }) =>
  USUAL.map((opening) => ({ day, ...opening })),
);

/** What is typed, in the words of the page, or null while nobody can read it. */
function readBack(texts: WeekTexts): string | null {
  try {
    return weekWords(weekIn(texts));
  } catch {
    return null;
  }
}

export function EditHours({
  hours: now,
  zone,
  onChanged,
  onClose,
}: Props & { hours: Hours | null }) {
  const site = useSite();
  // As they were when the form was filled from them. The list behind it is read again from time
  // to time, and a form of before must not go with the mark of a newer reading.
  const [hours] = useState(now);
  const [name, setName] = useState(hours?.name ?? "");
  const [texts, setTexts] = useState(() => weekTexts(hours?.week ?? NEW));
  const [own, setOwn] = useState(hours?.zone ?? "");
  const action = useAction(async () => {
    const plan = {
      name: name.trim(),
      zone: own || null,
      week: weekIn(texts),
      special: hours?.special ?? [],
    };
    const answer =
      hours === null
        ? await lineApi.addHours(plan)
        : await lineApi.changeHours(hours.id, plan, hours.version).catch((error: unknown) => {
            // The list behind this shows what somebody else has made of them.
            if (error instanceof ApiError && error.code === "changed_elsewhere") onChanged();
            throw error;
          });
    site.refreshStatus();
    onChanged();
    onClose();
    const done = hours === null ? "added" : "changed";
    site.say(...said(`The hours ${apart(plan.name)} were ${done}.`, answer));
  });
  const { error } = action;
  const read = readBack(texts);
  const title = hours === null ? "Add hours" : `Change the hours ${apart(hours.name)}`;
  const zones = own === "" || own in ZONES ? Object.keys(ZONES) : [own, ...Object.keys(ZONES)];
  const fields = ["name", "zone", ...DAYS.map(({ day }) => day)];
  return (
    <Dialog title={title} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <Field
          label="Name"
          hint="Such as Office or Workshop."
          value={name}
          onChange={setName}
          error={errorAt(error, "name")}
          autoCapitalize="words"
          maxLength={60}
        />
        <fieldset>
          <legend>When somebody is there</legend>
          <p className="hint">
            Such as 8:30 am to 5 pm, or 9 am to 12 pm, 1 pm to 5 pm. Leave a day empty when you are
            closed.
          </p>
          {DAYS.map(({ day, name }) => (
            <Field
              key={day}
              label={name}
              required={false}
              value={texts[day]}
              onChange={(text) => setTexts({ ...texts, [day]: text })}
              error={errorAt(error, day)}
              maxLength={120}
            />
          ))}
          <div className="buttons">
            <Button
              onClick={() => {
                const { monday } = texts;
                const same = { tuesday: monday, wednesday: monday, thursday: monday };
                setTexts({ ...texts, ...same, friday: monday });
              }}
            >
              Same as Monday until Friday
            </Button>
          </div>
          <p role="status">{read}</p>
        </fieldset>
        <Select
          label="Whose clocks count"
          value={own}
          onChange={setOwn}
          error={errorAt(error, "zone")}
        >
          <option value="">Those of this phone system: {zoneName(zone)}</option>
          {zones.map((zone) => (
            <option key={zone} value={zone}>
              {zoneName(zone)}
            </option>
          ))}
        </Select>
        <FormError error={errorElsewhere(error, fields)} />
        <div className="buttons">
          <Submit action={action} busy={hours === null ? "Adding" : "Changing"}>
            {hours === null ? "Add hours" : "Change hours"}
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

/** One day after the other, and each is saved at once. So a year of holidays needs no long form. */
export function SpecialDays({ hours, zone, onChanged, onClose }: Props & { hours: Hours }) {
  const site = useSite();
  const [date, setDate] = useState("");
  const [name, setName] = useState("");
  const [text, setText] = useState("");
  const [done, setDone] = useState<string | null>(null);
  // What this dialog saved last. Each save sends all days, and the list behind the dialog is
  // loaded anew only after it, which can take long or fail. Going by that list, the next day
  // would be sent without the one before.
  const [kept, setKept] = useState({ special: hours.special, version: hours.version });
  const [seen, setSeen] = useState(hours);
  if (seen !== hours) {
    // The list has been read again, and may have what somebody else has changed.
    setSeen(hours);
    setKept({ special: hours.special, version: hours.version });
  }
  const plan = planOf(hours);
  const days = daysInOrder(kept.special);
  const now = serverNow();
  const over = days.filter((day) => isOver(day, hours.zone ?? zone, now));
  const isFull = days.length >= MOST_DAYS;

  const save = async (special: Hours["special"], words: string) => {
    setDone(null);
    let answer: Awaited<ReturnType<typeof lineApi.changeHours>>;
    try {
      answer = await lineApi.changeHours(hours.id, { ...plan, special }, kept.version);
    } catch (error) {
      // The list behind this shows what somebody else has made of them, and this follows it.
      if (error instanceof ApiError && error.code === "changed_elsewhere") onChanged();
      throw error;
    }
    setKept({ special, version: answer.version });
    site.refreshStatus();
    onChanged();
    setDone(said(words, answer)[0]);
  };
  const add = useAction(async () => {
    const day = { date, name: name.trim() || null, open: openingsIn(text, "open") };
    await save([...kept.special, day], `${calendarDay(date)} was added.`);
    setDate("");
    setName("");
    setText("");
  });
  const [gone, setGone] = useState<string[]>([]);
  const remove = useAction(async () => {
    const left = kept.special.filter((day) => !gone.includes(day.date));
    const [first = ""] = gone;
    const words = gone.length === 1 ? `${calendarDay(first)} was` : `${gone.length} days were`;
    await save(left, `${words} removed.`);
    setGone([]);
  });
  const choose = (date: string, isIn: boolean) =>
    setGone(isIn ? [...gone, date] : gone.filter((other) => other !== date));
  const { error } = add;
  return (
    <Dialog
      title={`Days that differ in the hours ${apart(hours.name)}`}
      onClose={onClose}
      busy={add.busy || remove.busy}
    >
      <p>
        On such a day only what stands here counts, and not the day of the week. That is right for
        public holidays, and for a day when you close early.
      </p>
      <p role="status">{done}</p>
      {!isFull && (
        <form onSubmit={add.submit}>
          <Field
            label="Date"
            type="date"
            value={date}
            onChange={setDate}
            error={errorAt(error, "special")}
          />
          <Field
            label="Name"
            hint="Such as Christmas Day. It can stay empty."
            required={false}
            value={name}
            onChange={setName}
            autoCapitalize="words"
            maxLength={60}
          />
          <Field
            label="When somebody is there"
            hint="Such as 9 am to 12 pm. Leave it empty when you are closed all day."
            required={false}
            value={text}
            onChange={setText}
            error={errorAt(error, "open")}
            maxLength={120}
          />
          <FormError error={errorElsewhere(error, ["special", "open"])} />
          <div className="buttons">
            <Submit action={add} busy="Adding">
              Add day
            </Submit>
          </div>
        </form>
      )}
      {isFull && <p>There are {days.length} days, and that is the most that there can be.</p>}
      {days.length > 0 && (
        <form onSubmit={remove.submit}>
          <fieldset>
            <legend>These are in there</legend>
            {days.map((day) => (
              <label key={day.date} className="check">
                <input
                  type="checkbox"
                  checked={gone.includes(day.date)}
                  onChange={(event) => choose(day.date, event.target.checked)}
                />
                <span>
                  {specialWords(day)}
                  {over.includes(day) && " (over)"}
                </span>
              </label>
            ))}
          </fieldset>
          <FormError error={remove.error} />
          <div className="buttons">
            {gone.length > 0 && (
              <Submit action={remove} busy="Removing">
                {gone.length === 1 ? "Remove the chosen day" : "Remove the chosen days"}
              </Submit>
            )}
            {over.length > 0 && gone.length === 0 && (
              <Button onClick={() => setGone(over.map(({ date }) => date))}>
                Choose those that are over
              </Button>
            )}
          </div>
        </form>
      )}
      <div className="buttons">
        <CloseButton>Close</CloseButton>
      </div>
    </Dialog>
  );
}

export function RemoveHours({ hours, onChanged, onClose }: Props & { hours: Hours }) {
  const site = useSite();
  const what = `The hours ${apart(hours.name)}`;
  const action = useAction(async () => {
    const answer = await lineApi.removeHours(hours.id);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...said(`${what} were removed.`, answer));
  });
  return (
    <Dialog title={`Remove the hours ${apart(hours.name)}?`} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <p>No number goes by them any more. Calls go where they went before.</p>
        <FormError error={action.error} notRemoved={`${what} were NOT removed.`} />
        <div className="buttons">
          <Submit action={action} busy="Removing">
            Remove hours
          </Submit>
          <CloseButton>Keep them</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
