// Adding, renaming and deleting an extension. Used from the list and from the extension's page.

import { useEffect, useState } from "react";

import { ApiError, api, type Extension, type NewPhone } from "../api.ts";
import { takesPhone } from "../engine.ts";
import { ifUnanswered } from "../errors.ts";
import { apart, suggestNumber } from "../extensions.ts";
import { useSite } from "../site.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import { Button, errorFor, Field, FormError, NAME_ERRORS, Submit } from "./form.tsx";
import { LOOK_AGAIN, useAction, useWarnBeforeLeaving } from "./hooks.ts";
import { DoneIcon, WarningIcon } from "./icons.tsx";
import { closeAndFocusTitle } from "./navigation.tsx";
import { useShowOnce } from "./once.tsx";
import { SecretLine, ShownOnce } from "./secret.tsx";

interface Props {
  onChanged: () => void;
  onClose: () => void;
}

const NUMBER_ERRORS = ["invalid_number", "emergency_number", "outside_number", "extension_exists"];

export function AddExtension({ all, onChanged, onClose }: Props & { all: Extension[] }) {
  const site = useSite();
  const showOnce = useShowOnce();
  const [number, setNumber] = useState(() => suggestNumber(all));
  const [name, setName] = useState("");
  const action = useAction(async () => {
    const adding = api.addExtension(number.trim(), name.trim());
    const phone = await ifUnanswered("extension_unanswered", adding);
    showOnce((close) => (
      <NewPhoneDialog
        title={`Set up the phone for ${phone.number}`}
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
  const numberError = errorFor(action.error, NUMBER_ERRORS);
  const nameError = errorFor(action.error, NAME_ERRORS);
  return (
    <Dialog title="Add extension" onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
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
          hint="The person or place it rings. Other phones show it when this one calls."
          value={name}
          onChange={setName}
          error={nameError}
          autoCapitalize="words"
          maxLength={60}
        />
        <FormError error={numberError || nameError ? null : action.error} />
        <div className="buttons">
          <Submit action={action} busy="Adding">
            Add extension
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

interface NewPhoneProps {
  title: string;
  number: string;
  phone: NewPhone;
  onClose: () => void;
}

/** The only time that anyone sees this password. The server keeps nothing it could show again. */
export function NewPhoneDialog({ title, number, phone, onClose }: NewPhoneProps) {
  const { device: login, applied } = phone;
  const isTaken = useIsTaken(number, login.username) ?? (applied ? null : false);
  useWarnBeforeLeaving(true);
  return (
    <Dialog title={title}>
      <div role="status">
        <WhetherTaken isTaken={isTaken} />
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
    </Dialog>
  );
}

/** The change can be in use and this phone be left out of it, so `applied` is not enough. */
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

/** Whether the phone can sign in, for as long as the page asks. Null while nobody knows. */
function useIsTaken(number: string, username: string): boolean | null {
  const [isTaken, setTaken] = useState<boolean | null>(null);
  useEffect(() => {
    const abort = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const look = async () => {
      let now: boolean | null = null;
      let isSignedOut = false;
      try {
        now = takesPhone(await api.status(true, abort.signal), number, username);
      } catch (error) {
        isSignedOut = error instanceof ApiError && error.status === 401;
      }
      if (abort.signal.aborted) return;
      setTaken(now);
      if (!isSignedOut) timer = setTimeout(look, LOOK_AGAIN);
    };
    void look();
    return () => {
      clearTimeout(timer);
      abort.abort();
    };
  }, [number, username]);
  return isTaken;
}

export function RenameExtension({
  extension,
  onChanged,
  onClose,
}: Props & { extension: Extension }) {
  const site = useSite();
  const [name, setName] = useState(extension.name);
  const action = useAction(async () => {
    await api.renameExtension(extension.number, name.trim());
    site.refreshStatus();
    site.say(`Extension ${extension.number} is now called ${apart(name.trim())}.`);
    onChanged();
    onClose();
  });
  const nameError = errorFor(action.error, NAME_ERRORS);
  return (
    <Dialog title={`Rename extension ${extension.number}`} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <Field
          label="Name"
          hint="Other phones show it when this one calls."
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
    if (applied || devices.length === 0) site.say(`Extension ${number} was deleted.`);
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
          Its voicemail messages are gone for good as well. Recordings that were sent by mail stay
          in the mail account.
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
