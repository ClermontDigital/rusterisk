import { useState } from "react";

import { api, type Extension, type Group } from "../api.ts";
import { apart } from "../extensions.ts";
import { afterRinging, extensionName, groupsInOrder, type Places } from "../groups.ts";
import { sentenceList } from "../sentence.ts";
import { Button, LoadState } from "../ui/form.tsx";
import { EditGroup, RemoveGroup } from "../ui/group-dialogs.tsx";
import { useLoad } from "../ui/hooks.ts";
import { Link, PageTitle } from "../ui/navigation.tsx";

type Open = { dialog: "add" } | { dialog: "change" | "remove"; group: Group };

export function GroupsPage() {
  const loaded = useLoad(api.groups);
  const people = useLoad(api.extensions);
  const [open, setOpen] = useState<Open | null>(null);
  const { data, reload } = loaded;

  const groups = groupsInOrder(data ?? []);
  const extensions = people.data;
  const places: Places = { extensions: extensions ?? [], groups };
  const close = () => setOpen(null);
  // As it is now, or as it was when it has gone since the dialog was opened.
  const current = (old: Group) => groups.find(({ id }) => id === old.id) ?? old;
  const canAdd = data !== null && extensions !== null && extensions.length > 0;
  return (
    <>
      <div className="page-top">
        <PageTitle title="Groups" />
        {canAdd && (
          <Button look="main" onClick={() => setOpen({ dialog: "add" })}>
            Add group
          </Button>
        )}
      </div>
      <p>
        A call to a group rings everybody who is in it at the same time. Whoever answers first has
        it.
      </p>
      <LoadState loaded={loaded} />
      {data !== null && <LoadState loaded={people} />}
      {data !== null && extensions !== null && groups.length === 0 && (
        <div className="empty">
          {canAdd ? (
            <>
              <h2>Add the first group</h2>
              <p>For example everybody who answers calls about orders.</p>
            </>
          ) : (
            <>
              <h2>There is nobody for a group yet</h2>
              <p>
                <Link href="/">Add the extensions first</Link>.
              </p>
            </>
          )}
        </div>
      )}
      {groups.length > 0 && extensions !== null && (
        <ul className="rows">
          {groups.map((group) => (
            <li key={group.id}>
              <div>
                <h2 dir="auto">{group.name}</h2>
                <p>{numberOf(group)}</p>
                <p>{membersOf(group, extensions)}</p>
                <p>{afterRinging(group.seconds, group.next, places)}</p>
              </div>
              <div className="buttons">
                <Button
                  aria-label={`Change the group ${apart(group.name)}`}
                  onClick={() => setOpen({ dialog: "change", group })}
                >
                  Change
                </Button>
                <Button
                  aria-label={`Remove the group ${apart(group.name)}`}
                  onClick={() => setOpen({ dialog: "remove", group })}
                >
                  Remove
                </Button>
              </div>
            </li>
          ))}
        </ul>
      )}
      {(open?.dialog === "add" || open?.dialog === "change") && (
        <EditGroup
          group={open.dialog === "add" ? null : open.group}
          places={places}
          onChanged={reload}
          onClose={close}
        />
      )}
      {open?.dialog === "remove" && (
        <RemoveGroup group={current(open.group)} onChanged={reload} onClose={close} />
      )}
    </>
  );
}

function numberOf({ number }: Group): string {
  return number === null ? "It has no number, so nobody can dial it." : `Its number is ${number}.`;
}

function membersOf({ members }: Group, extensions: Extension[]): string {
  if (members.length === 0) return "Nobody is in it, so it does not ring.";
  return `It rings ${sentenceList(members.map((number) => extensionName(number, extensions)))}.`;
}
