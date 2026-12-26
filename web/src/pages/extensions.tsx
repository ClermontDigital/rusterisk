import { useState } from "react";

import { api, type Extension } from "../api.ts";
import { inOrder, phoneCount, search } from "../extensions.ts";
import { extensionPath } from "../route.ts";
import { AddExtension, DeleteExtension, RenameExtension } from "../ui/extension-dialogs.tsx";
import { Button, Field, LoadState } from "../ui/form.tsx";
import { useLoad } from "../ui/hooks.ts";
import { Link, PageTitle } from "../ui/navigation.tsx";

type Open =
  | { dialog: "add" }
  | { dialog: "rename"; extension: Extension }
  | { dialog: "delete"; extension: Extension };

/** The browser keeps it with this place in its history, so Back brings the search back too. */
function searchBefore(): string {
  const state: unknown = history.state;
  const isOurs = typeof state === "object" && state !== null && "query" in state;
  return isOurs && typeof state.query === "string" ? state.query : "";
}

export function ExtensionsPage() {
  const loaded = useLoad(api.extensions);
  const { data, reload } = loaded;
  const [query, setQuery] = useState(searchBefore);
  const look = (query: string) => {
    setQuery(query);
    history.replaceState({ query }, "");
  };
  const [open, setOpen] = useState<Open | null>(null);

  const all = data === null ? [] : inOrder(data);
  const found = search(all, query);
  const close = () => setOpen(null);
  // As it is now, or as it was when it has gone since the dialog was opened.
  const current = (old: Extension) => all.find(({ number }) => number === old.number) ?? old;
  return (
    <>
      <div className="page-top">
        <PageTitle title="Extensions" />
        {data !== null && (
          <Button look="main" onClick={() => setOpen({ dialog: "add" })}>
            Add extension
          </Button>
        )}
      </div>
      <LoadState loaded={loaded} />
      {data !== null && all.length === 0 && (
        <div className="empty">
          <h2>Add the first extension</h2>
          <p>
            An extension is a short number that rings one person or place, such as 101 for the front
            desk. You get a username and a password for its phone straight away.
          </p>
        </div>
      )}
      {all.length > 0 && (
        <>
          <Field
            label="Search by number, name or phone"
            type="search"
            required={false}
            value={query}
            onChange={look}
            className="search"
          />
          <p role="status" className={query.trim() === "" ? "hidden" : "found"}>
            {query.trim() === ""
              ? ""
              : found.length === 0
                ? "Nothing matches. Check the spelling, or search for less."
                : `${found.length} of ${all.length} extensions`}
          </p>
          <ul className="phone-list">
            {found.map((extension) => (
              <li key={extension.number}>
                <Link href={extensionPath(extension.number)} className="entry">
                  <span className="number">{extension.number}</span>{" "}
                  <span className="entry-name" dir="auto">
                    {extension.name}
                  </span>{" "}
                  <span className="entry-phones">
                    {phoneCount(extension.devices)}
                    {extension.nearly_full && <strong> Voicemail is nearly full</strong>}
                  </span>
                </Link>
                <div className="entry-actions">
                  <Button
                    look="quiet"
                    aria-label={`Rename extension ${extension.number}`}
                    onClick={() => setOpen({ dialog: "rename", extension })}
                  >
                    Rename
                  </Button>
                  <Button
                    look="quiet"
                    aria-label={`Delete extension ${extension.number}`}
                    onClick={() => setOpen({ dialog: "delete", extension })}
                  >
                    Delete
                  </Button>
                </div>
              </li>
            ))}
          </ul>
        </>
      )}
      {open?.dialog === "add" && <AddExtension all={all} onChanged={reload} onClose={close} />}
      {open?.dialog === "rename" && (
        <RenameExtension extension={current(open.extension)} onChanged={reload} onClose={close} />
      )}
      {open?.dialog === "delete" && (
        <DeleteExtension extension={current(open.extension)} onChanged={reload} onClose={close} />
      )}
    </>
  );
}
