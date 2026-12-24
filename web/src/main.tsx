import "./styles.css";

import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App, pagesAt } from "./app.tsx";

const root = document.getElementById("root");
if (root) {
  // The words in index.html stay until then, and also if it never comes.
  void pagesAt(location.pathname).then((Pages) =>
    createRoot(root).render(
      <StrictMode>
        <App Pages={Pages} />
      </StrictMode>,
    ),
  );
}
