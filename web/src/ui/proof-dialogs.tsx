// Whether somebody has tried a line, with a call to a mobile phone. No program can find that out.

import { useState } from "react";
import type { PhoneLine, Tried } from "../api.ts";
import { apart } from "../extensions.ts";
import { lineApi } from "../line-api.ts";
import { saidOf } from "../lines.ts";
import { shownNumber } from "../our-numbers.ts";
import { useSite } from "../site.ts";
import { ConfirmStep, useTwoSteps } from "./confirm.tsx";
import { CloseButton, Dialog } from "./dialog.tsx";
import { FormError, Submit } from "./form.tsx";
import { useAction } from "./hooks.ts";
import { closeAndFocusTitle } from "./navigation.tsx";

interface Props {
  line: PhoneLine;
  onChanged: () => void;
  onClose: () => void;
}

const NOTHING: Tried = { both_heard: false, number_shown: false, address_right: false };

/** Each of the three is said on its own, because each can be wrong while the others are right. */
export function ProveLine({ line, office, onChanged, onClose }: Props & { office: string }) {
  const site = useSite();
  const [tried, setTried] = useState(NOTHING);
  const steps = useTwoSteps(async (confirm) => {
    const answer = await lineApi.proveLine(line.id, tried, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`It is saved that the line ${apart(line.name)} was tried.`, answer));
  });
  const number = shownNumber(line.main_number);
  const parts: [keyof Tried, string][] = [
    ["both_heard", "Both sides heard each other"],
    ["number_shown", `The mobile phone showed ${number}`],
    [
      "address_right",
      `The provider has said which street address belongs to ${number}, and it is that of ${office}`,
    ],
  ];
  return (
    <>
      <Dialog
        title={`Try the line ${apart(line.name)}`}
        onClose={onClose}
        busy={steps.first.busy}
        readFirst
      >
        <form onSubmit={steps.first.submit}>
          <ol className="numbered">
            <li>
              Take a phone of an extension that shows {number} to people outside. The page of each
              extension says which number it shows.
            </li>
            <li>
              Call a mobile phone that you have at hand. <strong>Never call 000 for this.</strong>
            </li>
            <li>
              Look which number the mobile phone shows, answer it, and talk in both directions.
            </li>
            <li>Hang up first, and then say here what was right.</li>
          </ol>
          {parts.map(([part, text]) => (
            <label className="check" key={part}>
              <input
                type="checkbox"
                checked={tried[part]}
                onChange={(event) => setTried({ ...tried, [part]: event.target.checked })}
              />
              <span>{text}</span>
            </label>
          ))}
          <FormError error={steps.first.error} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking for the call">
              Save that all was right
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep
        steps={steps}
        title={`Save that the line ${apart(line.name)} was tried?`}
        act="Save"
        busy="Saving"
      >
        <p>
          You say that somebody has tried this line as it is now, and that both sides heard each
          other, that the mobile phone showed {number}, and that the provider has the address of{" "}
          {office} for it. Emergency services may go to that address.
        </p>
        <p>
          Once the provider, the number or the office of the line changes, it has to be tried again.
        </p>
      </ConfirmStep>
    </>
  );
}

/** It only makes people more careful, so nobody has to confirm it. */
export function TakeBackProof({ line, onChanged, onClose }: Props) {
  const site = useSite();
  const action = useAction(async () => {
    const answer = await lineApi.takeBackProof(line.id);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`The line ${apart(line.name)} counts as not tried now.`, answer));
  });
  return (
    <Dialog
      title={`Was something wrong with ${apart(line.name)}?`}
      onClose={onClose}
      busy={action.busy}
    >
      <form onSubmit={action.submit}>
        <p>
          The line then counts as not tried, and these pages say that nobody can count on it for
          calls to 000. It goes on making and taking calls.
        </p>
        <FormError error={action.error} />
        <div className="buttons">
          <Submit action={action} busy="Saving">
            It counts as not tried
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
