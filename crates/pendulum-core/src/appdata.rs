//! Small JSON files in the app's data folder: machine-local state that never goes in a project.

use crate::atomic;
use crate::error::{CoreError, ErrorCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::path::Path;

/// Read a file. `None` when it is missing, damaged or in another format.
pub(crate) fn read<T: DeserializeOwned>(dir: &Path, file: &str) -> Option<T> {
    serde_json::from_slice(&fs::read(dir.join(file)).ok()?).ok()
}

/// Write a whole file, so that it is never left half-written. `what` names it in the error.
pub(crate) fn write<T: Serialize>(dir: &Path, file: &str, content: &T, what: &str) -> Result<(), CoreError> {
    let failed = || CoreError::new(ErrorCode::Io, format!("{what} could not be saved"));
    let text = serde_json::to_vec_pretty(content).map_err(|_| failed())?;
    atomic::write(&dir.join(file), &text).map_err(|_| failed())
}
