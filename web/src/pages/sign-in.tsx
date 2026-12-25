import { useState } from "react";

import { api } from "../api.ts";
import {
  Field,
  FormError,
  isStillGood,
  NO_CODE,
  PasswordField,
  SecondFactorField,
  Submit,
  secondFactor,
} from "../ui/form.tsx";
import { FrontPage } from "../ui/front-page.tsx";
import { useAction } from "../ui/hooks.ts";
import { WarningIcon } from "../ui/icons.tsx";
import { Link, PageTitle } from "../ui/navigation.tsx";
import { NotEncrypted } from "../ui/not-encrypted.tsx";
import type { Farewell } from "../visitor.tsx";

const ENDED =
  "You were signed out. That happens after 30 minutes without use, after 12 hours, and when you " +
  "sign out in another tab. More rarely, it is because of five wrong tries with your password or " +
  "code, a change to your account, or work on the server.";
const NO_WAY_IN = "If signing in does not work, open “I cannot sign in” below.";

const FAREWELLS: Record<Farewell, string> = {
  ended: `${ENDED} If you were changing something, it was not done. ${NO_WAY_IN}`,
  "ended-unsure":
    `${ENDED} This page cannot tell whether your last change was done. Sign in, and look before ` +
    "you do it again. If it was your password or your authenticator, try the new one first, then " +
    `the old one. ${NO_WAY_IN}`,
  "signed-out": "You are signed out.",
  removed: "Your account was removed, and you are signed out.",
  "codes-lost":
    "An answer from the server was lost, and your recovery codes with it. Your account is most " +
    "likely there. Sign in with the name and the password you chose. Then choose Replace " +
    "authenticator on the page Account, which gives you new recovery codes. If you cannot sign " +
    "in, use your setup code again.",
  "not-kept":
    "The password and the code were right, but this browser did not keep the sign-in. Safari does " +
    "that at an address that starts with http://. Use another browser, or an https:// address.",
};

const BAD_NEWS: Farewell[] = ["ended", "ended-unsure", "codes-lost", "not-kept"];

interface Props {
  farewell: Farewell | null;
  onDone: () => Promise<void>;
}

export function SignInPage({ farewell, onDone }: Props) {
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState(NO_CODE);
  const action = useAction(async () => {
    // Each code works once.
    setCode({ ...code, text: "" });
    try {
      await api.signIn(name.trim().toLowerCase(), { password, ...secondFactor(code) });
    } catch (error) {
      if (isStillGood(code, error)) setCode(code);
      throw error;
    }
    await onDone();
  });

  if (!isSecureContext) return <NotEncrypted />;
  return (
    <FrontPage>
      <PageTitle title="Sign in" />
      <div role="status">
        {farewell !== null && action.error === null && (
          <p className={BAD_NEWS.includes(farewell) ? "error" : "said"}>
            {BAD_NEWS.includes(farewell) && <WarningIcon />}
            <span>{FAREWELLS[farewell]}</span>
          </p>
        )}
      </div>
      <form onSubmit={action.submit}>
        <Field
          label="Name"
          value={name}
          onChange={setName}
          autoComplete="username"
          maxLength={64}
        />
        <PasswordField
          label="Password"
          autoComplete="current-password"
          value={password}
          onChange={setPassword}
        />
        <SecondFactorField value={code} onChange={setCode} />
        <FormError error={action.error} />
        <div className="buttons">
          <Submit action={action} busy="Signing in">
            Sign in
          </Submit>
        </div>
      </form>
      <details>
        <summary>I cannot sign in</summary>
        <p>
          <strong>No authenticator?</strong> Use one of the recovery codes you saved.
        </p>
        <p>
          <strong>Forgot your password, or have no recovery codes left?</strong> Whoever runs the
          server can reset your account with <code>rusterisk-server reset-account</code> and your
          name. That gives you a setup code, and with it you start again under the same name.
        </p>
        <p>
          <strong>After the server's data was put back from a copy,</strong> every password is gone.
          Whoever runs the server gives you a setup code.
        </p>
      </details>
      <p>
        <Link href="/setup">I have a setup code</Link>
      </p>
    </FrontPage>
  );
}
