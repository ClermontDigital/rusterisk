// What every address begins with. Whoever opens a link from an email waits for all that is imported
// here, so what is only for people who sign in stays out of it. README.md says more.

import type { ComponentType } from "react";

import { MailLinkPage } from "./pages/mail-link.tsx";
import { PairPage } from "./pages/pair.tsx";
import { parseRoute } from "./route.ts";
import { Boundary } from "./ui/boundary.tsx";
import { OnceLayer } from "./ui/once.tsx";

/** No page leads from one of these to another, so the address decides once. */
export async function pagesAt(path: string): Promise<ComponentType> {
  switch (parseRoute(path).page) {
    // A phone that opens the address in a pairing code. It has nothing to do with being signed in.
    case "pair":
      return PairPage;
    // Someone with a mail about voicemail, who often has no account.
    case "voicemail":
      return MailLinkPage;
    default:
      return (await import("./visitor.tsx")).Visitor;
  }
}

export function App({ Pages }: { Pages: ComponentType }) {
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
