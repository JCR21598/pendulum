//! Small JSON files in the app's data folder: machine-local state that never goes in a project.

use crate::error::{CoreError, ErrorCode};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::io::Write;
use std::path::Path;

/// Read a file. `None` when it is missing, damaged or in another format.
pub(crate) fn read<T: DeserializeOwned>(dir: &Path, file: &str) -> Option<T> {
    serde_json::from_slice(&fs::read(dir.join(file)).ok()?).ok()
}

/// Write a whole file through a temporary one, so it is never left half-written. `what` names it in
/// the error.
pub(crate) fn write<T: Serialize>(dir: &Path, file: &str, content: &T, what: &str) -> Result<(), CoreError> {
    let failed = || CoreError::new(ErrorCode::Io, format!("{what} could not be saved"));
    fs::create_dir_all(dir).map_err(|_| failed())?;
    let text = serde_json::to_vec_pretty(content).map_err(|_| failed())?;
    let temp = dir.join(format!(".{file}.{}.tmp", std::process::id()));
    let written = fs::File::create(&temp)
        .and_then(|mut f| f.write_all(&text).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&temp, dir.join(file)));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written.map_err(|_| failed())
}
