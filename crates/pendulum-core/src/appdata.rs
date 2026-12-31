//! Small JSON files in the app's data folder: machine-local state that never goes in a project.
//!
//! Every running app uses the same files. A file is always replaced whole, so a reader sees one
//! version or the next. [`update`] changes one under a lock, so that two apps changing it at the same
//! time both have their way; an app that dies halfway leaves the version before, and its lock goes
//! with it.

use crate::atomic;
use crate::error::{CoreError, ErrorCode};
use crate::locks;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::time::Duration;

/// How long to wait for another app to finish its change, which takes it a moment.
const TURN: Duration = Duration::from_secs(5);

/// Read a file. `None` when it is missing, damaged or in another format.
pub(crate) fn read<T: DeserializeOwned>(dir: &Path, file: &str) -> Option<T> {
    parse(&contents(&dir.join(file)).ok()??)
}

/// Replace a file with what `change` makes of it (`None` when it is missing, damaged or in another
/// format), while no other app changes it. `what` names it in the error.
pub(crate) fn update<T: DeserializeOwned + Serialize>(
    dir: &Path,
    file: &str,
    what: &str,
    change: impl FnOnce(Option<T>) -> T,
) -> Result<(), CoreError> {
    let failed = |why: &str| CoreError::new(ErrorCode::Io, format!("{what} could not be saved{why}"));
    let _turn = locks::hold_within(&dir.join(format!(".{file}.lock")), TURN)
        .map_err(|_| failed(": another Pendulum window is using it"))?;
    let path = dir.join(file);
    // A file that is there but can't be read now is not an empty one: writing would lose it.
    let current = contents(&path).map_err(|_| failed(""))?;
    let next = change(current.as_deref().and_then(parse));
    let text = serde_json::to_vec_pretty(&next).map_err(|_| failed(""))?;
    atomic::remove_leftovers(&path); // of apps that died: nobody else is writing it
    atomic::write(&path, &text).map_err(|_| failed(""))
}

fn parse<T: DeserializeOwned>(text: &[u8]) -> Option<T> {
    serde_json::from_slice(text).ok()
}

/// What a file holds, or `None` if there is none.
pub(crate) fn contents(path: &Path) -> io::Result<Option<Vec<u8>>> {
    let mut tries = 0;
    loop {
        match fs::read(path) {
            Ok(text) => return Ok(Some(text)),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            // Windows refuses to open a file in the moment another app is replacing it.
            Err(e) if cfg!(windows) && e.kind() == ErrorKind::PermissionDenied && tries < 40 => {
                tries += 1;
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(e) => return Err(e),
        }
    }
}
