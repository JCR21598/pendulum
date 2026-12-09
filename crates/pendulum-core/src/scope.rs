//! Path confinement. A [`Scope`] is a folder the UI may read from; every path the UI sends is a
//! plain `/`-separated relative path that must resolve, after following symlinks, inside it.

use crate::error::{CoreError, ErrorCode};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Scope {
    root: PathBuf,
}

impl Scope {
    /// Create a scope rooted at an existing folder.
    pub fn new(root: impl AsRef<Path>) -> Result<Self, CoreError> {
        let root = root
            .as_ref()
            .canonicalize()
            .map_err(|_| CoreError::new(ErrorCode::NotFound, "scope root does not exist"))?;
        if !root.is_dir() {
            return Err(CoreError::new(ErrorCode::NotFound, "scope root is not a folder"));
        }
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve a project-relative path to an existing file inside the scope.
    ///
    /// Rejected forms: absolute or drive-relative paths, `\` separators, `:` (drive letters and
    /// NTFS streams), `~`, `.`/`..`/empty segments, control characters, and any `.git` segment.
    /// The final check runs on the canonical path, so symlinks can't lead outside the root.
    pub fn resolve(&self, rel: &str) -> Result<PathBuf, CoreError> {
        let segments = check_relative(rel)?;
        let joined = segments.iter().fold(self.root.clone(), |p, s| p.join(s));
        let resolved = joined.canonicalize().map_err(|e| match e.kind() {
            ErrorKind::NotFound => CoreError::new(ErrorCode::NotFound, format!("{rel} does not exist")),
            _ => CoreError::new(ErrorCode::Io, format!("{rel} could not be resolved")),
        })?;
        if !resolved.starts_with(&self.root) {
            return Err(CoreError::path(format!("{rel} resolves outside the allowed folder")));
        }
        if !resolved.is_file() {
            return Err(CoreError::new(ErrorCode::NotFound, format!("{rel} is not a file")));
        }
        Ok(resolved)
    }
}

fn check_relative(rel: &str) -> Result<Vec<&str>, CoreError> {
    if rel.is_empty() {
        return Err(CoreError::path("path is empty"));
    }
    if rel.len() > crate::contract::MAX_PATH_BYTES {
        return Err(CoreError::path("path is too long"));
    }
    if rel.chars().any(|c| c.is_control()) {
        return Err(CoreError::path("path contains control characters"));
    }
    if rel.contains('\\') || rel.contains(':') {
        return Err(CoreError::path(format!("{rel} is not a plain relative path")));
    }
    if rel.starts_with('/') || rel.starts_with('~') {
        return Err(CoreError::path(format!("{rel} is not a relative path")));
    }
    let segments: Vec<&str> = rel.split('/').collect();
    for segment in &segments {
        if segment.is_empty() || *segment == "." || *segment == ".." {
            return Err(CoreError::path(format!("{rel} has an empty, `.` or `..` segment")));
        }
        if segment.eq_ignore_ascii_case(".git") {
            return Err(CoreError::path(format!("{rel} is inside a Git folder")));
        }
    }
    Ok(segments)
}
