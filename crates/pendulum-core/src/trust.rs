//! Which projects may use their own build settings.
//!
//! Trusting a project lets its `.latexmkrc` run and lets TeX start other programs (shell escape).
//! It changes nothing about the operating-system sandbox, which every build runs in (see
//! [`crate::sandbox`]).
//!
//! Trust is this user's decision on this computer. It is kept in the app's data folder and never
//! read from the project, which could otherwise trust itself.

use crate::appdata;
use crate::error::CoreError;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub const TRUST_FILE: &str = "trusted-projects.json";
const TRUST_VERSION: u64 = 1;

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    version: u64,
    /// Real folder paths, with links resolved.
    projects: Vec<String>,
}

/// The trusted-projects file in an app data folder, which every running app reads and changes.
#[derive(Debug, Clone)]
pub struct TrustStore {
    dir: PathBuf,
}

impl TrustStore {
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn new(app_data_dir: impl Into<PathBuf>) -> Self {
        Self { dir: app_data_dir.into() }
    }

    /// Whether the user trusted the folder that is really at `project`. Anything unreadable means no.
    pub fn is_trusted(&self, project: &Path) -> bool {
        real_path(project).is_some_and(|path| self.read().contains(&path))
    }

    pub fn set(&self, project: &Path, trusted: bool) -> Result<(), CoreError> {
        let path = real_path(project)
            .ok_or_else(|| CoreError::path("the project folder is missing or its path isn't valid text"))?;
        appdata::update(&self.dir, TRUST_FILE, "the build trust choice", |stored| {
            let mut projects = projects(stored);
            projects.retain(|p| *p != path);
            if trusted {
                projects.push(path);
            }
            Stored { version: TRUST_VERSION, projects }
        })
    }

    fn read(&self) -> Vec<String> {
        projects(appdata::read(&self.dir, TRUST_FILE))
    }
}

fn projects(stored: Option<Stored>) -> Vec<String> {
    stored.filter(|stored| stored.version == TRUST_VERSION).map(|stored| stored.projects).unwrap_or_default()
}

/// Trust follows the folder, not a link to it: pointing a trusted link elsewhere trusts nothing new.
fn real_path(project: &Path) -> Option<String> {
    project.canonicalize().ok()?.to_str().map(str::to_string)
}
