import { type ReactNode, useRef, useState } from "react";

import { ApiError, type Enrolment, type RecoveryCodes } from "../api.ts";
import { isUnanswered } from "../errors.ts";
import { FormError, Submit, TotpField } from "./form.tsx";
import { type Action, useAction } from "./hooks.ts";
import { QrCode } from "./qr.tsx";
import { CopyButton } from "./secret.tsx";

export interface LastStep {
  enrolment: Enrolment;
  onCodes: (codes: string[]) => void;
  /**
   * The server has given up on this try, so it has to start again. `unanswered` means that an
   * answer was lost before, so it may have worked, and then nobody has seen the recovery codes.
   */
  onOver: (error: unknown, unanswered: boolean) => void;
}

interface Last {
  code: string;
  setCode: (code: string) => void;
  action: Action;
}

/** Someone else can have used the setup code meanwhile. */
const OVER = ["enrolment_ended", "invalid_setup_code", "account_exists", "not_found"];

/** Sends the first code. The authenticator, and a new account, count only when that has worked. */
export function useLastStep(
  { enrolment, onCodes, onOver }: LastStep,
  send: (enrolment: string, totp: string) => Promise<RecoveryCodes>,
): Last {
  const [code, setCode] = useState("");
  const unanswered = useRef(false);
  const action = useAction(async () => {
    let codes: string[];
    try {
      codes = (await send(enrolment.enrolment, code.replace(/\s/g, ""))).recovery_codes;
    } catch (error) {
      if (isUnanswered(error)) {
        unanswered.current = true;
        throw new ApiError("last_step_unanswered", "The server did not answer.");
      }
      if (!(error instanceof ApiError && OVER.includes(error.code))) throw error;
      onOver(error, unanswered.current);
      return;
    }
    onCodes(codes);
  });
  return { code, setCode, action };
}

interface Props {
  enrolment: Enrolment;
  last: Last;
  /** Beside the button that goes on. */
  children?: ReactNode;
}

/** Adds an account to an authenticator app, and proves that it is there. */
export function AddAuthenticator({ enrolment, last, children }: Props) {
  const { code, setCode, action } = last;
  const isWrongCode = action.error instanceof ApiError && action.error.code === "wrong_code";
  const key = enrolment.totp_secret.replace(/(.{4})(?=.)/g, "$1 ");
  return (
    <form onSubmit={action.submit}>
      <p>
        Scan this with an authenticator app, such as the one in your password manager. If you have
        none, install one from your phone's app store first.
      </p>
      <QrCode text={enrolment.totp_url} label="QR code for your authenticator app" />
      <details>
        <summary>I cannot scan it</summary>
        <p>
          On the phone that has the app, <a href={enrolment.totp_url}>open it in the app</a>. Or
          type this key into the app by hand:
        </p>
        <p className="mono key">{key}</p>
        <CopyButton text={enrolment.totp_secret}>Copy key</CopyButton>
      </details>
      <TotpField
        value={code}
        onChange={setCode}
        error={isWrongCode ? action.error : null}
        hint="The 6 digits the app shows for Rusterisk now. This step has to be done within 10 minutes."
      />
      <FormError error={isWrongCode ? null : action.error} />
      <div className="buttons">
        <Submit action={action} busy="Checking">
          Continue
        </Submit>
        {children}
      </div>
    </form>
  );
}
