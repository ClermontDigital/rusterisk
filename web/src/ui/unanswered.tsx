// For how long something rings, and where a call goes that nobody takes. The same for an extension
// and for a group.

import { useState } from "react";

import { ApiError, api, type Extension } from "../api.ts";
import { inOrder } from "../extensions.ts";
import { fromChoice, type Places, SECONDS, toChoice } from "../groups.ts";
import { useSite, WHILE_UNUSED } from "../site.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import { errorFor, Field, FormError, Select, Submit } from "./form.tsx";
import { useAction } from "./hooks.ts";

export const SECONDS_ERRORS = ["invalid_seconds"];

/** The error when it is about where a call goes that nobody takes. */
export function errorForNext(error: unknown): unknown {
  const isRule = error instanceof ApiError && error.code === "breaks_rule";
  if (isRule && String(error.details.row).startsWith("then of ")) return error;
  return errorFor(error, ["invalid_target"]);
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

export function WhenNobodyAnswers(props: WhenProps) {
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

interface Props {
  extension: Extension;
  places: Places;
  onChanged: () => void;
  onClose: () => void;
}

export function ChangeUnanswered({ extension, places, onChanged, onClose }: Props) {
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
