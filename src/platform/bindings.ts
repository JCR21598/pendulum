// Generated from crates/pendulum-core by `npm run contract`. Do not edit by hand.

export type Request = { "command": "workspace.open" } | { "command": "file.readText", "args": FileArgs } | { "command": "file.readPdf", "args": FileArgs } | { "command": "toolchain.detect" } | { "command": "diagnostics.report", "args": DiagnosticsReport };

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
