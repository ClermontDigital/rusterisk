import { type ComponentType, lazy } from "react";

import { NotLoadedPage } from "../pages/not-loaded.tsx";
import { TryAgain } from "./form.tsx";

/** What is needed seldom comes only when somebody goes there. README.md says why. */
export function later<Props extends object>(
  load: () => Promise<ComponentType<Props>>,
  otherwise: ComponentType = NotLoadedPage,
) {
  return lazy(async (): Promise<{ default: ComponentType<Props> }> => {
    try {
      return { default: await load() };
    } catch {
      return { default: otherwise as ComponentType<Props> };
    }
  });
}

/** The rest of the page is there, and works. */
export function PartNotLoaded() {
  return (
    <>
      <p>This part of the page did not load. Check your network connection.</p>
      <TryAgain onAgain={() => location.reload()}>Load the page again</TryAgain>
    </>
  );
}
