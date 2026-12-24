import "./styles.css";

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App, pagesAt } from "./app.tsx";

const root = document.getElementById("root");
if (root) {
  // The words in index.html stay until then, and also if it never comes. With "await" it would
  // never come, because the script that it waits for imports from this one.
  void pagesAt(location.pathname).then((Pages) =>
    createRoot(root).render(
      <StrictMode>
        <App Pages={Pages} />
      </StrictMode>,
    ),
  );
}
