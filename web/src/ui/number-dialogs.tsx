// Adding, changing, naming and removing our numbers in the public network.

import { useState } from "react";
import type { Hours, LineList, OurNumber, PhoneLine, WhenClosed } from "../api.ts";
import { apart, inOrder } from "../extensions.ts";
import { groupsInOrder, type Places } from "../groups.ts";
import { hoursInOrder, hoursName } from "../hours.ts";
import { lineApi } from "../line-api.ts";
import { errorAt, errorElsewhere, FIELDS, naming, saidOf } from "../lines.ts";
import {
  AT_ONCE,
  canBeShown,
  choiceOf,
  common,
  goesTo,
  lineName,
  numbersIn,
  numbersRead,
  targetOf,
  theNumbers,
  withCountry,
} from "../numbers.ts";
import { shownNumber } from "../our-numbers.ts";
import { useSite } from "../site.ts";
import { ConfirmStep, useTwoSteps } from "./confirm.tsx";
import { CloseButton, Dialog } from "./dialog.tsx";
import { FormError, LongField, Select, Submit } from "./form.tsx";
import { Rename } from "./line-dialogs.tsx";
import { closeAndFocusTitle, Link } from "./navigation.tsx";
import { MeansForHelp } from "./route-dialogs.tsx";

interface Props {
  onChanged: () => void;
  onClose: () => void;
}

/** These show it themselves. Any other error stands below the form. */
const TARGET = ["target", "numbers.target"];
const CLOSED = [
  "when_closed.target",
  "numbers.when_closed.target",
  "when_closed.hours",
  "numbers.when_closed.hours",
];

const PROVIDER =
  "Your provider has to send calls to these numbers over this line. Ask it for that.";

export function AddNumbers({
  lines,
  places,
  hours,
  onChanged,
  onClose,
}: Props & { lines: PhoneLine[]; places: Places; hours: Hours[] }) {
  const site = useSite();
  const [line, setLine] = useState(lines.length === 1 ? String(lines[0]?.id) : "");
  const [text, setText] = useState("");
  const [choice, setChoice] = useState("");
  const [closed, setClosed] = useState<ClosedChoice>(ALWAYS);
  const [typed, setTyped] = useState<string[]>([]);
  const target = targetOf(choice);
  const steps = useTwoSteps(async (confirm) => {
    if (target === null) return;
    const all = numbersIn(text);
    setTyped(all.map(withCountry));
    const when_closed = whenClosedOf(closed);
    const added = {
      line: Number(line),
      numbers: all.map((number) => ({ number, name: null, target, when_closed })),
    };
    const answer = await naming("numbers.number", all, lineApi.addNumbers(added, confirm));
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    const were = all.length === 1 ? "was" : "were";
    site.say(...saidOf(`${theNumbers(numbers)} ${were} added.`, answer));
  });
  // The server reads each one with the area code of the office of its line, and knows forms that
  // this page does not. What it has read is what is kept, so that is what the question shows.
  const numbers = numbersRead(steps.needed) ?? typed;
  const { error, busy } = steps.first;
  const wrong = errorAt(error, "numbers") ?? errorAt(error, "numbers.number");
  const shown = ["numbers", "numbers.number", "line", ...TARGET, ...CLOSED];
  return (
    <>
      <Dialog title="Add numbers" onClose={onClose} busy={busy}>
        <form onSubmit={steps.first.submit}>
          {lines.length > 1 && (
            <LineField
              lines={lines}
              value={line}
              onChange={setLine}
              error={errorAt(error, "line")}
              none="Choose one"
            />
          )}
          <LongField
            label="Numbers"
            hint={`One in each line, or with commas. A block can be such as ${BLOCK}. Up to ${AT_ONCE} at once.`}
            value={text}
            onChange={setText}
            error={wrong}
          />
          <TargetField
            label="Where calls to them go"
            places={places}
            value={choice}
            onChange={setChoice}
            error={errorOfTarget(error)}
            none="Choose one"
          />
          <ClosedFields {...{ hours, places, error }} value={closed} onChange={setClosed} />
          <p className="hint">{PROVIDER}</p>
          <FormError error={errorElsewhere(error, shown)} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Add numbers
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep
        steps={steps}
        title={`Add ${theNumbers(numbers)}?`}
        act="Add numbers"
        busy="Adding"
      >
        <dl className="which">
          <dt>{FIELDS.numbers}</dt>
          <dd>
            <All numbers={numbers} />
          </dd>
          <dt>Line</dt>
          <dd>{apart(lines.find(({ id }) => id === Number(line))?.name ?? "")}</dd>
          <dt>Calls to them go</dt>
          <dd>{target && goesTo(target, places)}</dd>
          <ClosedInWords closed={whenClosedOf(closed)} {...{ hours, places }} />
        </dl>
      </ConfirmStep>
    </>
  );
}

/** With spaces at which no line ends. */
const BLOCK = `${shownNumber("+61755501200")} to ${shownNumber("+61755501299")}`;

/** Whoever confirms it has to be able to see each of them, but not all hundred at once. */
function All({ numbers }: { numbers: string[] }) {
  if (numbers.length <= 5) return numbers.map(shownNumber).join(", ");
  const [first = "", last = ""] = [numbers[0], numbers.at(-1)];
  return (
    <details>
      <summary>
        {numbers.length}, from {shownNumber(first)} to {shownNumber(last)}
      </summary>
      {numbers.map(shownNumber).join(", ")}
    </details>
  );
}

interface NumbersProps extends Props {
  numbers: OurNumber[];
  lines: PhoneLine[];
  places: Places;
  hours: Hours[];
}

/** For one number or for several. What they do not have in common stays until somebody chooses. */
export function ChangeNumbers(props: NumbersProps) {
  const { numbers, lines, places, hours, onChanged, onClose } = props;
  const site = useSite();
  const [before] = useState(() => ({
    choice: common(numbers, ({ target }) => choiceOf(target)) ?? "",
    line: String(common(numbers, ({ line }) => line) ?? ""),
    closed: closedOf(numbers),
  }));
  const [choice, setChoice] = useState(before.choice);
  const [line, setLine] = useState(before.line);
  const [closed, setClosed] = useState(before.closed);
  const isOther = closed.hours !== before.closed.hours || closed.goesTo !== before.closed.goesTo;
  const target = choice === before.choice ? null : targetOf(choice);
  const isMoved = line !== before.line && line !== "";
  const names = numbers.map(({ number }) => number);
  const steps = useTwoSteps(async (confirm) => {
    if (target === null && !isMoved && !isOther) return onClose();
    const change = {
      ...(isMoved && { line: Number(line) }),
      ...(target && { target }),
      ...(isOther && { when_closed: whenClosedOf(closed) }),
    };
    const answer = await naming("numbers", names, lineApi.changeNumbers(names, change, confirm));
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    const were = names.length === 1 ? "was" : "were";
    site.say(...saidOf(`${theNumbers(names)} ${were} changed.`, answer));
  });
  const { error, busy } = steps.first;
  const hasMain = numbers.some(({ is_main }) => is_main);
  const title = `Change ${theNumbers(names)}`;
  const them = names.length === 1 ? "it" : "them";
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={busy}>
        <form onSubmit={steps.first.submit}>
          <TargetField
            label={`Where calls to ${them} go`}
            places={places}
            value={choice}
            onChange={setChoice}
            error={errorOfTarget(error)}
            none={before.choice === "" ? "As it is now" : null}
          />
          <ClosedFields {...{ hours, places, error }} value={closed} onChange={setClosed} />
          {lines.length > 1 && !hasMain && (
            <LineField
              lines={lines}
              value={line}
              onChange={setLine}
              error={errorAt(error, "line")}
              none={before.line === "" ? "As it is now" : null}
            />
          )}
          {lines.length > 1 && hasMain && (
            <p className="hint">
              {names.length === 1
                ? "It is the main number of its line, so it cannot go to another one."
                : "A main number is with them, so they cannot go to another line."}
            </p>
          )}
          <FormError error={errorElsewhere(error, ["line", ...TARGET, ...CLOSED])} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Change
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={`${title}?`} act="Change" busy="Changing">
        <dl className="which">
          <dt>{FIELDS.numbers}</dt>
          <dd>
            <All numbers={names} />
          </dd>
          {target && (
            <>
              <dt>Calls to {them} go</dt>
              <dd>{goesTo(target, places)}</dd>
            </>
          )}
          {isOther && <ClosedInWords closed={whenClosedOf(closed)} {...{ hours, places }} />}
          {isMoved && (
            <>
              <dt>Calls to {them} come in on</dt>
              <dd>{lineName(Number(line), lines)}</dd>
            </>
          )}
        </dl>
        {isMoved && <p>{PROVIDER}</p>}
      </ConfirmStep>
    </>
  );
}

export function RemoveNumbers({ numbers, onChanged, onClose }: Props & { numbers: OurNumber[] }) {
  const site = useSite();
  const names = numbers.map(({ number }) => number);
  const [are, they] = names.length === 1 ? ["was", "it"] : ["were", "them"];
  const steps = useTwoSteps(async (confirm) => {
    const answer = await naming("numbers", names, lineApi.removeNumbers(names, confirm));
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`${theNumbers(names)} ${are} removed.`, answer));
  });
  const title = `Remove ${theNumbers(names)}?`;
  const what = (
    <>
      <p>
        <All numbers={names} />
      </p>
      <p>
        Nobody outside reaches you at {they} any more. Tell the provider as well, or it goes on
        sending a bill.
      </p>
    </>
  );
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          {what}
          <FormError
            error={steps.first.error}
            notRemoved={`${theNumbers(names)} ${are} NOT removed.`}
          />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Remove
            </Submit>
            <CloseButton>{`Keep ${they}`}</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={title} act="Remove" busy="Removing">
        {what}
      </ConfirmStep>
    </>
  );
}

export function NameNumber({ number, ...props }: Props & { number: OurNumber }) {
  return (
    <Rename
      {...props}
      isOptional
      title={`Name of ${shownNumber(number.number)}`}
      name={number.name ?? ""}
      save={(name) => lineApi.nameNumber(number.number, name || null)}
    />
  );
}

/** What people see who are called over a line, and what emergency services see. */
export function ChangeMainNumber({
  line,
  list,
  numbers,
  onChanged,
  onClose,
}: Props & { line: PhoneLine; list: LineList; numbers: OurNumber[] }) {
  const site = useSite();
  const [number, setNumber] = useState(line.main_number);
  const steps = useTwoSteps(async (confirm) => {
    if (number === line.main_number) return onClose();
    const answer = await lineApi.changeLine(line.id, { main_number: number }, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`The main number is now ${shownNumber(number)}.`, answer));
  });
  const error = errorAt(steps.first.error, "main_number");
  const title = `Main number of the line ${apart(line.name)}`;
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          <Select
            label="Main number"
            hint="People who are called over this line see it. Only a landline or a mobile number can be shown."
            value={number}
            onChange={setNumber}
            error={error}
          >
            {numbers.filter(canBeShown).map(({ number, name }) => (
              <option key={number} value={number}>
                {shownNumber(number)} {name}
              </option>
            ))}
          </Select>
          <FormError error={error ? null : steps.first.error} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Change the main number
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={title} act="Change the main number" busy="Changing">
        <dl className="which">
          <dt>{FIELDS.main_number}</dt>
          <dd>
            {shownNumber(number)}{" "}
            <span className="hint">(before: {shownNumber(line.main_number)})</span>
          </dd>
        </dl>
        <p>
          Emergency services see it too. Ask the provider which street address belongs to it. That
          has to be the address of the office where the phones are.
        </p>
        <MeansForHelp {...{ steps, list }} />
      </ConfirmStep>
    </>
  );
}

interface FieldProps {
  value: string;
  onChange: (value: string) => void;
  error: unknown;
  /** The words for when nothing is chosen. Null: that cannot be. */
  none: string | null;
}

function LineField({ lines, none, ...field }: FieldProps & { lines: PhoneLine[] }) {
  const isNeeded = none === "Choose one";
  return (
    <Select label="Line" required={isNeeded} {...field}>
      {none !== null && <option value="">{none}</option>}
      {lines.map(({ id, name }) => (
        <option key={id} value={id}>
          {name}
        </option>
      ))}
    </Select>
  );
}

/** The error if it is about where calls go. A rule of the engine does not say at which field. */
function errorOfTarget(error: unknown): unknown {
  return errorAt(error, "target") ?? errorAt(error, "numbers.target");
}

/** What is chosen for all other times. */
interface ClosedChoice {
  /** The ID of the hours. */
  hours: string;
  goesTo: string;
}

const ALWAYS: ClosedChoice = { hours: "", goesTo: "" };
/** Several numbers that do not have the same. */
const AS_NOW = "as now";

function closedOf(numbers: OurNumber[]): ClosedChoice {
  const said = ({ when_closed: closed }: OurNumber) =>
    closed ? `${closed.hours} ${choiceOf(closed.target)}` : "";
  const all = common(numbers, said);
  if (all === null) return { hours: AS_NOW, goesTo: "" };
  const [hours = "", ...rest] = all.split(" ");
  return { hours, goesTo: rest.join(" ") };
}

function whenClosedOf({ hours, goesTo }: ClosedChoice): WhenClosed | null {
  const target = targetOf(goesTo);
  return hours === "" || target === null ? null : { hours: Number(hours), target };
}

interface ClosedProps {
  hours: Hours[];
  places: Places;
  value: ClosedChoice;
  onChange: (value: ClosedChoice) => void;
  error: unknown;
}

/** Where calls go while nobody is there. */
function ClosedFields({ hours, places, value, onChange, error }: ClosedProps) {
  const [before] = useState(value.hours);
  const at = (field: string) => errorAt(error, field) ?? errorAt(error, `numbers.${field}`);
  if (hours.length === 0) {
    return (
      <p className="hint">
        To send calls somewhere else while you are closed, add{" "}
        <Link href="/hours">opening hours</Link> first.
      </p>
    );
  }
  const isChosen = value.hours !== "" && value.hours !== AS_NOW;
  return (
    <>
      <Select
        label="While you are closed"
        value={value.hours}
        onChange={(hours) => onChange({ ...value, hours })}
        error={at("when_closed.hours")}
      >
        {before === AS_NOW && <option value={AS_NOW}>As it is now</option>}
        <option value="">Calls go the same way</option>
        {hoursInOrder(hours).map(({ id, name }) => (
          <option key={id} value={id}>
            Somewhere else outside the hours {name}
          </option>
        ))}
      </Select>
      {isChosen && (
        <TargetField
          label="Where they go then"
          places={places}
          value={value.goesTo}
          onChange={(goesTo) => onChange({ ...value, goesTo })}
          error={at("when_closed.target")}
          none={value.goesTo === "" ? "Choose one" : null}
          isNeeded
        />
      )}
    </>
  );
}

function ClosedInWords({
  closed,
  hours,
  places,
}: { closed: WhenClosed | null } & Pick<ClosedProps, "hours" | "places">) {
  return (
    <>
      <dt>While you are closed</dt>
      <dd>
        {closed === null
          ? "the same way"
          : `outside ${hoursName(closed.hours, hours)} they go ${goesTo(closed.target, places)}`}
      </dd>
    </>
  );
}

/** Rusterisk has no words of its own for them yet. */
const HEARS: Record<string, string> = {
  closed: "Whoever calls hears from their own provider that nobody can be reached.",
  not_in_use: "Whoever calls hears from their own provider that the number is not in use.",
};

function TargetField({
  places,
  none,
  isNeeded = none === "Choose one",
  ...field
}: FieldProps & { label: string; places: Places; isNeeded?: boolean }) {
  const { status } = useSite();
  const groups = groupsInOrder(places.groups);
  const extensions = inOrder(places.extensions);
  // What is chosen already has to stand there, whatever has changed since.
  const hasVoicemail = status?.voicemail.state !== "off" || field.value.startsWith("messages ");
  const hears = HEARS[field.value];
  return (
    <>
      <Select required={isNeeded} {...field}>
        {none !== null && <option value="">{none}</option>}
        <optgroup label="To an extension">
          {extensions.map(({ number, name }) => (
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
        {hasVoicemail && (
          <optgroup label="Straight to the voicemail of">
            {extensions.map(({ number, name }) => (
              <option key={number} value={`messages ${number}`}>
                Voicemail of {number} {name}
              </option>
            ))}
          </optgroup>
        )}
        <optgroup label="Nowhere">
          <option value="closed">The office is closed</option>
          <option value="not_in_use">The number is not in use</option>
        </optgroup>
      </Select>
      {hears && <p className="hint">{hears}</p>}
    </>
  );
}
