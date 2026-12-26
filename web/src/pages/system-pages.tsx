// The page about other systems, and what the page of an extension says about them. They are a
// script of their own, see README.md.

import { explainWith } from "../errors.ts";
import { explainSystems } from "../systems.ts";

export { BrowserOf } from "../ui/browser-of.tsx";
export { SystemsPage } from "./systems.tsx";

explainWith(explainSystems);
