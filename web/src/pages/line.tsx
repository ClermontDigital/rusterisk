import { Fragment, useState } from "react";
import {
  api,
  type LineList,
  type LineNow,
  type LineSignIn,
  type Office,
  type PhoneLine,
} from "../api.ts";
import { apart } from "../extensions.ts";
import { extensionName, type Places } from "../groups.ts";
import { lineApi } from "../line-api.ts";
import {
  ALL_IS_DONE,
  callsTo,
  FIELDS,
  inWords,
  KNOWN,
  KNOWS_US,
  missingForHelp,
  SOUND_PORTS,
  textForProvider,
  troubles,
  useOf,
} from "../lines.ts";
import { canBeShown } from "../numbers.ts";
import { shownNumber } from "../our-numbers.ts";
import { date, shortTime } from "../time.ts";
import { Button, LoadState } from "../ui/form.tsx";
import { useLoad } from "../ui/hooks.ts";
import { ChangeLine, RemoveLine, RenameLine } from "../ui/line-dialogs.tsx";
import { Link, navigate, PageTitle } from "../ui/navigation.tsx";
import { ChangeMainNumber } from "../ui/number-dialogs.tsx";
import { ProveLine, TakeBackProof } from "../ui/proof-dialogs.tsx";
import { CopyButton } from "../ui/secret.tsx";
import { HowItIs, NotUsed } from "./lines.tsx";

type Open = "rename" | "change" | "remove" | "main-number" | "prove" | "take-back";

export function LinePage({ id }: { id: number }) {
  const lines = useLoad(lineApi.lines);
  const offices = useLoad(lineApi.offices);
  const people = useLoad(api.extensions);
  const groups = useLoad(api.groups);
  const numbers = useLoad(lineApi.numbers);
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
      {line.state !== "not_used_yet" && <Now line={line} list={data} />}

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
      {line.state !== "not_used_yet" && (
        <div className="buttons">
          {line.proof === null ? (
            <Button onClick={() => setOpen("prove")}>Try this line</Button>
          ) : (
            <Button onClick={() => setOpen("take-back")}>Something was wrong after all</Button>
          )}
        </div>
      )}

      {open === "prove" && (
        <ProveLine
          line={line}
          office={officeOf(line, all ?? [])}
          onChanged={reload}
          onClose={close}
        />
      )}
      {open === "take-back" && <TakeBackProof line={line} onChanged={reload} onClose={close} />}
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

function officeOf({ office }: PhoneLine, offices: Office[]): string {
  const known = offices.find(({ id }) => id === office);
  return known === undefined ? "its office" : apart(known.name);
}

/** What the call engine says of the line. */
function Now({ line, list }: { line: PhoneLine; list: LineList }) {
  const { now } = line;
  const use = useOf(line);
  return (
    <>
      <h2>How it is now</h2>
      <HowItIs line={line} />
      {troubles(line).map((text) => (
        <p key={text}>{text}</p>
      ))}
      {now !== null && (
        <>
          <p>
            That has been so since {shortTime(now.since)}. {use}
          </p>
          <SeenAt now={now} list={list} />
          <Unlisted
            what="The provider also uses these addresses, which are not in its networks here. Calls from there do not get in:"
            items={now.unlisted}
          />
          <Unlisted
            what="These numbers were called on this line, and are not among your numbers here:"
            items={now.unknown.map(shownNumber)}
          />
        </>
      )}
    </>
  );
}

/** With another address, calls can be without sound. */
function SeenAt({ now, list: { our_address: ours } }: { now: LineNow; list: LineList }) {
  if (now.seen_at === null) return null;
  return (
    <p>
      The provider sees this phone system at <span className="mono">{now.seen_at}</span>
      {now.seen_port !== null && (
        <>
          , port <span className="mono">{now.seen_port}</span>
        </>
      )}
      .
      {ours !== null &&
        ours !== now.seen_at &&
        " That is not the address that is set here, so calls may be without sound. Ask whoever runs the server to look at RUSTERISK_EXTERNAL_ADDRESS."}
    </p>
  );
}

/** Without a button to add them, because nobody should do that only because they stand here. */
function Unlisted({ what, items }: { what: string; items: string[] }) {
  if (items.length === 0) return null;
  return (
    <>
      <p>{what}</p>
      <ul className="listed mono">
        {items.map((item) => (
          <li key={item}>{item}</li>
        ))}
      </ul>
      <p>Compare this with your provider's letter.</p>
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
      {line.proof !== null && (
        <p>
          {line.proof.by === "" ? "Somebody" : apart(line.proof.by)} has tried this line on{" "}
          {date(line.proof.at)}, and all was right.
        </p>
      )}
      {reasons.length === 0 && <p>{ALL_IS_DONE}</p>}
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
