// The questions about voicemail that need more than one press of a button.

import { type ReactNode, useId, useState } from "react";

import { api, type Message, type Voicemail, type VoicemailSettings } from "../api.ts";
import { calendarDay, dateAndTime, playingTime } from "../time.ts";
import { caller, isMailed } from "../voicemail.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import { errorFor, Field, FormError, Submit } from "./form.tsx";
import { useAction } from "./hooks.ts";
import { WarningIcon } from "./icons.tsx";

interface Props {
  number: string;
  voicemail: Voicemail;
  onClose: () => void;
}

export function SwitchOff({
  number,
  voicemail,
  onSwitchOff,
  onClose,
}: Props & { onSwitchOff: () => Promise<void> }) {
  const action = useAction(async () => {
    await onSwitchOff();
    onClose();
  });
  return (
    <Dialog title={`Stop taking messages for ${number}?`} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <p>
          After this, callers cannot leave a message when nobody answers. Links to listen that were
          sent by email before stop working for good.
        </p>
        {voicemail.messages.length > 0 && (
          <p>
            Messages that are here stay until someone deletes them or their time is over, and can
            still be heard.
          </p>
        )}
        <FormError error={action.error} notRemoved="Voicemail is still on." />
        <div className="buttons">
          <Submit action={action} busy="Switching off">
            Stop taking messages
          </Submit>
          <CloseButton>Keep it on</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

interface MailProps extends Props {
  onSave: (settings: Partial<VoicemailSettings>, done: string) => Promise<void>;
}

const ADDRESS_ERRORS = ["invalid_mail_address"];

export function MailSettings({ number, voicemail, onSave, onClose }: MailProps) {
  const before = voicemail.mail_to ?? "";
  const [address, setAddress] = useState(before);
  const [recording, setRecording] = useState(voicemail.mail_recording);
  const [link, setLink] = useState(voicemail.mail_link);
  const to = address.trim();
  const isNew = to !== before;
  const action = useAction(async () => {
    let done = "Saved.";
    if (isNew && to === "") done = "No email is sent about new messages any more.";
    else if (isNew) {
      done = `Saved. No message is sent to ${to} yet. Send a test email, which has the link to confirm the address.`;
    }
    const settings = { mail_recording: recording, mail_link: link };
    const change = isNew ? { mail_to: to === "" ? null : to, ...settings } : settings;
    await onSave(change, done);
    onClose();
  });
  const addressError = errorFor(action.error, ADDRESS_ERRORS);
  return (
    <Dialog title={`Email about new messages for ${number}`} onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <Field
          label="Email address"
          hint="Leave it empty to send no email. A new address gets no message until someone has opened the link in the test email and confirmed the address."
          type="email"
          required={false}
          value={address}
          onChange={setAddress}
          error={addressError}
          maxLength={254}
        />
        {isNew && before !== "" && (
          <p>
            {isMailed(voicemail) && `${before} gets an email that says it was changed. `}
            Links to listen that were sent by email before stop working for good.
          </p>
        )}
        <Check
          label="Attach the recording"
          hint="It stays in the email account, even when the message is deleted here."
          checked={recording}
          onChange={setRecording}
        />
        <Check
          label="Put in a link to listen"
          hint={
            "For people without the app. It works for 7 days, for anyone who has the email." +
            (voicemail.mail_link
              ? " Without this, links that were sent before stop working for good as well."
              : "")
          }
          checked={link}
          onChange={setLink}
        />
        <FormError error={addressError ? null : action.error} />
        <div className="buttons">
          <Submit action={action} busy="Saving">
            Save
          </Submit>
          <CloseButton>Cancel</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}

interface CheckProps {
  label: string;
  hint: ReactNode;
  checked: boolean;
  onChange: (checked: boolean) => void;
}

function Check({ label, hint, checked, onChange }: CheckProps) {
  const id = useId();
  return (
    <div>
      <label className="check">
        <input
          type="checkbox"
          checked={checked}
          onChange={(event) => onChange(event.target.checked)}
          aria-describedby={id}
        />
        {label}
      </label>
      <p id={id} className="hint">
        {hint}
      </p>
    </div>
  );
}

interface DeleteProps {
  number: string;
  message: Message;
  onDeleted: () => void;
  onClose: () => void;
}

export function DeleteMessage({ number, message, onDeleted, onClose }: DeleteProps) {
  const action = useAction(async () => {
    await api.deleteMessage(number, message.id);
    onDeleted();
  });
  return (
    <Dialog title="Delete this message?" onClose={onClose} busy={action.busy}>
      <form onSubmit={action.submit}>
        <dl className="which">
          <dt>From</dt>
          <dd>{caller(message)}</dd>
          <dt>Left</dt>
          <dd>{dateAndTime(message.left_at)}</dd>
          <dt>Length</dt>
          <dd>{playingTime(message.seconds)}</dd>
        </dl>
        {!message.heard && (
          <p className="error">
            <WarningIcon />
            <span>Nobody has heard this message yet.</span>
          </p>
        )}
        <p>
          It is gone for good, here and in the app, and a link to it in an email stops working. If
          the recording was sent by email, that copy stays in the email account.
        </p>
        <p>If you keep it, it is deleted on {calendarDay(message.delete_on)} at the latest.</p>
        <FormError error={action.error} notRemoved="The message was NOT deleted." />
        <div className="buttons">
          <Submit action={action} busy="Deleting">
            Delete message
          </Submit>
          <CloseButton>Keep it</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
