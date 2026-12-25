// Who is rung when emergency services call back, and what every change says about calls to 000.

import { useState } from "react";
import { ApiError, type Extension, type LineList, type PhoneLine } from "../api.ts";
import { apart, inOrder } from "../extensions.ts";
import { extensionName } from "../groups.ts";
import {
  endsCalls,
  meansForHelp,
  type NoRoute,
  saying,
  tryAgain,
  whatThen,
  whatTheyShow,
  withoutRoute,
} from "../help.ts";
import { lineApi } from "../line-api.ts";
import { errorAt, FIELDS, NOBODY, saidOf } from "../lines.ts";
import { shownNumber } from "../our-numbers.ts";
import { useSite } from "../site.ts";
import { ConfirmStep, type TwoSteps, useTwoSteps } from "./confirm.tsx";
import { CloseButton, Dialog } from "./dialog.tsx";
import { FormError, Select, Submit } from "./form.tsx";
import { closeAndFocusTitle } from "./navigation.tsx";

interface CallbackProps {
  extensions: Extension[];
  /** Whether "nobody" can be chosen as well. */
  isOptional?: boolean;
  value: string;
  onChange: (callback: string) => void;
  error: unknown;
}

/** Somebody has to decide it. "Nobody" is an answer, and leaving it out is not. */
export function CallbackField({ extensions, isOptional, ...field }: CallbackProps) {
  return (
    <Select
      label="Who is rung when emergency services call back?"
      hint="For a day after a call to 000, the phone that called them rings as well, but nobody may be near it. Choose one that somebody can always hear."
      required
      {...field}
    >
      <option value="">Choose one</option>
      {inOrder(extensions).map(({ number, name, devices }) => (
        <option key={number} value={number}>
          {number} {name}
          {devices.length === 0 && ", has no phone"}
        </option>
      ))}
      {isOptional && <option value={NOBODY}>Nobody yet</option>}
    </Select>
  );
}

/** What the server has said about offices that a change leaves without anybody who is rung. */
export interface LastRoute {
  offices: NoRoute[];
  isMeant: boolean;
  setMeant: (isMeant: boolean) => void;
  /** Asks the server, and keeps what it says about them. */
  ask: <T>(run: (without: ReturnType<typeof saying>) => Promise<T>) => Promise<T>;
}

/** The server knows which change does that. So the question comes only once it has said so. */
export function useLastRoute(): LastRoute {
  const [offices, setOffices] = useState<NoRoute[]>([]);
  const [isMeant, setMeant] = useState(false);
  const ask: LastRoute["ask"] = async (run) => {
    try {
      return await run(saying(isMeant));
    } catch (error) {
      if (error instanceof ApiError && error.code === "last_route") {
        setOffices(withoutRoute(error.details.offices));
      }
      throw error;
    }
  };
  return { offices, isMeant, setMeant, ask };
}

/** Stands above the buttons of a form that can take the last one away. */
export function MeansIt({ last: { offices, isMeant, setMeant } }: { last: LastRoute }) {
  if (offices.length === 0) return null;
  return (
    <>
      {offices.map((office) => (
        <p key={office.id}>
          <strong>{whatThen(office)}</strong>
        </p>
      ))}
      <label className="check">
        <input
          type="checkbox"
          checked={isMeant}
          onChange={(event) => setMeant(event.target.checked)}
        />
        <span>I know that, and I mean it</span>
      </label>
    </>
  );
}

/** In the second step of every change to a line. */
export function EndsCalls({ steps }: { steps: TwoSteps }) {
  const text = steps.needed === null ? null : endsCalls(steps.needed);
  if (text === null) return null;
  return (
    <p>
      <strong>{text}</strong>
    </p>
  );
}

/** In the second step of every change that can mean something for calls to 000. */
export function MeansForHelp({ steps, list }: { steps: TwoSteps; list: LineList }) {
  if (steps.needed === null) return null;
  const means = meansForHelp(steps.needed);
  const { offices, phones } = means;
  return (
    <>
      {offices.map((office) => (
        <p key={office.id}>
          <strong>{whatThen(office)}</strong>
        </p>
      ))}
      {phones.map((office) => (
        <p key={office.id}>
          <strong>{whatTheyShow(office)}</strong>
        </p>
      ))}
      {/* Before lines are used, nobody can have tried one. */}
      {list.lines !== "not_used_yet" && tryAgain(means).map((text) => <p key={text}>{text}</p>)}
    </>
  );
}

interface Props {
  line: PhoneLine;
  list: LineList;
  extensions: Extension[];
  onChanged: () => void;
  onClose: () => void;
}

export function ChooseCallback({ line, list, extensions, onChanged, onClose }: Props) {
  const site = useSite();
  const [callback, setCallback] = useState(line.callback ?? "");
  const steps = useTwoSteps(async (confirm) => {
    if (callback === line.callback) return onClose();
    const answer = await lineApi.setCallback(line.id, callback, confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    const who = extensionName(callback, extensions);
    site.say(...saidOf(`${who} is now chosen for calls back on ${apart(line.name)}.`, answer));
  });
  const before = line.callback === null ? "nobody" : extensionName(line.callback, extensions);
  const error = errorAt(steps.first.error, "callback");
  const title = `Calls back on the line ${apart(line.name)}`;
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          <CallbackField
            extensions={extensions}
            value={callback}
            onChange={setCallback}
            error={error}
          />
          <FormError error={error ? null : steps.first.error} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Save
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={title} act="Save" busy="Saving">
        <dl className="which">
          <dt>{FIELDS.callback}</dt>
          <dd>
            {extensionName(callback, extensions)} <span className="hint">(before: {before})</span>
          </dd>
        </dl>
        <MeansForHelp {...{ steps, list }} />
      </ConfirmStep>
    </>
  );
}

export function RemoveCallback({ line, list, extensions, onChanged, onClose }: Props) {
  const site = useSite();
  const last = useLastRoute();
  const steps = useTwoSteps(async (confirm) => {
    const answer = await last.ask((without) => lineApi.removeCallback(line.id, without, confirm));
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    site.say(...saidOf(`Nobody is chosen for ${apart(line.name)} any more.`, answer));
  });
  const who = extensionName(line.callback ?? "?", extensions);
  const what = (
    <p>
      If emergency services call back on {shownNumber(line.main_number)}, {who} does not ring any
      more. Only the phone that has called them does, and whoever takes calls to that number. If you
      want somebody else to be rung, choose them instead.
    </p>
  );
  const title = `Remove ${who} from calls back on ${apart(line.name)}?`;
  return (
    <>
      <Dialog title={title} onClose={onClose} busy={steps.first.busy}>
        <form onSubmit={steps.first.submit}>
          {what}
          <FormError error={steps.first.error} />
          <MeansIt last={last} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Remove
            </Submit>
            <CloseButton>Keep it</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep steps={steps} title={title} act="Remove" busy="Removing">
        {what}
        <MeansForHelp {...{ steps, list }} />
      </ConfirmStep>
    </>
  );
}
