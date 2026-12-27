//! Path confinement. A [`Scope`] is a folder the UI may read, write and reorganize; every path the UI
//! sends is a plain `/`-separated relative path that must resolve, after following symlinks, inside it.

use crate::error::{CoreError, ErrorCode};
use crate::files::{version_of, version_read};
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, OpenOptions};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{self, ErrorKind, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

mod entries;
pub(crate) use entries::is_hidden;
pub use entries::{EntryKind, Listing, MAX_LIST_ENTRIES, StrandedEntry};

#[derive(Debug)]
pub struct Scope {
    root: PathBuf,
    /// Handle on the root, so opens are confined to it even if the tree changes after a check.
    dir: Dir,
}

impl Scope {
    /// Another handle on the same folder, for work that goes on without what this one is part of.
    pub(crate) fn try_clone(&self) -> std::io::Result<Self> {
        Ok(Self { root: self.root.clone(), dir: self.dir.try_clone()? })
    }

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

    /// What tells the root folder from every other one on this computer, whatever path leads to it.
    /// `None` where the disk doesn't number its files.
    pub fn identity(&self) -> Option<(u64, u64)> {
        let folder = self.dir.dir_metadata().ok()?;
        let (device, file) = (MetadataExt::dev(&folder), MetadataExt::ino(&folder));
        (file != 0).then_some((device, file))
    }

    /// Resolve a project-relative path to an existing file inside the scope.
    ///
    /// Rejected forms: absolute or drive-relative paths, `\` separators, `:` (drive letters and
    /// NTFS streams), `~`, `.`/`..`/empty segments, control characters, and any `.git` segment.
    /// The containment and `.git` checks run again on the canonical path, so symlinks can't lead
    /// outside the root or into a Git folder.
    pub fn resolve(&self, rel: &str) -> Result<PathBuf, CoreError> {
        let resolved = self.root.join(self.canonical_inner(rel, &check_relative(rel)?)?);
        if !resolved.is_file() {
            return Err(CoreError::new(ErrorCode::NotFound, format!("{rel} is not a file")));
        }
        Ok(resolved)
    }

    /// The one path that names the file at `rel`: links followed and, on case-insensitive disks,
    /// spelled as on disk. Every alias of a file inside the project gives the same path, so it can
    /// stand for the file. Fails like [`Scope::resolve`], and for a file whose real name can't be
    /// written as a project path. Hard links are separate files here: saving one replaces it.
    pub fn canonical_path(&self, rel: &str) -> Result<String, CoreError> {
        let resolved = self.resolve(rel)?;
        self.project_path(&resolved)
            .ok_or_else(|| CoreError::path(format!("{rel} leads to a file whose name can't be used in a project path")))
    }

    /// `resolved`, which is canonical and inside the root, as the UI names it.
    fn project_path(&self, resolved: &Path) -> Option<String> {
        let segments: Option<Vec<&str>> =
            resolved.strip_prefix(&self.root).ok()?.iter().map(|segment| segment.to_str()).collect();
        let path = segments?.join("/");
        check_relative(&path).is_ok().then_some(path)
    }

    /// The canonical form of `segments`, relative to the root: inside it, and not in a Git folder.
    fn canonical_inner(&self, rel: &str, segments: &[&str]) -> Result<PathBuf, CoreError> {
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
        Ok(inner.to_path_buf())
    }

    /// Open a project-relative file for reading.
    ///
    /// The path is checked with [`Scope::resolve`], then its canonical form, which has no symlinks
    /// left, is opened one component at a time through the handle on the root folder without
    /// following symlinks. A file or folder swapped for a symlink between the check and the open
    /// fails to open, so it can't lead outside the root or into a Git folder.
    pub fn open(&self, rel: &str) -> Result<File, CoreError> {
        let resolved = self.resolve(rel)?;
        let inner = resolved
            .strip_prefix(&self.root)
            .map_err(|_| CoreError::path(format!("{rel} resolves outside the allowed folder")))?;
        self.open_beneath(rel, inner)
    }

    fn open_beneath(&self, rel: &str, inner: &Path) -> Result<File, CoreError> {
        let (parent, file_name) = self.parent_beneath(rel, inner)?;
        let mut options = OpenOptions::new();
        options.read(true).follow(FollowSymlinks::No);
        let file =
            parent.as_ref().unwrap_or(&self.dir).open_with(&file_name, &options).map_err(opened(rel))?.into_std();
        let is_file =
            file.metadata().map_err(|_| CoreError::new(ErrorCode::Io, format!("{rel} could not be read")))?.is_file();
        if !is_file {
            return Err(CoreError::new(ErrorCode::NotFound, format!("{rel} is not a file")));
        }
        Ok(file)
    }

    /// Replace the contents of an existing project-relative file.
    ///
    /// The path is checked like [`Scope::open`], and its folders are opened the same way, one
    /// component at a time without following symlinks. The new contents go to a fresh temporary
    /// file next to the target, which is then renamed over it, so a crash never leaves a half-written
    /// file and a target swapped for a symlink is replaced rather than followed. The file keeps its
    /// permissions. Only existing files can be written: this never creates new paths.
    pub fn replace(&self, rel: &str, contents: &[u8]) -> Result<(), CoreError> {
        let resolved = self.resolve(rel)?;
        let inner = resolved
            .strip_prefix(&self.root)
            .map_err(|_| CoreError::path(format!("{rel} resolves outside the allowed folder")))?;
        self.replace_beneath(rel, inner, contents, None)
    }

    /// [`Scope::replace`], only if the file's contents are still `version` (see
    /// [`crate::files::version_of`]); otherwise it fails with `changedOnDisk` and leaves the file
    /// alone. A file that already holds `contents` counts as written.
    ///
    /// The contents are checked last thing before the new file is renamed into place. Another
    /// program that writes in the instant between the two is not noticed: file systems have no
    /// rename that depends on what it replaces.
    pub fn replace_version(&self, rel: &str, contents: &[u8], version: &str) -> Result<(), CoreError> {
        let resolved = self.resolve(rel)?;
        let inner = resolved
            .strip_prefix(&self.root)
            .map_err(|_| CoreError::path(format!("{rel} resolves outside the allowed folder")))?;
        self.replace_beneath(rel, inner, contents, Some(version))
    }

    fn replace_beneath(
        &self,
        rel: &str,
        inner: &Path,
        contents: &[u8],
        version: Option<&str>,
    ) -> Result<(), CoreError> {
        let (parent, file_name) = self.parent_beneath(rel, inner)?;
        let dir = parent.as_ref().unwrap_or(&self.dir);
        let io = |e: io::Error| match e.kind() {
            ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
                CoreError::new(ErrorCode::PermissionDenied, format!("{rel} could not be written: permission denied"))
            }
            ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
                CoreError::new(ErrorCode::Io, format!("{rel} could not be written: the disk is full"))
            }
            _ => CoreError::new(ErrorCode::Io, format!("{rel} could not be written")),
        };
        let target = dir.symlink_metadata(&file_name).map_err(opened(rel))?;
        if !target.is_file() {
            return Err(CoreError::path(format!("{rel} is not a regular file inside the allowed folder")));
        }

        // Whether the file still needs writing: an error if it is gone or not `version`.
        let check = || -> Result<bool, CoreError> {
            let Some(version) = version else {
                // Gone since: renaming onto the name now would bring back a deleted file.
                return dir.symlink_metadata(&file_name).map(|_| true).map_err(opened(rel));
            };
            let mut options = OpenOptions::new();
            options.read(true).follow(FollowSymlinks::No);
            let current = dir.open_with(&file_name, &options).map_err(opened(rel))?.into_std();
            let current = version_read(current)
                .map_err(|_| CoreError::new(ErrorCode::Io, format!("{rel} could not be read before saving")))?;
            if current == version {
                Ok(true)
            } else if current == version_of(contents) {
                Ok(false)
            } else {
                Err(CoreError::new(ErrorCode::ChangedOnDisk, format!("{rel} was changed on disk by something else")))
            }
        };
        if !check()? {
            return Ok(());
        }

        let (temp_name, mut temp) = create_temp(dir, &file_name).map_err(io)?;
        let written = temp
            .write_all(contents)
            .and_then(|()| temp.sync_all())
            .and_then(|()| dir.set_permissions(&temp_name, target.permissions()))
            .map_err(io)
            .and_then(|()| check()) // again, now that the slow part is done
            .and_then(|needed| if needed { dir.rename(&temp_name, dir, &file_name).map_err(io) } else { Ok(()) });
        // After a rename there is nothing left at this name.
        let _ = dir.remove_file(&temp_name);
        written
    }

    /// The folder that holds `inner`, opened beneath the root without following symlinks (`None`
    /// for the root itself), and the file's name in it.
    fn parent_beneath(&self, rel: &str, inner: &Path) -> Result<(Option<Dir>, OsString), CoreError> {
        let mut names = Vec::new();
        for component in inner.components() {
            match component {
                Component::Normal(name) => names.push(name),
                _ => return Err(CoreError::path(format!("{rel} is not a plain relative path"))),
            }
        }
        let Some(file_name) = names.pop() else {
            return Err(CoreError::new(ErrorCode::NotFound, format!("{rel} is not a file")));
        };
        let mut parent: Option<Dir> = None;
        for name in names {
            let next = parent.as_ref().unwrap_or(&self.dir).open_dir_nofollow(name).map_err(opened(rel))?;
            parent = Some(next);
        }
        Ok((parent, file_name.to_os_string()))
    }
}

fn opened(rel: &str) -> impl Fn(io::Error) -> CoreError + '_ {
    move |e| match e.kind() {
        ErrorKind::NotFound => CoreError::new(ErrorCode::NotFound, format!("{rel} does not exist")),
        _ => CoreError::path(format!("{rel} could not be opened inside the allowed folder")),
    }
}

/// Create a new, uniquely named file next to `file_name`. `create_new` fails rather than reuse or
/// follow anything already at that name.
fn create_temp(dir: &Dir, file_name: &OsStr) -> io::Result<(OsString, File)> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).follow(FollowSymlinks::No);
    loop {
        let mut name = OsString::from(".");
        name.push(file_name);
        name.push(format!(".pendulum-{}-{}.tmp", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed)));
        match dir.open_with(&name, &options) {
            Ok(file) => return Ok((name, file.into_std())),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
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
        fs::create_dir(project.path().join(".git")).unwrap();
        fs::write(project.path().join(".git/config"), "[core]").unwrap();
        fs::write(project.path().join(".git/intro.tex"), "git internals").unwrap();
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

    #[test]
    fn a_file_swapped_for_a_symlink_into_git_after_the_check_is_not_opened() {
        let (project, _outside, scope) = setup();
        let resolved = scope.resolve("main.tex").unwrap();
        fs::remove_file(project.path().join("main.tex")).unwrap();
        symlink(".git/config", project.path().join("main.tex")).unwrap();
        let err = scope.open_beneath("main.tex", checked(&scope, &resolved)).unwrap_err();
        assert_eq!(err.code, ErrorCode::PathRejected);
    }

    #[test]
    fn a_file_swapped_for_an_outside_symlink_before_a_write_is_replaced_not_followed() {
        let (project, outside, scope) = setup();
        let resolved = scope.resolve("main.tex").unwrap();
        fs::remove_file(project.path().join("main.tex")).unwrap();
        symlink(outside.path().join("main.tex"), project.path().join("main.tex")).unwrap();
        let err = scope.replace_beneath("main.tex", checked(&scope, &resolved), b"new", None).unwrap_err();
        assert_eq!(err.code, ErrorCode::PathRejected);
        assert_eq!(fs::read_to_string(outside.path().join("main.tex")).unwrap(), "secret");
    }

    #[test]
    fn a_folder_swapped_for_an_outside_symlink_before_a_write_is_not_written_through() {
        let (project, outside, scope) = setup();
        let resolved = scope.resolve("chapters/intro.tex").unwrap();
        fs::remove_dir_all(project.path().join("chapters")).unwrap();
        symlink(outside.path(), project.path().join("chapters")).unwrap();
        let err = scope.replace_beneath("chapters/intro.tex", checked(&scope, &resolved), b"new", None).unwrap_err();
        assert_eq!(err.code, ErrorCode::PathRejected);
        assert_eq!(fs::read_to_string(outside.path().join("intro.tex")).unwrap(), "secret");
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 2, "no temporary file left outside");
    }

    #[test]
    fn a_folder_swapped_for_a_symlink_into_git_after_the_check_is_not_opened() {
        let (project, _outside, scope) = setup();
        let resolved = scope.resolve("chapters/intro.tex").unwrap();
        fs::remove_dir_all(project.path().join("chapters")).unwrap();
        symlink(".git", project.path().join("chapters")).unwrap();
        let err = scope.open_beneath("chapters/intro.tex", checked(&scope, &resolved)).unwrap_err();
        assert_eq!(err.code, ErrorCode::PathRejected);
    }
}
