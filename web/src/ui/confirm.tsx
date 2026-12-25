// Changes that count only with the password and a code.

import { type ReactNode, useState } from "react";

import { ApiError, type Confirmation } from "../api.ts";
import { useSite } from "../site.ts";
import { CloseButton, Dialog } from "./dialog.tsx";
import {
  ConfirmFields,
  type ConfirmState,
  confirmation,
  FormError,
  isStillGood,
  NO_CODE,
  NOT_CONFIRMED,
  Submit,
} from "./form.tsx";
import { type Action, useAction } from "./hooks.ts";

/** The password can be tried again. The code goes, unless it is still good. */
export function useConfirm(run: (confirm: Confirmation) => Promise<void>) {
  const [state, setState] = useState<ConfirmState>(NOT_CONFIRMED);
  const action = useAction(async () => {
    const confirm = confirmation(state);
    try {
      await run(confirm);
    } catch (error) {
      if (!isStillGood(state.code, error)) {
        setState((state) => ({ ...state, code: { ...NO_CODE, recovery: state.code.recovery } }));
      }
      throw error;
    }
  });
  return { state, setState, action };
}

export interface TwoSteps {
  /** For the form itself. The server looks at it, and changes nothing. */
  first: Action;
  /** What the server said when it only lacked the confirmation. Null: not so far yet. */
  needed: ApiError | null;
  second: ReturnType<typeof useConfirm>;
  back: () => void;
}

/**
 * The server is asked without a confirmation first. So a mistake shows at its field before anybody
 * types a code, which works only once.
 */
export function useTwoSteps(run: (confirm: Confirmation | null) => Promise<void>): TwoSteps {
  const [needed, setNeeded] = useState<ApiError | null>(null);
  const first = useAction(async () => {
    try {
      await run(null);
    } catch (error) {
      if (!(error instanceof ApiError) || error.code !== "confirm_needed") throw error;
      setNeeded(error);
    }
  });
  const second = useConfirm(run);
  const back = () => {
    setNeeded(null);
    second.setState(NOT_CONFIRMED);
    second.action.clear();
  };
  return { first, needed, second, back };
}

interface Props {
  steps: TwoSteps;
  title: string;
  /** What is about to happen. Whoever confirms it has to be able to read it here. */
  children: ReactNode;
  /** The words on the button, and while it is on its way. */
  act: string;
  busy: string;
}

/** Why a new phone needs a confirmation. Without a line that costs money, it needs none. */
export function CanCallOutside({ number }: { number: string }) {
  return <p>People outside can be called from {number}, and that can cost money.</p>;
}

/** The second step, over the form of the first, which stays as it is. */
export function ConfirmStep({ steps, title, children, act, busy }: Props) {
  const site = useSite();
  const { state, setState, action } = steps.second;
  if (steps.needed === null) return null;
  return (
    <Dialog title={title} onClose={steps.back} busy={action.busy} readFirst>
      <form onSubmit={action.submit}>
        {children}
        <p>If the server has an address for warnings, an email about this goes there.</p>
        <ConfirmFields account={site.account} value={state} onChange={setState} />
        <FormError error={action.error} />
        <div className="buttons">
          <Submit action={action} busy={busy}>
            {act}
          </Submit>
          <CloseButton>Back</CloseButton>
        </div>
      </form>
    </Dialog>
  );
}
