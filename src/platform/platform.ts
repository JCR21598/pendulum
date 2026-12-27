import type {
  BuildLog,
  BuildTrigger,
  ErrorCode,
  FolderListing,
  PdfPlace,
  QaReply,
  RecentProject,
  Recovery,
  RecoveryWrite,
  SessionEvent,
  SettingsUpdate,
  SourcePlace,
  TextFile,
  WorkspaceInfo,
  WrittenFile,
} from "./bindings";

/** How the desktop app was started; measurement runs report timings through the core. */
export type DiagnosticsMode = "off" | "smoke" | "measure";

/**
 * Everything the UI may ask of the platform. Components depend on this interface and on
 * {@link ProjectPlatform} only; the Tauri implementation lives in `tauri.ts`, and tests pass fakes.
 */
export interface Platform {
  readonly diagnostics: DiagnosticsMode;
  /** The app is a QA build started by `npm run qa`; automated checks drive it (see `src/qa/`). */
  readonly qa: boolean;
  /** The project open now, whichever it is. */
  openWorkspace(): Promise<WorkspaceInfo>;
  /** The commands about the project opened as `session`, an id from {@link WorkspaceInfo}. */
  project(session: number): ProjectPlatform;
  /** Stop keeping unsaved text. Works for any project, also one that was just left. */
  discardRecovery(id: string): Promise<void>;
  /** Show the native folder picker and open the chosen project; `null` if the user cancels. */
  chooseProject(): Promise<WorkspaceInfo | null>;
  /** Recently opened projects, most recent first. */
  recentProjects(): Promise<RecentProject[]>;
  /** Open a project from the recent list. */
  openRecentProject(path: string): Promise<WorkspaceInfo>;
  /** Remove a project from the recent list; returns the list without it. */
  forgetRecentProject(path: string): Promise<RecentProject[]>;
  /**
   * From now on, call `handler` when the user quits the app or closes its window, which then stays
   * open until `confirmClose`. Doing nothing cancels. Returns a function that stops listening.
   */
  onCloseRequested(handler: () => void): () => void;
  /** Close the app, as last requested. Unsaved changes are lost. */
  confirmClose(): Promise<void>;
  reportDiagnostics(event: string, metrics: Record<string, number>): Promise<void>;
  /** Answer a command from the QA host. Forbidden outside QA mode. */
  qaReply(reply: QaReply): Promise<void>;
}

/**
 * What the UI may ask about one opening of a project. Once another project is open, or the same one
 * again, every call fails with `sessionEnded` and does nothing.
 */
export interface ProjectPlatform {
  /** The project as it is on disk now. */
  readInfo(): Promise<WorkspaceInfo>;
  readText(path: string): Promise<TextFile>;
  /**
   * Replace the contents of an existing source file in the project, edited from `version`. Fails
   * with `changedOnDisk` if the file is another version by now. Resolves the new version.
   */
  writeText(path: string, text: string, version: string): Promise<string>;
  /** Write a new file at `path`, or near it if that is taken. Never replaces anything. */
  writeCopy(path: string, text: string): Promise<WrittenFile & { version: string }>;
  readPdf(path: string): Promise<Uint8Array>;
  /** List one project folder; `""` is the project folder itself. */
  listFolder(path: string): Promise<FolderListing>;
  /** Create an empty file. Fails with `alreadyExists` rather than replace anything. */
  createFile(path: string): Promise<WorkspaceInfo>;
  /** Create an empty folder. Fails with `alreadyExists` rather than replace anything. */
  createFolder(path: string): Promise<WorkspaceInfo>;
  /** Rename or move a file or folder. Fails with `alreadyExists` rather than replace anything. */
  moveEntry(from: string, to: string): Promise<WorkspaceInfo>;
  /** Move a file or folder to the operating system's Trash. */
  trashEntry(path: string): Promise<WorkspaceInfo>;
  /** Put back an entry whose move to the Trash was interrupted. Resolves where it went. */
  putBack(id: string): Promise<string>;
  /** What an interrupted session left behind in the project, and what `writeRecovery` keeps now. */
  listRecovery(): Promise<Recovery>;
  /** One entry's unsaved text, with the version on disk it was edited from. */
  readRecovery(id: string): Promise<TextFile>;
  /** Keep unsaved text outside the project, in place of what is kept under the same id. */
  writeRecovery(entry: RecoveryWrite): Promise<void>;
  /**
   * Own the project, so that it can be changed here. Fails with `readOnly` while another running app
   * owns it. Files may have changed since they were read.
   */
  claimProject(): Promise<WorkspaceInfo>;
  /** Change the project's shared settings (`pendulum.json`). */
  updateSettings(update: SettingsUpdate): Promise<WorkspaceInfo>;
  /** Trust the open project's own build settings, or stop. Kept on this computer only. */
  setBuildTrust(trusted: boolean): Promise<WorkspaceInfo>;
  /**
   * Say when files of the project change, as `files.changed` events with this `task` number, a new one
   * each time. The first comes once the project is watched.
   */
  watchFiles(task: number): Promise<void>;
  /**
   * Start checking the TeX installation, in place of a check still under way. Resolves once it has
   * started; how it goes comes as `toolchain.*` events with this `task` number, a new one each time.
   */
  detectToolchain(task: number): Promise<void>;
  /**
   * Build the project from what is on disk, in place of a build under way. Resolves once it has
   * started; how it goes comes as `build.*` events with this `task` number, a new one each time. An
   * `automatic` build fails with `forbidden` unless the user trusts the project.
   */
  startBuild(task: number, trigger: BuildTrigger): Promise<void>;
  /** Stop the build with this number, if it is still under way. It sends no more events. */
  cancelBuild(task: number): Promise<void>;
  /** The PDF of the build with this number. Fails with `notFound` once a newer one has replaced it. */
  readBuiltPdf(build: number): Promise<Uint8Array>;
  /**
   * Where the PDF of that build shows line `line` of a source file, or what is closest to it; `null` if
   * nothing in the PDF is from that file. Fails with `notFound` like `readBuiltPdf`, and for a PDF that
   * was made without SyncTeX data.
   */
  findInPdf(build: number, path: string, line: number): Promise<PdfPlace | null>;
  /**
   * The source line that made what is at `x`, `y` on a page of that build's PDF, or closest to it; `null`
   * if that is from no file of the project. In points from the top left corner. Fails like `findInPdf`.
   */
  findInSource(build: number, page: number, x: number, y: number): Promise<SourcePlace | null>;
  /**
   * Everything the last build printed, in parts: the one that starts at `offset` of log number `log`, or the
   * first one for `null`. When a newer build has replaced that log, it is the first part of the new one.
   */
  readBuildLog(log: number | null, offset: number): Promise<BuildLog>;
  /**
   * From now on, call `handler` with what the core says about background work of this session, and
   * of no other. Returns a function that stops listening.
   */
  onEvent(handler: (event: SessionEvent) => void): () => void;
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
