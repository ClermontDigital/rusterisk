import { Fragment, useState } from "react";

import { api, type LineList, type LineSignIn, type Office, type PhoneLine } from "../api.ts";
import { extensionName, type Places } from "../groups.ts";
import {
  callsTo,
  FIELDS,
  inWords,
  KNOWN,
  KNOWS_US,
  missingForHelp,
  SOUND_PORTS,
  textForProvider,
} from "../lines.ts";
import { canBeShown } from "../numbers.ts";
import { shownNumber } from "../our-numbers.ts";
import { date } from "../time.ts";
import { Button, LoadState } from "../ui/form.tsx";
import { useLoad } from "../ui/hooks.ts";
import { ChangeLine, RemoveLine, RenameLine } from "../ui/line-dialogs.tsx";
import { Link, navigate, PageTitle } from "../ui/navigation.tsx";
import { ChangeMainNumber } from "../ui/number-dialogs.tsx";
import { CopyButton } from "../ui/secret.tsx";
import { NotUsed } from "./lines.tsx";

type Open = "rename" | "change" | "remove" | "main-number";

export function LinePage({ id }: { id: number }) {
  const lines = useLoad(api.lines);
  const offices = useLoad(api.offices);
  const people = useLoad(api.extensions);
  const groups = useLoad(api.groups);
  const numbers = useLoad(api.numbers);
  const [open, setOpen] = useState<Open | null>(null);
  const close = () => setOpen(null);
  const { data, reload } = lines;
  const line = data?.items.find((line) => line.id === id);
  if (data === null || line === undefined) {
    return (
      <>
        <PageTitle title="Line" />
        <LoadState loaded={lines} />
        {data !== null && (
          <p>
            This line is not there. It may have been removed.{" "}
            <Link href="/activity">Look in the activity</Link> to see who did that, or{" "}
            <Link href="/lines">go to the lines</Link>.
          </p>
        )}
      </>
    );
  }
  const places: Places = { extensions: people.data ?? [], groups: groups.data ?? [] };
  const all = offices.data;
  const ours = (numbers.data ?? []).filter((number) => number.line === id);
  return (
    <>
      <p className="back">
        <Link href="/lines">All lines</Link>
      </p>
      <PageTitle title={line.name}>
        <span dir="auto">{line.name}</span>
      </PageTitle>
      {all !== null && (
        <div className="buttons">
          <Button onClick={() => setOpen("rename")}>Rename</Button>
          <Button onClick={() => setOpen("change")}>Change</Button>
          <Button onClick={() => setOpen("remove")}>Remove line</Button>
        </div>
      )}
      <LoadState loaded={lines} />
      <LoadState loaded={offices} />
      <NotUsed list={data} what="Lines" />

      <h2>For the provider and the firewall</h2>
      <Access line={line} list={data} />

      <h2>What the provider has told you</h2>
      <Settings line={line} offices={all ?? []} />

      <h2>Numbers</h2>
      <p>
        {callsTo(line.main_number, line.target, places)} Whoever is called over this line sees{" "}
        {shownNumber(line.main_number)}.
      </p>
      {ours.length > 1 && (
        <p>
          {ours.length === 2
            ? "One more number is on this line."
            : `${ours.length - 1} more numbers are on this line.`}{" "}
          <Link href="/numbers">Look at the numbers</Link>
        </p>
      )}
      <LoadState loaded={numbers} />
      {ours.filter(canBeShown).length > 1 && (
        <div className="buttons">
          <Button onClick={() => setOpen("main-number")}>Change the main number</Button>
        </div>
      )}

      <h2>Calls to 000</h2>
      <ForHelp line={line} places={places} />

      {open === "rename" && <RenameLine line={line} onChanged={reload} onClose={close} />}
      {open === "change" && all !== null && (
        <ChangeLine line={line} list={data} offices={all} onChanged={reload} onClose={close} />
      )}
      {open === "main-number" && (
        <ChangeMainNumber
          line={line}
          list={data}
          numbers={ours}
          onChanged={() => {
            reload();
            numbers.reload();
          }}
          onClose={close}
        />
      )}
      {open === "remove" && all !== null && (
        <RemoveLine
          line={line}
          list={data}
          offices={all}
          onChanged={() => navigate("/lines")}
          onClose={close}
        />
      )}
    </>
  );
}

/** What has to be let in. Nothing here says that it is, because the page cannot know. */
function Access({ line, list }: { line: PhoneLine; list: LineList }) {
  const text = textForProvider(list.our_address, line.our_port);
  return (
    <>
      <p>
        The provider reaches this phone system at{" "}
        {list.our_address === null ? (
          "an address that is not set here. Ask whoever runs the server to set RUSTERISK_EXTERNAL_ADDRESS. The port is "
        ) : (
          <>
            <span className="mono">{list.our_address}</span>,{" "}
          </>
        )}
        UDP <span className="mono">{line.our_port}</span>. That port is only for this line, and
        stays the same.
      </p>
      {line.inside ? (
        <p>
          The provider's box is in your office, so nothing has to be let in from the internet for
          this line.
        </p>
      ) : (
        <>
          <p>
            The firewall in front of this phone system has to let in UDP{" "}
            <span className="mono">{line.our_port}</span>, and UDP {SOUND_PORTS} for sound, from
            these addresses and from nobody else:
          </p>
          <ul className="listed mono">
            {line.networks.map((network) => (
              <li key={network}>{network}</li>
            ))}
          </ul>
        </>
      )}
      <div className="buttons">
        <CopyButton text={text}>Copy a text for the provider</CopyButton>
      </div>
    </>
  );
}

const SHOWN = [
  "office",
  "server",
  "port",
  "networks",
  "inside",
  "calls",
  "minutes_a_day",
  "sends",
  "shown_in",
  "from_user",
  "domain",
] as const;

/** What a line has nothing for is left out, because most have nothing there. */
function Settings({ line, offices }: { line: PhoneLine; offices: Office[] }) {
  const shown = SHOWN.filter(
    (field) =>
      line[field] !== null &&
      (field !== "inside" || line.inside) &&
      (field !== "office" || offices.length > 1),
  );
  return (
    <dl className="which">
      {shown.map((field) => (
        <Fragment key={field}>
          <dt>{FIELDS[field]}</dt>
          <dd>{inWords(field, line[field], offices)}</dd>
        </Fragment>
      ))}
      <dt>{KNOWN}</dt>
      <dd>{line.sign_in === null ? KNOWS_US.address : KNOWS_US.password}</dd>
      {line.sign_in !== null && <SignsIn {...line.sign_in} />}
    </dl>
  );
}

function SignsIn({ user, register, password, password_since }: LineSignIn) {
  return (
    <>
      <dt>{FIELDS.user}</dt>
      <dd>{user}</dd>
      <dt>{FIELDS.password}</dt>
      <dd>
        {password === "unreadable" ? (
          <strong>The server cannot read it any more. Enter it again with "Change".</strong>
        ) : (
          `Saved on ${date(password_since)}. No page shows it.`
        )}
      </dd>
      <dt>{FIELDS.register}</dt>
      <dd>{inWords("register", register, [])}</dd>
    </>
  );
}

function ForHelp({ line, places }: { line: PhoneLine; places: Places }) {
  const reasons = missingForHelp(line);
  return (
    <>
      {line.callback !== null && (
        <p>
          If emergency services call back, {extensionName(line.callback, places.extensions)} is
          rung, and so is the phone that called them.
        </p>
      )}
      {reasons.length > 0 && (
        <>
          <p>Do not rely on this line for calls to 000:</p>
          <ul className="listed">
            {reasons.map((reason) => (
              <li key={reason}>{reason}</li>
            ))}
          </ul>
        </>
      )}
      <p>
        Never try it by calling 000. Ask the provider which street address belongs to{" "}
        {shownNumber(line.main_number)}, because emergency services see that one. It has to be the
        address of the office where the phones are.
      </p>
      <p>
        <Link href="/emergency">Look at calls to 000</Link>
      </p>
    </>
  );
}
