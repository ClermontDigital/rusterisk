// The parts of a form.

import {
  type ButtonHTMLAttributes,
  type InputHTMLAttributes,
  type ReactNode,
  useEffect,
  useId,
  useRef,
  useState,
} from "react";

import { ApiError, type Confirmation, NOT_BEGUN, type SecondFactor } from "../api.ts";
import { explain, isStillThere } from "../errors.ts";
import type { Action, Loaded } from "./hooks.ts";
import { WarningIcon } from "./icons.tsx";
import { useFocusTitleAfter } from "./navigation.tsx";

type ButtonProps = ButtonHTMLAttributes<HTMLButtonElement> & {
  look?: "main" | "plain" | "quiet";
};

export function Button({ look = "plain", className = "", type = "button", ...rest }: ButtonProps) {
  return <button {...rest} type={type} className={`button ${look} ${className}`.trim()} />;
}

interface SubmitProps {
  action: Action;
  /** Says what happens, in the same words as the message afterwards. */
  children: string;
  busy: string;
}

/**
 * The button that sends a form. It is never disabled, because a disabled button loses the focus.
 * `useAction` ignores a second press instead.
 */
export function Submit({ action, children, busy }: SubmitProps) {
  const waiting = action.wait > 0;
  return (
    <Button type="submit" look="main" aria-disabled={action.busy || waiting}>
      {waiting ? `Wait ${action.wait} s` : action.busy ? busy : children}
    </Button>
  );
}

interface FormErrorProps {
  error: unknown;
  /** Said first when a removal was refused, because someone may rely on it. */
  notRemoved?: string;
}

export function FormError({ error, notRemoved }: FormErrorProps) {
  return (
    <div role="alert">
      {error !== null && error !== undefined && (
        <p className="error">
          <WarningIcon />
          <span>
            {notRemoved !== undefined && isStillThere(error) && <strong>{notRemoved} </strong>}
            {explain(error)}
          </span>
        </p>
      )}
    </div>
  );
}

/** The error when it is about one field, which then shows it. */
export function errorFor(error: unknown, codes: string[]): unknown {
  return error instanceof ApiError && codes.includes(error.code) ? error : null;
}

export const NUMBER_ERRORS = [
  "invalid_number",
  "emergency_number",
  "outside_number",
  "extension_exists",
  "number_exists",
];
export const NAME_ERRORS = ["invalid_name", "name_too_long"];
/** The server's rule for the name of an extension, for before anyone breaks it. */
export const NAME_RULE = "Up to 40 letters, digits, spaces, dots, apostrophes and hyphens.";

/** What a page says while it has nothing to show yet, or when what it shows may be old. */
export function LoadState({ loaded: { data, error, reload } }: { loaded: Loaded<unknown> }) {
  return (
    <>
      <FormError error={error} />
      {error !== null && <TryAgain onAgain={reload} />}
      {data === null && error === null && <p className="loading">Loading</p>}
    </>
  );
}

interface TryAgainProps {
  onAgain: () => void;
  children?: string;
}

/** It goes when it is pressed, and also when there is nothing to try again any more. */
export function TryAgain({ onAgain, children = "Try again" }: TryAgainProps) {
  const buttons = useFocusTitleAfter<HTMLDivElement>();
  return (
    <div className="buttons" ref={buttons}>
      <Button onClick={onAgain}>{children}</Button>
    </div>
  );
}

type FieldProps = Omit<InputHTMLAttributes<HTMLInputElement>, "onChange" | "value"> & {
  label: string;
  value: string;
  onChange: (value: string) => void;
  hint?: ReactNode;
  /** What is wrong with this field. The form's own error is for everything else. */
  error?: unknown;
  /** Shown after the input, such as a button that belongs to it. */
  children?: ReactNode;
};

export function Field({
  label,
  value,
  onChange,
  hint,
  error,
  children,
  className = "",
  ...input
}: FieldProps) {
  const id = useId();
  const element = useRef<HTMLInputElement>(null);
  const isWrong = error !== null && error !== undefined;
  useEffect(() => {
    if (isWrong) element.current?.focus();
  }, [isWrong]);
  const described = [hint ? `${id}-hint` : "", isWrong ? `${id}-error` : ""].filter(Boolean);
  return (
    <div className={`field ${className}`.trim()}>
      <label htmlFor={id}>{label}</label>
      {hint && (
        <p id={`${id}-hint`} className="hint">
          {hint}
        </p>
      )}
      <input
        required
        spellCheck={false}
        autoCapitalize="none"
        autoComplete="off"
        {...input}
        ref={element}
        id={id}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        aria-invalid={isWrong}
        aria-describedby={described.join(" ") || undefined}
      />
      {children}
      <FieldError id={`${id}-error`} error={error} />
    </div>
  );
}

/** What is wrong with one part of a form. */
export function FieldError({ id, error }: { id?: string; error: unknown }) {
  if (error === null || error === undefined) return null;
  return (
    <p id={id} className="error" role="alert">
      <WarningIcon />
      <span>{explain(error)}</span>
    </p>
  );
}

type LongFieldProps = Pick<
  FieldProps,
  "label" | "value" | "onChange" | "hint" | "error" | "required"
>;

/** For something that can have several lines, or be copied out of a letter. */
export function LongField(props: LongFieldProps) {
  const { label, value, onChange, hint, error, required = true } = props;
  const id = useId();
  const element = useRef<HTMLTextAreaElement>(null);
  const isWrong = error !== null && error !== undefined;
  useEffect(() => {
    if (isWrong) element.current?.focus();
  }, [isWrong]);
  const described = [hint ? `${id}-hint` : "", isWrong ? `${id}-error` : ""].filter(Boolean);
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      {hint && (
        <p id={`${id}-hint`} className="hint">
          {hint}
        </p>
      )}
      <textarea
        required={required}
        spellCheck={false}
        autoCapitalize="none"
        autoComplete="off"
        rows={3}
        ref={element}
        id={id}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        aria-invalid={isWrong}
        aria-describedby={described.join(" ") || undefined}
      />
      <FieldError id={`${id}-error`} error={error} />
    </div>
  );
}

interface SelectProps {
  label: string;
  value: string;
  onChange: (value: string) => void;
  error?: unknown;
  hint?: ReactNode;
  /** One of the choices has to be taken, and the first one is none. */
  required?: boolean;
  /** The choices. */
  children: ReactNode;
}

export function Select(props: SelectProps) {
  const { label, value, onChange, error, hint, required = false, children } = props;
  const id = useId();
  const element = useRef<HTMLSelectElement>(null);
  const isWrong = error !== null && error !== undefined;
  useEffect(() => {
    if (isWrong) element.current?.focus();
  }, [isWrong]);
  const described = [hint ? `${id}-hint` : "", isWrong ? `${id}-error` : ""].filter(Boolean);
  return (
    <div className="field">
      <label htmlFor={id}>{label}</label>
      {hint && (
        <p id={`${id}-hint`} className="hint">
          {hint}
        </p>
      )}
      <select
        required={required}
        ref={element}
        id={id}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        aria-invalid={isWrong}
        aria-describedby={described.join(" ") || undefined}
      >
        {children}
      </select>
      <FieldError id={`${id}-error`} error={error} />
    </div>
  );
}

interface PasswordProps {
  label: string;
  value: string;
  onChange: (value: string) => void;
  autoComplete: "current-password" | "new-password";
  hint?: ReactNode;
  error?: unknown;
  required?: boolean;
  /** Whether somebody else has made it, who has rules of their own for how long it is. */
  isForeign?: boolean;
}

export function PasswordField({ isForeign = false, ...props }: PasswordProps) {
  const [visible, setVisible] = useState(false);
  const isNew = props.autoComplete === "new-password" && !isForeign;
  return (
    <Field
      {...props}
      type={visible ? "text" : "password"}
      className="password"
      {...(isNew ? { minLength: 12 } : {})}
      maxLength={128}
    >
      <label className="check">
        <input
          type="checkbox"
          checked={visible}
          onChange={(event) => setVisible(event.target.checked)}
        />
        Show the password
      </label>
    </Field>
  );
}

/** The six digits. Many authenticators show them with a space in the middle. */
export function TotpField({
  value,
  onChange,
  error,
  hint,
}: Pick<FieldProps, "value" | "onChange" | "error" | "hint">) {
  return (
    <Field
      label="Code from your authenticator"
      hint={hint ?? "The 6 digits it shows now. Each code works once."}
      value={value}
      onChange={onChange}
      error={error}
      className="short code"
      inputMode="numeric"
      autoComplete="one-time-code"
      pattern="\s*[0-9]{3}\s*[0-9]{3}\s*"
      title="6 digits"
      maxLength={9}
    />
  );
}

export interface SecondFactorState {
  recovery: boolean;
  text: string;
}

export const NO_CODE: SecondFactorState = { recovery: false, text: "" };

export function secondFactor({ recovery, text }: SecondFactorState): SecondFactor {
  return recovery ? { recovery_code: text.trim() } : { totp: text.replace(/\s/g, "") };
}

/**
 * Whether the same code can be sent again after this error. The six digits are good for about a
 * minute, so only when the next try is a moment away. A recovery code does not grow old, but after
 * any other error it may be used up.
 */
export function isStillGood({ recovery }: SecondFactorState, error: unknown): boolean {
  if (!(error instanceof ApiError)) return false;
  const soon = [NOT_BEGUN, "too_many_sign_ins"];
  const later = ["too_many_attempts", "database_held"];
  return soon.includes(error.code) || (recovery && later.includes(error.code));
}

interface SecondFactorProps {
  value: SecondFactorState;
  onChange: (value: SecondFactorState) => void;
}

/** A code from the authenticator, or one of the recovery codes for someone who has lost it. */
export function SecondFactorField({ value, onChange }: SecondFactorProps) {
  const text = (text: string) => onChange({ ...value, text });
  return (
    <div className="stack tight">
      {value.recovery ? (
        <Field
          label="Recovery code"
          hint="One of the codes you saved when you set up your account. Each works once."
          value={value.text}
          onChange={text}
          className="code"
          maxLength={40}
        />
      ) : (
        <TotpField value={value.text} onChange={text} />
      )}
      <Button look="quiet" onClick={() => onChange({ recovery: !value.recovery, text: "" })}>
        {value.recovery ? "Use the authenticator" : "Use a recovery code instead"}
      </Button>
    </div>
  );
}

export interface ConfirmState {
  password: string;
  code: SecondFactorState;
}

export const NOT_CONFIRMED: ConfirmState = { password: "", code: NO_CODE };

export function confirmation({ password, code }: ConfirmState): Confirmation {
  return { password, ...secondFactor(code) };
}

interface ConfirmProps {
  /** Whose password it is, so that a password manager offers the right one. */
  account: string;
  value: ConfirmState;
  onChange: (value: ConfirmState) => void;
  /** For a form that has another password in it as well. */
  passwordLabel?: string;
}

/** What changes to accounts ask for again, however recent the sign-in is. */
export function ConfirmFields({
  account,
  value,
  onChange,
  passwordLabel = "Your password",
}: ConfirmProps) {
  return (
    <fieldset>
      <legend>Show that it is you</legend>
      <input hidden readOnly autoComplete="username" value={account} />
      <PasswordField
        label={passwordLabel}
        autoComplete="current-password"
        value={value.password}
        onChange={(password) => onChange({ ...value, password })}
      />
      <SecondFactorField value={value.code} onChange={(code) => onChange({ ...value, code })} />
    </fieldset>
  );
}
