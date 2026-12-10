//! Path confinement. A [`Scope`] is a folder the UI may read from; every path the UI sends is a
//! plain `/`-separated relative path that must resolve, after following symlinks, inside it.

use crate::error::{CoreError, ErrorCode};
use cap_std::ambient_authority;
use cap_std::fs::Dir;
use std::fs::File;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

#[derive(Debug)]
pub struct Scope {
    root: PathBuf,
    /// Handle on the root, so opens are confined to it even if the tree changes after a check.
    dir: Dir,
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
        let dir = Dir::open_ambient_dir(&root, ambient_authority())
            .map_err(|_| CoreError::new(ErrorCode::Io, "scope root could not be opened"))?;
        Ok(Self { root, dir })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve a project-relative path to an existing file inside the scope.
    ///
    /// Rejected forms: absolute or drive-relative paths, `\` separators, `:` (drive letters and
    /// NTFS streams), `~`, `.`/`..`/empty segments, control characters, and any `.git` segment.
    /// The containment and `.git` checks run again on the canonical path, so symlinks can't lead
    /// outside the root or into a Git folder.
    pub fn resolve(&self, rel: &str) -> Result<PathBuf, CoreError> {
        let segments = check_relative(rel)?;
        let joined = segments.iter().fold(self.root.clone(), |p, s| p.join(s));
        let resolved = joined.canonicalize().map_err(|e| match e.kind() {
            ErrorKind::NotFound => CoreError::new(ErrorCode::NotFound, format!("{rel} does not exist")),
            _ => CoreError::new(ErrorCode::Io, format!("{rel} could not be resolved")),
        })?;
        let Ok(inner) = resolved.strip_prefix(&self.root) else {
            return Err(CoreError::path(format!("{rel} resolves outside the allowed folder")));
        };
        if inner.components().any(|c| c.as_os_str().eq_ignore_ascii_case(".git")) {
            return Err(CoreError::path(format!("{rel} resolves inside a Git folder")));
        }
        if !resolved.is_file() {
            return Err(CoreError::new(ErrorCode::NotFound, format!("{rel} is not a file")));
        }
        Ok(resolved)
    }

    /// Open a project-relative file for reading.
    ///
    /// The path is checked with [`Scope::resolve`], then its canonical form is opened through the
    /// handle on the root folder. A file or folder swapped for a symlink between the check and the
    /// open still can't lead outside the root.
    pub fn open(&self, rel: &str) -> Result<File, CoreError> {
        let resolved = self.resolve(rel)?;
        let inner = resolved
            .strip_prefix(&self.root)
            .map_err(|_| CoreError::path(format!("{rel} resolves outside the allowed folder")))?;
        self.open_beneath(rel, inner)
    }

    fn open_beneath(&self, rel: &str, inner: &Path) -> Result<File, CoreError> {
        let file = self
            .dir
            .open(inner)
            .map_err(|e| match e.kind() {
                ErrorKind::NotFound => CoreError::new(ErrorCode::NotFound, format!("{rel} does not exist")),
                _ => CoreError::path(format!("{rel} could not be opened inside the allowed folder")),
            })?
            .into_std();
        let is_file =
            file.metadata().map_err(|_| CoreError::new(ErrorCode::Io, format!("{rel} could not be read")))?.is_file();
        if !is_file {
            return Err(CoreError::new(ErrorCode::NotFound, format!("{rel} is not a file")));
        }
        Ok(file)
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

#[cfg(all(test, unix))]
mod tests {
    //! A path can change between `resolve` and the open. These tests make that change on purpose
    //! between the two steps, the way a racing process would.
    use super::*;
    use std::fs;
    use std::os::unix::fs::symlink;

    fn setup() -> (tempfile::TempDir, tempfile::TempDir, Scope) {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join("chapters")).unwrap();
        fs::write(project.path().join("chapters/intro.tex"), "Intro").unwrap();
        fs::write(project.path().join("main.tex"), "Main").unwrap();
        fs::write(outside.path().join("main.tex"), "secret").unwrap();
        fs::write(outside.path().join("intro.tex"), "secret").unwrap();
        let scope = Scope::new(project.path()).unwrap();
        (project, outside, scope)
    }

    fn checked<'a>(scope: &Scope, resolved: &'a Path) -> &'a Path {
        resolved.strip_prefix(scope.root()).unwrap()
    }

    #[test]
    fn a_file_swapped_for_an_outside_symlink_after_the_check_is_not_opened() {
        let (project, outside, scope) = setup();
        let resolved = scope.resolve("main.tex").unwrap();
        fs::remove_file(project.path().join("main.tex")).unwrap();
        symlink(outside.path().join("main.tex"), project.path().join("main.tex")).unwrap();
        let err = scope.open_beneath("main.tex", checked(&scope, &resolved)).unwrap_err();
        assert_eq!(err.code, ErrorCode::PathRejected);
    }

    #[test]
    fn a_folder_swapped_for_an_outside_symlink_after_the_check_is_not_opened() {
        let (project, outside, scope) = setup();
        let resolved = scope.resolve("chapters/intro.tex").unwrap();
        fs::remove_dir_all(project.path().join("chapters")).unwrap();
        symlink(outside.path(), project.path().join("chapters")).unwrap();
        let err = scope.open_beneath("chapters/intro.tex", checked(&scope, &resolved)).unwrap_err();
        assert_eq!(err.code, ErrorCode::PathRejected);
    }
}
