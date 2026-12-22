import { invoke, isTauri } from "@tauri-apps/api/core";
import { type DiagnosticsMode, type Platform, PlatformError } from "./platform";
import { createTauriPlatform } from "./tauri";

export type {
  Bibliography,
  Distribution,
  Engine,
  EntryKind,
  FolderEntry,
  FolderListing,
  QaState,
  QaUiCommand,
  Program,
  RecentProject,
  SettingsIssue,
  SettingsUpdate,
  TextFile,
  ToolchainStatus,
  ToolStatus,
  WorkspaceInfo,
} from "./bindings";
export { PlatformProvider, usePlatform } from "./context";
export { type DiagnosticsMode, type Platform, PlatformError } from "./platform";

declare global {
  interface Window {
    /** Set by the desktop host for measurement and smoke runs (`PENDULUM_DIAGNOSTICS`). */
    __PENDULUM_DIAGNOSTICS__?: unknown;
    /** Set by QA builds started in QA mode (`npm run qa`). */
    __PENDULUM_QA__?: unknown;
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
    qa: false,
    openWorkspace: fail,
    readText: fail,
    writeText: fail,
    readPdf: fail,
    listFolder: fail,
    createFile: fail,
    createFolder: fail,
    moveEntry: fail,
    trashEntry: fail,
    chooseProject: fail,
    recentProjects: fail,
    openRecentProject: fail,
    forgetRecentProject: fail,
    updateSettings: fail,
    setBuildTrust: fail,
    detectToolchain: fail,
    onCloseRequested: () => () => {},
    confirmClose: fail,
    reportDiagnostics: fail,
    qaReply: fail,
  };
}

export function createPlatform(): Platform {
  return isTauri()
    ? createTauriPlatform(invoke, diagnosticsMode(), window.__PENDULUM_QA__ === true)
    : unavailablePlatform();
}
