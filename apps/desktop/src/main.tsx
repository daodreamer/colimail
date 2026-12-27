import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { App } from "./App";
import { reportPageErrors } from "./page-errors";
import { hidePointerFocus } from "./pointer-focus";
import "./styles.css";
import { applyTheme } from "./theme";

reportPageErrors();
// Before the first render, so that a dark window does not flash white.
applyTheme();
hidePointerFocus();

const root = document.getElementById("root");
if (!root) {
  throw new Error("Missing #root element");
}

createRoot(root).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
