//! Recently opened projects: machine-local metadata kept in the app's data folder, never in the
//! project. Each entry records the folder the user picked, so reopening it opens that same folder.
//!
//! The UI can only reopen folders listed here: a path it sends must match an entry exactly, so it
//! can't open a folder the user never picked.

use crate::error::{CoreError, ErrorCode};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use ts_rs::TS;

pub const RECENT_FILE: &str = "recent-projects.json";
const RECENT_VERSION: u64 = 1;
/// Most projects remembered; older ones drop off.
pub const MAX_RECENT: usize = 10;

/// A recent project as the UI sees it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecentProject {
    /// The folder's absolute path on this machine, as recorded when it was opened.
    pub path: String,
    pub name: String,
    /// Whether the folder still exists.
    pub available: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    version: u64,
    projects: Vec<StoredProject>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredProject {
    path: String,
    name: String,
    /// Unix time in milliseconds.
    opened_at: u64,
}

/// The recent-projects file in an app data folder.
#[derive(Debug, Clone)]
pub struct RecentStore {
    dir: PathBuf,
}

impl RecentStore {
    pub fn new(app_data_dir: impl Into<PathBuf>) -> Self {
        Self { dir: app_data_dir.into() }
    }

    /// Most recent first. A missing or unreadable file reads as an empty list.
    pub fn list(&self) -> Vec<RecentProject> {
        self.read()
            .into_iter()
            .map(|p| RecentProject { available: Path::new(&p.path).is_dir(), path: p.path, name: p.name })
            .collect()
    }

    /// Whether `path` is listed, exactly as recorded.
    pub fn contains(&self, path: &str) -> bool {
        self.read().iter().any(|p| p.path == path)
    }

    /// Put a project at the top of the list.
    pub fn record(&self, path: &Path, name: &str) -> Result<(), CoreError> {
        let Some(path) = path.to_str() else {
            return Ok(()); // can't be sent back as text, so it couldn't be reopened from the list
        };
        let mut projects = self.read();
        projects.retain(|p| p.path != path);
        let opened_at = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
        projects.insert(0, StoredProject { path: path.to_string(), name: name.to_string(), opened_at });
        projects.truncate(MAX_RECENT);
        self.write(projects)
    }

    /// Remove a project from the list. Its folder is left alone.
    pub fn forget(&self, path: &str) -> Result<(), CoreError> {
        let mut projects = self.read();
        projects.retain(|p| p.path != path);
        self.write(projects)
    }

    fn file(&self) -> PathBuf {
        self.dir.join(RECENT_FILE)
    }

    fn read(&self) -> Vec<StoredProject> {
        // A damaged or newer file is replaced on the next write: it only holds shortcuts.
        fs::read(self.file())
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Stored>(&bytes).ok())
            .filter(|stored| stored.version == RECENT_VERSION)
            .map(|stored| stored.projects)
            .unwrap_or_default()
    }

    /// Write the whole list through a temporary file, so it is never left half-written.
    fn write(&self, projects: Vec<StoredProject>) -> Result<(), CoreError> {
        let io = |_| CoreError::new(ErrorCode::Io, "the recent projects list could not be saved");
        fs::create_dir_all(&self.dir).map_err(io)?;
        let stored = Stored { version: RECENT_VERSION, projects };
        let text = serde_json::to_vec_pretty(&stored)
            .map_err(|_| CoreError::new(ErrorCode::Io, "recent projects did not serialize"))?;
        let temp = self.dir.join(format!(".{RECENT_FILE}.{}.tmp", std::process::id()));
        let written = fs::File::create(&temp)
            .and_then(|mut f| f.write_all(&text).and_then(|()| f.sync_all()))
            .and_then(|()| fs::rename(&temp, self.file()));
        if written.is_err() {
            let _ = fs::remove_file(&temp);
        }
        written.map_err(io)
    }
}
