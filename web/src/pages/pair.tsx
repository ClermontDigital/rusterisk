import { useEffect } from "react";

import { FrontPage } from "../ui/front-page.tsx";
import { PageTitle } from "../ui/navigation.tsx";

/**
 * Where a pairing QR code leads on a phone without the app. The code itself is of no use here, and
 * is taken out of the address, so that nobody sees or shares it, and Back does not lead to it.
 */
export function PairPage() {
  useEffect(() => {
    if (location.hash !== "") history.replaceState(null, "", location.pathname);
  }, []);
  return (
    <FrontPage>
      <PageTitle title="Pair this phone in the app" />
      <p>
        This code is for the Rusterisk app, and a browser cannot use it. Open the app on this phone
        and scan the code from there.
      </p>
      <p>
        A code works once, for 10 minutes. If it is too old, ask the person who showed it to you for
        a new one.
      </p>
    </FrontPage>
  );
}
