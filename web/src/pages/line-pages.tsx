// All pages about phone lines, and what those of the extensions say about calls to the outside. They
// are a script of their own, see README.md.

import { explainWith } from "../errors.ts";
import { explainLines } from "../line-errors.ts";
import type { LineRoute } from "../route.ts";
import { AddLinePage } from "./add-line.tsx";
import { EmergencyPage } from "./emergency.tsx";
import { HoursPage } from "./hours.tsx";
import { LinePage } from "./line.tsx";
import { LinesPage } from "./lines.tsx";
import { NumbersPage } from "./numbers.tsx";
import { OfficesPage } from "./offices.tsx";

export { AskOffice, ChooseOffice } from "../ui/office-choice.tsx";
export { ChooseOutside, OutsideOf } from "../ui/outside.tsx";

explainWith(explainLines);

export function LinePages({ route }: { route: LineRoute }) {
  switch (route.page) {
    case "lines":
      return <LinesPage />;
    case "line":
      return <LinePage id={route.id} />;
    case "add-line":
      return <AddLinePage />;
    case "numbers":
      return <NumbersPage />;
    case "hours":
      return <HoursPage />;
    case "offices":
      return <OfficesPage />;
    case "emergency":
      return <EmergencyPage />;
  }
}
