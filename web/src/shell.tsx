// What is around every page once someone is signed in.

import {
  type ComponentType,
  lazy,
  type MouseEvent,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { api, type SessionState } from "./api.ts";
import { notices } from "./notices.ts";
import { ExtensionPage } from "./pages/extension.tsx";
import { ExtensionsPage } from "./pages/extensions.tsx";
import { GroupsPage } from "./pages/groups.tsx";
import { NotLoadedPage } from "./pages/not-loaded.tsx";
import { UnknownPage } from "./pages/unknown.tsx";
import type { Route } from "./route.ts";
import { SessionEnd } from "./session-end.tsx";
import { type Site, SiteContext } from "./site.ts";
import { useStatus } from "./status.ts";
import { EmergencyWarning } from "./ui/emergency.tsx";
import { FormError } from "./ui/form.tsx";
import { useAction } from "./ui/hooks.ts";
import { DoneIcon } from "./ui/icons.tsx";
import { Link, usePath } from "./ui/navigation.tsx";
import { Notices } from "./ui/notices.tsx";
import type { Farewell } from "./visitor.tsx";

interface Props {
  route: Route;
  session: Extract<SessionState, { state: "signed_in" }>;
  onAsk: () => Promise<SessionState | null>;
  onLeave: (why: Farewell) => void;
}

interface Message {
  text: string;
  page: string;
  isInUse: boolean;
}

const PAGES = [
  { path: "/", label: "Extensions", pages: ["extensions", "extension"] },
  { path: "/groups", label: "Groups", pages: ["groups"] },
  { path: "/lines", label: "Lines", pages: ["lines", "line", "add-line"] },
  { path: "/numbers", label: "Numbers", pages: ["numbers"] },
  { path: "/emergency", label: "Calls to 000", pages: ["emergency"] },
  { path: "/activity", label: "Activity", pages: ["activity"] },
  { path: "/account", label: "Account", pages: ["account"] },
];

/** A page that is opened seldom comes only when somebody goes there. README.md says why. */
function later<Props>(load: () => Promise<ComponentType<Props>>) {
  return lazy(async () => {
    try {
      return { default: await load() };
    } catch {
      return { default: NotLoadedPage };
    }
  });
}

const AccountPage = later(async () => (await import("./pages/account.tsx")).AccountPage);
const ActivityPage = later(async () => (await import("./pages/activity.tsx")).ActivityPage);
const LinePages = later(async () => (await import("./pages/line-pages.tsx")).LinePages);

/** Each extension and each line has a page of its own, which begins anew. */
function keyOf(route: Route): string {
  if (route.page === "extension") return route.number;
  return route.page === "line" ? `line ${route.id}` : route.page;
}

export function Shell({ route, session, onAsk, onLeave }: Props) {
  const { status, answers, removals, paired, refresh, watchRemoval } = useStatus();
  const [message, setMessage] = useState<Message | null>(null);
  const page = keyOf(route);
  const account = session.account.name;

  const say = useCallback((text: string, isInUse = false) => {
    setMessage({ text, page: location.pathname, isInUse });
  }, []);
  const path = usePath();
  useEffect(() => {
    // Whoever comes back to that page later must not take it for news.
    setMessage((message) => (message?.page === path ? message : null));
  }, [path]);
  const list = notices(status, answers, removals, paired);
  const shown = list.map(({ id }) => id).join(" ");
  const shownBefore = useRef("");
  useEffect(() => {
    const before = shownBefore.current.split(" ");
    shownBefore.current = shown;
    if (shown === "" || shown.split(" ").every((id) => before.includes(id))) return;
    // What is wrong now can be the opposite of that. Any other message points to the notices, or
    // has nothing to do with them.
    setMessage((message) => (message?.isInUse ? null : message));
  }, [shown]);
  const main = useRef<HTMLElement>(null);
  const skip = (event: MouseEvent) => {
    // Not by the address, or the next Back would seem to do nothing.
    event.preventDefault();
    main.current?.focus();
  };
  // The last good news is worth nothing once the server has stopped answering.
  const current = answers ? status : null;
  const site: Site = useMemo(
    () => ({
      account,
      status: current,
      refreshStatus: refresh,
      say,
      watchRemoval: (what) => {
        // Nothing that says "done" may stand beside this.
        setMessage(null);
        watchRemoval(what);
      },
      leave: onLeave,
    }),
    [account, current, refresh, say, watchRemoval, onLeave],
  );
  const leave = async () => {
    await api.signOut();
    onLeave("signed-out");
  };
  const signOut = useAction(leave);

  return (
    <SiteContext value={site}>
      {/* biome-ignore lint/a11y/useValidAnchor: it does lead to a part of the page. */}
      <a href="#main" className="skip" onClick={skip}>
        Skip to the page
      </a>
      {/* It can come while the page is open, and a screen reader has to say it then. */}
      <div role="alert">
        <EmergencyWarning status={current} />
      </div>
      <header className="masthead">
        <div className="inside">
          <Link href="/" className="name">
            Rusterisk
          </Link>
          <nav aria-label="Pages">
            {PAGES.map(({ path, label, pages }) => (
              <Link
                key={path}
                href={path}
                aria-current={pages.includes(route.page) ? "page" : undefined}
              >
                {label}
              </Link>
            ))}
          </nav>
          <div className="who">
            <span className="who-name">{account}</span>
            <button type="button" onClick={() => signOut.submit()}>
              Sign out
            </button>
          </div>
        </div>
      </header>
      <main id="main" ref={main} tabIndex={-1} className="inside">
        <Notices list={list} />
        <FormError error={signOut.error} />
        <div role="status">
          {message?.page === path && (
            <p className="done">
              <DoneIcon />
              <span>{message.text}</span>
            </p>
          )}
        </div>
        <Suspense key={page} fallback={<p className="loading">Loading</p>}>
          <Page route={route} />
        </Suspense>
        {status?.engine_status && (
          <footer className="hint">Call engine {status.engine_status.version}</footer>
        )}
      </main>
      <SessionEnd expiresAt={session.expires_at} onAsk={onAsk} onSignOut={leave} />
    </SiteContext>
  );
}

function Page({ route }: { route: Route }) {
  switch (route.page) {
    case "extensions":
      return <ExtensionsPage />;
    case "extension":
      return <ExtensionPage number={route.number} />;
    case "groups":
      return <GroupsPage />;
    case "lines":
    case "line":
    case "add-line":
    case "numbers":
    case "emergency":
      return <LinePages route={route} />;
    case "activity":
      return <ActivityPage />;
    case "account":
      return <AccountPage />;
    default:
      return <UnknownPage />;
  }
}
