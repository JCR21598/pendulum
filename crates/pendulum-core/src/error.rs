//! The one error type every command can return. It crosses the boundary as `{ code, message }`.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// Machine-readable reason a command failed. The UI branches on this, never on `message`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ErrorCode {
    /// The payload is not a known command with well-formed arguments.
    InvalidRequest,
    /// The serialized payload is over [`crate::contract::MAX_REQUEST_BYTES`].
    PayloadTooLarge,
    /// The path is not a plain project-relative path, or it resolves outside its scope.
    PathRejected,
    /// The path is well-formed but no file exists there.
    NotFound,
    /// The file is over the size limit for its kind.
    FileTooLarge,
    /// The file's contents are not the ones the editor last read or saved: something else wrote it.
    ChangedOnDisk,
    /// A file or folder already exists at the path a create or move would use.
    AlreadyExists,
    /// The operating system refused the operation, e.g. on a read-only folder.
    PermissionDenied,
    /// A new file or folder name can't be used on every platform (see [`crate::names`]).
    InvalidName,
    /// The file is not valid UTF-8 text.
    NotText,
    /// The file is not a PDF.
    NotPdf,
    /// The program or its arguments are not on the process allowlist.
    ProcessRejected,
    /// An allowlisted program could not be run to completion.
    ProcessFailed,
    /// Builds can't be isolated on this computer, so none are run (see [`crate::sandbox`]).
    IsolationUnavailable,
    /// The request is from a project session that has ended: a project was opened since, be it
    /// another one or the same one again. Nothing was done.
    SessionEnded,
    /// Another running app owns the project (see [`crate::ownership`]), so this one can't change it.
    ReadOnly,
    /// The command exists but is disabled in this session.
    Forbidden,
    /// An unexpected I/O failure.
    Io,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema, thiserror::Error)]
#[error("{code:?}: {message}")]
#[serde(deny_unknown_fields)]
pub struct CoreError {
    pub code: ErrorCode,
    /// Human-readable detail. Never contains absolute paths from the user's machine, except in
    /// `isolationUnavailable`, where the fix may be a command to run on the TeX folder.
    pub message: String,
}

impl CoreError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self { code, message: message.into() }
    }

    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::InvalidRequest, message)
    }

    pub fn path(message: impl Into<String>) -> Self {
        Self::new(ErrorCode::PathRejected, message)
    }
}
