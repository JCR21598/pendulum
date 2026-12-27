//! QA mode's share of the contract: the commands a QA build's host forwards to the UI, and the
//! state the UI reports back through the `qa.reply` request.
//!
//! The QA control server itself lives in the desktop host and is compiled only into QA builds
//! (`npm run qa`). Without it nothing sends [`QaUiCommand`]s, and the core rejects `qa.reply` as
//! forbidden because no reply sink is installed (see [`crate::dispatch::Core::with_qa`]).

use crate::contract::{Recovery, WorkspaceInfo};
use crate::error::CoreError;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// A command the host asks the UI to run. Serialized as `{ "command": "<name>", "args": { ... } }`.
/// The UI answers each one with a [`QaReply`] carrying the same id.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(tag = "command", content = "args", rename_all = "camelCase")]
pub enum QaUiCommand {
    /// Report the current state.
    State(QaStateArgs),
    /// Replace one line of a source file in the editor, opening the file first if needed.
    Edit(QaEditArgs),
    /// Save a file, or every file with unsaved changes.
    Save(QaSaveArgs),
    /// Settle one thing an interrupted session left behind, as the recovery dialog does.
    Recover(QaRecoverArgs),
    /// Compile the project, as the Compile button does.
    Compile(QaCompileArgs),
    /// Stop the build under way, as the Cancel button does.
    CancelCompile,
    /// Show in the preview what is on a line of a source file, which is opened with the cursor there. As
    /// the user does it. Fails with `notFound` if the PDF doesn't show anything of that file.
    ShowInPdf(QaLineArgs),
    /// Put the editor's cursor on the source of what is at a place in the PDF, as a double-click there does.
    /// Fails with `notFound` if that doesn't come from a file of the project.
    ShowInSource(QaPointArgs),
    /// Turn to a page of the preview, zoom it, or both. Answers once the pages in view are drawn.
    Preview(QaPreviewArgs),
    /// Load the workspace again from the core, dropping unsaved changes, and answer once it is
    /// ready. The host sends this after switching the core to another project.
    Reload,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QaStateArgs {
    /// Include the full text of every open file, and what the page at the top of the preview shows.
    pub text: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QaLineArgs {
    /// A project-relative path, as for `file.readText`.
    pub path: String,
    /// 1-based line number.
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QaPointArgs {
    /// 1-based.
    pub page: u32,
    /// In points (1/72 inch) from the top left corner of the page.
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QaPreviewArgs {
    /// The page to put at the top, 1-based; `null` stays where it is.
    pub page: Option<u32>,
    /// The scale, where 1 is one CSS pixel per point; `null` leaves it, and 0 fits the page's width.
    pub zoom: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QaEditArgs {
    /// A project-relative path, as for `file.readText`.
    pub path: String,
    /// 1-based line number. One past the last line appends a line.
    pub line: u32,
    /// The new line, without a line break.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QaSaveArgs {
    /// The file to save; `null` saves every open file with unsaved changes.
    pub path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QaCompileArgs {
    /// Answer once this build has ended and the pages of its PDF that are in view are drawn. `compile` and
    /// `diagnostics` in the state are then about this build, also when another one has taken its place. If
    /// that one's PDF is shown before this one's could be, `compile` is `superseded`.
    pub wait: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QaRecoverArgs {
    /// An id from the state's `recovery`.
    pub id: String,
    pub action: QaRecoverAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum QaRecoverAction {
    /// Open unsaved text in the editor, or put back an entry that was on its way to the Trash.
    Restore,
    /// Write unsaved text to a new file and leave the one on disk alone.
    KeepBoth,
    /// Delete unsaved text.
    Discard,
}

/// The UI's answer to one [`QaUiCommand`]: the state after running it, or why it failed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct QaReply {
    pub id: u32,
    pub state: Option<QaState>,
    pub error: Option<CoreError>,
}

impl QaReply {
    pub(crate) fn validate(&self) -> Result<(), CoreError> {
        match (&self.state, &self.error) {
            (Some(_), None) | (None, Some(_)) => Ok(()),
            _ => Err(CoreError::invalid("a QA reply carries either a state or an error")),
        }
    }
}

/// What the app is showing, as JSON for automated checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaState {
    /// The workspace has loaded: the source is in the editor and the PDF has settled (the pages in view
    /// are drawn, or it is missing or failed).
    pub ready: bool,
    /// The open project, once it has loaded.
    pub workspace: Option<WorkspaceInfo>,
    /// Why the workspace could not be opened, if it couldn't.
    pub error: Option<String>,
    /// The file shown in the editor.
    pub active_file: Option<String>,
    /// The 1-based line the cursor is on in that file.
    pub active_line: Option<u32>,
    pub open_files: Vec<QaOpenFile>,
    /// Some open file has changes that are not saved.
    pub unsaved_changes: bool,
    /// What the recovery dialog offers.
    pub recovery: Recovery,
    pub toolchain: QaToolchain,
    pub compile: QaCompile,
    /// Errors and warnings of the last build that ended by itself.
    pub diagnostics: Vec<QaDiagnostic>,
    pub pdf: QaPdf,
    pub window: QaWindow,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaOpenFile {
    pub path: String,
    /// Lines in the editor's copy, including unsaved changes.
    pub lines: u32,
    /// The editor's copy differs from the file on disk as last read or saved.
    pub dirty: bool,
    /// Something else wrote or removed the file on disk, so saving waits for the user to choose.
    pub conflict: bool,
    /// The editor's text, when the state was asked for with `text`.
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaToolchain {
    pub status: QaToolchainStatus,
}

/// The search for LaTeX that runs in the background for the open project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum QaToolchainStatus {
    Checking,
    /// The search has finished, whether or not it found every program.
    Checked,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaCompile {
    pub status: QaCompileStatus,
    /// Why it didn't work out.
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum QaCompileStatus {
    /// Nothing has been compiled since the project was opened.
    NotCompiled,
    /// Saving files for a build, or building.
    Building,
    Succeeded,
    Failed,
    /// Stopped because it took too long.
    TimedOut,
    Cancelled,
    /// Stopped because a newer build took its place. Only a `compile` that waited is told this.
    Superseded,
    /// The build could not run: a file couldn't be saved, say, or LaTeX isn't installed.
    NotRun,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaDiagnostic {
    pub severity: QaSeverity,
    pub message: String,
    pub file: Option<String>,
    pub line: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum QaSeverity {
    Error,
    Warning,
    Info,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaPdf {
    /// About the PDF that should be on screen now. After an error the one before it can still be there.
    pub status: QaPdfStatus,
    /// The number of the build that made the PDF on screen; `null` without one, or if it came with the project.
    pub build: Option<u32>,
    /// The PDF, relative to the build output folder.
    pub file: Option<String>,
    /// Page count; 0 until the PDF is open.
    pub pages: u32,
    /// The page at the top of the preview; 0 until the PDF is open.
    pub current_page: u32,
    /// The preview's scale, where 1 is one CSS pixel per point; 0 until the PDF is open.
    pub zoom: f64,
    /// The place in the PDF that was shown last for a source line.
    pub mark: Option<QaMark>,
    /// What the page at the top shows, when the state was asked for with `text`.
    pub shown: Option<QaShownPage>,
    /// Why the PDF is missing or could not be shown.
    pub message: Option<String>,
}

/// A place that is marked in the preview, in points from the top left corner of the page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaMark {
    pub page: u32,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// It is in the part of the PDF that is on screen, at least partly.
    pub in_view: bool,
}

/// What can be read off a page in the preview.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaShownPage {
    pub text: String,
    /// The share of its pixels, as drawn, that aren't white; 0 while it isn't drawn.
    pub ink: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum QaPdfStatus {
    Loading,
    Ready,
    Missing,
    Error,
}

/// Whether the web view is drawing. Web views stop drawing in windows that are hidden or fully
/// covered, and on a locked screen; checks that need pixels can't pass then.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct QaWindow {
    /// `document.visibilityState` is `visible`.
    pub visible: bool,
    /// An animation frame ran when the state was taken.
    pub rendering: bool,
}
