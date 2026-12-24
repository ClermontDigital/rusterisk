import { Component, type ReactNode } from "react";

import { CANNOT_TELL } from "../emergency.ts";
import { Button } from "./form.tsx";
import { FrontPage } from "./front-page.tsx";
import { PageTitle } from "./navigation.tsx";

/** Shows this instead of an empty page when something in it cannot be drawn. */
export class Boundary extends Component<{ children: ReactNode }, { failed: boolean }> {
  override state = { failed: false };

  static getDerivedStateFromError() {
    return { failed: true };
  }

  override render() {
    if (!this.state.failed) return this.props.children;
    return (
      <FrontPage>
        <PageTitle title="This page has a fault" />
        <p>
          <strong>{CANNOT_TELL}</strong>
        </p>
        <p>
          Load the page again. If it goes on, ask whoever runs the server to report it, with what
          you did before it happened.
        </p>
        <div className="buttons">
          <Button look="main" onClick={() => location.reload()}>
            Load the page again
          </Button>
        </div>
      </FrontPage>
    );
  }
}
