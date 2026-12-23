//! Which running app may change a project. The first one to open a project owns it until it closes
//! it or dies; in any other one the project is read-only.
//!
//! An owner holds a lock on a file in the app's data folder, named after the project folder's
//! identity on disk rather than its path: a link to the folder, or another spelling of its path, is the
//! same project. The system lets go of the lock when the app ends, however it does, so an owner that
//! crashed is no owner any more. The lock files are empty and stay behind, one per project.

use crate::files::version_of;
use crate::locks::{self, Held};
use crate::scope::Scope;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// The folder for the lock files, inside the app's data folder.
const LOCKS_FOLDER: &str = "projects";

/// Owning a project, until the last copy of this is dropped.
pub(crate) type Ownership = Arc<Held>;

/// The projects this app owns.
#[derive(Debug)]
pub struct Owners {
    /// Where the lock files are.
    dir: PathBuf,
    /// A project that is opened again is claimed again before its earlier opening lets go of it.
    /// Locks don't tell an app's own from another's, so it has to know.
    held: Mutex<HashMap<String, Weak<Held>>>,
}

impl Owners {
    /// `app_data_dir` is shared by every running app.
    pub fn new(app_data_dir: impl Into<PathBuf>) -> Self {
        Self { dir: app_data_dir.into().join(LOCKS_FOLDER), held: Mutex::default() }
    }

    /// Own the project in `sources`, unless another running app does.
    ///
    /// Best effort: where files can't be locked, every app owns the project, as if it was the only
    /// one. Saves don't rely on this to keep what others wrote (see [`Scope::replace_version`]).
    pub(crate) fn claim(&self, sources: &Scope) -> Option<Ownership> {
        let name = lock_name(sources);
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.retain(|_, ownership| ownership.strong_count() > 0);
        if let Some(ownership) = held.get(&name).and_then(Weak::upgrade) {
            return Some(ownership);
        }
        let ownership = Arc::new(locks::try_hold(&self.dir.join(&name))?);
        held.insert(name, Arc::downgrade(&ownership));
        Some(ownership)
    }
}

fn lock_name(sources: &Scope) -> String {
    let project = match sources.identity() {
        Some((device, file)) => format!("{device}:{file}"),
        // A disk that doesn't number its files. The canonical path at least covers links.
        None => sources.root().to_string_lossy().into_owned(),
    };
    format!("{}.lock", &version_of(project.as_bytes())[..32])
}
