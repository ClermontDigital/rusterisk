// The voicemail of one extension: who gets the messages and how, and the messages themselves.

import { type ReactNode, useRef, useState } from "react";

import {
  ApiError,
  api,
  type Extension,
  type Message,
  type Voicemail,
  type VoicemailSettings,
} from "../api.ts";
import { serverNow } from "../clock.ts";
import { ifRefused, ifUnanswered } from "../errors.ts";
import { useSite } from "../site.ts";
import {
  caller,
  facts,
  fromCaller,
  isMailed,
  messageCount,
  whenLeft,
  whoElse,
} from "../voicemail.ts";
import { Button, FormError, LoadState } from "./form.tsx";
import { type Loaded, useAction } from "./hooks.ts";
import { DoneIcon, WarningIcon } from "./icons.tsx";
import { closeAndFocus, useLostFocus } from "./navigation.tsx";
import { Recording } from "./recording.tsx";
import { DeleteMessage, MailSettings, SwitchOff } from "./voicemail-dialogs.tsx";

type Open = { dialog: "switch-off" } | { dialog: "mail" } | { dialog: "delete"; message: Message };

/** Said beside what it is about, because the top of the page is out of sight from here. */
interface Said {
  at: "taking" | "desk" | "mail" | "messages";
  text: string;
}

const NOT_YET =
  "This is saved, but the call engine does not know yet. The notices at the top of the page say " +
  "why, and it counts once that is over.";

interface Props {
  extension: Extension;
  loaded: Loaded<Voicemail>;
}

export function VoicemailOf({ extension, loaded }: Props) {
  const { number } = extension;
  const { data, reload } = loaded;
  // The server may not say in advance who can play messages, or that may have changed since.
  const [isRefused, setRefused] = useState(false);
  const voicemail = data !== null && isRefused ? { ...data, can_play: false } : data;
  const site = useSite();
  const messagesTitle = useRef<HTMLHeadingElement>(null);
  const [open, setOpen] = useState<Open | null>(null);
  const [said, setSaid] = useState<Said | null>(null);
  const close = () => setOpen(null);
  const saidAt = (at: Said["at"]) => (said?.at === at ? said.text : null);

  const change = async (at: Said["at"], change: Partial<VoicemailSettings>, done: string) => {
    setSaid(null);
    const { applied } = await api.changeVoicemail(number, change);
    setSaid({ at, text: applied ? done : NOT_YET });
    site.refreshStatus();
    reload();
  };
  const switchOn = useAction(() =>
    change("taking", { on: true }, "Callers can leave a message from now on."),
  );
  const isAtDesk = voicemail?.desk_listening === true;
  const switchDesk = useAction(() =>
    change(
      "desk",
      { desk_listening: !isAtDesk },
      isAtDesk
        ? "Desk phones cannot play messages any more."
        : "Desk phones can play messages from now on.",
    ),
  );
  const testMail = useAction(async () => {
    setSaid(null);
    const sending = ifUnanswered("test_mail_unanswered", api.sendTestMail(number));
    await ifRefused(429, "too_many_mails", sending);
    const isConfirmed = voicemail !== null && isMailed(voicemail);
    setSaid({
      at: "mail",
      text:
        `A test mail was sent to ${voicemail?.mail_to}. If it does not come within a few minutes, ` +
        `look among the unwanted mail.${isConfirmed ? "" : " Press the link in it to confirm the address."}`,
    });
    reload();
  });

  if (voicemail === null) {
    return (
      <>
        <h2>Voicemail</h2>
        <LoadState loaded={loaded} />
      </>
    );
  }
  const { on, messages, nearly_full } = voicemail;
  return (
    <>
      <h2>Voicemail</h2>
      <LoadState loaded={loaded} />
      {site.status?.voicemail.state === "off" && (
        <p className="once">
          <WarningIcon />
          <span>
            The call engine does not take messages yet, so callers cannot leave any. What you set
            here counts once it does.
          </span>
        </p>
      )}
      <ul className="rows">
        <Setting
          title="Taking messages"
          said={saidAt("taking")}
          error={switchOn.error}
          buttons={
            <Button
              onClick={() => (on ? setOpen({ dialog: "switch-off" }) : switchOn.submit())}
              aria-disabled={switchOn.busy}
              aria-label={`Switch ${on ? "off" : "on"} taking messages`}
            >
              Switch {on ? "off" : "on"}
            </Button>
          }
        >
          {on ? (
            <>
              <strong>On.</strong> Callers can leave a message when nobody answers.
            </>
          ) : (
            <>
              <strong>Off.</strong> Callers cannot leave a message.
              {messages.length > 0 && " Those that are here can still be heard."}
            </>
          )}
        </Setting>
        <Setting
          title="Listening on desk phones"
          said={saidAt("desk")}
          error={switchDesk.error}
          buttons={
            <Button
              onClick={() => switchDesk.submit()}
              aria-disabled={switchDesk.busy}
              aria-label={`Switch ${isAtDesk ? "off" : "on"} listening on desk phones`}
            >
              Switch {isAtDesk ? "off" : "on"}
            </Button>
          }
        >
          {isAtDesk ? (
            <>
              <strong>On.</strong> The lamp of a desk phone shows new messages, and *97 plays them
              to whoever is at the phone. Switch this off for a desk that several people share.
            </>
          ) : (
            <>
              <strong>Off,</strong> as for a shared desk. Desk phones show no new messages and
              cannot play any. Mobile phones of {number} can.
            </>
          )}
        </Setting>
        <Setting
          title="Mail about new messages"
          said={saidAt("mail")}
          error={testMail.error}
          buttons={
            <>
              {voicemail.mail_to !== null && (
                <Button
                  look={isMailed(voicemail) ? "plain" : "main"}
                  onClick={() => testMail.submit()}
                  aria-disabled={testMail.busy || testMail.wait > 0}
                >
                  {testMail.busy ? "Sending" : "Send test mail"}
                </Button>
              )}
              <Button onClick={() => setOpen({ dialog: "mail" })}>
                {voicemail.mail_to === null ? "Set a mail address" : "Change mail"}
              </Button>
            </>
          }
        >
          <MailState voicemail={voicemail} />
          {site.status?.mail === "not_configured" && (
            <>
              {" "}
              This server cannot send mail yet. Ask whoever runs the server to set that up, with the
              settings that begin with RUSTERISK_SMTP_ and RUSTERISK_MAIL_FROM.
            </>
          )}
        </Setting>
      </ul>

      <h2 ref={messagesTitle} tabIndex={-1}>
        {messageCount(messages)}
      </h2>
      <Said text={saidAt("messages")} />
      {nearly_full && (
        <p className="once">
          <WarningIcon />
          <span>
            This mailbox is nearly full. When it is, callers cannot leave a message for {number}.
            Someone has to listen to the new messages, or delete those that nobody needs.
          </span>
        </p>
      )}
      <p>{whoElse(number, voicemail)}</p>
      <Messages
        number={number}
        voicemail={voicemail}
        isRefused={isRefused}
        onRefused={() => setRefused(true)}
        onChanged={reload}
        onDelete={(message) => setOpen({ dialog: "delete", message })}
      />

      {open?.dialog === "switch-off" && (
        <SwitchOff
          number={number}
          voicemail={voicemail}
          onSwitchOff={() =>
            change("taking", { on: false }, "Callers cannot leave a message any more.")
          }
          onClose={close}
        />
      )}
      {open?.dialog === "mail" && (
        <MailSettings
          number={number}
          voicemail={voicemail}
          onSave={(settings, done) => change("mail", settings, done)}
          onClose={close}
        />
      )}
      {open?.dialog === "delete" && (
        <DeleteMessage
          number={number}
          message={open.message}
          onDeleted={() => {
            setSaid({
              at: "messages",
              text: `The message ${fromCaller(open.message)} was deleted.`,
            });
            reload();
            closeAndFocus(close, messagesTitle.current);
          }}
          onClose={close}
        />
      )}
    </>
  );
}

function MailState({ voicemail }: { voicemail: Voicemail }) {
  const { mail_to, mail_recording, mail_link } = voicemail;
  if (mail_to === null) {
    return (
      <>
        <strong>Off.</strong> Nobody gets a mail about a new message.
      </>
    );
  }
  if (!isMailed(voicemail)) {
    return (
      <>
        To <strong>{mail_to}</strong>, which is <strong>not confirmed yet</strong>. No message is
        mailed there until someone has pressed the link in the test mail.
      </>
    );
  }
  const contents = [
    mail_recording && "has the recording attached",
    mail_link && "has a link to listen, which works for 7 days",
  ].filter((what) => what !== false);
  return (
    <>
      To <strong>{mail_to}</strong>, which is <strong>confirmed</strong>. Each mail says who called,
      and {contents.join(" and ") || "has neither the recording nor a link to it"}.
    </>
  );
}

interface SettingProps {
  title: string;
  children: ReactNode;
  buttons: ReactNode;
  said: string | null;
  error: unknown;
}

function Setting({ title, children, buttons, said, error }: SettingProps) {
  return (
    <li>
      <div>
        <h3>{title}</h3>
        <p>{children}</p>
      </div>
      <div className="buttons">{buttons}</div>
      <Said text={said} />
      <FormError error={error} />
    </li>
  );
}

function Said({ text }: { text: string | null }) {
  return (
    <div role="status">
      {text !== null && (
        <p className="done">
          <DoneIcon />
          <span>{text}</span>
        </p>
      )}
    </div>
  );
}

interface MessagesProps {
  number: string;
  voicemail: Voicemail;
  isRefused: boolean;
  onRefused: () => void;
  onChanged: () => void;
  onDelete: (message: Message) => void;
}

function Messages({ number, voicemail, isRefused, onRefused, onChanged, onDelete }: MessagesProps) {
  const { messages } = voicemail;
  const canPlay = voicemail.can_play !== false;
  if (messages.length === 0) return null;
  return (
    <>
      {isRefused && <NotAllowed />}
      <p className="hint">
        A caller from outside can make any number appear here.
        {canPlay &&
          ` Playing a message here leaves it new for ${number}, and is recorded under Activity.`}
      </p>
      <ul className="rows">
        {messages.map((message) => (
          <Row
            key={message.id}
            number={number}
            message={message}
            canPlay={canPlay}
            onRefused={onRefused}
            onChanged={onChanged}
            onDelete={() => onDelete(message)}
          />
        ))}
      </ul>
    </>
  );
}

function NotAllowed() {
  const text = useLostFocus<HTMLParagraphElement>();
  return (
    <p ref={text} tabIndex={-1} className="error">
      <WarningIcon />
      <span>This site does not let people who sign in here play messages.</span>
    </p>
  );
}

interface RowProps {
  number: string;
  message: Message;
  canPlay: boolean;
  onRefused: () => void;
  onChanged: () => void;
  onDelete: () => void;
}

function Row({ number, message, canPlay, onRefused, onChanged, onDelete }: RowProps) {
  const [hasPlayed, setPlayed] = useState(false);
  const mark = useAction(async () => {
    await api.markHeard(number, message.id);
    onChanged();
  });
  const load = async (signal: AbortSignal) => {
    try {
      return await api.recording(message.id, signal);
    } catch (error) {
      if (error instanceof ApiError && error.code === "not_allowed") onRefused();
      throw error;
    }
  };
  const when = whenLeft(message, serverNow());
  const what = `the message ${fromCaller(message)}, ${when}`;
  return (
    <li>
      <div>
        <h3>
          {caller(message)} {!message.heard && <span className="new">New</span>}
        </h3>
        <p>
          <time dateTime={message.left_at}>{when}</time>, {facts(message)}
        </p>
      </div>
      <div className="buttons">
        {canPlay && <Recording what={what} load={load} onStarted={() => setPlayed(true)} />}
        {hasPlayed && !message.heard && (
          <Button onClick={() => mark.submit()} aria-disabled={mark.busy}>
            Mark as heard
          </Button>
        )}
        {hasPlayed && message.heard && <Marked />}
        <Button onClick={onDelete} aria-label={`Delete ${what}`}>
          Delete
        </Button>
      </div>
      <FormError error={mark.error} />
    </li>
  );
}

/** Takes the place of the button, and the focus with it. */
function Marked() {
  const text = useLostFocus<HTMLParagraphElement>();
  return (
    <p ref={text} tabIndex={-1} className="done">
      <DoneIcon />
      <span>Heard</span>
    </p>
  );
}
