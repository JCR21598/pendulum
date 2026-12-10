import { invoke, isTauri } from "@tauri-apps/api/core";
import { type DiagnosticsMode, type Platform, PlatformError } from "./platform";
import { createTauriPlatform } from "./tauri";

export type { TextFile, ToolchainStatus, WorkspaceInfo } from "./bindings";
export { PlatformProvider, usePlatform } from "./context";
export { type DiagnosticsMode, type Platform, PlatformError } from "./platform";

declare global {
  interface Window {
    /** Set by the desktop host for measurement and smoke runs (`PENDULUM_DIAGNOSTICS`). */
    __PENDULUM_DIAGNOSTICS__?: unknown;
  }
}

function diagnosticsMode(): DiagnosticsMode {
  const mode = window.__PENDULUM_DIAGNOSTICS__;
  return mode === "smoke" || mode === "measure" ? mode : "off";
}

/** A platform for a plain browser tab, where no core is reachable. */
function unavailablePlatform(): Platform {
  const fail = () =>
    Promise.reject(new PlatformError("transport", "The core runs inside the desktop app. Start it with `npm run dev`."));
  return {
    diagnostics: "off",
    openWorkspace: fail,
    readText: fail,
    readPdf: fail,
    detectToolchain: fail,
    reportDiagnostics: fail,
  };
}

export function createPlatform(): Platform {
  return isTauri() ? createTauriPlatform(invoke, diagnosticsMode()) : unavailablePlatform();
}
