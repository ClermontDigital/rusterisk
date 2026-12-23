import { useState } from "react";

import { ApiError, api, type Enrolment } from "../api.ts";
import { AddAuthenticator, type LastStep, useLastStep } from "../ui/authenticator.tsx";
import { Dialog } from "../ui/dialog.tsx";
import { Field, FormError, PasswordField, Submit } from "../ui/form.tsx";
import { FrontPage } from "../ui/front-page.tsx";
import { useAction } from "../ui/hooks.ts";
import { Link, PageTitle } from "../ui/navigation.tsx";
import { NotEncrypted } from "../ui/not-encrypted.tsx";
import { useShowOnce } from "../ui/once.tsx";
import { RecoveryCodesList } from "../ui/recovery-codes.tsx";

const STEPS = ["Name and password", "Authenticator", "Recovery codes"];

type Step =
  | { at: 0 }
  | { at: 1; name: string; enrolment: Enrolment }
  /** The codes themselves are in a dialog above all pages. */
  | { at: 2 };

interface Props {
  /** There is no account at all yet, so the setup code is on the server itself. */
  isFirst: boolean;
  onDone: () => void;
  /** The account is most likely there, but an answer was lost, and the recovery codes with it. */
  onCodesLost: () => void;
}

export function SetupPage({ isFirst, onDone, onCodesLost }: Props) {
  const showOnce = useShowOnce();
  const [step, setStep] = useState<Step>({ at: 0 });
  const [ended, setEnded] = useState<unknown>(null);
  const title = isFirst ? "Set up Rusterisk" : "Set up your account";

  if (!isSecureContext) return <NotEncrypted />;

  const showCodes = (name: string, codes: string[]) => {
    setStep({ at: 2 });
    showOnce((close) => (
      <Dialog title="Save your recovery codes">
        <RecoveryCodesList
          account={name}
          codes={codes}
          onDone={() => {
            close();
            onDone();
          }}
        />
      </Dialog>
    ));
  };
  const startAgain = (error: unknown, unanswered: boolean) => {
    setEnded(error);
    setStep({ at: 0 });
    if (unanswered) onCodesLost();
  };
  return (
    <FrontPage>
      <PageTitle title={title} />
      <ol className="steps">
        {STEPS.map((name, index) => (
          <li key={name} aria-current={index === step.at ? "step" : undefined}>
            {name}
          </li>
        ))}
      </ol>
      {step.at === 0 && (
        <Details
          isFirst={isFirst}
          ended={ended}
          onStarted={(name, enrolment) => setStep({ at: 1, name, enrolment })}
        />
      )}
      {step.at === 1 && (
        <Authenticator
          enrolment={step.enrolment}
          onCodes={(codes) => showCodes(step.name, codes)}
          onOver={startAgain}
        />
      )}
      {step.at === 2 && <p>Your account is ready.</p>}
    </FrontPage>
  );
}

function Authenticator(props: LastStep) {
  const last = useLastStep(props, api.finishSetup);
  return <AddAuthenticator enrolment={props.enrolment} last={last} />;
}

interface DetailsProps {
  isFirst: boolean;
  /** Why an earlier try has to start again. */
  ended: unknown;
  onStarted: (name: string, enrolment: Enrolment) => void;
}

const FIELDS: Record<string, "code" | "name" | "password"> = {
  invalid_setup_code: "code",
  other_account: "name",
  account_exists: "name",
  invalid_account_name: "name",
  invalid_password: "password",
  common_password: "password",
};

function Details({ isFirst, ended, onStarted }: DetailsProps) {
  const [code, setCode] = useState("");
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const action = useAction(async () => {
    const chosen = name.trim().toLowerCase();
    onStarted(chosen, await api.startSetup(code, chosen, password));
  });
  const error = action.error;
  const field = error instanceof ApiError ? FIELDS[error.code] : undefined;
  const errorOf = (name: string) => (field === name ? error : null);
  return (
    <form onSubmit={action.submit}>
      {isFirst ? (
        <>
          <p>
            Nobody has an account here yet. You are making the first one, so you need the setup code
            from the machine that Rusterisk runs on.
          </p>
          <p>
            <strong>Do you have scripts that use the admin token?</strong> It stops working for good
            when this account is made, and nothing takes its place yet.
          </p>
        </>
      ) : (
        <p>
          You need the setup code from the person who invited you. If your account was reset, use
          the code that came with that, and the name you had.
        </p>
      )}
      <Field
        label="Setup code"
        hint={
          isFirst ? (
            <>
              Whoever runs the machine can read it there, in the folder of Rusterisk, with{" "}
              <code>docker compose exec server cat /data/setup-code</code>
            </>
          ) : (
            "26 letters and digits. It works once."
          )
        }
        value={code}
        onChange={setCode}
        error={errorOf("code")}
        className="code"
        maxLength={64}
      />
      <Field
        label="Choose a name"
        hint="You sign in with it, and the record of changes shows it. Small letters, digits, dots, hyphens and underscores."
        value={name}
        onChange={setName}
        error={errorOf("name")}
        autoComplete="username"
        maxLength={32}
      />
      <PasswordField
        label="Choose a password"
        hint="At least 12 characters. A few words in a row work well."
        autoComplete="new-password"
        value={password}
        onChange={setPassword}
        error={errorOf("password")}
      />
      <FormError error={field ? null : (error ?? ended)} />
      <div className="buttons">
        <Submit action={action} busy="Checking">
          Continue
        </Submit>
      </div>
      {!isFirst && (
        <p>
          <Link href="/">I have an account already</Link>
        </p>
      )}
    </form>
  );
}
