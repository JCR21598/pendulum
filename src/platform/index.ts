import { invoke, isTauri } from "@tauri-apps/api/core";
import { type DiagnosticsMode, type Platform, PlatformError } from "./platform";
import { createTauriPlatform } from "./tauri";

export type {
  Bibliography,
  BuildReport,
  BuildTrigger,
  DiskState,
  Distribution,
  Engine,
  EntryKind,
  FolderEntry,
  FolderListing,
  ManagedTexStatus,
  ManagedTexWork,
  QaRecoverAction,
  QaState,
  QaUiCommand,
  Program,
  ProjectChanges,
  ProjectEvent,
  RecentProject,
  Recovery,
  RecoveryEdit,
  RecoveryWrite,
  SessionEvent,
  SettingsIssue,
  SettingsUpdate,
  StrandedEntry,
  TexPackage,
  TextFile,
  ToolchainProgress,
  ToolchainStatus,
  ToolStatus,
  WorkspaceInfo,
} from "./bindings";
export { PlatformProvider, usePlatform } from "./context";
export { fileProblem, isErrorCode } from "./errors";
export { type DiagnosticsMode, type Platform, PlatformError, type ProjectPlatform } from "./platform";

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
    // No project ever opens here, so nothing gets as far as asking about one.
    project: () => {
      throw new PlatformError("transport", "No project is open.");
    },
    discardRecovery: fail,
    chooseProject: fail,
    recentProjects: fail,
    openRecentProject: fail,
    forgetRecentProject: fail,
    readTex: fail,
    installTex: fail,
    findTexPackages: fail,
    addTexPackages: fail,
    cancelTex: fail,
    removeTex: fail,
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
