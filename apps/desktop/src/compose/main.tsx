// The page of a compose window. It is separate from the main window, which does not need the editor.
import { QueryClient } from "@tanstack/react-query";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";

import { Frame } from "../App";
import "../styles.css";
import { applyTheme } from "../theme";
import { Compose } from "./Compose";

applyTheme();

const root = document.getElementById("root");
if (!root) {
  throw new Error("Missing #root element");
}

createRoot(root).render(
  <StrictMode>
    <Frame client={new QueryClient()}>
      <Compose />
    </Frame>
  </StrictMode>,
);
