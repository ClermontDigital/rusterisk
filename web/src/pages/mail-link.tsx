// Where the links in mails about voicemail lead. Many who come here have never seen Rusterisk, have no
// account, and look at this on a phone, inside a mail app.

import { useCallback, useLayoutEffect, useState } from "react";

import { ApiError, type LinkedMessage, linkApi } from "../api.ts";
import { explain, ifRefused, ifUnanswered } from "../errors.ts";
import { apart } from "../extensions.ts";
import { type MailLink, readLink } from "../link.ts";
import { calendarDay, dateAndTime, playingTime } from "../time.ts";
import { Button, FormError, Submit } from "../ui/form.tsx";
import { FrontPage } from "../ui/front-page.tsx";
import { useAction, useLoad } from "../ui/hooks.ts";
import { DoneIcon } from "../ui/icons.tsx";
import { PageTitle } from "../ui/navigation.tsx";
import { Recording } from "../ui/recording.tsx";
import { caller, fromCaller } from "../voicemail.ts";

/**
 * The key is only in the memory of this page. It leaves the address before anything is on the
 * screen, so that nobody sees or shares it, and Back does not lead to it. What the browser itself
 * wrote down when the link was opened is out of reach.
 */
function useMailLink(): MailLink | null {
  const [link, setLink] = useState(() => readLink(location.hash));
  useLayoutEffect(() => {
    const take = () => {
      if (location.hash === "") return;
      setLink(readLink(location.hash));
      history.replaceState(null, "", location.pathname);
    };
    take();
    // Another link that opens in this tab changes nothing but what is after the "#".
    addEventListener("hashchange", take);
    return () => removeEventListener("hashchange", take);
  }, []);
  return link;
}

export function MailLinkPage() {
  const link = useMailLink();
  return (
    <FrontPage>
      {link === null ? (
        <NoKey />
      ) : link.use === "confirm" ? (
        <ConfirmAddress key={link.key} linkKey={link.key} />
      ) : (
        <PlayMessage key={link.key} linkKey={link.key} />
      )}
    </FrontPage>
  );
}

function NoKey() {
  return (
    <>
      <PageTitle title="Open the link in the email again" />
      <p>
        This page plays one voicemail message, and needs the whole link from the email about it. Go
        back to that email and open the link there.
      </p>
      <p>
        The page takes the key out of its address when it opens, so that nobody finds it there
        later. That is why it does not help to load the page again, or to open its address in
        another browser.
      </p>
    </>
  );
}

interface Props {
  linkKey: string;
}

const codeOf = (error: unknown) => (error instanceof ApiError ? error.code : null);

function PlayMessage({ linkKey }: Props) {
  const load = useCallback(
    (_background: boolean, signal: AbortSignal) => linkApi.message(linkKey, signal),
    [linkKey],
  );
  // Not again when the person comes back, because that could take away what is playing.
  const loaded = useLoad(load, false);
  const [ended, setEnded] = useState<unknown>(null);
  const error = ended ?? loaded.error;

  switch (codeOf(error)) {
    case "link_expired":
      return <Expired linkKey={linkKey} onEnded={setEnded} />;
    case "invalid_link":
    case "message_not_found":
      return <Ended />;
  }
  if (error !== null) {
    return (
      <>
        <PageTitle title="Your message cannot be shown now" />
        <p>{explain(error)}</p>
        <div className="buttons">
          <Button look="main" onClick={loaded.reload}>
            Try again
          </Button>
        </div>
      </>
    );
  }
  if (loaded.data === null) return <p className="loading">Loading</p>;
  return <Linked linkKey={linkKey} linked={loaded.data} onEnded={setEnded} />;
}

interface LinkedProps extends Props {
  linked: LinkedMessage;
  onEnded: (error: unknown) => void;
}

function Linked({ linkKey, linked, onEnded }: LinkedProps) {
  const { extension, message, expires_at } = linked;
  const [isNotMarked, setNotMarked] = useState(false);
  const load = async (signal: AbortSignal) => {
    try {
      return await linkApi.recording(linkKey, signal);
    } catch (error) {
      if (codeOf(error) === "link_expired" || codeOf(error) === "invalid_link") onEnded(error);
      throw error;
    }
  };
  const markHeard = () => {
    linkApi.markHeard(linkKey).catch(() => setNotMarked(true));
  };
  return (
    <>
      <PageTitle title="Voicemail message">
        Voicemail for <span dir="auto">{apart(extension.name)}</span> ({extension.number})
      </PageTitle>
      <dl className="which">
        <dt>From</dt>
        <dd>{caller(message)}</dd>
        <dt>Left</dt>
        <dd>{dateAndTime(message.left_at)}</dd>
        <dt>Length</dt>
        <dd>{playingTime(message.seconds)}</dd>
      </dl>
      <div className="buttons">
        <Recording
          what={`the message ${fromCaller(message)}`}
          look="main"
          load={load}
          onStarted={markHeard}
        />
      </div>
      <div role="status">
        {isNotMarked && (
          <p>This page could not mark the message as heard, so it may still be shown as new.</p>
        )}
      </div>
      <p>
        This link works until {dateAndTime(expires_at)} for anyone who has it, so do not pass the
        email on. The message itself will be deleted on {calendarDay(message.delete_on)} at the
        latest.
      </p>
      {message.from.name === null && message.from.number !== null && (
        <p className="hint">
          A caller can make any number appear here. Do not rely on it when a message asks for money
          or passwords.
        </p>
      )}
      <p className="hint">Rusterisk is the phone system that took this message.</p>
    </>
  );
}

function Expired({ linkKey, onEnded }: Props & { onEnded: (error: unknown) => void }) {
  const [isSent, setSent] = useState(false);
  const renew = useAction(async () => {
    const sending = ifUnanswered("new_link_unanswered", linkApi.renew(linkKey));
    const asked = ifRefused(409, "no_new_link", sending);
    try {
      await ifRefused("too_many_attempts", "too_many_mails", asked);
    } catch (error) {
      if (codeOf(error) === "invalid_link") onEnded(error);
      throw error;
    }
    setSent(true);
  });
  if (isSent) {
    return (
      <Finished title="A new link was sent">
        It went to the email address that is set for this voicemail, and can take a few minutes. If
        it does not come, look under junk or spam. You can close this page.
      </Finished>
    );
  }
  return (
    <>
      <PageTitle title="This link has expired" />
      <p>
        A link to a voicemail message works for 7 days. You can have a new one for the same message.
        It is sent only to the email address that is set for this voicemail.
      </p>
      <form onSubmit={renew.submit}>
        <FormError error={renew.error} />
        <div className="buttons">
          <Submit action={renew} busy="Sending">
            Send a new link
          </Submit>
        </div>
      </form>
    </>
  );
}

function Ended() {
  return (
    <>
      <PageTitle title="This link does not work any more" />
      <p>
        The message may have been deleted, the voicemail or its links may have been switched off, or
        the number may belong to someone else now. If you copied the link, check that you have all
        of it.
      </p>
      <p>
        If you have the Rusterisk app for this extension, your messages are there. Otherwise ask
        whoever looks after the phone system.
      </p>
    </>
  );
}

/** Only on a button: programs that check mails for viruses open every link in them. */
function ConfirmAddress({ linkKey }: Props) {
  const [isDone, setDone] = useState(false);
  const confirm = useAction(async () => {
    await linkApi.confirmAddress(linkKey);
    setDone(true);
  });
  if (isDone) {
    return (
      <Finished title="The email address is confirmed">
        From now on, an email comes there for each new voicemail message. You can close this page.
      </Finished>
    );
  }
  switch (codeOf(confirm.error)) {
    case "link_expired":
      return (
        <NotConfirmed title="This link has expired">
          The email address was not confirmed. Such a link works for 7 days. Ask whoever looks after
          the phone system to send you another test email.
        </NotConfirmed>
      );
    case "invalid_link":
      return (
        <NotConfirmed title="This link does not work any more">
          If you have confirmed the address before, there is nothing left to do. Otherwise it may
          have been changed since. Ask whoever looks after the phone system to send you another test
          email.
        </NotConfirmed>
      );
  }
  return (
    <>
      <PageTitle title="Get voicemail by email?" />
      <p>
        The phone system Rusterisk is to send an email to you for each new voicemail message.
        Confirm that the address where you got this link is the right one.
      </p>
      <form onSubmit={confirm.submit}>
        <FormError error={confirm.error} />
        <div className="buttons">
          <Submit action={confirm} busy="Confirming">
            Confirm this address
          </Submit>
        </div>
      </form>
      <p className="hint">
        If you do not know what this is about, close the page. Without your yes, no messages are
        sent to you.
      </p>
    </>
  );
}

interface ResultProps {
  title: string;
  children: string;
}

/** Each of these is a component of its own, so that its title takes the focus from the button. */
function NotConfirmed({ title, children }: ResultProps) {
  return (
    <>
      <PageTitle title={title} />
      <p>{children}</p>
    </>
  );
}

function Finished({ title, children }: ResultProps) {
  return (
    <>
      <PageTitle title={title} />
      <p className="done">
        <DoneIcon />
        <span>{children}</span>
      </p>
    </>
  );
}
