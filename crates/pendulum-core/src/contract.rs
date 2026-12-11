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
    /// Read a UTF-8 source file from the project folder.
    #[serde(rename = "file.readText")]
    FileReadText(FileArgs),
    /// Read a compiled PDF from the build output folder. The reply is raw bytes.
    #[serde(rename = "file.readPdf")]
    FileReadPdf(FileArgs),
    /// Replace the contents of an existing UTF-8 source file in the project folder.
    #[serde(rename = "file.writeText")]
    FileWriteText(TextFile),
    /// Check whether the LaTeX toolchain (latexmk) is installed.
    #[serde(rename = "toolchain.detect")]
    ToolchainDetect,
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
    Ack,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceInfo {
    pub name: String,
    /// The main source file, relative to the project folder.
    pub main_file: String,
    /// The compiled PDF, relative to the build output folder.
    pub pdf_file: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TextFile {
    pub path: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
pub struct ToolchainStatus {
    pub latexmk: ToolStatus,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
pub struct ToolStatus {
    pub found: bool,
    /// The version it reported, if it ran and printed one.
    pub version: Option<String>,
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
            Request::FileReadText(args) | Request::FileReadPdf(args) => check_path(&args.path),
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
            Request::WorkspaceOpen | Request::ToolchainDetect => Ok(()),
        }
    }
}

/// `startup.readyMs`-style names: start with a lowercase letter, then ASCII letters, digits, `.-_`.
fn is_metric_name(name: &str) -> bool {
    name.len() <= MAX_DIAGNOSTIC_NAME_BYTES
        && name.bytes().next().is_some_and(|b| b.is_ascii_lowercase())
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}
