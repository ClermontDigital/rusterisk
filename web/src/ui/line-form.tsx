// The fields of a phone line, for adding one and for changing it.

import { useState } from "react";

import type { NumberForm, NumberKind, Office, PhoneLine, ShownIn } from "../api.ts";
import {
  callsIn,
  count,
  errorAt,
  FORMS,
  KINDS,
  KNOWN,
  KNOWS_US,
  type LineForm,
  MOST_CALLS,
  needsPassword,
  SHOWN_IN,
} from "../lines.ts";
import { Field, FieldError, LongField, PasswordField, Select } from "./form.tsx";

interface Props {
  form: LineForm;
  onChange: (change: Partial<LineForm>) => void;
  error: unknown;
  password: string;
  onPassword: (password: string) => void;
  /** The line as it is saved. Null: it is a new one. */
  line: PhoneLine | null;
}

/** The fields that `ProviderFields` shows errors for. */
export const PROVIDER_FIELDS = [
  "server",
  "sign_in.user",
  "sign_in.password",
  "networks",
  "inside",
  "calls",
  "port",
  "domain",
  "from_user",
  "shown_in",
  "sends",
];
const SELDOM = ["port", "domain", "from_user", "shown_in", "sends"];

/** What stands in the letter of the provider. */
export function ProviderFields(props: Props) {
  const { form, onChange, error } = props;
  const [isOpen, setOpen] = useState(false);
  const isWrongInside = SELDOM.some((field) => errorAt(error, field) !== null);
  return (
    <>
      <Field
        label="Server"
        hint="The name or the address that calls go to, such as sip.provider.example."
        value={form.server}
        onChange={(server) => onChange({ server })}
        error={errorAt(error, "server")}
        inputMode="url"
        maxLength={253}
      />
      <SignInFields {...props} />
      <LongField
        label="Addresses of the provider"
        hint={
          <>
            All that it sends calls and sound from, such as 203.0.113.20 or 203.0.113.0/24. One in
            each line, or with commas. Whoever is at one of these counts as the provider, so enter
            no more than its letter says.
          </>
        }
        value={form.networks}
        onChange={(networks) => onChange({ networks })}
        error={errorAt(error, "networks")}
      />
      <label className="check">
        <input
          type="checkbox"
          checked={form.inside}
          onChange={(event) => onChange({ inside: event.target.checked })}
        />
        <span>The provider has put a box into our office, and this line goes to that box</span>
      </label>
      <Field
        label="Calls at once"
        hint="How many the provider lets through at the same time. Letters call them channels."
        type="number"
        min={1}
        max={MOST_CALLS}
        value={form.calls}
        onChange={(calls) => onChange({ calls })}
        error={errorAt(error, "calls")}
        className="short"
      />
      <details
        open={isOpen || isWrongInside}
        onToggle={(event) => setOpen(event.currentTarget.open)}
      >
        <summary>Only if the provider's letter says something about them</summary>
        <div className="stack">
          <Select
            label="How it wants numbers to be written"
            value={form.sends}
            onChange={(sends) => onChange({ sends: sends as NumberForm })}
            error={errorAt(error, "sends")}
          >
            {Object.entries(FORMS).map(([form, example]) => (
              <option key={form} value={form}>
                {example}
              </option>
            ))}
          </Select>
          <Select
            label="Where it looks for the number that we show"
            value={form.shown_in}
            onChange={(shown_in) => onChange({ shown_in: shown_in as ShownIn })}
            error={errorAt(error, "shown_in")}
          >
            {Object.entries(SHOWN_IN).map(([place, name]) => (
              <option key={place} value={place}>
                {name}
              </option>
            ))}
          </Select>
          <Field
            label="Name in our address"
            hint="What stands in front of the @, often an account number. Empty: our number."
            required={false}
            value={form.from_user}
            onChange={(from_user) => onChange({ from_user })}
            error={errorAt(error, "from_user")}
            maxLength={128}
          />
          <Field
            label="Domain in our address"
            hint="What stands behind the @. Empty: the server of the provider."
            required={false}
            value={form.domain}
            onChange={(domain) => onChange({ domain })}
            error={errorAt(error, "domain")}
            maxLength={253}
          />
          <Field
            label="Port of its server"
            hint="Empty: the provider's name server says which."
            required={false}
            type="number"
            min={1}
            max={65535}
            value={form.port}
            onChange={(port) => onChange({ port })}
            error={errorAt(error, "port")}
            className="short"
          />
        </div>
      </details>
    </>
  );
}

/** Comes after the server, because another server needs the password again. */
function SignInFields({ form, onChange, error, password, onPassword, line }: Props) {
  return (
    <>
      <Select
        label={KNOWN}
        hint="Its letter has a user name and a password for phones, or it goes by our address."
        value={form.knows_us}
        onChange={(knows_us) => onChange({ knows_us: knows_us as LineForm["knows_us"] })}
        required
      >
        <option value="">Choose one</option>
        {Object.entries(KNOWS_US).map(([how, name]) => (
          <option key={how} value={how}>
            {name}
          </option>
        ))}
      </Select>
      {form.knows_us === "password" && (
        <>
          <Field
            label="User name"
            hint="Often the phone number or an account number. Letters also call it SIP user."
            value={form.user}
            onChange={(user) => onChange({ user })}
            error={errorAt(error, "sign_in.user")}
            maxLength={128}
          />
          <PasswordField
            label="Password of the line"
            hint={aboutPassword(form, line, password)}
            value={password}
            onChange={onPassword}
            error={errorAt(error, "sign_in.password")}
            // So that no browser fills in the one for these pages.
            autoComplete="new-password"
            required={needsPassword(form, line)}
            isForeign
          />
          <label className="check">
            <input
              type="checkbox"
              checked={form.register}
              onChange={(event) => onChange({ register: event.target.checked })}
            />
            <span>
              Tell the provider where this phone system is. Most need that for calls to you.
            </span>
          </label>
        </>
      )}
    </>
  );
}

function aboutPassword(form: LineForm, line: PhoneLine | null, password: string): string {
  if (password !== password.trim()) {
    return "This begins or ends with a space. Take it away, unless it is a part of the password.";
  }
  if (line === null || line.sign_in === null) {
    return "The one for phones, and not the one for the provider's website. No page shows it again.";
  }
  if (line.sign_in.password === "unreadable") {
    return "The server cannot read the saved one any more. Enter it again.";
  }
  return needsPassword(form, line)
    ? "This is another server. Enter the password that belongs to it, because the saved one never goes to a different server."
    : "One is saved, and no page shows it. Leave this empty to keep it.";
}

interface OfficeProps {
  offices: Office[];
  value: string;
  onChange: (office: string) => void;
  error: unknown;
}

/** Nobody has to choose while there is only one. */
export function OfficeField({ offices, value, onChange, error }: OfficeProps) {
  if (offices.length < 2) return null;
  return (
    <Select
      label="Office"
      hint="Calls to 000 from this office go over this line first, with the address that belongs to its number."
      value={value}
      onChange={onChange}
      error={error}
      required
    >
      <option value="">Choose one</option>
      {offices.map(({ id, name }) => (
        <option key={id} value={id}>
          {name}
        </option>
      ))}
    </Select>
  );
}

interface MinutesProps {
  value: string;
  onChange: (minutes: string) => void;
  most: number | null;
  error: unknown;
}

export function MinutesOfLine({ value, onChange, most, error }: MinutesProps) {
  return (
    <Field
      label="Minutes a day on this line"
      hint={
        <>
          For all calls to the outside on this line in 24 hours. {callsIn(Number(value))} Calls to
          000 have no limit.
        </>
      }
      type="number"
      min={1}
      max={most ?? undefined}
      value={value}
      onChange={onChange}
      error={error}
      className="short"
    />
  );
}

interface LimitsProps {
  all: string;
  one: string;
  allowed: NumberKind[];
  onAll: (minutes: string) => void;
  onOne: (minutes: string) => void;
  onAllowed: (allowed: NumberKind[]) => void;
  /** The most that this machine allows. */
  most: number | null;
  errors: { all: unknown; one: unknown; allowed: unknown };
}

/** What calls to the outside can cost at the most, whoever makes them. */
export function LimitFields(props: LimitsProps) {
  const { all, one, allowed, onAll, onOne, onAllowed, most, errors } = props;
  const choose = (kind: NumberKind, isIn: boolean) =>
    onAllowed(isIn ? [...allowed, kind] : allowed.filter((other) => other !== kind));
  return (
    <>
      <Field
        label="Minutes a day for everybody together"
        hint={
          <>
            The most that a day can cost, also if somebody breaks in. {callsIn(Number(all))}
            {most !== null && ` This machine allows ${count(most)} minutes at the most.`}
          </>
        }
        type="number"
        min={0}
        max={most ?? undefined}
        value={all}
        onChange={onAll}
        error={errors.all}
        className="short"
      />
      <Field
        label="Minutes a day for one extension"
        type="number"
        min={0}
        max={most ?? undefined}
        value={one}
        onChange={onOne}
        error={errors.one}
        className="short"
      />
      <fieldset>
        <legend>What people can call</legend>
        <p className="hint">
          Calls to emergency services need no tick here. Nobody can call other countries or 190
          numbers.
        </p>
        <div>
          {Object.entries(KINDS).map(([kind, name]) => (
            <label key={kind} className="check">
              <input
                type="checkbox"
                checked={allowed.includes(kind as NumberKind)}
                onChange={(event) => choose(kind as NumberKind, event.target.checked)}
              />
              {name}
            </label>
          ))}
        </div>
        <FieldError error={errors.allowed} />
      </fieldset>
    </>
  );
}
