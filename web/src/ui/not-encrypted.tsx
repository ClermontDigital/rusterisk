import { FrontPage } from "./front-page.tsx";
import { PageTitle } from "./navigation.tsx";

/** Nobody should type a password into a page that others on the network can read and change. */
export function NotEncrypted() {
  return (
    <FrontPage>
      <PageTitle title="This connection is not safe" />
      <p>
        This page was opened without encryption, so others on the network could read your password.
        Open Rusterisk at its address that starts with https://. If you do not know it, ask whoever
        runs the server.
      </p>
    </FrontPage>
  );
}
