// Generated from crates/pendulum-core by `npm run contract`. Do not edit by hand.

export type Request = { "command": "workspace.open" } | { "command": "file.readText", "args": FileArgs } | { "command": "file.readPdf", "args": FileArgs } | { "command": "file.writeText", "args": TextFile } | { "command": "file.writeCopy", "args": CopyArgs } | { "command": "folder.list", "args": FileArgs } | { "command": "file.create", "args": FileArgs } | { "command": "folder.create", "args": FileArgs } | { "command": "entry.move", "args": MoveArgs } | { "command": "entry.trash", "args": FileArgs } | { "command": "entry.putBack", "args": IdArgs } | { "command": "recovery.list" } | { "command": "recovery.read", "args": IdArgs } | { "command": "recovery.write", "args": RecoveryWrite } | { "command": "recovery.discard", "args": IdArgs } | { "command": "project.choose" } | { "command": "project.recent" } | { "command": "project.openRecent", "args": ProjectArgs } | { "command": "project.claim" } | { "command": "project.forgetRecent", "args": ProjectArgs } | { "command": "project.updateSettings", "args": SettingsUpdate } | { "command": "project.setBuildTrust", "args": TrustArgs } | { "command": "project.watch", "args": TaskArgs } | { "command": "toolchain.detect", "args": TaskArgs } | { "command": "build.start", "args": BuildArgs } | { "command": "build.cancel", "args": TaskArgs } | { "command": "build.readPdf", "args": BuiltPdf } | { "command": "build.readLog", "args": LogArgs } | { "command": "tex.status" } | { "command": "tex.install" } | { "command": "tex.findPackages", "args": TexFilesArgs } | { "command": "tex.addPackages", "args": TexPackagesArgs } | { "command": "tex.cancel" } | { "command": "tex.remove" } | { "command": "app.close", "args": CloseArgs } | { "command": "diagnostics.report", "args": DiagnosticsReport } | { "command": "qa.reply", "args": QaReply };

export type FileArgs = { 
/**
 * A `/`-separated path relative to the scope's root, e.g. `sections/01/index.tex`.
 */
path: string, };

export type CopyArgs = { 
/**
 * Where the file should go, project-relative.
 */
path: string, text: string, };

export type IdArgs = { 
/**
 * An id from `recovery.list`.
 */
id: string, };

export type RecoveryWrite = { 
/**
 * The entry to create or replace: 32 lowercase hex digits, chosen by the UI per open file.
 */
id: string, 
/**
 * The file's project-relative path.
 */
path: string, text: string, 
/**
 * The version of the file on disk that the text was edited from.
 */
version: string, };

export type MoveArgs = { 
/**
 * The entry to move, project-relative.
 */
from: string, 
/**
 * Its new project-relative path: another name, another folder, or both.
 */
to: string, };

export type ProjectArgs = { 
/**
 * A project folder's absolute path, exactly as `project.recent` lists it.
 */
path: string, };

export type TrustArgs = { trusted: boolean, };

export type TaskArgs = { 
/**
 * The UI's number for this task, which its events carry: another one each time.
 */
task: number, };

export type BuildArgs = { 
/**
 * As in [`TaskArgs`].
 */
task: number, trigger: BuildTrigger, };

export type BuildTrigger = "manual" | "automatic";

export type LogArgs = { 
/**
 * The log that `offset` is in: `log` of the part before, or `null` for the first part.
 */
log: number | null, 
/**
 * Where to start: 0, or `next` of the part before.
 */
offset: number, };

export type BuiltPdf = { 
/**
 * The build's number in this project. Later ones are higher.
 */
build: number, };

export type TexFilesArgs = { 
/**
 * Names without folders, e.g. `siunitx.sty`.
 */
files: Array<string>, };

export type TexPackagesArgs = { 
/**
 * Packages as `tex.findPackages` names them.
 */
packages: Array<string>, };

export type SettingsUpdate = { mainFile: string | null, engine: Engine | null, bibliography: Bibliography | null, };

export type CloseArgs = { step: CloseStep, };

export type CloseStep = "ready" | "received" | "confirm";

export type DiagnosticsReport = { 
/**
 * Short event name: starts with a lowercase letter, then ASCII letters, digits, `.`, `-`, `_`.
 */
event: string, 
/**
 * Named measurements, in milliseconds unless the name says otherwise.
 */
metrics: { [key in string]: number }, };

export type Response = { "kind": "workspace", "data": WorkspaceInfo } | { "kind": "text", "data": TextFile } | { "kind": "written", "data": WrittenFile } | { "kind": "recovery", "data": Recovery } | { "kind": "folder", "data": FolderListing } | { "kind": "recentProjects", "data": Array<RecentProject> } | { "kind": "buildLog", "data": BuildLog } | { "kind": "managedTex", "data": ManagedTexStatus } | { "kind": "texPackages", "data": Array<TexPackage> } | { "kind": "cancelled" } | { "kind": "ack" };

export type WorkspaceInfo = { 
/**
 * This opening of the project, to send along with every request about it.
 */
session: number, name: string, 
/**
 * The project folder's absolute path as it was opened (as the recent list records it), to show
 * the user where the project lives.
 */
location: string, 
/**
 * The main source file, relative to the project folder; `null` when there is none to use.
 */
mainFile: string | null, 
/**
 * The name of the main file's PDF. Until a build has made one, it is read from where another program
 * would have put it (`file.readPdf`), and need not exist.
 */
pdfFile: string | null, 
/**
 * The last PDF Pendulum made of the main file, to read with `build.readPdf`.
 */
builtPdf: BuiltPdf | null, settings: ProjectSettings, 
/**
 * Whether the user trusts this project's own build settings (see [`crate::trust`]).
 */
buildTrusted: boolean, 
/**
 * Another running app owns the project, so nothing in it can be changed here: commands that would
 * fail with `readOnly`. See `project.claim`.
 */
readOnly: boolean, 
/**
 * Whether edits are saved by themselves. Not in the bundled sample, which is part of the app.
 */
autosave: boolean, };

export type ProjectSettings = { 
/**
 * The document to compile, relative to the project folder. `null` when there is none to use.
 */
mainFile: string | null, engine: Engine, bibliography: Bibliography, 
/**
 * When the user has to choose the main file, the files found that could be it: several start a
 * document, or the project is too large to search in full. Empty otherwise.
 */
mainCandidates: Array<string>, 
/**
 * The canonical path of `pendulum.json`, as `file.readText` names it: elsewhere in the project
 * when it is a link.
 */
file: string, 
/**
 * Whether `pendulum.json` exists.
 */
hasFile: boolean, 
/**
 * Whether updates may write `pendulum.json`: false while it can't be read in full.
 */
writable: boolean, 
/**
 * Problems found while reading, each with what was used instead.
 */
issues: Array<SettingsIssue>, };

export type SettingsIssue = { 
/**
 * The setting concerned (`mainFile`, `engine`, ...), or `null` for the file as a whole.
 */
field: string | null, message: string, };

export type Engine = "pdflatex" | "xelatex" | "lualatex";

export type Bibliography = "auto" | "bibtex" | "biber" | "none";

export type FolderListing = { 
/**
 * The folder listed, project-relative (`""` for the project folder).
 */
path: string, 
/**
 * Sorted by name.
 */
entries: Array<FolderEntry>, 
/**
 * The folder holds more entries than one listing returns.
 */
truncated: boolean, };

export type FolderEntry = { name: string, 
/**
 * Project-relative path.
 */
path: string, kind: EntryKind, };

export type EntryKind = "file" | "folder" | "unavailable";

export type RecentProject = { 
/**
 * The folder's absolute path on this machine, as recorded when it was opened.
 */
path: string, name: string, 
/**
 * Whether the folder still exists.
 */
available: boolean, };

export type TextFile = { 
/**
 * Project-relative. In a reply, the file's canonical path, which may differ from the one asked for.
 */
path: string, text: string, 
/**
 * Names the contents on disk ([`crate::files::version_of`]): those read, or, in a write, those
 * the text was edited from.
 */
version: string, };

export type WrittenFile = { 
/**
 * Project-relative.
 */
path: string, 
/**
 * The version now on disk; `null` for an entry that was put back.
 */
version: string | null, };

export type Recovery = { edits: Array<RecoveryEdit>, stranded: Array<StrandedEntry>, };

export type RecoveryEdit = { id: string, path: string, 
/**
 * When the text was last kept, in Unix milliseconds.
 */
savedAt: number, disk: DiskState, 
/**
 * The version on disk now, if it is text.
 */
diskVersion: string | null, 
/**
 * When the file on disk was last written, in Unix milliseconds, if known.
 */
diskSavedAt: number | null, };

export type DiskState = "unchanged" | "changed" | "missing" | "unreadable";

export type StrandedEntry = { 
/**
 * Names the entry for [`Scope::put_back`].
 */
id: string, name: string, 
/**
 * Where it was, project-relative, if that was recorded.
 */
path: string | null, kind: EntryKind, };

export type ToolchainStatus = { 
/**
 * The installation the project's engine comes from (or, without it, the first tool whose
 * banner names one).
 */
distribution: Distribution | null, 
/**
 * Every program Pendulum uses, in a fixed order: latexmk, the engines, BibTeX, Biber, SyncTeX.
 */
tools: Array<ToolStatus>, 
/**
 * latexmk and at least one engine run, and that engine isn't from a release older than
 * Pendulum supports, so some project can be built.
 */
compatible: boolean, 
/**
 * Builds can run in the sandbox on this computer. When not, every build is refused, and
 * `issues` says which protection is missing.
 */
isolated: boolean, 
/**
 * It is the TeX Live that the app installed (see [`crate::managed`]).
 */
managed: boolean, 
/**
 * The app's own TeX Live would solve a problem here, so the UI offers to install it: there is no other
 * that this project can be built with.
 */
managedHelps: boolean, 
/**
 * What stops or limits building this project, most serious first.
 */
issues: Array<ToolchainIssue>, };

export type ToolStatus = { program: Program, state: ToolState, 
/**
 * Where it was found, for display.
 */
path: string | null, 
/**
 * The version it reported, if it ran and printed one.
 */
version: string | null, 
/**
 * Why it couldn't be used, when `state` is `failed`.
 */
problem: string | null, };

export type ToolState = "ready" | "failed" | "missing";

export type Program = "latexmk" | "pdflatex" | "xelatex" | "lualatex" | "bibtex" | "biber" | "synctex";

export type Distribution = { kind: DistributionKind, 
/**
 * The release as its banner gives it: `2026` for TeX Live, `24.1` for MiKTeX.
 */
version: string | null, 
/**
 * At least [`MIN_TEX_LIVE`] or [`MIN_MIKTEX`].
 */
supported: boolean, };

export type DistributionKind = "texLive" | "macTex" | "miktex";

export type ToolchainIssue = { severity: Severity, 
/**
 * The project setting it concerns (`engine`, `bibliography`), if changing it is one way out.
 */
setting: string | null, 
/**
 * The program it concerns, if any.
 */
program: Program | null, 
/**
 * What is wrong and what to do about it.
 */
message: string, };

export type Severity = "error" | "warning";

export type SessionEvent = { session: number, 
/**
 * The number the UI gave the task when it started it.
 */
task: number, event: ProjectEvent, };

export type ProjectEvent = { "kind": "toolchain.progress", "data": ToolchainProgress } | { "kind": "toolchain.detected", "data": ToolchainStatus } | { "kind": "toolchain.failed", "data": CoreError } | { "kind": "build.started", "data": BuildStart } | { "kind": "build.finished", "data": BuildReport } | { "kind": "build.failed", "data": CoreError } | { "kind": "files.changed", "data": ProjectChanges } | { "kind": "files.watchFailed", "data": CoreError };

export type ToolchainProgress = { 
/**
 * How many of the programs found have answered, or failed to.
 */
checked: number, total: number, };

export type BuildStart = { 
/**
 * The main file, as the settings name it when the build starts.
 */
mainFile: string, };

export type BuildReport = { outcome: BuildOutcome, mainFile: string, 
/**
 * Why it failed, when no error among the `diagnostics` says so.
 */
message: string | null, diagnostics: Array<Diagnostic>, 
/**
 * The PDF it made, if it succeeded: the same as before if nothing in it changed.
 */
built: BuiltPdf | null, 
/**
 * Files the document needs that the TeX installation doesn't have, as far as the log says so.
 */
missingFiles: Array<string>, elapsedMs: number, };

export type BuildOutcome = "succeeded" | "failed" | "timedOut";

export type Diagnostic = { severity: Severity, message: string, 
/**
 * The source file it is about, project-relative. `null` when that isn't known, or it isn't in the
 * project.
 */
file: string | null, 
/**
 * 1-based line in `file`.
 */
line: number | null, };

export type BuildLog = { 
/**
 * Which build's log it is. When that isn't the one asked for, a newer build has replaced it, and this
 * is the first part of the new one.
 */
log: number, text: string, 
/**
 * The offset of the next part; `null` when this is the last one.
 */
next: number | null, };

export type ProjectChanges = { 
/**
 * Project-relative paths of files and folders that were created, changed, moved or removed. For a
 * folder, all that is in it may have changed.
 */
paths: Array<string>, 
/**
 * Anything in the project may have changed; `paths` is empty.
 */
all: boolean, 
/**
 * The recent projects or the trusted ones may have changed.
 */
shared: boolean, };

export type ManagedTexStatus = { 
/**
 * Whether the app can install TeX Live on this kind of computer.
 */
available: boolean, 
/**
 * What installing it takes.
 */
offer: ManagedTexOffer, installed: ManagedTexInstallation | null, 
/**
 * What is being done right now.
 */
work: ManagedTexWork | null, 
/**
 * Another running app is working on it.
 */
busyElsewhere: boolean, 
/**
 * Why the last thing asked for wasn't done. `null` if it was, or was cancelled.
 */
problem: CoreError | null, 
/**
 * How the last thing asked for here ended.
 */
finished: ManagedTexFinished | null, };

export type ManagedTexFinished = { 
/**
 * The [`ManagedTexWork::id`] it had.
 */
id: number, outcome: ManagedTexOutcome, };

export type ManagedTexOutcome = "done" | "failed" | "cancelled";

export type ManagedTexOffer = { 
/**
 * The TeX Live release, such as `2025`.
 */
release: string, 
/**
 * About how much is downloaded.
 */
downloadBytes: number, 
/**
 * About how much space it takes once installed.
 */
diskBytes: number, 
/**
 * How much of an interrupted download is there already.
 */
keptBytes: number, };

export type ManagedTexInstallation = { release: string, 
/**
 * The folder it is in, to show.
 */
location: string, packages: number, diskBytes: number, 
/**
 * This version of the app comes with another release.
 */
outdated: boolean, 
/**
 * Some of its files are gone, so it has to be installed again.
 */
damaged: boolean, 
/**
 * Packages that were being added when that was interrupted. Adding them again finishes it.
 */
unfinished: Array<string>, };

export type ManagedTexWork = { 
/**
 * Tells it from everything else asked for while this app runs.
 */
id: number, kind: ManagedTexTask, step: ManagedTexStep, 
/**
 * Bytes downloaded, or packages installed. Zero of zero while that can't be told.
 */
done: number, total: number, 
/**
 * The packages being added.
 */
packages: Array<string>, 
/**
 * Whether it can be cancelled now. Not while an installation that is in use is being changed.
 */
cancellable: boolean, 
/**
 * It was cancelled and is about to stop.
 */
cancelling: boolean, };

export type ManagedTexTask = "install" | "addPackages" | "remove";

export type ManagedTexStep = "downloading" | "waiting" | "installing" | "finishing";

export type TexPackage = { name: string, 
/**
 * One line on what it is for.
 */
summary: string, 
/**
 * Which of the files asked for it has.
 */
files: Array<string>, 
/**
 * Its download, with what else it needs.
 */
downloadBytes: number, };

export type CoreError = { code: ErrorCode, 
/**
 * Human-readable detail. Never contains absolute paths from the user's machine, except in
 * `isolationUnavailable`, where the fix may be a command to run on the TeX folder.
 */
message: string, };

export type ErrorCode = "invalidRequest" | "payloadTooLarge" | "pathRejected" | "notFound" | "fileTooLarge" | "changedOnDisk" | "alreadyExists" | "permissionDenied" | "invalidName" | "notText" | "notPdf" | "processRejected" | "processFailed" | "isolationUnavailable" | "sessionEnded" | "readOnly" | "forbidden" | "io";

export type QaUiCommand = { "command": "state", "args": QaStateArgs } | { "command": "edit", "args": QaEditArgs } | { "command": "save", "args": QaSaveArgs } | { "command": "recover", "args": QaRecoverArgs } | { "command": "compile", "args": QaCompileArgs } | { "command": "cancelCompile" } | { "command": "reload" };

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

export type QaRecoverArgs = { 
/**
 * An id from the state's `recovery`.
 */
id: string, action: QaRecoverAction, };

export type QaRecoverAction = "restore" | "keepBoth" | "discard";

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
unsavedChanges: boolean, 
/**
 * What the recovery dialog offers.
 */
recovery: Recovery, toolchain: QaToolchain, compile: QaCompile, 
/**
 * Errors and warnings of the last build that ended by itself.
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
 * Something else wrote or removed the file on disk, so saving waits for the user to choose.
 */
conflict: boolean, 
/**
 * The editor's text, when the state was asked for with `text`.
 */
text: string | null, };

export type QaToolchain = { status: QaToolchainStatus, };

export type QaToolchainStatus = "checking" | "checked" | "failed";

export type QaCompileArgs = { 
/**
 * Answer once this build has ended and its PDF is on screen. `compile` and `diagnostics` in the
 * state are then about this build, also when another one has taken its place.
 */
wait: boolean, };

export type QaCompile = { status: QaCompileStatus, 
/**
 * Why it didn't work out.
 */
message: string | null, };

export type QaCompileStatus = "notCompiled" | "building" | "succeeded" | "failed" | "timedOut" | "cancelled" | "superseded" | "notRun";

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
