import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource-variable/inter";

import "./styles/theme.css";
import "./styles/app.css";
import { App } from "./App";
import { applyTheme, cachedTheme } from "./lib/theme";

// Apply the remembered theme before the first paint to avoid a flash.
applyTheme(cachedTheme());

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
