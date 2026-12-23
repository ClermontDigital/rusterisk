import type { Status } from "../api.ts";
import { type Notice, noPhoneLine } from "../notices.ts";
import { WarningIcon } from "./icons.tsx";

/** Above everything else, on every page, for as long as it is so. */
export function NoPhoneLine({ status }: { status: Status | null }) {
  if (!noPhoneLine(status)) return null;
  return (
    <aside className="no-line" aria-label="No emergency calls">
      <p className="inside">
        <strong>These phones cannot call emergency services.</strong> In an emergency, call from a
        mobile phone.
      </p>
    </aside>
  );
}

/** What is wrong now. A screen reader says it as soon as it appears. */
export function Notices({ list }: { list: Notice[] }) {
  return (
    <div role="alert" className="notices">
      {list.map(({ id, title, text }) => (
        <section key={id} className="notice">
          <WarningIcon />
          <div>
            <h2>{title}</h2>
            <p>{text}</p>
          </div>
        </section>
      ))}
    </div>
  );
}
