// In which office a new desk phone stands. Only asked where there are several.

import { useState } from "react";
import { lineApi } from "../line-api.ts";
import { NOT_KNOWN } from "../offices.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import { FormError, LoadState, Select, Submit } from "./form.tsx";
import { type Action, useLoad } from "./hooks.ts";

interface ChooseProps {
  /** Undefined: nothing is chosen, or there is nothing to choose. */
  onChange: (office: number | undefined) => void;
}

export function ChooseOffice({ onChange }: ChooseProps) {
  const offices = useLoad(lineApi.offices);
  const [choice, setChoice] = useState("");
  const choose = (choice: string) => {
    setChoice(choice);
    onChange(["", NOT_KNOWN].includes(choice) ? undefined : Number(choice));
  };
  if (offices.data === null) return offices.error === null ? null : <LoadState loaded={offices} />;
  if (offices.data.length < 2) return null;
  return (
    <Select
      label="In which office does the desk phone stand?"
      hint="It decides which address emergency services see when somebody calls 000 from it."
      value={choice}
      onChange={choose}
      required
    >
      <option value="">Choose one</option>
      {offices.data.map(({ id, name }) => (
        <option key={id} value={id}>
          {name}
        </option>
      ))}
      <option value={NOT_KNOWN}>I do not know yet</option>
    </Select>
  );
}

interface AskProps extends ChooseProps {
  number: string;
  action: Action;
  onClose: () => void;
}

/** Before a desk phone is added to an extension. */
export function AskOffice({ number, action, onChange, onClose }: AskProps) {
  return (
    <Dialog title={`Add a desk phone to ${number}`} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <ChooseOffice onChange={onChange} />
        <FormError error={action.error} />
        <div className="buttons">
          <Submit action={action} busy="Adding">
            Add a desk phone
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
