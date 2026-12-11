// Generated from crates/pendulum-core by `npm run contract`. Do not edit by hand.

export type Request = { "command": "workspace.open" } | { "command": "file.readText", "args": FileArgs } | { "command": "file.readPdf", "args": FileArgs } | { "command": "file.writeText", "args": TextFile } | { "command": "toolchain.detect" } | { "command": "diagnostics.report", "args": DiagnosticsReport } | { "command": "qa.reply", "args": QaReply };

export type FileArgs = { 
/**
 * A `/`-separated path relative to the scope's root, e.g. `sections/01/index.tex`.
 */
path: string, };

export type DiagnosticsReport = { 
/**
 * Short event name: starts with a lowercase letter, then ASCII letters, digits, `.`, `-`, `_`.
 */
event: string, 
/**
 * Named measurements, in milliseconds unless the name says otherwise.
 */
metrics: { [key in string]: number }, };

export type Response = { "kind": "workspace", "data": WorkspaceInfo } | { "kind": "text", "data": TextFile } | { "kind": "toolchain", "data": ToolchainStatus } | { "kind": "ack" };

export type WorkspaceInfo = { name: string, 
/**
 * The main source file, relative to the project folder.
 */
mainFile: string, 
/**
 * The compiled PDF, relative to the build output folder.
 */
pdfFile: string, };

export type TextFile = { path: string, text: string, };

export type ToolchainStatus = { latexmk: ToolStatus, };

export type ToolStatus = { found: boolean, 
/**
 * The version it reported, if it ran and printed one.
 */
version: string | null, };

export type CoreError = { code: ErrorCode, 
/**
 * Human-readable detail. Never contains absolute paths from the user's machine.
 */
message: string, };

export type ErrorCode = "invalidRequest" | "payloadTooLarge" | "pathRejected" | "notFound" | "fileTooLarge" | "notText" | "notPdf" | "processRejected" | "processFailed" | "forbidden" | "io";

export type QaUiCommand = { "command": "state", "args": QaStateArgs } | { "command": "edit", "args": QaEditArgs } | { "command": "save", "args": QaSaveArgs } | { "command": "reload" };

export type QaStateArgs = { 
/**
 * Include the full text of every open file.
 */
text: boolean, };

export type QaEditArgs = { 
/**
 * A project-relative path, as for `file.readText`.
 */
path: string, 
/**
 * 1-based line number. One past the last line appends a line.
 */
line: number, 
/**
 * The new line, without a line break.
 */
text: string, };

export type QaSaveArgs = { 
/**
 * The file to save; `null` saves every open file with unsaved changes.
 */
path: string | null, };

export type QaReply = { id: number, state: QaState | null, error: CoreError | null, };

export type QaState = { 
/**
 * The workspace has loaded: the source is in the editor and the PDF has settled (its first
 * page is on screen, or it is missing or failed).
 */
ready: boolean, 
/**
 * The open project, once it has loaded.
 */
workspace: WorkspaceInfo | null, 
/**
 * Why the workspace could not be opened, if it couldn't.
 */
error: string | null, 
/**
 * The file shown in the editor.
 */
activeFile: string | null, openFiles: Array<QaOpenFile>, 
/**
 * Some open file has changes that are not saved.
 */
unsavedChanges: boolean, compile: QaCompile, 
/**
 * Compiler errors and warnings. Empty until the app can compile.
 */
diagnostics: Array<QaDiagnostic>, pdf: QaPdf, window: QaWindow, };

export type QaOpenFile = { path: string, 
/**
 * Lines in the editor's copy, including unsaved changes.
 */
lines: number, 
/**
 * The editor's copy differs from the file on disk as last read or saved.
 */
dirty: boolean, 
/**
 * The editor's text, when the state was asked for with `text`.
 */
text: string | null, };

export type QaCompile = { status: QaCompileStatus, };

export type QaCompileStatus = "notCompiled";

export type QaDiagnostic = { severity: QaSeverity, message: string, file: string | null, line: number | null, };

export type QaSeverity = "error" | "warning" | "info";

export type QaPdf = { status: QaPdfStatus, 
/**
 * The PDF, relative to the build output folder.
 */
file: string | null, 
/**
 * Page count; 0 until the PDF is open.
 */
pages: number, 
/**
 * The page at the top of the preview; 0 until the PDF is open.
 */
currentPage: number, 
/**
 * Why the PDF is missing or could not be shown.
 */
message: string | null, };

export type QaPdfStatus = "loading" | "ready" | "missing" | "error";

export type QaWindow = { 
/**
 * `document.visibilityState` is `visible`.
 */
visible: boolean, 
/**
 * An animation frame ran when the state was taken.
 */
rendering: boolean, };
