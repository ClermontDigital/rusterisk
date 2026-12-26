import { useState } from "react";

import { apart } from "../extensions.ts";
import { type Connection, type PageOrigin, systemApi } from "../system-api.ts";
import {
  connectionsInOrder,
  itsExtensions,
  itsNumbers,
  lastUsed,
  MOST_CONNECTIONS,
  MOST_ORIGINS,
  originsInOrder,
  whatItMay,
  whereItComesFrom,
} from "../systems.ts";
import { date } from "../time.ts";
import { Button, LoadState } from "../ui/form.tsx";
import { useLoad } from "../ui/hooks.ts";
import { WarningIcon } from "../ui/icons.tsx";
import { Link, PageTitle } from "../ui/navigation.tsx";
import {
  AddConnection,
  AddOrigin,
  NewSecret,
  RemoveConnection,
  RemoveOrigin,
} from "../ui/system-dialogs.tsx";

type Open =
  | { dialog: "add" | "add-origin" }
  | { dialog: "secret" | "remove"; connection: Connection }
  | { dialog: "remove-origin"; origin: PageOrigin };

export function SystemsPage() {
  const loaded = useLoad(systemApi.connections);
  const pages = useLoad(systemApi.origins);
  const [open, setOpen] = useState<Open | null>(null);
  const connections = connectionsInOrder(loaded.data ?? []);
  const origins = originsInOrder(pages.data ?? []);
  const close = () => setOpen(null);
  // As it is now, or as it was when it has gone since the dialog was opened.
  const current = (old: Connection) => connections.find(({ id }) => id === old.id) ?? old;
  const props = { onChanged: loaded.reload, onClose: close };
  const ofPages = { onChanged: pages.reload, onClose: close };
  return (
    <>
      <div className="page-top">
        <PageTitle title="Other systems" />
        {loaded.data !== null && connections.length < MOST_CONNECTIONS && (
          <Button look="main" onClick={() => setOpen({ dialog: "add" })}>
            Add connection
          </Button>
        )}
      </div>
      <p>
        Another system, such as the website that an office works in, can let its people make and
        take calls in the browser. For that it needs a connection here, the address of its pages,
        and extensions of its own. <Link href="/">An extension's page</Link> says whose it is.
      </p>
      <LoadState loaded={loaded} />
      {loaded.data !== null && connections.length === 0 && (
        <div className="empty">
          <h2>No other system is connected</h2>
          <p>Add a connection to get the secret that the other system signs in with.</p>
        </div>
      )}
      {connections.length >= MOST_CONNECTIONS && (
        <p>There are {connections.length} connections, and that is the most that there can be.</p>
      )}
      {connections.length > 0 && (
        <ul className="rows">
          {connections.map((connection) => (
            <ConnectionRow key={connection.id} connection={connection} onOpen={setOpen} />
          ))}
        </ul>
      )}

      <h2>Where its pages are from</h2>
      <p>
        A page can be a phone only if it is from one of these addresses. That keeps pages of
        strangers from using a ticket that was meant for yours.
      </p>
      <LoadState loaded={pages} />
      {pages.data !== null && origins.length === 0 && <p>There is no address yet.</p>}
      {origins.length > 0 && (
        <ul className="rows">
          {origins.map((origin) => (
            <li key={origin.origin}>
              <div>
                <h3 className="mono">{origin.origin}</h3>
                <p>Added {date(origin.created_at)}</p>
              </div>
              <Button
                aria-label={`Remove the address ${origin.origin}`}
                onClick={() => setOpen({ dialog: "remove-origin", origin })}
              >
                Remove
              </Button>
            </li>
          ))}
        </ul>
      )}
      {origins.length >= MOST_ORIGINS && (
        <p>There are {origins.length} addresses, and that is the most that there can be.</p>
      )}
      {pages.data !== null && origins.length < MOST_ORIGINS && (
        <div className="buttons">
          <Button onClick={() => setOpen({ dialog: "add-origin" })}>Add an address of pages</Button>
        </div>
      )}

      {open?.dialog === "add" && <AddConnection {...props} />}
      {open?.dialog === "secret" && (
        <NewSecret {...props} connection={current(open.connection)} />
      )}
      {open?.dialog === "remove" && (
        <RemoveConnection {...props} connection={current(open.connection)} />
      )}
      {open?.dialog === "add-origin" && <AddOrigin {...ofPages} />}
      {open?.dialog === "remove-origin" && <RemoveOrigin {...ofPages} origin={open.origin} />}
    </>
  );
}

interface RowProps {
  connection: Connection;
  onOpen: (open: Open) => void;
}

function ConnectionRow({ connection, onOpen }: RowProps) {
  const name = apart(connection.name);
  return (
    <li>
      <div>
        <h2 dir="auto">{connection.name}</h2>
        {!connection.has_secret && (
          <p className="error">
            <WarningIcon />
            <span>
              Its secret does not work any more, because the data of this server was brought back
              from a copy. Make a new one, and enter it in the other system.
            </span>
          </p>
        )}
        <p>{whatItMay(connection)}</p>
        <p>{itsNumbers(connection)}</p>
        <p>{itsExtensions(connection)}</p>
        <p>{whereItComesFrom(connection)}</p>
        <p>{lastUsed(connection)}</p>
      </div>
      <div className="buttons">
        <Button
          aria-label={`Make a new secret for the connection ${name}`}
          onClick={() => onOpen({ dialog: "secret", connection })}
        >
          New secret
        </Button>
        <Button
          aria-label={`Remove the connection ${name}`}
          onClick={() => onOpen({ dialog: "remove", connection })}
        >
          Remove
        </Button>
      </div>
    </li>
  );
}
