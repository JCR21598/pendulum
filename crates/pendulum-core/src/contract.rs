//! The typed command contract between the UI and the core.
//!
//! These Rust types are the source of truth. The TypeScript types in `src/platform/bindings.ts` and
//! the JSON Schema in `crates/pendulum-core/schema/contract.schema.json` are generated from them, and
//! a test fails when either is stale (`npm run contract` regenerates both).
//!
//! The contract does not know about Tauri: any transport that can carry JSON (and bytes for PDFs)
//! can call [`crate::dispatch::Core::handle_value`].
//!
//! Each time a project is opened, that opening gets a [`SessionId`] of its own. A request about the
//! open project comes with the session it is meant for, and is refused with `sessionEnded` once
//! another project (or the same one again) is open: a path means another file there.

use crate::diagnostics::Diagnostic;
use crate::error::CoreError;
use crate::files::MAX_TEXT_BYTES;
use crate::managed::{MAX_PACKAGES, ManagedTexStatus, TexPackage};
use crate::qa::QaReply;
use crate::recent::RecentProject;
use crate::recovery::{RecoveryEdit, RecoveryWrite, check_id};
use crate::scope::{EntryKind, StrandedEntry};
use crate::settings::{ProjectSettings, SettingsUpdate};
pub use crate::toolchain::ToolchainStatus;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

/// Largest accepted request, measured as serialized JSON.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// Largest accepted request for the commands that carry file contents (see [`parse_request`]):
/// a source file at the editor's limit, plus room for JSON escaping and the other fields.
pub const MAX_CONTENT_REQUEST_BYTES: usize = 2 * MAX_TEXT_BYTES as usize + MAX_REQUEST_BYTES;
/// Longest accepted project-relative path, in bytes.
pub const MAX_PATH_BYTES: usize = 1024;
/// Longest accepted absolute project folder path (recent projects), in bytes.
pub const MAX_LOCATION_BYTES: usize = 4096;
/// Limits for diagnostics reports, which only carry timings.
pub const MAX_DIAGNOSTIC_METRICS: usize = 64;
pub const MAX_DIAGNOSTIC_NAME_BYTES: usize = 64;

/// Names one opening of a project. Never used twice while the app runs, not even for the same folder.
pub type SessionId = u32;

/// A command from the UI. Serialized as `{ "command": "<name>", "args": { ... } }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
// Extra top-level keys are rejected in `parse_request` (ts-rs can't read `deny_unknown_fields` on
// a tagged enum); `schemars(deny_unknown_fields)` keeps the schema in step.
#[serde(tag = "command", content = "args")]
#[schemars(deny_unknown_fields)]
pub enum Request {
    /// Describe the open workspace: its session, name, main source file and compiled PDF. Asked
    /// without a session, it describes whichever project is open.
    #[serde(rename = "workspace.open")]
    WorkspaceOpen,
    /// Read a UTF-8 source file from the project folder. The reply names the file by its canonical
    /// path, which is the same for every alias of it (a link, or other letter case on some disks).
    #[serde(rename = "file.readText")]
    FileReadText(FileArgs),
    /// Read a compiled PDF from the build output folder. The reply is raw bytes.
    #[serde(rename = "file.readPdf")]
    FileReadPdf(FileArgs),
    /// Replace the contents of an existing UTF-8 source file in the project folder. Fails with
    /// `changedOnDisk` unless the file still is the `version` the text was edited from.
    #[serde(rename = "file.writeText")]
    FileWriteText(TextFile),
    /// Write text to a new file at the path or, if that is taken or its folder is gone, near it.
    /// Never replaces an existing entry. The reply says where it went.
    #[serde(rename = "file.writeCopy")]
    FileWriteCopy(CopyArgs),
    /// List one folder of the project (`""` for the project folder itself).
    #[serde(rename = "folder.list")]
    FolderList(FileArgs),
    /// Create an empty file. Never replaces an existing entry.
    #[serde(rename = "file.create")]
    FileCreate(FileArgs),
    /// Create an empty folder. Never replaces an existing entry.
    #[serde(rename = "folder.create")]
    FolderCreate(FileArgs),
    /// Rename or move a file or folder inside the project. Never replaces an existing entry.
    #[serde(rename = "entry.move")]
    EntryMove(MoveArgs),
    /// Move a file or folder to the operating system's Trash, from where it can be restored.
    #[serde(rename = "entry.trash")]
    EntryTrash(FileArgs),
    /// Put back an entry whose move to the Trash was interrupted, as `recovery.list` names it.
    /// Never replaces an existing entry. The reply says where it went.
    #[serde(rename = "entry.putBack")]
    EntryPutBack(IdArgs),
    /// List what an interrupted session left behind in this project: unsaved text, and entries on
    /// their way to the Trash. Entries the UI itself is keeping (`recovery.write`) are listed too.
    #[serde(rename = "recovery.list")]
    RecoveryList,
    /// Read the unsaved text of one entry; `version` is the one on disk it was edited from.
    #[serde(rename = "recovery.read")]
    RecoveryRead(IdArgs),
    /// Keep a file's unsaved text in the app's data folder until it is saved or discarded.
    #[serde(rename = "recovery.write")]
    RecoveryWrite(RecoveryWrite),
    /// Delete one entry of unsaved text. Needs no session: its id is all that names it, and the user
    /// may choose to lose the changes to a project by opening another one.
    #[serde(rename = "recovery.discard")]
    RecoveryDiscard(IdArgs),
    /// Ask the user for a project folder with the native folder picker, then open it.
    #[serde(rename = "project.choose")]
    ProjectChoose,
    /// List recently opened projects, most recent first.
    #[serde(rename = "project.recent")]
    ProjectRecent,
    /// Open a recent project. The path must be one `project.recent` lists.
    #[serde(rename = "project.openRecent")]
    ProjectOpenRecent(ProjectArgs),
    /// Own the project, so that it can be changed here, if no other running app does any more. Fails
    /// with `readOnly` if one still does. Files may have changed meanwhile: the UI reads them again.
    #[serde(rename = "project.claim")]
    ProjectClaim,
    /// Remove a project from the recent list. Its folder is left alone.
    #[serde(rename = "project.forgetRecent")]
    ProjectForgetRecent(ProjectArgs),
    /// Change the shared settings in `pendulum.json`.
    #[serde(rename = "project.updateSettings")]
    ProjectUpdateSettings(SettingsUpdate),
    /// Trust the open project's own build settings (its `.latexmkrc` and shell escape), or stop
    /// trusting them. Kept on this computer, not in the project. Builds stay in the sandbox.
    #[serde(rename = "project.setBuildTrust")]
    ProjectSetBuildTrust(TrustArgs),
    /// Say when files of the project change, as `files.changed` events ([`ProjectEvent`]), until the
    /// project is closed or this is asked again. The first one comes once it is watched.
    #[serde(rename = "project.watch")]
    ProjectWatch(TaskArgs),
    /// Find the local TeX installation (latexmk, engines, BibTeX, Biber, SyncTeX), probe each
    /// program's version without building anything, and check it against the project's settings.
    /// The reply only says that this started; how it goes comes as `toolchain.*` events
    /// ([`ProjectEvent`]). An earlier check that is still running is stopped.
    #[serde(rename = "toolchain.detect")]
    ToolchainDetect(TaskArgs),
    /// Compile the project's main file as it is on disk now, so unsaved changes are saved first. The reply
    /// only says that this started; how it goes comes as `build.*` events ([`ProjectEvent`]). An earlier
    /// build that is still running is stopped, and this one starts once that has ended. Fails with
    /// `forbidden` for an automatic build of a project the user doesn't trust.
    #[serde(rename = "build.start")]
    BuildStart(BuildArgs),
    /// Stop this build, if it is still under way. No event about it comes after the reply.
    #[serde(rename = "build.cancel")]
    BuildCancel(TaskArgs),
    /// Read the PDF a build made, as [`WorkspaceInfo`] or [`BuildReport`] names it. The reply is raw
    /// bytes. Fails with `notFound` once a newer build has replaced it.
    #[serde(rename = "build.readPdf")]
    BuildReadPdf(BuiltPdf),
    /// Read part of everything the last build had to say.
    #[serde(rename = "build.readLog")]
    BuildReadLog(LogArgs),
    /// Say how it is with the app's own TeX Live (see [`crate::managed`]). While it is being worked on, the
    /// UI asks again now and then. Neither this nor the other `tex.*` commands belong to a project.
    #[serde(rename = "tex.status")]
    TexStatus,
    /// Download and install TeX Live for this user, or replace the app's older one. The reply only says that
    /// this started. What an interrupted download left is used.
    #[serde(rename = "tex.install")]
    TexInstall,
    /// Find the packages that have files a build couldn't find ([`BuildReport`]). Nothing is downloaded.
    #[serde(rename = "tex.findPackages")]
    TexFindPackages(TexFilesArgs),
    /// Download packages and add them to the app's own TeX Live. The reply only says that this started.
    #[serde(rename = "tex.addPackages")]
    TexAddPackages(TexPackagesArgs),
    /// Stop installing or adding packages. The reply may come before it has stopped.
    #[serde(rename = "tex.cancel")]
    TexCancel,
    /// Delete the app's own TeX Live, and nothing else. The reply only says that this started.
    #[serde(rename = "tex.remove")]
    TexRemove,
    /// Take part in closing the app: the host asks the UI before it closes, so unsaved changes can
    /// be saved first. See [`CloseStep`].
    #[serde(rename = "app.close")]
    AppClose(CloseArgs),
    /// Report timings for measurement runs. Forbidden unless the app was started for measurement.
    #[serde(rename = "diagnostics.report")]
    DiagnosticsReport(DiagnosticsReport),
    /// Answer a QA command (see [`crate::qa`]). Forbidden unless the app is a QA build in QA mode.
    #[serde(rename = "qa.reply")]
    QaReply(Box<QaReply>),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FileArgs {
    /// A `/`-separated path relative to the scope's root, e.g. `sections/01/index.tex`.
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CopyArgs {
    /// Where the file should go, project-relative.
    pub path: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct IdArgs {
    /// An id from `recovery.list`.
    pub id: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MoveArgs {
    /// The entry to move, project-relative.
    pub from: String,
    /// Its new project-relative path: another name, another folder, or both.
    pub to: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ProjectArgs {
    /// A project folder's absolute path, exactly as `project.recent` lists it.
    pub path: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TrustArgs {
    pub trusted: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TaskArgs {
    /// The UI's number for this task, which its events carry: another one each time.
    pub task: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuildArgs {
    /// As in [`TaskArgs`].
    pub task: u32,
    pub trigger: BuildTrigger,
}

/// Why a build was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BuildTrigger {
    /// The user asked for it.
    Manual,
    /// The project was opened or changed. Only for projects the user trusts.
    Automatic,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LogArgs {
    /// The log that `offset` is in: `log` of the part before, or `null` for the first part.
    pub log: Option<u32>,
    /// Where to start: 0, or `next` of the part before.
    pub offset: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TexFilesArgs {
    /// Names without folders, e.g. `siunitx.sty`.
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TexPackagesArgs {
    /// Packages as `tex.findPackages` names them.
    pub packages: Vec<String>,
}

/// The PDF a build made. It never changes: a build that makes another one has another number.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct BuiltPdf {
    /// The build's number in this project. Later ones are higher.
    pub build: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CloseArgs {
    pub step: CloseStep,
}

/// The UI's side of closing the app. The host sends the page a `pendulum:close-requested` event
/// when the user quits or closes the window. Cancelling needs no answer: the app just stays open.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum CloseStep {
    /// The UI is listening: from now on, ask it before closing.
    Ready,
    /// The UI got the request and is dealing with it, however long the user takes to decide.
    Received,
    /// Nothing is left to save, or the user chose to lose it: close now.
    Confirm,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DiagnosticsReport {
    /// Short event name: starts with a lowercase letter, then ASCII letters, digits, `.`, `-`, `_`.
    pub event: String,
    /// Named measurements, in milliseconds unless the name says otherwise.
    pub metrics: BTreeMap<String, f64>,
}

/// A successful JSON reply. Serialized as `{ "kind": "<name>", "data": { ... } }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "kind", content = "data", rename_all = "camelCase")]
pub enum Response {
    Workspace(WorkspaceInfo),
    Text(TextFile),
    /// A file was written.
    Written(WrittenFile),
    Recovery(Recovery),
    Folder(FolderListing),
    RecentProjects(Vec<RecentProject>),
    BuildLog(BuildLog),
    ManagedTex(Box<ManagedTexStatus>),
    TexPackages(Vec<TexPackage>),
    /// The user closed the folder picker without choosing a folder.
    Cancelled,
    Ack,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInfo {
    /// This opening of the project, to send along with every request about it.
    pub session: SessionId,
    pub name: String,
    /// The project folder's absolute path as it was opened (as the recent list records it), to show
    /// the user where the project lives.
    pub location: String,
    /// The main source file, relative to the project folder; `null` when there is none to use.
    pub main_file: Option<String>,
    /// The name of the main file's PDF. Until a build has made one, it is read from where another program
    /// would have put it (`file.readPdf`), and need not exist.
    pub pdf_file: Option<String>,
    /// The last PDF Pendulum made of the main file, to read with `build.readPdf`.
    pub built_pdf: Option<BuiltPdf>,
    pub settings: ProjectSettings,
    /// Whether the user trusts this project's own build settings (see [`crate::trust`]).
    pub build_trusted: bool,
    /// Another running app owns the project, so nothing in it can be changed here: commands that would
    /// fail with `readOnly`. See `project.claim`.
    pub read_only: bool,
    /// Whether edits are saved by themselves. Not in the bundled sample, which is part of the app.
    pub autosave: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct FolderListing {
    /// The folder listed, project-relative (`""` for the project folder).
    pub path: String,
    /// Sorted by name.
    pub entries: Vec<FolderEntry>,
    /// The folder holds more entries than one listing returns.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
pub struct FolderEntry {
    pub name: String,
    /// Project-relative path.
    pub path: String,
    pub kind: EntryKind,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextFile {
    /// Project-relative. In a reply, the file's canonical path, which may differ from the one asked for.
    pub path: String,
    pub text: String,
    /// Names the contents on disk ([`crate::files::version_of`]): those read, or, in a write, those
    /// the text was edited from.
    pub version: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
pub struct WrittenFile {
    /// Project-relative.
    pub path: String,
    /// The version now on disk; `null` for an entry that was put back.
    pub version: Option<String>,
}

/// What an interrupted session left behind in a project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
pub struct Recovery {
    pub edits: Vec<RecoveryEdit>,
    pub stranded: Vec<StrandedEntry>,
}

/// What the core tells the UI about background work, unasked. It says which session the work belongs
/// to, and which task of it; none is sent once the session has ended or the task was replaced, but
/// one may still be on its way then, so the UI looks too.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
pub struct SessionEvent {
    pub session: SessionId,
    /// The number the UI gave the task when it started it.
    pub task: u32,
    pub event: ProjectEvent,
}

/// Serialized as `{ "kind": "<name>", "data": { ... } }`. Every task ends with exactly one event
/// that says how it went, unless it is cancelled. Watching only ends by itself when it fails.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "kind", content = "data")]
pub enum ProjectEvent {
    /// `toolchain.detect` is under way.
    #[serde(rename = "toolchain.progress")]
    ToolchainProgress(ToolchainProgress),
    /// `toolchain.detect` is done.
    #[serde(rename = "toolchain.detected")]
    ToolchainDetected(ToolchainStatus),
    /// `toolchain.detect` could not be done. A missing or broken installation is not a failure.
    #[serde(rename = "toolchain.failed")]
    ToolchainFailed(CoreError),
    /// `build.start` has begun: its turn has come.
    #[serde(rename = "build.started")]
    BuildStarted(BuildStart),
    /// `build.start` is done, whether or not the document could be compiled.
    #[serde(rename = "build.finished")]
    BuildFinished(BuildReport),
    /// `build.start` could not run the build, e.g. without a TeX installation.
    #[serde(rename = "build.failed")]
    BuildFailed(CoreError),
    /// Files may have changed. This says where to look, not what is there, and there may be nothing
    /// new: it comes for the app's own changes too, and may come late or more than once.
    #[serde(rename = "files.changed")]
    FilesChanged(ProjectChanges),
    /// `project.watch` ended, which it shouldn't. A folder that can't be watched is not a failure: it
    /// is looked at now and then instead.
    #[serde(rename = "files.watchFailed")]
    FilesWatchFailed(CoreError),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildStart {
    /// The main file, as the settings name it when the build starts.
    pub main_file: String,
}

/// How a build went.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct BuildReport {
    pub outcome: BuildOutcome,
    pub main_file: String,
    /// Why it failed, when no error among the `diagnostics` says so.
    pub message: Option<String>,
    pub diagnostics: Vec<Diagnostic>,
    /// The PDF it made, if it succeeded: the same as before if nothing in it changed.
    pub built: Option<BuiltPdf>,
    /// Files the document needs that the TeX installation doesn't have, as far as the log says so.
    pub missing_files: Vec<String>,
    pub elapsed_ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum BuildOutcome {
    Succeeded,
    /// The document has errors, or the build hit a limit other than time.
    Failed,
    TimedOut,
}

/// Part of a build's log.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
pub struct BuildLog {
    /// Which build's log it is. When that isn't the one asked for, a newer build has replaced it, and this
    /// is the first part of the new one.
    pub log: u32,
    pub text: String,
    /// The offset of the next part; `null` when this is the last one.
    pub next: Option<u32>,
}

/// Where to look for changes.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
pub struct ProjectChanges {
    /// Project-relative paths of files and folders that were created, changed, moved or removed. For a
    /// folder, all that is in it may have changed.
    pub paths: Vec<String>,
    /// Anything in the project may have changed; `paths` is empty.
    pub all: bool,
    /// The recent projects or the trusted ones may have changed.
    pub shared: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
pub struct ToolchainProgress {
    /// How many of the programs found have answered, or failed to.
    pub checked: u32,
    pub total: u32,
}

/// What a transport sends back: JSON, or raw bytes for binary payloads such as PDFs.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    Json(Response),
    Bytes(Vec<u8>),
}

/// Parse and validate a request from JSON text.
pub fn parse_request_str(text: &str) -> Result<Request, CoreError> {
    if text.len() > MAX_CONTENT_REQUEST_BYTES {
        return Err(too_large(MAX_CONTENT_REQUEST_BYTES));
    }
    let value: serde_json::Value =
        serde_json::from_str(text).map_err(|e| CoreError::invalid(format!("request is not JSON: {e}")))?;
    parse_request(value)
}

/// Parse and validate a request that a transport has already decoded as JSON.
///
/// Rejects anything that is not exactly one of the [`Request`] shapes (unknown commands, unknown or
/// missing fields, wrong types), then applies the limits serde can't express.
pub fn parse_request(value: serde_json::Value) -> Result<Request, CoreError> {
    let size = serde_json::to_vec(&value).map(|v| v.len()).unwrap_or(usize::MAX);
    let limit = match value.get("command").and_then(|c| c.as_str()) {
        Some("file.writeText" | "file.writeCopy" | "recovery.write" | "qa.reply") => MAX_CONTENT_REQUEST_BYTES,
        _ => MAX_REQUEST_BYTES,
    };
    if size > limit {
        return Err(too_large(limit));
    }
    match &value {
        serde_json::Value::Object(map) if map.keys().all(|k| k == "command" || k == "args") => {}
        serde_json::Value::Object(_) => {
            return Err(CoreError::invalid("request has fields other than command and args"));
        }
        _ => return Err(CoreError::invalid("request is not an object")),
    }
    let request: Request =
        serde_json::from_value(value).map_err(|e| CoreError::invalid(format!("malformed request: {e}")))?;
    request.validate()?;
    Ok(request)
}

fn too_large(limit: usize) -> CoreError {
    CoreError::new(crate::error::ErrorCode::PayloadTooLarge, format!("request is over {limit} bytes"))
}

fn check_path(path: &str) -> Result<(), CoreError> {
    if path.is_empty() {
        return Err(CoreError::invalid("path is empty"));
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(CoreError::invalid(format!("path is over {MAX_PATH_BYTES} bytes")));
    }
    Ok(())
}

fn check_text(path: &str, text: &str) -> Result<(), CoreError> {
    check_path(path)?;
    if text.len() as u64 > MAX_TEXT_BYTES {
        return Err(CoreError::new(
            crate::error::ErrorCode::FileTooLarge,
            format!("{path} is over the {MAX_TEXT_BYTES}-byte limit"),
        ));
    }
    Ok(())
}

/// Names of TeX packages or of files in them.
fn check_names(names: &[String]) -> Result<(), CoreError> {
    if names.is_empty() || names.len() > MAX_PACKAGES || names.iter().any(|name| name.is_empty() || name.len() > 255) {
        return Err(CoreError::invalid(format!("between 1 and {MAX_PACKAGES} names of at most 255 bytes are allowed")));
    }
    Ok(())
}

/// Versions are SHA-256 in hex.
fn check_version(version: &str) -> Result<(), CoreError> {
    if version.len() == 64 && version.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(CoreError::invalid("version is not one the core gave out"))
    }
}

impl Request {
    /// Whether this changes the project, or what is kept for it on this computer, and so is only for the
    /// app that owns it.
    pub fn needs_ownership(&self) -> bool {
        match self {
            Request::FileWriteText(_)
            | Request::FileWriteCopy(_)
            | Request::FileCreate(_)
            | Request::FolderCreate(_)
            | Request::EntryMove(_)
            | Request::EntryTrash(_)
            | Request::EntryPutBack(_)
            // Unsaved text that the owner is keeping is not a leftover to recover.
            | Request::RecoveryList
            | Request::RecoveryRead(_)
            | Request::RecoveryWrite(_)
            | Request::ProjectUpdateSettings(_)
            | Request::ProjectSetBuildTrust(_)
            | Request::BuildStart(_)
            | Request::BuildCancel(_) => true,
            Request::WorkspaceOpen
            | Request::FileReadText(_)
            | Request::FileReadPdf(_)
            | Request::FolderList(_)
            // Names no project, and an id the UI knows is of text it kept itself.
            | Request::RecoveryDiscard(_)
            | Request::ProjectChoose
            | Request::ProjectRecent
            | Request::ProjectOpenRecent(_)
            | Request::ProjectForgetRecent(_)
            | Request::ProjectClaim
            | Request::ProjectWatch(_)
            | Request::ToolchainDetect(_)
            | Request::BuildReadPdf(_)
            | Request::BuildReadLog(_)
            | Request::TexStatus
            | Request::TexInstall
            | Request::TexFindPackages(_)
            | Request::TexAddPackages(_)
            | Request::TexCancel
            | Request::TexRemove
            | Request::AppClose(_)
            | Request::DiagnosticsReport(_)
            | Request::QaReply(_) => false,
        }
    }

    fn validate(&self) -> Result<(), CoreError> {
        match self {
            Request::FileReadText(args)
            | Request::FileReadPdf(args)
            | Request::FileCreate(args)
            | Request::FolderCreate(args)
            | Request::EntryTrash(args) => check_path(&args.path),
            Request::FolderList(args) if args.path.is_empty() => Ok(()),
            Request::FolderList(args) => check_path(&args.path),
            Request::EntryMove(args) => check_path(&args.from).and_then(|()| check_path(&args.to)),
            Request::ProjectOpenRecent(args) | Request::ProjectForgetRecent(args) => {
                if args.path.is_empty() || args.path.len() > MAX_LOCATION_BYTES {
                    return Err(CoreError::invalid("project path is empty or too long"));
                }
                Ok(())
            }
            Request::ProjectUpdateSettings(update) => update.main_file.as_deref().map_or(Ok(()), check_path),
            Request::FileWriteText(file) => {
                check_text(&file.path, &file.text).and_then(|()| check_version(&file.version))
            }
            Request::FileWriteCopy(copy) => check_text(&copy.path, &copy.text),
            Request::RecoveryWrite(write) => check_id(&write.id)
                .and_then(|()| check_text(&write.path, &write.text))
                .and_then(|()| check_version(&write.version)),
            Request::RecoveryRead(args) | Request::RecoveryDiscard(args) => check_id(&args.id),
            Request::EntryPutBack(args) => check_path(&args.id),
            Request::TexFindPackages(args) => check_names(&args.files),
            Request::TexAddPackages(args) => check_names(&args.packages),
            Request::QaReply(reply) => reply.validate(),
            Request::DiagnosticsReport(report) => {
                if !is_metric_name(&report.event) {
                    return Err(CoreError::invalid("diagnostics event name is not allowed"));
                }
                if report.metrics.len() > MAX_DIAGNOSTIC_METRICS {
                    return Err(CoreError::invalid("too many diagnostics metrics"));
                }
                if !report.metrics.iter().all(|(k, v)| is_metric_name(k) && v.is_finite()) {
                    return Err(CoreError::invalid("diagnostics metric names or values are not allowed"));
                }
                Ok(())
            }
            Request::WorkspaceOpen
            | Request::ProjectWatch(_)
            | Request::ToolchainDetect(_)
            | Request::BuildStart(_)
            | Request::BuildCancel(_)
            | Request::BuildReadPdf(_)
            | Request::BuildReadLog(_)
            | Request::ProjectSetBuildTrust(_)
            | Request::ProjectChoose
            | Request::ProjectRecent
            | Request::ProjectClaim
            | Request::RecoveryList
            | Request::TexStatus
            | Request::TexInstall
            | Request::TexCancel
            | Request::TexRemove
            | Request::AppClose(_) => Ok(()),
        }
    }
}

/// `startup.readyMs`-style names: start with a lowercase letter, then ASCII letters, digits, `.-_`.
fn is_metric_name(name: &str) -> bool {
    name.len() <= MAX_DIAGNOSTIC_NAME_BYTES
        && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}
