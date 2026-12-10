import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import { createPlatform } from "./platform";
import "./styles.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App platform={createPlatform()} />
  </StrictMode>,
);
