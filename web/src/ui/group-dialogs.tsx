// Adding, changing and removing a group.

import { useState } from "react";

import { api, type Extension, type Group } from "../api.ts";
import { apart, inOrder, search } from "../extensions.ts";
import { fromChoice, MOST_MEMBERS, type Places, toChoice } from "../groups.ts";
import { onlyNew } from "../only-new.ts";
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
  Submit,
} from "./form.tsx";
import { useAction } from "./hooks.ts";
import { closeAndFocusTitle } from "./navigation.tsx";
import { errorForNext, SECONDS_ERRORS, WhenNobodyAnswers } from "./unanswered.tsx";

interface Props {
  onChanged: () => void;
  onClose: () => void;
}

const MEMBER_ERRORS = ["invalid_members", "invalid_member"];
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
