// Adding, changing and removing an office, and saying where the desk phones stand.

import { useState } from "react";
import type { Extension, LineList, Office } from "../api.ts";
import { apart, search } from "../extensions.ts";
import { lineApi } from "../line-api.ts";
import { AREA_CODES, errorAt, errorElsewhere, FIELDS, networksIn, saidOf } from "../lines.ts";
import {
  aboutNetworks,
  deskPhones,
  NOT_KNOWN,
  officeName,
  PHONES_AT_ONCE,
  phoneWords,
  somePhones,
} from "../offices.ts";
import { onlyNew } from "../only-new.ts";
import { useSite } from "../site.ts";
import { ConfirmStep, useTwoSteps } from "./confirm.tsx";
import { CloseButton, Dialog } from "./dialog.tsx";
import {
  Button,
  Field,
  FieldError,
  FormError,
  LongField,
  NAME_RULE,
  Select,
  Submit,
} from "./form.tsx";
import { Changed, Rename } from "./line-dialogs.tsx";
import { closeAndFocusTitle } from "./navigation.tsx";
import { MeansForHelp } from "./route-dialogs.tsx";

interface Props {
  onChanged: () => void;
  onClose: () => void;
}

interface AreaCodeProps {
  value: string;
  onChange: (code: string) => void;
  error: unknown;
}

export function AreaCodeField({ value, onChange, error }: AreaCodeProps) {
  return (
    <Select
      label="Area code of the office"
      hint="For numbers with eight digits, which people dial without it."
      value={value}
      onChange={onChange}
      error={error}
      required
    >
      <option value="">Choose one</option>
      {Object.entries(AREA_CODES).map(([code, name]) => (
        <option key={code} value={code}>
          {name}
        </option>
      ))}
    </Select>
  );
}

interface NetworksProps {
  value: string;
  onChange: (networks: string) => void;
  error: unknown;
}

function NetworksField(props: NetworksProps) {
  return (
    <LongField
      {...props}
      label="Networks of the phones there"
      hint="Such as 192.168.1.0/24. The settings of the router there say it. Leave it empty if you do not know, or if another office has the same one."
      required={false}
    />
  );
}

/** What a network means, for whoever is about to say one. */
const IN_NETWORK =
  "Every phone that calls from one of these networks counts as being in this office, whatever " +
  "else is said about it.";

const inWords = (networks: string[]) => networks.join(", ") || "nothing";

export function AddOffice({ list, onChanged, onClose }: Props & { list: LineList | null }) {
  const site = useSite();
  const [name, setName] = useState("");
  const [code, setCode] = useState("");
  const [text, setText] = useState("");
  const networks = networksIn(text);
  const steps = useTwoSteps(async (confirm) => {
    const office = { name: name.trim(), area_code: code, networks };
    const answer = await aboutNetworks(networks, lineApi.addOffice(office, confirm));
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`The office ${apart(office.name)} was added.`, answer));
  });
  const { error, busy } = steps.first;
  return (
    <>
      <Dialog title="Add office" onClose={onClose} busy={busy}>
        <form onSubmit={steps.first.submit}>
          <Field
            label="Name"
            hint={`Such as the town that it is in. ${NAME_RULE}`}
            value={name}
            onChange={setName}
            error={errorAt(error, "name")}
            autoCapitalize="words"
            maxLength={60}
          />
          <AreaCodeField value={code} onChange={setCode} error={errorAt(error, "area_code")} />
          <NetworksField value={text} onChange={setText} error={errorAt(error, "networks")} />
          <p className="hint">{IN_NETWORK}</p>
          <FormError error={errorElsewhere(error, ["name", "area_code", "networks"])} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Add office
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep
        steps={steps}
        title={`Add the office ${apart(name.trim())}?`}
        act="Add office"
        busy="Adding"
      >
        <dl className="which">
          <dt>{FIELDS.area_code}</dt>
          <dd>{code}</dd>
          <dt>{FIELDS.phone_networks}</dt>
          <dd>{inWords(networks)}</dd>
        </dl>
        <p>
          <strong>It has no phone line yet.</strong> Until it has one, calls to 000 from there show
          a number of another office, and emergency services may go to the address of that one.
        </p>
        {list && <MeansForHelp {...{ steps, list }} />}
      </ConfirmStep>
    </>
  );
}

interface OfficeProps extends Props {
  office: Office;
  list: LineList | null;
}

export function RenameOffice({ office, ...props }: Props & { office: Office }) {
  return (
    <Rename
      {...props}
      title={`Rename the office ${apart(office.name)}`}
      name={office.name}
      save={(name) => lineApi.renameOffice(office.id, name)}
    />
  );
}

export function ChangeOffice({ office, list, onChanged, onClose }: OfficeProps) {
  const site = useSite();
  // What it was when this was opened, so that only what is new here is sent.
  const [before] = useState({ area_code: office.area_code, networks: office.networks });
  const [code, setCode] = useState(before.area_code ?? "");
  const [text, setText] = useState(before.networks.join("\n"));
  const networks = networksIn(text);
  const changed = onlyNew({ area_code: code || null, networks }, before);
  const steps = useTwoSteps(async (confirm) => {
    if (Object.keys(changed).length === 0) return onClose();
    const answer = await aboutNetworks(networks, lineApi.changeOffice(office.id, changed, confirm));
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`The office ${apart(office.name)} was changed.`, answer));
  });
  const { error, busy } = steps.first;
  const title = `Change the office ${apart(office.name)}`;
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={busy}>
        <form onSubmit={steps.first.submit}>
          <AreaCodeField value={code} onChange={setCode} error={errorAt(error, "area_code")} />
          <NetworksField value={text} onChange={setText} error={errorAt(error, "networks")} />
          <p className="hint">{IN_NETWORK}</p>
          <FormError error={errorElsewhere(error, ["area_code", "networks"])} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Change office
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={`${title}?`} act="Change office" busy="Changing">
        <dl className="which">
          {changed.area_code !== undefined && (
            <Changed
              name={FIELDS.area_code ?? ""}
              from={before.area_code ?? "nothing"}
              to={changed.area_code ?? "nothing"}
            />
          )}
          {changed.networks !== undefined && (
            <Changed
              name={FIELDS.phone_networks ?? ""}
              from={inWords(before.networks)}
              to={inWords(networks)}
            />
          )}
        </dl>
        {list && <MeansForHelp {...{ steps, list }} />}
      </ConfirmStep>
    </>
  );
}

export function RemoveOffice({ office, list, onChanged, onClose }: OfficeProps) {
  const site = useSite();
  const steps = useTwoSteps(async (confirm) => {
    const answer = await lineApi.removeOffice(office.id, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`The office ${apart(office.name)} was removed.`, answer));
  });
  const title = `Remove the office ${apart(office.name)}?`;
  const what = (
    <p>
      Phones that call from its networks then count as being in another office, and calls to 000
      from them show a number of that one. Remove it only if no phone is there any more.
    </p>
  );
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          {what}
          <FormError
            error={steps.first.error}
            notRemoved={`The office ${apart(office.name)} was NOT removed.`}
          />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Remove office
            </Submit>
            <CloseButton>Keep it</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={title} act="Remove office" busy="Removing">
        {what}
        {list && <MeansForHelp {...{ steps, list }} />}
      </ConfirmStep>
    </>
  );
}

/** With more than this, somebody looks for a name faster than through all of them. */
const MANY = 12;

interface PlaceProps extends Props {
  offices: Office[];
  extensions: Extension[];
  list: LineList | null;
}

export function PlacePhones({ offices, extensions, list, onChanged, onClose }: PlaceProps) {
  const site = useSite();
  const [choice, setChoice] = useState("");
  const [chosen, setChosen] = useState<string[]>([]);
  const [query, setQuery] = useState("");
  const office = choice === NOT_KNOWN ? null : Number(choice);
  const all = deskPhones(extensions);
  const found = deskPhones(search(extensions, query));
  const several = all.filter(({ username }) => chosen.includes(username));
  const count = `${several.length} desk ${several.length === 1 ? "phone" : "phones"}`;
  const steps = useTwoSteps(async (confirm) => {
    const phones = several.map(({ username }) => username);
    const answer = await lineApi.placeDeskPhones(office, phones, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    const said =
      office === null
        ? `It is open now where ${count} ${several.length === 1 ? "stands" : "stand"}.`
        : `${count} now ${several.length === 1 ? "stands" : "stand"} in ${officeName(office, offices)}.`;
    site.say(...saidOf(said, answer));
  });
  const { error, busy } = steps.first;
  const choose = (username: string, isIn: boolean) =>
    setChosen(isIn ? [...chosen, username] : chosen.filter((other) => other !== username));
  const wrong = errorAt(error, "phones");
  const title = "Where desk phones stand";
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={busy}>
        <form onSubmit={steps.first.submit}>
          <Select
            label="Office"
            hint="A phone that calls from a network of another office counts as being there all the same."
            value={choice}
            onChange={setChoice}
            error={errorAt(error, "office")}
            required
          >
            <option value="">Choose one</option>
            {offices.map(({ id, name }) => (
              <option key={id} value={id}>
                {name}
              </option>
            ))}
            <option value={NOT_KNOWN}>Nobody knows</option>
          </Select>
          <fieldset>
            <legend>Desk phones that stand there</legend>
            <p role="status" className="hint">
              {several.length === 0 ? "None chosen yet." : `${several.length} chosen.`}
              {several.length > PHONES_AT_ONCE && ` The most at once is ${PHONES_AT_ONCE}.`}
            </p>
            {all.length > MANY && (
              <Field
                label="Search by number, name or phone"
                type="search"
                required={false}
                value={query}
                onChange={setQuery}
              />
            )}
            <div className="choices">
              {found.map((phone) => (
                <label key={phone.username} className="check">
                  <input
                    type="checkbox"
                    checked={chosen.includes(phone.username)}
                    onChange={(event) => choose(phone.username, event.target.checked)}
                  />
                  <span>
                    {phoneWords(phone)}{" "}
                    <span className="hint">({officeName(phone.office, offices)})</span>
                  </span>
                </label>
              ))}
              {found.length === 0 && (
                <p>Nothing matches. Check the spelling, or search for less.</p>
              )}
            </div>
            <FieldError error={wrong} />
          </fieldset>
          {found.length > 1 && (
            <div className="buttons">
              <Button
                onClick={() =>
                  setChosen([...new Set([...chosen, ...found.map(({ username }) => username)])])
                }
              >
                Choose all that are shown
              </Button>
            </div>
          )}
          <FormError error={errorElsewhere(error, ["office", "phones"])} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Save where they stand
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep
        steps={steps}
        title="Save where they stand?"
        act="Save where they stand"
        busy="Saving"
      >
        <dl className="which">
          <dt>{FIELDS.desk_phones}</dt>
          <dd>{somePhones(several)}</dd>
          <dt>{FIELDS.office}</dt>
          <dd>{office === null ? "nobody knows" : officeName(office, offices)}</dd>
        </dl>
        {list && <MeansForHelp {...{ steps, list }} />}
      </ConfirmStep>
    </>
  );
}
