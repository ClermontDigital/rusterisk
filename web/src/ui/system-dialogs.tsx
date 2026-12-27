// Adding and removing the connection of another system and the address of its pages, and making a
// new secret.

import { useState } from "react";

import { ifRefused, ifUnanswered } from "../errors.ts";
import { apart } from "../extensions.ts";
import { useSite, WHILE_UNUSED } from "../site.ts";
import { type Connection, type PageOrigin, systemApi } from "../system-api.ts";
import {
  errorAt,
  itsExtensions,
  MESSAGES,
  MOST_NETWORKS,
  OLD_SECRET_HOURS,
  PEOPLE,
} from "../systems.ts";
import { ConfirmStep, useTwoSteps } from "./confirm.tsx";
import { CloseButton, Dialog } from "./dialog.tsx";
import {
  Button,
  errorFor,
  Field,
  FormError,
  LongField,
  NAME_ERRORS,
  NAME_RULE,
  Submit,
} from "./form.tsx";
import { useAction, useWarnBeforeLeaving } from "./hooks.ts";
import { closeAndFocusTitle } from "./navigation.tsx";
import { useOnce } from "./once.tsx";
import { SecretLine, ShownOnce } from "./secret.tsx";

interface Props {
  onChanged: () => void;
  onClose: () => void;
}

const NETWORK_ERRORS = ["network_of_connection", "too_many_networks", "messages_need_networks"];
const NUMBER_PATTERN = "\\s*[1-9][0-9]{1,5}\\s*";
const NUMBER_TITLE = "2 to 6 digits, and the first is not 0";

/** Networks as people type them: one in each line, or with commas. */
const networksIn = (text: string) => text.split(/[\s,;]+/).filter(Boolean);

/** The only time that anyone sees this secret. The server keeps nothing it could show again. */
function SecretShown({ secret, onClose }: { secret: string; onClose: () => void }) {
  useWarnBeforeLeaving(true);
  return (
    <>
      <p>
        Enter it in the settings of the other system. That system sends it with every request, in
        the header <span className="mono">Authorization</span>, after the word{" "}
        <span className="mono">Bearer</span>.
      </p>
      <ShownOnce>The secret is shown once. If you lose it, make a new one.</ShownOnce>
      <div className="secrets">
        <SecretLine label="Secret" value={secret} />
      </div>
      <div className="buttons">
        <Button look="main" onClick={onClose}>
          I have entered or saved it
        </Button>
      </div>
    </>
  );
}

export function AddConnection({ onChanged, onClose }: Props) {
  const site = useSite();
  const once = useOnce();
  const [name, setName] = useState("");
  const [first, setFirst] = useState("");
  const [last, setLast] = useState("");
  const [text, setText] = useState("");
  const [hears, setHears] = useState(false);
  const networks = networksIn(text);
  const range = { first: first.trim() || null, last: last.trim() || null };
  const steps = useTwoSteps(async (confirm) => {
    const connection = {
      name: name.trim(),
      rights: hears ? [PEOPLE, MESSAGES] : [PEOPLE],
      first_number: range.first,
      last_number: range.last,
      networks,
    };
    const asking = systemApi.addConnection(connection, confirm);
    const adding = ifRefused("invalid_network", "network_of_connection", asking);
    // Without a confirmation the server only looks at it.
    const added = await (confirm === null ? adding : ifUnanswered("connection_unanswered", adding));
    const what = `the connection ${apart(connection.name)}`;
    once.show(`The secret of ${what}`, (close) => (
      <SecretShown
        secret={added.secret}
        onClose={() => {
          close();
          site.say(`The connection ${apart(connection.name)} was added.`);
        }}
      />
    ));
    onChanged();
    onClose();
  });
  const { error, busy } = steps.first;
  const errors = {
    name: errorFor(error, [...NAME_ERRORS, "connection_exists"]),
    first: errorAt(error, "first_number"),
    last: errorAt(error, "last_number"),
    networks: errorFor(error, NETWORK_ERRORS),
  };
  const isAboutField = Object.values(errors).some((error) => error !== null);
  return (
    <>
      <Dialog title="Add connection" onClose={onClose} busy={busy}>
        <form onSubmit={steps.first.submit}>
          <Field
            label="Name"
            hint={`What the other system is called, such as Website. ${NAME_RULE}`}
            value={name}
            onChange={setName}
            error={errors.name}
            autoCapitalize="words"
            maxLength={60}
          />
          <fieldset>
            <legend>Extension numbers that it can give out</legend>
            <p className="hint">
              It can add extensions with these numbers for its people. Leave both empty if it gets
              only extensions that you hand over to it.
            </p>
            <Field
              label="First number"
              required={false}
              value={first}
              onChange={setFirst}
              error={errors.first}
              inputMode="numeric"
              pattern={NUMBER_PATTERN}
              title={NUMBER_TITLE}
              className="short number-field"
              maxLength={8}
            />
            <Field
              label="Last number"
              required={false}
              value={last}
              onChange={setLast}
              error={errors.last}
              inputMode="numeric"
              pattern={NUMBER_PATTERN}
              title={NUMBER_TITLE}
              className="short number-field"
              maxLength={8}
            />
          </fieldset>
          <label className="check">
            <input
              type="checkbox"
              checked={hears}
              onChange={(event) => setHears(event.target.checked)}
            />
            Its people hear their voicemail there
          </label>
          <p className="hint">
            The other system can then fetch, mark and delete the messages of its extensions. This
            cannot be changed later, and it needs the networks below.
          </p>
          <LongField
            label="Networks that its requests come from"
            hint={
              hears
                ? `Such as 203.0.113.20, the address of its server. Up to ${MOST_NETWORKS}. The secret works only from these.`
                : `Such as 203.0.113.20, the address of its server. Up to ${MOST_NETWORKS}. Leave it empty if the address can change: then the secret works from anywhere.`
            }
            required={hears}
            value={text}
            onChange={setText}
            error={errors.networks}
          />
          <FormError error={isAboutField ? null : error} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Add connection
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep
        steps={steps}
        title={`Add the connection ${apart(name.trim())}?`}
        act="Add connection"
        busy="Adding"
      >
        <p>
          Whoever has its secret can let the people of its extensions make and take calls in a
          browser{range.first === null ? "." : ", and can add extensions for more people."}
        </p>
        {hears && (
          <p>
            <strong>They can also listen to the voicemail of those extensions,</strong> mark it as
            heard and delete it. That holds for each extension that you hand over to it later, with
            the messages that are there then.
          </p>
        )}
        <dl className="which">
          <dt>Numbers that it can give out</dt>
          <dd>{range.first === null ? "none" : `${range.first} to ${range.last}`}</dd>
          <dt>Its requests come from</dt>
          <dd>{networks.join(", ") || "anywhere"}</dd>
        </dl>
      </ConfirmStep>
    </>
  );
}

export function NewSecret({ connection, onChanged, onClose }: Props & { connection: Connection }) {
  const site = useSite();
  const once = useOnce();
  const [stolen, setStolen] = useState(false);
  const name = apart(connection.name);
  const steps = useTwoSteps(async (confirm) => {
    const asking = systemApi.newSecret(connection.id, stolen, confirm);
    const made = await (confirm === null ? asking : ifUnanswered("secret_unanswered", asking));
    once.show(`The new secret of the connection ${name}`, (close) => (
      <SecretShown
        secret={made.secret}
        onClose={() => {
          close();
          const done = `The connection ${name} has a new secret.`;
          site.say(made.applied ? done : `${done} ${WHILE_UNUSED}`, made.applied);
        }}
      />
    ));
    site.refreshStatus();
    onChanged();
    onClose();
  });
  const means = stolen ? (
    <p>
      <strong>The secret that it has now stops working at once.</strong> Each page in a browser of
      its extensions is cut off, a call on it ends, and it comes in again only with a ticket that
      the other system asks for with the new secret.
    </p>
  ) : (
    <p>
      {connection.has_secret
        ? `The secret that it has now goes on working for ${OLD_SECRET_HOURS} hours, so that there is time to enter the new one in the other system.`
        : "It has no secret that works at the moment."}
    </p>
  );
  const title = `Make a new secret for the connection ${name}`;
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          <label className="check">
            <input
              type="checkbox"
              checked={stolen}
              onChange={(event) => setStolen(event.target.checked)}
            />
            Somebody may have the secret who should not have it
          </label>
          {means}
          <FormError error={steps.first.error} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Make a new secret
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={`${title}?`} act="Make a new secret" busy="Making it">
        {means}
      </ConfirmStep>
    </>
  );
}

export function RemoveConnection({
  connection,
  onChanged,
  onClose,
}: Props & { connection: Connection }) {
  const site = useSite();
  const what = `The connection ${apart(connection.name)}`;
  const action = useAction(async () => {
    const { applied } = await systemApi.removeConnection(connection.id);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    const done = `${what} was removed.`;
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
  });
  return (
    <Dialog
      title={`Remove the connection ${apart(connection.name)}?`}
      onClose={onClose}
      busy={action.busy}
    >
      <form onSubmit={action.submit}>
        <p>
          Its secret stops working at once, and the other system cannot ask for anything any more.
          {connection.extensions > 0 &&
            ` ${itsExtensions(connection)} They stay, with their numbers and their other phones, and belong to no other system. Nobody can call with them in a browser any more, and such calls end.`}
        </p>
        <FormError error={action.error} notRemoved={`${what} was NOT removed.`} />
        <div className="buttons">
          <Submit action={action} busy="Removing">
            Remove connection
          </Submit>
          <CloseButton>Keep it</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

export function AddOrigin({ onChanged, onClose }: Props) {
  const site = useSite();
  const [text, setText] = useState("https://");
  const origin = text.trim();
  const steps = useTwoSteps(async (confirm) => {
    const { applied } = await systemApi.addOrigin(origin, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    const done = `Pages from ${origin} can be phones now.`;
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
  });
  const { error, busy } = steps.first;
  const ofField = errorFor(error, ["invalid_origin", "origin_exists"]);
  return (
    <>
      <Dialog title="Add an address of pages" onClose={onClose} busy={busy}>
        <form onSubmit={steps.first.submit}>
          <Field
            label="Address"
            hint="Where people open the other system in their browser, such as https://office.example.com. Without anything after the name."
            value={text}
            onChange={setText}
            error={ofField}
            inputMode="url"
            maxLength={300}
          />
          <FormError error={ofField ? null : error} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Add address
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep
        steps={steps}
        title={`Let pages from ${origin} be phones?`}
        act="Add address"
        busy="Adding"
      >
        <p>
          A page from there can make and take the calls of an extension, once the other system has
          given it a ticket. Add only the address of a system that you trust.
        </p>
      </ConfirmStep>
    </>
  );
}

export function RemoveOrigin({ origin, onChanged, onClose }: Props & { origin: PageOrigin }) {
  const site = useSite();
  const where = origin.origin;
  const steps = useTwoSteps(async (confirm) => {
    const { applied } = await systemApi.removeOrigin(where, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    const done = `Pages from ${where} cannot be phones any more.`;
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
  });
  const title = `Remove the address ${where}?`;
  const what = (
    <p>
      No page from there can come in any more. A page that is connected already stays until its
      connection ends.
    </p>
  );
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          {what}
          <FormError
            error={steps.first.error}
            notRemoved={`The address ${where} was NOT removed.`}
          />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Remove address
            </Submit>
            <CloseButton>Keep it</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={title} act="Remove address" busy="Removing">
        {what}
      </ConfirmStep>
    </>
  );
}
