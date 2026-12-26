// What people see when the server cannot say who they are, or cannot let anyone in.

import { CANNOT_TELL } from "../emergency.ts";
import { explain, isBusy, isUnanswered } from "../errors.ts";
import { EmergencyWarning } from "../ui/emergency.tsx";
import { Button } from "../ui/form.tsx";
import { FrontPage } from "../ui/front-page.tsx";
import { PageTitle } from "../ui/navigation.tsx";

export function LoadingPage() {
  return (
    <>
      <EmergencyWarning status={null} />
      <main className="loading">Loading</main>
    </>
  );
}

interface Props {
  onAgain: () => void;
}

export function NoAnswerPage({ error, onAgain }: Props & { error: unknown }) {
  const title = isUnanswered(error)
    ? "The Rusterisk server does not answer"
    : isBusy(error)
      ? "The Rusterisk server is busy"
      : "Something is wrong with Rusterisk";
  return (
    <FrontPage>
      <PageTitle title={title} />
      <p>
        <strong>{CANNOT_TELL}</strong>
      </p>
      <p>{explain(error)}</p>
      <div className="buttons">
        <Button look="main" onClick={onAgain}>
          Try again
        </Button>
      </div>
    </FrontPage>
  );
}

/** The server runs, but something that it needs for signing in is missing or damaged. */
export function SignInOffPage({ onAgain }: Props) {
  return (
    <FrontPage>
      <PageTitle title="Nobody can sign in for now" />
      <p>
        The server has a problem with what it needs for signing in, such as its own address or the
        file with a key. This does not stop phones that are set up already.
      </p>
      <p>
        Whoever runs the server can find the reason in its log, in the folder of Rusterisk, with{" "}
        <code>docker compose logs server</code>. After the repair, the server has to be started
        again.
      </p>
      <div className="buttons">
        <Button look="main" onClick={onAgain}>
          Try again
        </Button>
      </div>
    </FrontPage>
  );
}
