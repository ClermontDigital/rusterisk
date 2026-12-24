// Giving a number to someone else, without what was left for the person before.

import { useState } from "react";

import { ApiError, api, type Extension, type Voicemail } from "../api.ts";
import { apart } from "../extensions.ts";
import { useSite, WHILE_UNUSED } from "../site.ts";
import { whatGoes, whatStays } from "../voicemail.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import { CALLS_END } from "./extension-dialogs.tsx";
import { errorFor, Field, FormError, NAME_ERRORS, NAME_RULE, Submit } from "./form.tsx";
import { useAction } from "./hooks.ts";

interface Props {
  extension: Extension;
  /** Null while it is not known, and the question must not wait for that. */
  voicemail: Voicemail | null;
  onChanged: () => void;
  onClose: () => void;
}

const NUMBER_ERRORS = ["not_the_number"];

export function NewPerson({ extension, voicemail, onChanged, onClose }: Props) {
  const { number, devices } = extension;
  const mobiles = devices.filter(({ kind }) => kind === "mobile").length;
  const site = useSite();
  const [name, setName] = useState("");
  const [typed, setTyped] = useState("");
  const action = useAction(async () => {
    // One press of a button is too little for something that nobody can undo.
    if (typed.trim() !== number) throw new ApiError("not_the_number", "Not the number.");
    const { applied } = await api.newPerson(number, name.trim());
    if (applied || mobiles === 0) {
      const done = `${number} is now for ${apart(name.trim())}, with an empty mailbox.`;
      site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
    } else {
      site.watchRemoval(`the mobile ${mobiles === 1 ? "phone" : "phones"} of ${number}`);
    }
    site.refreshStatus();
    onChanged();
    onClose();
  });
  const nameError = errorFor(action.error, NAME_ERRORS);
  const numberError = errorFor(action.error, NUMBER_ERRORS);
  return (
    <Dialog title={`Give ${number} to a new person`} onClose={onClose} busy={action.busy} readFirst>
      <form onSubmit={action.submit}>
        <div className="goes">
          <h3>Gone for good</h3>
          <ul>
            {whatGoes(extension, voicemail).map((what) => (
              <li key={what}>{what}</li>
            ))}
          </ul>
          {mobiles > 0 && <p>{CALLS_END}</p>}
        </div>
        <div className="stays">
          <h3>Stays</h3>
          <ul>
            {whatStays(extension).map((what) => (
              <li key={what}>{what}</li>
            ))}
          </ul>
        </div>
        <Field
          label="Name of the new person"
          hint={`Other phones show it when this one calls. ${NAME_RULE}`}
          value={name}
          onChange={setName}
          error={nameError}
          autoCapitalize="words"
          maxLength={60}
        />
        <Field
          label={`Type ${number} to show that you mean it`}
          value={typed}
          onChange={setTyped}
          error={numberError}
          inputMode="numeric"
          className="short"
          maxLength={8}
        />
        <FormError
          error={nameError || numberError ? null : action.error}
          notRemoved={`Nothing was changed. ${number} is still for ${apart(extension.name)}.`}
        />
        <div className="buttons">
          <Submit action={action} busy="Changing">
            Delete all this and change the name
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
