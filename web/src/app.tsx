// Decides what a visitor may see: setting up, signing in, or the pages themselves.

import { useCallback, useEffect, useRef, useState } from "react";

import { api, knowsAllEndings, onSignedOut, type SessionState } from "./api.ts";
import { AlreadySignedIn } from "./pages/already-signed-in.tsx";
import { MailLinkPage } from "./pages/mail-link.tsx";
import { LoadingPage, NoAnswerPage, SignInOffPage } from "./pages/no-session.tsx";
import { PairPage } from "./pages/pair.tsx";
import { SetupPage } from "./pages/setup.tsx";
import { SignInPage } from "./pages/sign-in.tsx";
import { parseRoute } from "./route.ts";
import { Shell } from "./shell.tsx";
import { Boundary } from "./ui/boundary.tsx";
import { useWhenBack } from "./ui/hooks.ts";
import { navigate, usePath } from "./ui/navigation.tsx";
import { OnceLayer } from "./ui/once.tsx";

/** Why someone has to sign in, when they did not expect that. */
export type Farewell =
  "ended" | "ended-unsure" | "signed-out" | "removed" | "codes-lost" | "not-kept";

const ended = (): Farewell => (knowsAllEndings() ? "ended" : "ended-unsure");

export function App() {
  return (
    <Boundary>
      <OnceLayer>
        {/* A fault in a page must not take away what is shown once. */}
        <Boundary>
          <Pages />
        </Boundary>
      </OnceLayer>
    </Boundary>
  );
}

function Pages() {
  const route = parseRoute(usePath());
  // A phone that opens the address in a pairing code. It has nothing to do with being signed in.
  if (route.page === "pair") return <PairPage />;
  // Someone with a mail about voicemail, who often has no account.
  if (route.page === "voicemail") return <MailLinkPage />;
  return <Visitor />;
}

function Visitor() {
  const route = parseRoute(usePath());
  const [session, setSession] = useState<SessionState | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [farewell, setFarewell] = useState<Farewell | null>(null);
  // An answer that was on its way while something newer happened says nothing any more.
  const latest = useRef(0);

  const ask = useCallback(async () => {
    latest.current += 1;
    const turn = latest.current;
    setError(null);
    try {
      const now = await api.session();
      if (turn === latest.current) setSession(now);
      return now;
    } catch (error) {
      if (turn === latest.current) setError(error);
      return null;
    }
  }, []);

  useEffect(() => {
    void ask();
  }, [ask]);

  const leave = useCallback((why: Farewell) => {
    latest.current += 1;
    setFarewell(why);
    setSession({ state: "signed_out" });
  }, []);

  useEffect(() => {
    onSignedOut(() => leave(ended()));
    return () => onSignedOut(() => {});
  }, [leave]);

  // Another tab or window may have signed in or out meanwhile, even as someone else.
  const wasSignedIn = session?.state === "signed_in";
  const askAgain = useCallback(async () => {
    const now = await ask();
    if (wasSignedIn && now !== null && now.state !== "signed_in") setFarewell(ended());
    return now;
  }, [ask, wasSignedIn]);
  useWhenBack(askAgain);

  /** The server said yes. This finds out whether the browser kept the cookie as well. */
  const enter = async () => {
    const now = await ask();
    // Seen only when it turns out that there is no session after all.
    setFarewell("not-kept");
    // Or the page would look as if nothing had happened.
    if (now === null) setSession(null);
    if (location.pathname === "/setup") navigate("/");
  };
  const codesLost = () => {
    setFarewell("codes-lost");
    navigate("/");
    void ask();
  };

  if (session === null) {
    return error === null ? <LoadingPage /> : <NoAnswerPage error={error} onAgain={ask} />;
  }
  switch (session.state) {
    case "off":
      return <SignInOffPage onAgain={ask} />;
    case "setup":
      return <SetupPage isFirst onDone={enter} onCodesLost={codesLost} />;
    case "signed_out":
      return route.page === "setup" ? (
        <SetupPage isFirst={false} onDone={enter} onCodesLost={codesLost} />
      ) : (
        <SignInPage farewell={farewell} onDone={enter} />
      );
    case "signed_in": {
      const { name } = session.account;
      return route.page === "setup" ? (
        <AlreadySignedIn name={name} onSignedOut={() => leave("signed-out")} />
      ) : (
        // Nothing that one person has begun is left there for another.
        <Shell key={name} route={route} session={session} onAsk={askAgain} onLeave={leave} />
      );
    }
  }
}
