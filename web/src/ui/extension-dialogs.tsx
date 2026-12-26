// Adding, renaming and deleting an extension. Used from the list and from the extension's page.

import { Suspense, useState } from "react";

import { api, type Extension, type NewPhone } from "../api.ts";
import { takesPhone } from "../engine.ts";
import { ifUnanswered } from "../errors.ts";
import { apart, suggestNumber } from "../extensions.ts";
import { useSite, WHILE_UNUSED } from "../site.ts";
import { useStatusNow } from "../status.ts";
import { CanCallOutside, ConfirmStep, useTwoSteps } from "./confirm.tsx";
import { CloseButton, Dialog } from "./dialog.tsx";
import {
  Button,
  errorFor,
  Field,
  FormError,
  NAME_ERRORS,
  NAME_RULE,
  NUMBER_ERRORS,
  Submit,
} from "./form.tsx";
import { useAction, useWarnBeforeLeaving } from "./hooks.ts";
import { DoneIcon, WarningIcon } from "./icons.tsx";
import { later, PartNotLoaded } from "./later.tsx";
import { closeAndFocusTitle } from "./navigation.tsx";
import { useOnce } from "./once.tsx";
import { SecretLine, ShownOnce } from "./secret.tsx";

interface Props {
  onChanged: () => void;
  onClose: () => void;
}

/** Only for a site with a line. It comes with the pages about those. */
const ChooseOutside = later(
  async () => (await import("../pages/line-pages.tsx")).ChooseOutside,
  PartNotLoaded,
);
/** And this one only for a site with several offices. */
const ChooseOffice = later(
  async () => (await import("../pages/line-pages.tsx")).ChooseOffice,
  PartNotLoaded,
);

export function AddExtension({ all, onChanged, onClose }: Props & { all: Extension[] }) {
  const site = useSite();
  const once = useOnce();
  const [number, setNumber] = useState(() => suggestNumber(all));
  const [name, setName] = useState("");
  const [callsOutside, setCallsOutside] = useState(false);
  const [office, setOffice] = useState<number>();
  const steps = useTwoSteps(async (confirm) => {
    const minutes = callsOutside ? null : undefined;
    const adding = api.addExtension(number.trim(), name.trim(), minutes, office, confirm);
    const phone = await ifUnanswered("extension_unanswered", adding);
    once.show(`Set up the phone for ${phone.number}`, (close) => (
      <NewPhoneLogin
        number={phone.number}
        phone={phone}
        onClose={() => {
          close();
          site.say(`Extension ${phone.number} was added.`);
        }}
      />
    ));
    site.refreshStatus();
    onChanged();
    onClose();
  });
  const { error, busy, submit } = steps.first;
  const numberError = errorFor(error, NUMBER_ERRORS);
  const nameError = errorFor(error, NAME_ERRORS);
  return (
    <>
      <Dialog title="Add extension" onClose={onClose} busy={busy}>
        <form onSubmit={submit}>
          <Field
            label="Number"
            hint="What people dial to reach it. 2 to 6 digits."
            value={number}
            onChange={setNumber}
            error={numberError}
            inputMode="numeric"
            pattern="\s*[1-9][0-9]{1,5}\s*"
            title="2 to 6 digits, and the first is not 0"
            className="short number-field"
            maxLength={8}
          />
          <Field
            label="Name"
            hint={`The person or place it rings. Other phones show it when this one calls. ${NAME_RULE}`}
            value={name}
            onChange={setName}
            error={nameError}
            autoCapitalize="words"
            maxLength={60}
          />
          <Suspense fallback={null}>
            <ChooseOffice onChange={setOffice} />
            <ChooseOutside value={callsOutside} onChange={setCallsOutside} />
          </Suspense>
          <FormError error={numberError || nameError ? null : error} />
          <div className="buttons">
            <Submit action={steps.first} busy="Adding">
              Add extension
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep
        steps={steps}
        title={`Add extension ${number.trim()}?`}
        act="Add extension"
        busy="Adding"
      >
        <CanCallOutside number={number.trim()} />
      </ConfirmStep>
    </>
  );
}

interface NewPhoneProps {
  number: string;
  phone: NewPhone;
  onClose: () => void;
}

/** The only time that anyone sees this password. The server keeps nothing it could show again. */
export function NewPhoneLogin({ number, phone, onClose }: NewPhoneProps) {
  const { device: login } = phone;
  const status = useStatusNow();
  useWarnBeforeLeaving(true);
  return (
    <>
      <div role="status">
        <WhetherTaken isTaken={status && takesPhone(status, number, login.username)} />
      </div>
      <p>Enter these in the settings of the desk phone.</p>
      <ShownOnce>
        The password is shown once. If you lose it, remove this phone and add another.
      </ShownOnce>
      <div className="secrets">
        <SecretLine label="Username" value={login.username} />
        <SecretLine label="Password" value={login.password} />
      </div>
      <p className="hint">
        If the phone also asks for a realm, it is <span className="mono">{login.realm}</span>. The
        server or registrar is the address of the machine that Rusterisk runs on.
      </p>
      <div className="buttons">
        <Button look="main" onClick={onClose}>
          I have entered or saved them
        </Button>
      </div>
    </>
  );
}

/**
 * What the server said when the phone was added is not enough. The change can be in use without
 * this phone, and it can come into use a moment later. Null while nobody knows.
 */
function WhetherTaken({ isTaken }: { isTaken: boolean | null }) {
  if (isTaken === null) {
    return <p className="hint">This page does not know yet whether the phone can sign in.</p>;
  }
  if (isTaken) {
    return (
      <p className="done">
        <DoneIcon />
        <span>The call engine is ready for this phone.</span>
      </p>
    );
  }
  return (
    <p className="error">
      <WarningIcon />
      <span>
        This phone cannot sign in yet, because the call engine does not use it. The notices at the
        top of the page say why.
      </span>
    </p>
  );
}

export function RenameExtension({
  extension,
  onChanged,
  onClose,
}: Props & { extension: Extension }) {
  const site = useSite();
  const [name, setName] = useState(extension.name);
  const action = useAction(async () => {
    const { applied } = await api.renameExtension(extension.number, name.trim());
    site.refreshStatus();
    const done = `Extension ${extension.number} is now called ${apart(name.trim())}.`;
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
    onChanged();
    onClose();
  });
  const nameError = errorFor(action.error, NAME_ERRORS);
  return (
    <Dialog title={`Rename extension ${extension.number}`} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <Field
          label="Name"
          hint={`Other phones show it when this one calls. ${NAME_RULE}`}
          value={name}
          onChange={setName}
          error={nameError}
          autoCapitalize="words"
          maxLength={60}
        />
        <p>
          If someone else gets this number, do not rename it. Choose "New person" on the page of the
          extension, or they can hear the messages that were left for{" "}
          <span dir="auto">{apart(extension.name)}</span>.
        </p>
        <FormError error={nameError ? null : action.error} />
        <div className="buttons">
          <Submit action={action} busy="Renaming">
            Rename
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

/** Said wherever a phone is removed. */
export const CALLS_END =
  "Calls that are going on there end within a few seconds, except to emergency services.";

export function DeleteExtension({
  extension,
  onChanged,
  onClose,
}: Props & { extension: Extension }) {
  const { number, name, devices } = extension;
  const site = useSite();
  const action = useAction(async () => {
    const { applied } = await api.deleteExtension(number);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    if (applied || devices.length === 0) site.say(`Extension ${number} was deleted.`, applied);
    else site.watchRemoval(`the ${devices.length === 1 ? "phone" : "phones"} of ${number}`);
  });
  return (
    <Dialog title={`Delete extension ${number}?`} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <p>
          Nobody can call <strong dir="auto">{name}</strong> on {number} any more
          {devices.length === 0
            ? "."
            : devices.length === 1
              ? ", and its phone stops working."
              : `, and its ${devices.length} phones stop working.`}{" "}
          {devices.length > 0 && CALLS_END} This cannot be undone.
        </p>
        <p>
          Its voicemail messages are gone for good as well. Recordings that were sent by email stay
          in the email account.
        </p>
        <FormError
          error={action.error}
          notRemoved={`Extension ${number} was NOT deleted.${devices.length === 0 ? "" : " Whoever has a phone of it can still use that."}`}
        />
        <div className="buttons">
          <Submit action={action} busy="Deleting">
            {`Delete extension ${number}`}
          </Submit>
          <CloseButton>Keep it</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
