// On the page of an extension: which other system it belongs to, and whether its person calls with
// a page in a browser.

import { useState } from "react";

import type { Extension } from "../api.ts";
import { apart } from "../extensions.ts";
import { useSite, WHILE_UNUSED } from "../site.ts";
import { type Connection, systemApi } from "../system-api.ts";
import { connectionName, connectionsInOrder, MESSAGES } from "../systems.ts";
import { ConfirmStep, useTwoSteps } from "./confirm.tsx";
import { CloseButton, Dialog } from "./dialog.tsx";
import { Button, FormError, LoadState, Select, Submit } from "./form.tsx";
import { useAction, useLoad } from "./hooks.ts";
import { closeAndFocusTitle, Link } from "./navigation.tsx";

interface Props {
  extension: Extension;
  onChanged: () => void;
}

export function BrowserOf({ extension, onChanged }: Props) {
  const site = useSite();
  const loaded = useLoad(systemApi.connections);
  const [open, setOpen] = useState<"hand-over" | "take-back" | null>(null);
  const { number } = extension;
  const owner = extension.connection ?? null;
  const hasPage = extension.devices.some(({ kind }) => kind === "browser");
  const allowing = useTwoSteps(async (confirm) => {
    const { applied } = await systemApi.allowBrowser(number, confirm);
    allowing.back();
    site.refreshStatus();
    onChanged();
    const done = `The person of ${number} can call with a page in a browser now.`;
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
  });
  const connections = loaded.data;
  // Most sites have no other system, and then there is nothing to say here.
  const isUsed = owner !== null || hasPage || (connections?.length ?? 0) > 0;
  if (!isUsed && loaded.error === null) return null;
  const props = { extension, onChanged, onClose: () => setOpen(null) };
  return (
    <>
      <h2>Calls in a browser</h2>
      <LoadState loaded={loaded} />
      {connections !== null && (
        <>
          <p>
            {owner === null
              ? "This extension belongs to no other system."
              : `This extension belongs to ${connectionName(owner, connections)}. That system can let its person call with a page in a browser.`}{" "}
            <Link href="/systems">Look at the other systems</Link>
          </p>
          <p>
            {hasPage
              ? "Its person can call with a page in a browser. The page is in the list of phones above, and removing it there ends that."
              : "Nobody has said that its person calls with a page in a browser."}
          </p>
          <FormError error={allowing.first.error} />
          <div className="buttons">
            {owner !== null && !hasPage && (
              <Button onClick={() => allowing.first.submit()} aria-disabled={allowing.first.busy}>
                Let its person call in a browser
              </Button>
            )}
            {owner === null && connections.length > 0 && (
              <Button onClick={() => setOpen("hand-over")}>Hand it over to another system</Button>
            )}
            {owner !== null && <Button onClick={() => setOpen("take-back")}>Take it back</Button>}
          </div>
        </>
      )}
      <ConfirmStep
        steps={allowing}
        title={`Let the person of ${number} call in a browser?`}
        act="Let them call in a browser"
        busy="Saving"
      >
        <p>
          A page of the other system can then make and take the calls of {number}. People outside
          can be called from {number}, and that can cost money.
        </p>
      </ConfirmStep>
      {open === "hand-over" && connections !== null && (
        <HandOver {...props} connections={connectionsInOrder(connections)} />
      )}
      {open === "take-back" && connections !== null && owner !== null && (
        <TakeBack {...props} from={connectionName(owner, connections)} />
      )}
    </>
  );
}

interface DialogProps extends Props {
  onClose: () => void;
}

function HandOver({
  extension,
  connections,
  onChanged,
  onClose,
}: DialogProps & { connections: Connection[] }) {
  const site = useSite();
  const { number } = extension;
  const [choice, setChoice] = useState(connections.length === 1 ? String(connections[0]?.id) : "");
  const chosen = connections.find(({ id }) => String(id) === choice);
  const name = apart(chosen?.name ?? "");
  const hears = chosen?.rights.includes(MESSAGES) ?? false;
  const steps = useTwoSteps(async (confirm) => {
    const { applied } = await systemApi.handOver(number, Number(choice), confirm);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    const done = `Extension ${number} belongs to the connection ${name} now.`;
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
  });
  return (
    <>
      <Dialog
        title={`Hand ${number} over to another system`}
        onClose={onClose}
        busy={steps.first.busy}
      >
        <form onSubmit={steps.first.submit}>
          <Select label="Connection" value={choice} onChange={setChoice} required>
            <option value="">Choose one</option>
            {connections.map(({ id, name }) => (
              <option key={id} value={String(id)}>
                {name}
              </option>
            ))}
          </Select>
          <p>The extension stays as it is, with its name, its phones and its voicemail.</p>
          {hears && (
            <p>That system can then fetch the voicemail of {number}, so say so to its person.</p>
          )}
          <FormError error={steps.first.error} />
          <div className="buttons">
            <Submit action={steps.first} busy="Looking at it">
              Hand it over
            </Submit>
            <CloseButton>Cancel</CloseButton>
          </div>
        </form>
      </Dialog>
      <ConfirmStep
        steps={steps}
        title={`Hand ${number} over to the connection ${name}?`}
        act="Hand it over"
        busy="Handing it over"
      >
        <p>
          Whoever has the secret of that connection can then let somebody make and take the calls of{" "}
          {number} in a browser. People outside can be called from {number} as before, and that can
          cost money.
        </p>
        {hears && (
          <p>
            They can also fetch the voicemail of {number}: the messages that are there now, and
            every later one.
          </p>
        )}
      </ConfirmStep>
    </>
  );
}

function TakeBack({ extension, from, onChanged, onClose }: DialogProps & { from: string }) {
  const site = useSite();
  const { number } = extension;
  const action = useAction(async () => {
    const { applied } = await systemApi.handOver(number, null, null);
    site.refreshStatus();
    onChanged();
    closeAndFocusTitle(onClose);
    const done = `Extension ${number} belongs to no other system any more.`;
    site.say(applied ? done : `${done} ${WHILE_UNUSED}`, applied);
  });
  return (
    <Dialog title={`Take ${number} back?`} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <p>
          It belongs to {from} now. After this, that system cannot let anybody call as {number} any
          more. The page in a browser of {number} goes, and a call on it ends. The extension stays,
          with its other phones.
        </p>
        <FormError error={action.error} notRemoved={`Extension ${number} was NOT taken back.`} />
        <div className="buttons">
          <Submit action={action} busy="Taking it back">
            Take it back
          </Submit>
          <CloseButton>Leave it</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
