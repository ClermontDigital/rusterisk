// Decides what a visitor may see: setting up, signing in, or the pages themselves.

import { useCallback, useEffect, useRef, useState } from "react";

import { api, knowsAllEndings, onSignedOut, type SessionState } from "./api.ts";
import { serverNow } from "./clock.ts";
import { forgetDraft } from "./draft.ts";
import { loadAgainAfter } from "./errors.ts";
import { AlreadySignedIn } from "./pages/already-signed-in.tsx";
import { LoadingPage, NoAnswerPage, SignInOffPage } from "./pages/no-session.tsx";
import { SetupPage } from "./pages/setup.tsx";
import { SignInPage } from "./pages/sign-in.tsx";
import { parseRoute } from "./route.ts";
import { whileSeen } from "./seen.ts";
import { Shell } from "./shell.tsx";
import { useWhenBack } from "./ui/hooks.ts";
import { navigate, usePath } from "./ui/navigation.tsx";
import { useOnce } from "./ui/once.tsx";

/** Why someone has to sign in, when they did not expect that. */
export type Farewell =
  "ended" | "ended-unsure" | "signed-out" | "removed" | "codes-lost" | "not-kept";

const ended = (): Farewell => (knowsAllEndings() ? "ended" : "ended-unsure");

export function Visitor() {
  const route = parseRoute(usePath());
  const [session, setSession] = useState<SessionState | null>(null);
  const [error, setError] = useState<unknown>(null);
  const [farewell, setFarewell] = useState<Farewell | null>(null);
  // An answer that was on its way while something newer happened says nothing any more.
  const latest = useRef(0);

  const ask = useCallback(async () => {
    latest.current += 1;
    const turn = latest.current;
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

  // As a list does. What the page says stays there until something else is known.
  useEffect(() => {
    const wait = session === null ? loadAgainAfter(error) : null;
    if (wait === null) return;
    return whileSeen(() => {
      const timer = setTimeout(ask, wait);
      return () => clearTimeout(timer);
    });
  }, [session, error, ask]);
  const tryAgain = () => {
    setError(null);
    void ask();
  };

  const leave = useCallback((why: Farewell) => {
    latest.current += 1;
    // After the end of a session it stays, for the same person.
    if (why === "signed-out") forgetDraft();
    setFarewell(why);
    setSession({ state: "signed_out" });
  }, []);

  useEffect(() => {
    onSignedOut(() => leave(ended()));
    return () => onSignedOut(() => {});
  }, [leave]);

  // Whoever comes here next does not see at once what was shown to somebody else.
  const { cover } = useOnce();
  const lastSession = useRef<{ name: string | null; end: string }>({ name: null, end: "" });
  useEffect(() => {
    if (session === null) return;
    const before = lastSession.current;
    const now =
      session.state === "signed_in"
        ? { name: session.account.name, end: session.expires_at }
        : { name: null, end: before.end };
    const isOther = before.name !== null && before.name !== now.name;
    if (now.name === null || isOther) cover(before.end);
    lastSession.current = now;
  }, [session, cover]);

  // A silent server does not say that the session has ended, but the page knows when it does. That
  // can be too early, because another tab may have kept the session going. Its real end covers it
  // again then. What is shown after an end comes from a server that answers, so each end counts
  // once. A timer for the end itself would stand still while a laptop sleeps.
  const endsAt = session?.state === "signed_in" ? session.expires_at : null;
  useEffect(() => {
    if (endsAt === null) return;
    const timer = setInterval(() => {
      if (serverNow() < Date.parse(endsAt)) return;
      clearInterval(timer);
      cover(endsAt);
    }, 1000);
    return () => clearInterval(timer);
  }, [endsAt, cover]);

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
    return error === null ? <LoadingPage /> : <NoAnswerPage error={error} onAgain={tryAgain} />;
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
