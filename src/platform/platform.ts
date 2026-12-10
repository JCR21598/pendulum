import type { ErrorCode, TextFile, ToolchainStatus, WorkspaceInfo } from "./bindings";

/** How the desktop app was started; measurement runs report timings through the core. */
export type DiagnosticsMode = "off" | "smoke" | "measure";

/**
 * Everything the UI may ask of the platform. Components depend on this interface only; the Tauri
 * implementation lives in `tauri.ts`, and tests pass fakes.
 */
export interface Platform {
  readonly diagnostics: DiagnosticsMode;
  openWorkspace(): Promise<WorkspaceInfo>;
  readText(path: string): Promise<TextFile>;
  readPdf(path: string): Promise<Uint8Array>;
  detectToolchain(): Promise<ToolchainStatus>;
  reportDiagnostics(event: string, metrics: Record<string, number>): Promise<void>;
}

/** Core error codes, plus failures of the transport itself and replies the UI can't use. */
export type PlatformErrorCode = ErrorCode | "transport" | "unexpectedReply";

export class PlatformError extends Error {
  readonly code: PlatformErrorCode;

  constructor(code: PlatformErrorCode, message: string) {
    super(message);
    this.name = "PlatformError";
    this.code = code;
  }
}
