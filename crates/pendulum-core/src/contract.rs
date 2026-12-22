//! The typed command contract between the UI and the core.
//!
//! These Rust types are the source of truth. The TypeScript types in `src/platform/bindings.ts` and
//! the JSON Schema in `crates/pendulum-core/schema/contract.schema.json` are generated from them, and
//! a test fails when either is stale (`npm run contract` regenerates both).
//!
//! The contract does not know about Tauri: any transport that can carry JSON (and bytes for PDFs)
//! can call [`crate::dispatch::Core::handle_value`].

use crate::error::CoreError;
use crate::files::MAX_TEXT_BYTES;
use crate::qa::QaReply;
use crate::recent::RecentProject;
use crate::scope::EntryKind;
use crate::settings::{ProjectSettings, SettingsUpdate};
pub use crate::toolchain::ToolchainStatus;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use ts_rs::TS;

/// Largest accepted request, measured as serialized JSON.
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
/// Largest accepted request for the commands that carry file contents (`file.writeText`, `qa.reply`):
/// a source file at the editor's limit, plus room for JSON escaping and the other fields.
pub const MAX_CONTENT_REQUEST_BYTES: usize = 2 * MAX_TEXT_BYTES as usize + MAX_REQUEST_BYTES;
/// Longest accepted project-relative path, in bytes.
pub const MAX_PATH_BYTES: usize = 1024;
/// Longest accepted absolute project folder path (recent projects), in bytes.
pub const MAX_LOCATION_BYTES: usize = 4096;
/// Limits for diagnostics reports, which only carry timings.
pub const MAX_DIAGNOSTIC_METRICS: usize = 64;
pub const MAX_DIAGNOSTIC_NAME_BYTES: usize = 64;

/// A command from the UI. Serialized as `{ "command": "<name>", "args": { ... } }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
// Extra top-level keys are rejected in `parse_request` (ts-rs can't read `deny_unknown_fields` on
// a tagged enum); `schemars(deny_unknown_fields)` keeps the schema in step.
#[serde(tag = "command", content = "args")]
#[schemars(deny_unknown_fields)]
pub enum Request {
    /// Describe the open workspace: its name, main source file and compiled PDF.
    #[serde(rename = "workspace.open")]
    WorkspaceOpen,
    /// Read a UTF-8 source file from the project folder. The reply names the file by its canonical
    /// path, which is the same for every alias of it (a link, or other letter case on some disks).
    #[serde(rename = "file.readText")]
    FileReadText(FileArgs),
    /// Read a compiled PDF from the build output folder. The reply is raw bytes.
    #[serde(rename = "file.readPdf")]
    FileReadPdf(FileArgs),
    /// Replace the contents of an existing UTF-8 source file in the project folder.
    #[serde(rename = "file.writeText")]
    FileWriteText(TextFile),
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
    /// Ask the user for a project folder with the native folder picker, then open it.
    #[serde(rename = "project.choose")]
    ProjectChoose,
    /// List recently opened projects, most recent first.
    #[serde(rename = "project.recent")]
    ProjectRecent,
    /// Open a recent project. The path must be one `project.recent` lists.
    #[serde(rename = "project.openRecent")]
    ProjectOpenRecent(ProjectArgs),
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
    /// Find the local TeX installation (latexmk, engines, BibTeX, Biber, SyncTeX), probe each
    /// program's version without building anything, and check it against the project's settings.
    #[serde(rename = "toolchain.detect")]
    ToolchainDetect,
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
    Toolchain(ToolchainStatus),
    Folder(FolderListing),
    RecentProjects(Vec<RecentProject>),
    /// The user closed the folder picker without choosing a folder.
    Cancelled,
    Ack,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInfo {
    pub name: String,
    /// The project folder's absolute path as it was opened (as the recent list records it), to show
    /// the user where the project lives.
    pub location: String,
    /// The main source file, relative to the project folder; `null` when there is none to use.
    pub main_file: Option<String>,
    /// The compiled PDF for the main file, relative to the build output folder.
    pub pdf_file: Option<String>,
    pub settings: ProjectSettings,
    /// Whether the user trusts this project's own build settings (see [`crate::trust`]).
    pub build_trusted: bool,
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
        Some("file.writeText" | "qa.reply") => MAX_CONTENT_REQUEST_BYTES,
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

impl Request {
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
                check_path(&file.path)?;
                if file.text.len() as u64 > MAX_TEXT_BYTES {
                    return Err(CoreError::new(
                        crate::error::ErrorCode::FileTooLarge,
                        format!("{} is over the {MAX_TEXT_BYTES}-byte limit", file.path),
                    ));
                }
                Ok(())
            }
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
            | Request::ToolchainDetect
            | Request::ProjectSetBuildTrust(_)
            | Request::ProjectChoose
            | Request::ProjectRecent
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
