import { Suspense, useCallback, useState } from "react";
import { api, type Device, type Extension, type Office } from "../api.ts";
import { APPS } from "../engine.ts";
import { ifUnanswered } from "../errors.ts";
import { apart, exactPhoneName, phoneName, platformName } from "../extensions.ts";
import { afterRinging, targetName } from "../groups.ts";
import { lineApi } from "../line-api.ts";
import { leadingTo } from "../our-numbers.ts";
import { useSite } from "../site.ts";
import { date, dateAndTime } from "../time.ts";
import { CanCallOutside, ConfirmStep, useTwoSteps } from "../ui/confirm.tsx";
import { CloseButton, Dialog } from "../ui/dialog.tsx";
import {
  CALLS_END,
  DeleteExtension,
  NewPhoneLogin,
  RenameExtension,
} from "../ui/extension-dialogs.tsx";
import { Button, FormError, LoadState, Submit } from "../ui/form.tsx";
import { useAction, useLoad } from "../ui/hooks.ts";
import { WarningIcon } from "../ui/icons.tsx";
import { later, PartNotLoaded } from "../ui/later.tsx";
import { closeAndFocusTitle, Link, navigate, PageTitle } from "../ui/navigation.tsx";
import { NewPerson } from "../ui/new-person-dialog.tsx";
import { useOnce } from "../ui/once.tsx";
import { PairDialog } from "../ui/pair-dialog.tsx";
import { ChangeUnanswered } from "../ui/unanswered.tsx";
import { VoicemailOf } from "../ui/voicemail.tsx";

type Open =
  | { dialog: "rename" }
  | { dialog: "new-person" }
  | { dialog: "delete" }
  | { dialog: "pair" }
  | { dialog: "desk-phone" }
  | { dialog: "unanswered" }
  | { dialog: "remove"; device: Device };

const OutsideOf = later(async () => (await import("./line-pages.tsx")).OutsideOf, PartNotLoaded);
const AskOffice = later(async () => (await import("./line-pages.tsx")).AskOffice, PartNotLoaded);
const BrowserOf = later(async () => (await import("./system-pages.tsx")).BrowserOf, PartNotLoaded);

export function ExtensionPage({ number }: { number: string }) {
  const site = useSite();
  const loaded = useLoad(api.extensions);
  const { data, reload } = loaded;
  const groups = useLoad(api.groups);
  const numbers = useLoad(lineApi.numbers);
  const offices = useLoad(lineApi.offices);
  const [office, setOffice] = useState<number>();
  const loadVoicemail = useCallback(
    (background: boolean, signal: AbortSignal) => api.voicemail(number, background, signal),
    [number],
  );
  const voicemail = useLoad(loadVoicemail);
  const [open, setOpen] = useState<Open | null>(null);
  const close = () => setOpen(null);
  const once = useOnce();
  const adding = useTwoSteps(async (confirm) => {
    const phone = await ifUnanswered("phone_unanswered", api.addDeskPhone(number, office, confirm));
    adding.back();
    close();
    once.show(`Set up a desk phone for ${number}`, (close) => (
      <NewPhoneLogin
        number={number}
        phone={phone}
        onClose={() => {
          close();
          site.say(`A desk phone was added to ${number}.`);
        }}
      />
    ));
    site.refreshStatus();
    reload();
  });
  const addDeskPhone = adding.first;

  const extension = data?.find((extension) => extension.number === number);
  if (extension === undefined) {
    return (
      <>
        <PageTitle title={`Extension ${number}`} />
        <LoadState loaded={loaded} />
        {data !== null && (
          <p>
            There is no extension {number}. It may have been deleted.{" "}
            <Link href="/activity">Look in the activity</Link> to see who did that, or{" "}
            <Link href="/">go to the extensions</Link>.
          </p>
        )}
      </>
    );
  }
  const { name, devices, seconds, next = null } = extension;
  const places = { extensions: data ?? [], groups: groups.data ?? [] };
  const leading = leadingTo(number, numbers.data ?? []);
  const isOneOffice = offices.data?.length === 1;
  return (
    <>
      <p className="back">
        <Link href="/">All extensions</Link>
      </p>
      <PageTitle title={`${number} ${name}`} className="extension-title">
        <span className="big-number">{number}</span>{" "}
        <span className="extension-name" dir="auto">
          {name}
        </span>
      </PageTitle>
      <div className="buttons">
        <Button onClick={() => setOpen({ dialog: "rename" })}>Rename</Button>
        <Button onClick={() => setOpen({ dialog: "new-person" })}>New person</Button>
        <Button onClick={() => setOpen({ dialog: "delete" })}>Delete extension</Button>
      </div>
      <LoadState loaded={loaded} />

      <h2>Phones</h2>
      {devices.length === 0 ? (
        <p>
          Nothing rings when someone calls {number}, because it has no phone. Add a desk phone
          {APPS.canConnect ? " or pair a mobile phone." : "."}
        </p>
      ) : (
        <ul className="rows">
          {devices.map((device) => (
            <Phone
              key={device.username}
              device={device}
              offices={offices.data ?? []}
              onRemove={() => setOpen({ dialog: "remove", device })}
            />
          ))}
        </ul>
      )}
      {(offices.data?.length ?? 0) > 1 && (
        <p className="hint">
          <Link href="/offices">Say where desk phones stand</Link>
        </p>
      )}
      <FormError error={isOneOffice ? addDeskPhone.error : null} />
      <div className="buttons">
        <Button
          look="main"
          onClick={() => (isOneOffice ? addDeskPhone.submit() : setOpen({ dialog: "desk-phone" }))}
          aria-disabled={addDeskPhone.busy}
        >
          Add a desk phone
        </Button>
        <Button onClick={() => setOpen({ dialog: "pair" })}>Pair a mobile phone</Button>
      </div>
      {open?.dialog === "desk-phone" && (
        <Suspense fallback={null}>
          <AskOffice {...{ number, action: addDeskPhone }} onChange={setOffice} onClose={close} />
        </Suspense>
      )}
      <ConfirmStep
        steps={adding}
        title={`Add a desk phone to ${number}?`}
        act="Add a desk phone"
        busy="Adding"
      >
        <CanCallOutside number={number} />
      </ConfirmStep>
      {!APPS.canConnect && <p className="hint">Mobile phones cannot take calls yet.</p>}

      {(leading !== null || numbers.error !== null) && (
        <>
          <h2>Numbers outside</h2>
          {leading !== null && (
            <p>
              {leading} <Link href="/numbers">Look at the numbers</Link>
            </p>
          )}
          <LoadState loaded={numbers} />
        </>
      )}

      {seconds !== undefined && (
        <>
          <h2>When nobody answers</h2>
          {devices.length > 0 && <p>{afterRinging(seconds, next, places)}</p>}
          {devices.length === 0 && next !== null && (
            <p>Calls go straight to {targetName(next, places)}, because there is no phone here.</p>
          )}
          <LoadState loaded={groups} />
          {groups.data !== null && (
            <div className="buttons">
              <Button onClick={() => setOpen({ dialog: "unanswered" })}>
                Change what happens then
              </Button>
            </div>
          )}
        </>
      )}

      <VoicemailOf extension={extension} loaded={voicemail} />

      <Suspense fallback={<p className="loading">Loading</p>}>
        <OutsideOf extension={extension} onChanged={reload} />
      </Suspense>
      <Suspense fallback={null}>
        <BrowserOf extension={extension} onChanged={reload} />
      </Suspense>

      {open?.dialog === "rename" && (
        <RenameExtension extension={extension} onChanged={reload} onClose={close} />
      )}
      {open?.dialog === "new-person" && (
        <NewPerson
          extension={extension}
          voicemail={voicemail.data}
          onChanged={() => {
            reload();
            voicemail.reload();
          }}
          onClose={close}
        />
      )}
      {open?.dialog === "delete" && (
        <DeleteExtension extension={extension} onChanged={() => navigate("/")} onClose={close} />
      )}
      {open?.dialog === "unanswered" && (
        <ChangeUnanswered
          extension={extension}
          places={places}
          onChanged={reload}
          onClose={close}
        />
      )}
      {open?.dialog === "pair" && (
        <PairDialog extension={extension} onPaired={reload} onClose={close} />
      )}
      {open?.dialog === "remove" && (
        <RemovePhone
          device={open.device}
          extension={extension}
          onRemoved={reload}
          onClose={close}
        />
      )}
    </>
  );
}

interface PhoneProps {
  device: Device;
  offices: Office[];
  onRemove: () => void;
}

function Phone({ device, offices, onRemove }: PhoneProps) {
  const { kind, office } = device;
  // With one office there is nothing to say.
  const isAsked = kind === "desk" && offices.length > 1;
  const name = offices.find(({ id }) => id === office)?.name;
  return (
    <li>
      <div>
        <h3 dir="auto">{device.name ?? platformName(device)}</h3>
        <p>
          {device.name !== null && `${platformName(device)}, `}
          username <span className="mono">{device.username}</span>, added {date(device.created_at)}
        </p>
        {isAsked && (
          <p>
            {name ? `It stands in ${apart(name)}.` : "Nobody has said in which office it stands."}
          </p>
        )}
      </div>
      <Button onClick={onRemove} aria-label={`Remove ${exactPhoneName(device)}`}>
        Remove
      </Button>
    </li>
  );
}

interface RemoveProps {
  device: Device;
  extension: Extension;
  onRemoved: () => void;
  onClose: () => void;
}

function RemovePhone({ device, extension, onRemoved, onClose }: RemoveProps) {
  const site = useSite();
  const what = phoneName(device);
  const What = what[0]?.toUpperCase() + what.slice(1);
  const isNameShared =
    device.name !== null && extension.devices.filter(({ name }) => name === device.name).length > 1;
  const action = useAction(async () => {
    const { applied } = await api.removePhone(device.username);
    if (applied) {
      site.say(`Done. ${What}, username ${device.username}, cannot sign in any more.`, true);
    } else {
      site.watchRemoval(exactPhoneName(device));
    }
    site.refreshStatus();
    onRemoved();
    closeAndFocusTitle(onClose);
  });
  return (
    <Dialog title="Remove this phone?" onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <p>
          <strong>{What}</strong> cannot sign in any more, and does not ring when someone calls{" "}
          {extension.number}. {CALLS_END}
        </p>
        <dl className="which">
          <dt>Added</dt>
          <dd>{dateAndTime(device.created_at)}</dd>
          <dt>Username</dt>
          <dd className="mono">{device.username}</dd>
        </dl>
        {isNameShared && (
          <p className="error">
            <WarningIcon />
            <span>
              {extension.number} has more than one phone with this name. Check the date, so that you
              do not remove the wrong one.
            </span>
          </p>
        )}
        <p>To use the phone again later, it has to be set up as a new one.</p>
        <FormError
          error={action.error}
          notRemoved="This phone was NOT removed. Whoever has it can still use it."
        />
        <div className="buttons">
          <Submit action={action} busy="Removing">
            Remove phone
          </Submit>
          <CloseButton>Keep it</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
