// Changes to accounts. Each asks for the password and a code again.

import { useState } from "react";

import { ApiError, api, type Enrolment, type Invitation } from "../api.ts";
import { ifUnanswered } from "../errors.ts";
import { useSite } from "../site.ts";
import { dateAndTime } from "../time.ts";
import { AddAuthenticator, type LastStep, useLastStep } from "./authenticator.tsx";
import { CloseButton, Dialog } from "./dialog.tsx";
import {
  Button,
  ConfirmFields,
  type ConfirmState,
  confirmation,
  FormError,
  isStillGood,
  NO_CODE,
  NOT_CONFIRMED,
  PasswordField,
  Submit,
} from "./form.tsx";
import { useAction, useWarnBeforeLeaving } from "./hooks.ts";
import { closeAndFocusTitle } from "./navigation.tsx";
import { useOnce } from "./once.tsx";
import { RecoveryCodesList } from "./recovery-codes.tsx";
import { SecretLine, ShownOnce } from "./secret.tsx";

interface Props {
  onClose: () => void;
}

/** The password can be tried again. The code goes, unless it is still good. */
function useConfirm(run: (confirm: ReturnType<typeof confirmation>) => Promise<void>) {
  const [state, setState] = useState<ConfirmState>(NOT_CONFIRMED);
  const action = useAction(async () => {
    const confirm = confirmation(state);
    try {
      await run(confirm);
    } catch (error) {
      if (!isStillGood(state.code, error)) {
        setState((state) => ({ ...state, code: { ...NO_CODE, recovery: state.code.recovery } }));
      }
      throw error;
    }
  });
  return { state, setState, action };
}

export function ChangePassword({ onClose }: Props) {
  const site = useSite();
  const [password, setPassword] = useState("");
  const { state, setState, action } = useConfirm(async (confirm) => {
    await ifUnanswered("password_unanswered", api.changePassword(password, confirm));
    site.say("Your password was changed. Everywhere else you were signed in, you are signed out.");
    onClose();
  });
  const isAboutPassword =
    action.error instanceof ApiError &&
    ["invalid_password", "common_password"].includes(action.error.code);
  return (
    <Dialog title="Change password" onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <PasswordField
          label="New password"
          hint="At least 12 characters. A few words in a row work well."
          autoComplete="new-password"
          value={password}
          onChange={setPassword}
          error={isAboutPassword ? action.error : null}
        />
        <ConfirmFields
          account={site.account}
          value={state}
          onChange={setState}
          passwordLabel="Password you have now"
        />
        <p>
          Your recovery codes go on working after this. If you think that somebody has seen them,
          replace your authenticator, which gives you new ones.
        </p>
        <FormError error={isAboutPassword ? null : action.error} />
        <div className="buttons">
          <Submit action={action} busy="Changing">
            Change password
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

export function InvitePerson({ onClose }: Props) {
  const site = useSite();
  const once = useOnce();
  const { state, setState, action } = useConfirm(async (confirm) => {
    const invitation = await ifUnanswered("invitation_unanswered", api.invite(confirm));
    once.show("Pass this on", (close) => <Invited invitation={invitation} onClose={close} />);
    onClose();
  });
  return (
    <Dialog title="Invite another person" onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <p>
          You get a setup code to pass on. Whoever has it can make one account, and can then change
          everything here, as you can.
        </p>
        <ConfirmFields account={site.account} value={state} onChange={setState} />
        <FormError error={action.error} />
        <div className="buttons">
          <Submit action={action} busy="Making the code">
            Make a setup code
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

function Invited({ invitation, onClose }: { invitation: Invitation; onClose: () => void }) {
  useWarnBeforeLeaving(true);
  return (
    <>
      <p>
        Give the person the address and the code. Send the code in a way that only they can read,
        and not together with the address. If somebody else may have read the code, change your
        password. That cancels it, unless it has been used. So look at "People who can sign in" as
        well.
      </p>
      <ShownOnce>
        The code is shown once. It works once, until {dateAndTime(invitation.expires_at)}.
      </ShownOnce>
      <div className="secrets">
        <SecretLine label="Address" value={`${location.origin}/setup`} />
        <SecretLine label="Setup code" value={invitation.setup_code} />
      </div>
      <div className="buttons">
        <Button look="main" onClick={onClose}>
          I have passed it on or saved it
        </Button>
      </div>
    </>
  );
}

export function RemoveAccount({
  name,
  onRemoved,
  onClose,
}: Props & { name: string; onRemoved: () => void }) {
  const site = useSite();
  const isSelf = name === site.account;
  const { state, setState, action } = useConfirm(async (confirm) => {
    await api.removeAccount(name, confirm);
    if (isSelf) {
      site.leave("removed");
      return;
    }
    site.say(`The account ${name} was removed.`);
    onRemoved();
    closeAndFocusTitle(onClose);
  });
  return (
    <Dialog
      title={isSelf ? "Remove your own account?" : `Remove ${name}?`}
      onClose={onClose}
      busy={action.busy}
    >
      <form onSubmit={action.submit}>
        <p>
          {isSelf
            ? "You are signed out at once, and cannot sign in again."
            : `${name} is signed out everywhere at once, and cannot sign in again.`}{" "}
          Setup codes that {isSelf ? "you" : name} made and nobody has used yet stop working. The
          extensions and phones stay as they are.
        </p>
        <ConfirmFields account={site.account} value={state} onChange={setState} />
        <FormError error={action.error} />
        <div className="buttons">
          <Submit action={action} busy="Removing">
            {isSelf ? "Remove my account" : `Remove ${name}`}
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

export function ReplaceAuthenticator({ onClose }: Props) {
  const site = useSite();
  const once = useOnce();
  const [enrolment, setEnrolment] = useState<Enrolment | null>(null);
  const [ended, setEnded] = useState<unknown>(null);
  const { state, setState, action } = useConfirm(async (confirm) => {
    setEnrolment(await api.startAuthenticator(confirm));
  });
  if (enrolment !== null) {
    return (
      <ScanDialog
        key="scan"
        enrolment={enrolment}
        onCodes={(codes) => {
          once.show("Save your new recovery codes", (close) => (
            <RecoveryCodesList
              account={site.account}
              codes={codes}
              onDone={() => {
                close();
                site.say(
                  "Your authenticator was replaced. Everywhere else you were signed in, you are " +
                    "signed out.",
                );
              }}
            />
          ));
          onClose();
        }}
        onOver={(error, unanswered) => {
          setEnded(unanswered ? new ApiError("authenticator_unsure", "") : error);
          setState(NOT_CONFIRMED);
          setEnrolment(null);
        }}
        onClose={onClose}
      />
    );
  }
  return (
    <Dialog key="confirm" title="Replace authenticator" onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <p>
          For a new phone, or another authenticator app. The one you have now works until the new
          one has shown a code. You also get new recovery codes, and the old ones stop working.
        </p>
        <ConfirmFields account={site.account} value={state} onChange={setState} />
        <FormError error={action.error ?? ended} />
        <div className="buttons">
          <Submit action={action} busy="Checking">
            Continue
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

function ScanDialog({ onClose, ...props }: Props & LastStep) {
  const last = useLastStep(props, api.finishAuthenticator);
  return (
    <Dialog title="Add the new authenticator" onClose={onClose} busy={last.action.busy}>
      <AddAuthenticator enrolment={props.enrolment} last={last}>
        <CloseButton>Cancel</CloseButton>
      </AddAuthenticator>
    </Dialog>
  );
}
