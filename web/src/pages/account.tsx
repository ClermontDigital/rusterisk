import { useState } from "react";

import { type Account, api } from "../api.ts";
import { useSite } from "../site.ts";
import { date, dateAndTime } from "../time.ts";
import {
  ChangePassword,
  InvitePerson,
  RemoveAccount,
  ReplaceAuthenticator,
} from "../ui/account-dialogs.tsx";
import { Button, FormError, LoadState } from "../ui/form.tsx";
import { useAction, useLoad } from "../ui/hooks.ts";
import { PageTitle } from "../ui/navigation.tsx";

type Open =
  | { dialog: "password" }
  | { dialog: "authenticator" }
  | { dialog: "invite" }
  | { dialog: "remove"; name: string };

export function AccountPage() {
  const site = useSite();
  const loaded = useLoad(api.accounts);
  const { data, reload } = loaded;
  const [open, setOpen] = useState<Open | null>(null);
  const close = () => setOpen(null);
  const signOut = useAction(async () => {
    await api.signOut();
    site.leave("signed-out");
  });
  return (
    <>
      <PageTitle title="Account" />
      <p>
        You are signed in as <strong>{site.account}</strong>.
      </p>
      <div className="buttons">
        <Button onClick={() => setOpen({ dialog: "password" })}>Change password</Button>
        <Button onClick={() => setOpen({ dialog: "authenticator" })}>Replace authenticator</Button>
        <Button onClick={() => signOut.submit()}>Sign out</Button>
      </div>
      <FormError error={signOut.error} />

      <h2>People who can sign in</h2>
      <p>Everyone here can change everything, including these accounts.</p>
      <LoadState loaded={loaded} />
      {data !== null && (
        <>
          <ul className="rows">
            {data.map((account) => (
              <Person
                key={account.name}
                account={account}
                isSelf={account.name === site.account}
                onRemove={() => setOpen({ dialog: "remove", name: account.name })}
              />
            ))}
          </ul>
          <div className="buttons">
            <Button look="main" onClick={() => setOpen({ dialog: "invite" })}>
              Invite another person
            </Button>
          </div>
        </>
      )}

      {open?.dialog === "password" && <ChangePassword onClose={close} />}
      {open?.dialog === "authenticator" && <ReplaceAuthenticator onClose={close} />}
      {open?.dialog === "invite" && <InvitePerson onClose={close} />}
      {open?.dialog === "remove" && (
        <RemoveAccount name={open.name} onRemoved={reload} onClose={close} />
      )}
    </>
  );
}

interface PersonProps {
  account: Account;
  isSelf: boolean;
  onRemove: () => void;
}

function Person({ account, isSelf, onRemove }: PersonProps) {
  const { name, created_at, last_sign_in_at } = account;
  return (
    <li>
      <div>
        <h3>
          {name}
          {isSelf && " (you)"}
        </h3>
        <p>
          Here since {date(created_at)}.{" "}
          {last_sign_in_at === null
            ? "Has not signed in."
            : `Last signed in ${dateAndTime(last_sign_in_at)}.`}
        </p>
      </div>
      <Button onClick={onRemove} aria-label={isSelf ? "Remove your account" : `Remove ${name}`}>
        Remove
      </Button>
    </li>
  );
}
