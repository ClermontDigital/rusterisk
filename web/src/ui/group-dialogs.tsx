// Adding, changing and removing a group, and where a call goes that nobody takes.

import { useState } from "react";

import { ApiError, api, type Extension, type Group } from "../api.ts";
import { apart, inOrder, search } from "../extensions.ts";
import { fromChoice, MOST_MEMBERS, type Places, SECONDS, toChoice } from "../groups.ts";
import { useSite, WHILE_UNUSED } from "../site.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import {
  errorFor,
  Field,
  FieldError,
  FormError,
  NAME_ERRORS,
  NAME_RULE,
  NUMBER_ERRORS,
  Select,
  Submit,
} from "./form.tsx";
import { useAction } from "./hooks.ts";
import { closeAndFocusTitle } from "./navigation.tsx";

interface Props {
  onChanged: () => void;
  onClose: () => void;
}

const MEMBER_ERRORS = ["invalid_members", "invalid_member"];
const SECONDS_ERRORS = ["invalid_seconds"];
/** With more than this, somebody looks for a name faster than through all of them. */
const MANY = 12;

export function EditGroup({
  group,
  places,
  onChanged,
  onClose,
}: Props & { group: Group | null; places: Places }) {
  const site = useSite();
  const [name, setName] = useState(group?.name ?? "");
  const [number, setNumber] = useState(group?.number ?? "");
  const [members, setMembers] = useState(group?.members ?? []);
  const [seconds, setSeconds] = useState(String(group?.seconds ?? 20));
  const [next, setNext] = useState(toChoice(group?.next ?? null));
  const action = useAction(async () => {
    const all = {
      name: name.trim(),
      number: number.trim() || null,
      members,
      seconds: Number(seconds),
      next: fromChoice(next),
    };
    const { applied } =
      group === null
        ? await api.addGroup(all)
        : await api.changeGroup(group.id, onlyNew(all, group));
    site.refreshStatus();
    const done = `The group ${apart(all.name)} was ${group === null ? "added" : "changed"}.`;
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
    onChanged();
    onClose();
  });
  const errors = {
    name: errorFor(action.error, [...NAME_ERRORS, "name_exists"]),
    number: errorFor(action.error, NUMBER_ERRORS),
    members: errorFor(action.error, MEMBER_ERRORS),
    seconds: errorFor(action.error, SECONDS_ERRORS),
    next: errorForNext(action.error),
  };
  const isAboutField = Object.values(errors).some((error) => error !== null);
  const title = group === null ? "Add group" : `Change the group ${apart(group.name)}`;
  return (
    <Dialog title={title} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <Field
          label="Name"
          hint={`Such as Orders or Support. ${NAME_RULE}`}
          value={name}
          onChange={setName}
          error={errors.name}
          autoCapitalize="words"
          maxLength={60}
        />
        <Field
          label="Number"
          hint="What people in the office dial to ring everybody in it. 2 to 6 digits. Leave it empty if nobody needs to."
          required={false}
          value={number}
          onChange={setNumber}
          error={errors.number}
          inputMode="numeric"
          pattern="\s*[1-9][0-9]{1,5}\s*"
          title="2 to 6 digits, and the first is not 0"
          className="short number-field"
          maxLength={8}
        />
        <Members
          extensions={places.extensions}
          chosen={members}
          onChange={setMembers}
          error={errors.members}
        />
        <WhenNobodyAnswers
          places={places}
          except={group === null ? "" : `group ${group.id}`}
          seconds={seconds}
          onSeconds={setSeconds}
          secondsError={errors.seconds}
          next={next}
          onNext={setNext}
          nextError={errors.next}
        />
        <FormError error={isAboutField ? null : action.error} />
        <div className="buttons">
          <Submit action={action} busy={group === null ? "Adding" : "Changing"}>
            {group === null ? "Add group" : "Change group"}
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

/** Somebody else may have changed the rest since this was opened. */
function onlyNew(now: Omit<Group, "id">, before: Group): Partial<Omit<Group, "id">> {
  const isNew = ([name, value]: [string, unknown]) =>
    JSON.stringify(value) !== JSON.stringify(before[name as keyof Group]);
  return Object.fromEntries(Object.entries(now).filter(isNew));
}

/** The error when it is about where a call goes that nobody takes. */
function errorForNext(error: unknown): unknown {
  const isRule = error instanceof ApiError && error.code === "breaks_rule";
  if (isRule && String(error.details.row).startsWith("then of ")) return error;
  return errorFor(error, ["invalid_target"]);
}

interface MembersProps {
  extensions: Extension[];
  chosen: string[];
  onChange: (chosen: string[]) => void;
  error: unknown;
}

function Members({ extensions, chosen, onChange, error }: MembersProps) {
  const [query, setQuery] = useState("");
  const all = inOrder(extensions);
  const found = search(all, query);
  const choose = (number: string, isIn: boolean) =>
    onChange(isIn ? [...chosen, number] : chosen.filter((other) => other !== number));
  return (
    <fieldset>
      <legend>Who is in it</legend>
      <p role="status" className="hint">
        {chosen.length === 0
          ? `Nobody yet. Choose 1 to ${MOST_MEMBERS} extensions.`
          : `${chosen.length} chosen. The most is ${MOST_MEMBERS}.`}
      </p>
      {all.length > MANY && (
        <Field
          label="Search by number, name or phone"
          type="search"
          required={false}
          value={query}
          onChange={setQuery}
        />
      )}
      <div className="choices">
        {found.map(({ number, name }) => (
          <label key={number} className="check">
            <input
              type="checkbox"
              checked={chosen.includes(number)}
              onChange={(event) => choose(number, event.target.checked)}
            />
            <span>
              {number} <span dir="auto">{name}</span>
            </span>
          </label>
        ))}
        {found.length === 0 && <p>Nothing matches. Check the spelling, or search for less.</p>}
      </div>
      <FieldError error={error} />
    </fieldset>
  );
}

interface WhenProps {
  places: Places;
  /** What cannot be chosen, because it is what the call comes from. */
  except: string;
  seconds: string;
  onSeconds: (seconds: string) => void;
  secondsError: unknown;
  next: string;
  onNext: (next: string) => void;
  nextError: unknown;
}

function WhenNobodyAnswers(props: WhenProps) {
  const { places, except, seconds, onSeconds, secondsError, next, onNext, nextError } = props;
  const extensions = inOrder(places.extensions).map(({ number, name }) => ({
    value: `extension ${number}`,
    label: `${number} ${name}`,
  }));
  const groups = places.groups.map(({ id, name }) => ({ value: `group ${id}`, label: name }));
  const others = (all: { value: string; label: string }[]) =>
    all.filter(({ value }) => value !== except);
  return (
    <>
      <Field
        label="How many seconds it rings"
        hint={`${SECONDS.least} to ${SECONDS.most}.`}
        type="number"
        min={SECONDS.least}
        max={SECONDS.most}
        value={seconds}
        onChange={onSeconds}
        error={secondsError}
        className="short"
      />
      <Select label="If nobody answers" value={next} onChange={onNext} error={nextError}>
        <option value="">The call ends</option>
        <optgroup label="It goes to an extension">
          {others(extensions).map(({ value, label }) => (
            <option key={value} value={value}>
              {label}
            </option>
          ))}
        </optgroup>
        {others(groups).length > 0 && (
          <optgroup label="It goes to a group">
            {others(groups).map(({ value, label }) => (
              <option key={value} value={value}>
                {label}
              </option>
            ))}
          </optgroup>
        )}
      </Select>
    </>
  );
}

export function ChangeUnanswered({
  extension,
  places,
  onChanged,
  onClose,
}: Props & { extension: Extension; places: Places }) {
  const { number } = extension;
  const site = useSite();
  const [seconds, setSeconds] = useState(String(extension.seconds ?? 30));
  const [next, setNext] = useState(toChoice(extension.next ?? null));
  const action = useAction(async () => {
    const { applied } = await api.changeUnanswered(number, Number(seconds), fromChoice(next));
    site.refreshStatus();
    const done = `What happens when nobody answers ${number} was changed.`;
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
    onChanged();
    onClose();
  });
  const secondsError = errorFor(action.error, SECONDS_ERRORS);
  const nextError = errorForNext(action.error);
  return (
    <Dialog title={`When nobody answers ${number}`} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <WhenNobodyAnswers
          places={places}
          except={`extension ${number}`}
          seconds={seconds}
          onSeconds={setSeconds}
          secondsError={secondsError}
          next={next}
          onNext={setNext}
          nextError={nextError}
        />
        <FormError error={secondsError || nextError ? null : action.error} />
        <div className="buttons">
          <Submit action={action} busy="Changing">
            Change
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

export function RemoveGroup({ group, onChanged, onClose }: Props & { group: Group }) {
  const site = useSite();
  const what = `The group ${apart(group.name)}`;
  const action = useAction(async () => {
    const { applied } = await api.removeGroup(group.id);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    const done = `${what} was removed.`;
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
  });
  return (
    <Dialog title={`Remove the group ${apart(group.name)}?`} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <p>
          {group.number === null
            ? "It does not ring any more."
            : `Nobody can call ${group.number} any more.`}{" "}
          The extensions in it stay, with their own numbers.
        </p>
        <FormError error={action.error} notRemoved={`${what} was NOT removed.`} />
        <div className="buttons">
          <Submit action={action} busy="Removing">
            Remove group
          </Submit>
          <CloseButton>Keep it</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
