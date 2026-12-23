//! Folder listings and the operations that change a project's structure: create, move (which is
//! also rename) and move to the Trash.
//!
//! Every folder on the way to an entry is checked on its canonical path, then opened one
//! component at a time through the root's handle without following symlinks, as for reads and
//! saves. Folders are only reached by their own path, never through a symlink to them, so each
//! file has one path and a move can't leave another path to it stale. The entry itself is never
//! followed: renaming or trashing a symlink acts on the link.

use super::{Scope, check_relative, create_temp, opened};
use crate::error::{CoreError, ErrorCode};
use crate::locks;
use crate::names::check_new_name;
use cap_fs_ext::{DirExt, FollowSymlinks, MetadataExt, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, Metadata, OpenOptions};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::io::{self, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use ts_rs::TS;

/// Most entries one folder listing returns; the rest are left out and the listing says so.
pub const MAX_LIST_ENTRIES: usize = 5_000;

/// What a listing shows for one entry. A symlink to a file inside the project shows as a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum EntryKind {
    File,
    Folder,
    /// Present but out of reach: a symlink to a folder, one that leads outside the project, into a
    /// Git folder or nowhere, or a name that can't be written as a project path (e.g. one
    /// containing `:`).
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listing {
    /// Names and kinds, sorted by name.
    pub entries: Vec<(String, EntryKind)>,
    /// The folder holds more than [`MAX_LIST_ENTRIES`] entries.
    pub truncated: bool,
}

/// An entry that was on its way to the Trash when the app was interrupted: see
/// [`Scope::trash_entry`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct StrandedEntry {
    /// Names the entry for [`Scope::put_back`].
    pub id: String,
    pub name: String,
    /// Where it was, project-relative, if that was recorded.
    pub path: Option<String>,
    pub kind: EntryKind,
}

/// Staging folders for the Trash, directly inside the root.
const STAGE_PREFIX: &str = ".pendulum-trash-";
/// Says, inside a staging folder, where its entry came from. The app holds a lock on it while it
/// is working on the entry, so another one can tell an interrupted move from one under way.
const ORIGIN_FILE: &str = ".pendulum-origin.json";

/// Longest record read: a path of the longest kind, with every character escaped.
const MAX_ORIGIN_BYTES: u64 = 6 * crate::contract::MAX_PATH_BYTES as u64 + 64;

#[derive(Serialize, Deserialize)]
struct Origin {
    path: String,
}

/// An entry's place: its parent folder, opened beneath the root, and its name in it.
struct Located {
    dir: Dir,
    /// The parent's canonical path relative to the root (empty for the root).
    parent: PathBuf,
    name: String,
}

impl Scope {
    /// List one folder (`""` for the root). Git folders, `.DS_Store` and Pendulum's own temporary
    /// files are left out.
    pub fn list(&self, rel: &str) -> Result<Listing, CoreError> {
        let inner = self.folder_inner(rel)?;
        let dir = self.open_folder(rel, &inner)?;
        let read = |_| CoreError::new(ErrorCode::Io, format!("{} could not be listed", shown(rel)));
        let mut entries = Vec::new();
        let mut truncated = false;
        for entry in dir.entries().map_err(read)? {
            let entry = entry.map_err(read)?;
            let name = entry.file_name();
            // Paths cross the boundary as UTF-8, so other names can't be addressed at all.
            let Some(name) = name.to_str() else { continue };
            if is_hidden(name) {
                continue;
            }
            if entries.len() == MAX_LIST_ENTRIES {
                truncated = true;
                break;
            }
            let child = if rel.is_empty() { name.to_string() } else { format!("{rel}/{name}") };
            let kind = match entry.file_type() {
                _ if check_relative(&child).is_err() => EntryKind::Unavailable,
                Ok(t) if t.is_dir() => EntryKind::Folder,
                Ok(t) if t.is_file() => EntryKind::File,
                Ok(t) if t.is_symlink() => self.link_kind(&child),
                _ => EntryKind::Unavailable,
            };
            entries.push((name.to_string(), kind));
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(Listing { entries, truncated })
    }

    /// Create an empty file. Fails if anything already exists at `rel`.
    pub fn create_file(&self, rel: &str) -> Result<(), CoreError> {
        let at = self.locate(rel)?;
        check_new_name(&at.name)?;
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).follow(FollowSymlinks::No);
        at.dir.open_with(&at.name, &options).map(drop).map_err(|e| {
            // Windows refuses access, rather than saying it exists, when a folder has the name.
            let taken = e.kind() == ErrorKind::PermissionDenied && at.dir.symlink_metadata(&at.name).is_ok();
            changed(rel, "created")(if taken { ErrorKind::AlreadyExists.into() } else { e })
        })
    }

    /// Create a file holding `contents`. It is written to a temporary file first and renamed into
    /// place without replacing anything, so the new file appears complete or not at all.
    pub fn create_file_with(&self, rel: &str, contents: &[u8]) -> Result<(), CoreError> {
        let at = self.locate(rel)?;
        check_new_name(&at.name)?;
        let (temp_name, mut temp) = create_temp(&at.dir, OsStr::new(&at.name)).map_err(changed(rel, "created"))?;
        let temp_name = temp_name.to_string_lossy().into_owned();
        let written = temp
            .write_all(contents)
            .and_then(|()| temp.sync_all())
            .and_then(|()| rename_noreplace(&at.dir, &temp_name, &at.dir, &at.name));
        if written.is_err() {
            let _ = at.dir.remove_file(&temp_name);
        }
        written.map_err(changed(rel, "created"))
    }

    /// Create a file holding `contents` without replacing anything: at `rel` if that is free, else
    /// next to it under a name like `intro-recovered.tex`. If its folder is gone, the nearest one
    /// above it that exists takes its place. Returns the path used.
    pub fn create_copy(&self, rel: &str, contents: &[u8]) -> Result<String, CoreError> {
        self.at_free_path(rel, |path| self.create_file_with(path, contents))
    }

    /// Run `create` for `rel`, then for other names near it, until one isn't taken.
    fn at_free_path(&self, rel: &str, create: impl Fn(&str) -> Result<(), CoreError>) -> Result<String, CoreError> {
        let mut folders = check_relative(rel)?;
        let name = folders.pop().expect("check_relative returns at least one segment");
        while !self.is_folder(&folders.join("/")) {
            folders.pop();
        }
        let (stem, extension) = match name.rfind('.') {
            Some(dot) if dot > 0 => name.split_at(dot),
            _ => (name, ""),
        };
        for n in 0..1000 {
            let name = match n {
                0 => name.to_string(),
                1 => format!("{stem}-recovered{extension}"),
                n => format!("{stem}-recovered-{n}{extension}"),
            };
            let path = folders.iter().copied().chain([name.as_str()]).collect::<Vec<_>>().join("/");
            match create(&path) {
                Err(e) if e.code == ErrorCode::AlreadyExists => continue,
                // An existing file can have a name no new one may (`aux.tex`); the next one can be fine.
                Err(e) if n == 0 && e.code == ErrorCode::InvalidName => continue,
                result => return result.map(|()| path),
            }
        }
        Err(CoreError::new(ErrorCode::AlreadyExists, format!("no free name was found for {rel}")))
    }

    /// Create an empty folder. Fails if anything already exists at `rel`.
    pub fn create_folder(&self, rel: &str) -> Result<(), CoreError> {
        let at = self.locate(rel)?;
        check_new_name(&at.name)?;
        at.dir.create_dir(&at.name).map_err(changed(rel, "created"))
    }

    /// Rename or move a file or folder. Never replaces an existing entry: on macOS and Linux the
    /// rename itself refuses to (`RENAME_EXCL`/`RENAME_NOREPLACE`), elsewhere it is checked just
    /// before. A rename that only changes letter case is allowed on case-insensitive disks.
    pub fn move_entry(&self, from: &str, to: &str) -> Result<(), CoreError> {
        let source = self.locate(from)?;
        let meta = source.dir.symlink_metadata(&source.name).map_err(opened(from))?;
        let target = self.locate(to)?;
        check_new_name(&target.name)?;
        let same_folder = source.parent == target.parent;
        if same_folder && source.name == target.name {
            return Ok(());
        }
        if meta.is_dir() && target.parent.starts_with(source.parent.join(&source.name)) {
            return Err(CoreError::invalid(format!("{from} can't be moved into itself")));
        }
        match target.dir.symlink_metadata(&target.name) {
            // On a case-insensitive disk `Main.tex` finds `main.tex`: renaming an entry to another
            // spelling of its own name is fine, anything else already there is not.
            Ok(existing)
                if same_folder
                    && same_spelling(&source.name, &target.name)
                    && same_entry(&meta, &existing)
                    && !has_entry_named(&target.dir, &target.name).map_err(changed(to, "checked"))? =>
            {
                return source.dir.rename(&source.name, &target.dir, &target.name).map_err(changed(from, "renamed"));
            }
            Ok(_) => return Err(CoreError::new(ErrorCode::AlreadyExists, format!("{to} already exists"))),
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(changed(to, "checked")(e)),
        }
        rename_noreplace(&source.dir, &source.name, &target.dir, &target.name).map_err(|e| match e.kind() {
            ErrorKind::AlreadyExists => CoreError::new(ErrorCode::AlreadyExists, format!("{to} already exists")),
            ErrorKind::CrossesDevices => {
                CoreError::new(ErrorCode::Io, format!("{from} can't be moved to another disk inside the project"))
            }
            _ => changed(from, "moved")(e),
        })
    }

    /// Entries left in staging folders by a move to the Trash that was interrupted, e.g. because the
    /// app was killed. They are only looked at: nothing here deletes them. A staging folder with
    /// nothing in it but the app's own record is removed.
    pub fn stranded_entries(&self) -> Vec<StrandedEntry> {
        let Ok(entries) = self.dir.entries() else { return Vec::new() };
        let mut found = Vec::new();
        for entry in entries.flatten() {
            let Ok(stage_name) = entry.file_name().into_string() else { continue };
            if !stage_name.starts_with(STAGE_PREFIX) {
                continue;
            }
            let Ok(stage) = self.dir.open_dir_nofollow(&stage_name) else { continue };
            let (recorded, path) = match open_origin(&stage) {
                Some(origin) if locks::is_claimed(&origin) => continue,
                Some(origin) => {
                    let origin = serde_json::from_reader::<_, Origin>(origin.take(MAX_ORIGIN_BYTES));
                    (true, origin.ok().map(|o| o.path))
                }
                None => (false, None),
            };
            let Ok(inside) = stage.entries() else { continue };
            let mut empty = true;
            for entry in inside {
                let Ok(entry) = entry else {
                    empty = false;
                    continue;
                };
                if entry.file_name() == ORIGIN_FILE {
                    continue;
                }
                empty = false;
                let Ok(name) = entry.file_name().into_string() else { continue };
                let kind = match entry.file_type() {
                    Ok(t) if t.is_dir() => EntryKind::Folder,
                    _ => EntryKind::File,
                };
                let path = path.clone().filter(|path| is_origin_of(path, &name));
                found.push(StrandedEntry { id: format!("{stage_name}/{name}"), name, path, kind });
            }
            if empty && recorded {
                self.remove_stage(&stage_name, stage);
            }
        }
        found.sort_by(|a, b| a.id.cmp(&b.id));
        found
    }

    /// Move an entry [`Scope::stranded_entries`] found back to where it was, or near it if
    /// something else is there now: nothing is replaced. Returns its path.
    pub fn put_back(&self, id: &str) -> Result<String, CoreError> {
        let entry = self
            .stranded_entries()
            .into_iter()
            .find(|e| e.id == id)
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "that item is no longer waiting to be put back"))?;
        let (stage_name, _) = id.split_once('/').expect("ids are made with one");
        let stage = self.dir.open_dir_nofollow(stage_name).map_err(opened(&entry.name))?;
        let path = self.at_free_path(entry.path.as_deref().unwrap_or(&entry.name), |path| {
            let to = self.locate(path)?;
            rename_noreplace(&stage, &entry.name, &to.dir, &to.name).map_err(changed(path, "put back"))
        })?;
        self.remove_stage(stage_name, stage);
        Ok(path)
    }

    /// Remove a staging folder, unless something besides the app's own record is in it.
    fn remove_stage(&self, name: &str, stage: Dir) {
        let only_record =
            stage.entries().is_ok_and(|mut entries| entries.all(|e| e.is_ok_and(|e| e.file_name() == ORIGIN_FILE)));
        if only_record {
            let _ = stage.remove_file(ORIGIN_FILE);
            drop(stage); // Windows can't remove a folder that is still open.
            let _ = self.dir.remove_dir(name);
        }
    }

    /// Record in a staging folder where its entry comes from, and hold on to the record. Best effort:
    /// a full disk must not keep the user from making room on it.
    fn record_origin(&self, stage: &Dir, at: &Located) -> Option<std::fs::File> {
        let parent = at.parent.to_str()?.replace(std::path::MAIN_SEPARATOR, "/");
        let path = if parent.is_empty() { at.name.clone() } else { format!("{parent}/{}", at.name) };
        let mut options = OpenOptions::new();
        options.write(true).create_new(true).follow(FollowSymlinks::No);
        let mut file = stage.open_with(ORIGIN_FILE, &options).ok()?.into_std();
        locks::claim(&file);
        let _ = file.write_all(&serde_json::to_vec(&Origin { path }).ok()?).and_then(|()| file.sync_all());
        Some(file)
    }

    /// Move a file or folder to the Trash through `trash`, which, like the OS Trash, only takes a
    /// path. The root itself can't be named.
    ///
    /// A path through the project's folders could change between the check and the Trash, so the
    /// entry is first moved, through the folder handle opened during the check, into a new staging
    /// folder directly inside the root. Only that folder's path goes to the Trash, once it is
    /// confirmed to still be the folder made for it. If the Trash fails, the entry is moved back.
    ///
    /// If the app is interrupted on the way, the entry stays in the staging folder, along with a
    /// record of where it was, for [`Scope::stranded_entries`] to find.
    ///
    /// The Trash still looks that path up itself, after the check, so something that can rename
    /// folders at the project's top level could swap the staging folder in between. Closing that
    /// would mean a Trash of our own per OS; the staging folder's name (process id and a counter)
    /// is predictable, not secret.
    pub fn trash_entry(&self, rel: &str, trash: impl FnOnce(&Path) -> io::Result<()>) -> Result<(), CoreError> {
        let at = self.locate(rel)?;
        self.trash_located(rel, at, trash)
    }

    fn trash_located(
        &self,
        rel: &str,
        at: Located,
        trash: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<(), CoreError> {
        at.dir.symlink_metadata(&at.name).map_err(opened(rel))?;
        let failed = || CoreError::new(ErrorCode::Io, format!("{rel} could not be moved to the Trash"));
        let (stage_name, stage) = self.create_stage().map_err(changed(rel, "moved to the Trash"))?;
        let origin = self.record_origin(&stage, &at);
        if let Err(e) = rename_noreplace(&at.dir, &at.name, &stage, &at.name) {
            drop(origin);
            self.remove_stage(&stage_name, stage);
            return Err(match e.kind() {
                ErrorKind::CrossesDevices => CoreError::new(
                    ErrorCode::Io,
                    format!("{rel} is on another disk inside the project and can't be moved to the Trash"),
                ),
                _ => changed(rel, "moved to the Trash")(e),
            });
        }
        let stage_path = self.root.join(&stage_name);
        let trashed = if is_folder_at(&stage_path, &stage) {
            trash(&stage_path.join(&at.name)).map_err(|_| failed())
        } else {
            Err(CoreError::path(format!("{rel} could not be moved to the Trash: the project folder changed")))
        };
        if trashed.is_err() && rename_noreplace(&stage, &at.name, &at.dir, &at.name).is_err() {
            // Left where it can be found: say where, since the staging folder isn't listed.
            return Err(CoreError::new(
                ErrorCode::Io,
                format!("{rel} could not be moved to the Trash or back; it is in the hidden folder {stage_name}"),
            ));
        }
        drop(origin);
        self.remove_stage(&stage_name, stage);
        trashed
    }

    /// A new, empty, uniquely named folder directly inside the root, and a handle on it.
    fn create_stage(&self) -> io::Result<(String, Dir)> {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        loop {
            let name = format!("{STAGE_PREFIX}{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
            match self.dir.create_dir(&name) {
                Ok(()) => return Ok((name.clone(), self.dir.open_dir_nofollow(&name)?)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    /// Whether `rel` is an existing folder (`""` is the root).
    pub fn is_folder(&self, rel: &str) -> bool {
        self.folder_inner(rel).is_ok()
    }

    /// The canonical path of a folder relative to the root (`""` is the root itself).
    fn folder_inner(&self, rel: &str) -> Result<PathBuf, CoreError> {
        if rel.is_empty() {
            return Ok(PathBuf::new());
        }
        let inner = self.plain_inner(rel, &check_relative(rel)?)?;
        if !self.root.join(&inner).is_dir() {
            return Err(CoreError::new(ErrorCode::NotFound, format!("{rel} is not a folder")));
        }
        Ok(inner)
    }

    /// Open a folder by its canonical inner path, one component at a time without following
    /// symlinks, so a folder swapped for a symlink after the check fails to open.
    fn open_folder(&self, rel: &str, inner: &Path) -> Result<Dir, CoreError> {
        let mut dir = self
            .dir
            .try_clone()
            .map_err(|_| CoreError::new(ErrorCode::Io, "the project folder could not be opened"))?;
        for component in inner.components() {
            dir = dir.open_dir_nofollow(component.as_os_str()).map_err(opened(rel))?;
        }
        Ok(dir)
    }

    /// The parent folder of `rel`, which must exist inside the scope, and the last segment's name.
    fn locate(&self, rel: &str) -> Result<Located, CoreError> {
        let mut segments = check_relative(rel)?;
        let name = segments.pop().expect("check_relative returns at least one segment").to_string();
        let parent = if segments.is_empty() { PathBuf::new() } else { self.plain_inner(rel, &segments)? };
        if !self.root.join(&parent).is_dir() {
            return Err(CoreError::new(ErrorCode::NotFound, format!("{}'s folder does not exist", rel)));
        }
        let dir = self.open_folder(rel, &parent)?;
        Ok(Located { dir, parent, name })
    }

    /// The canonical path of `segments`, which must be the path as given: none of its folders
    /// may be a symlink, even to somewhere inside the project.
    fn plain_inner(&self, rel: &str, segments: &[&str]) -> Result<PathBuf, CoreError> {
        let inner = self.canonical_inner(rel, segments)?;
        if inner != segments.iter().collect::<PathBuf>() {
            return Err(CoreError::path(format!("{rel} goes through a linked folder; use the folder it links to")));
        }
        Ok(inner)
    }

    /// Where `rel` really is, relative to the root: its folders resolved, its last segment not
    /// followed. `None` if a folder on the way is missing or outside the project.
    pub fn physical_path(&self, rel: &str) -> Option<String> {
        let mut segments = check_relative(rel).ok()?;
        let name = segments.pop()?;
        let parent = if segments.is_empty() { PathBuf::new() } else { self.canonical_inner(rel, &segments).ok()? };
        let mut path = parent.to_str()?.replace(std::path::MAIN_SEPARATOR, "/");
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(name);
        Some(path)
    }

    /// Locate now, trash later: how a racing change between the two is tested.
    #[cfg(all(test, unix))]
    fn trash_after(
        &self,
        rel: &str,
        between: impl FnOnce(),
        trash: impl FnOnce(&Path) -> io::Result<()>,
    ) -> Result<(), CoreError> {
        let at = self.locate(rel)?;
        between();
        self.trash_located(rel, at, trash)
    }

    fn link_kind(&self, rel: &str) -> EntryKind {
        let Ok(segments) = check_relative(rel) else { return EntryKind::Unavailable };
        match self.canonical_inner(rel, &segments).map(|inner| self.root.join(inner)) {
            Ok(path) if path.is_file() && self.project_path(&path).is_some() => EntryKind::File,
            _ => EntryKind::Unavailable,
        }
    }
}

fn shown(rel: &str) -> &str {
    if rel.is_empty() { "The project folder" } else { rel }
}

/// Entries the UI never shows: Git's, and ones that are only there while something is under way.
pub(crate) fn is_hidden(name: &str) -> bool {
    name.eq_ignore_ascii_case(".git")
        || name == ".DS_Store"
        || (name.starts_with('.') && name.contains(".pendulum-") && name.ends_with(".tmp"))
        || name.starts_with(STAGE_PREFIX)
}

/// The record in a staging folder. The project can come from anywhere, so anything but a regular file
/// is no record: a link could lead elsewhere, and opening a pipe would wait forever.
fn open_origin(stage: &Dir) -> Option<std::fs::File> {
    if !stage.symlink_metadata(ORIGIN_FILE).ok()?.is_file() {
        return None;
    }
    let mut options = OpenOptions::new();
    options.read(true).follow(FollowSymlinks::No);
    Some(stage.open_with(ORIGIN_FILE, &options).ok()?.into_std())
}

/// Whether `path`, from a record, can be where the staged entry `name` was: staging keeps the name, and
/// nothing is ever staged from a staging folder.
fn is_origin_of(path: &str, name: &str) -> bool {
    check_relative(path).is_ok_and(|segments| {
        segments.last() == Some(&name) && !segments.iter().any(|segment| segment.starts_with(STAGE_PREFIX))
    })
}

/// Map a failed create, rename or move to an error the UI can explain.
fn changed<'a>(rel: &'a str, verb: &'a str) -> impl Fn(io::Error) -> CoreError + 'a {
    move |e| match e.kind() {
        ErrorKind::AlreadyExists => CoreError::new(ErrorCode::AlreadyExists, format!("{rel} already exists")),
        ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem => {
            CoreError::new(ErrorCode::PermissionDenied, format!("{rel} could not be {verb}: permission denied"))
        }
        ErrorKind::NotFound => CoreError::new(ErrorCode::NotFound, format!("{rel} does not exist")),
        _ => CoreError::new(ErrorCode::Io, format!("{rel} could not be {verb}")),
    }
}

/// Whether two names differ only in letter case. A hard link under another name is the same file
/// too, but renaming onto it would do nothing, so that counts as taken; so does a hard link whose
/// name differs only in case on a case-sensitive disk (see `has_entry_named`).
fn same_spelling(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Whether `dir` holds an entry spelled exactly `name`, not just one a case-insensitive disk
/// matches to it.
fn has_entry_named(dir: &Dir, name: &str) -> io::Result<bool> {
    for entry in dir.entries()? {
        if entry?.file_name() == OsStr::new(name) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether `path` is a real folder (not a symlink) and the one `dir` has open.
fn is_folder_at(path: &Path, dir: &Dir) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return false };
    // Looked up through a handle on the parent: on Windows, metadata read from a path alone has no
    // file id, and asking for one panics.
    let Ok(parent) = Dir::open_ambient_dir(parent, ambient_authority()) else { return false };
    let (Ok(found), Ok(open)) = (parent.symlink_metadata(name), dir.dir_metadata()) else { return false };
    // Where the disk has no file ids, the folder check is all there is.
    found.is_dir() && (found.ino() == 0 || same_entry(&open, &found))
}

/// Whether two entries are the same file or folder (same device and file id).
fn same_entry(a: &Metadata, b: &Metadata) -> bool {
    a.ino() != 0 && a.dev() == b.dev() && a.ino() == b.ino()
}

#[cfg(target_os = "macos")]
fn rename_noreplace(from_dir: &Dir, from: &str, to_dir: &Dir, to: &str) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    let (from_c, to_c) = (CString::new(from)?, CString::new(to)?);
    // SAFETY: both strings are NUL-terminated and both descriptors are open folders we hold.
    let rc = unsafe {
        libc::renameatx_np(from_dir.as_raw_fd(), from_c.as_ptr(), to_dir.as_raw_fd(), to_c.as_ptr(), libc::RENAME_EXCL)
    };
    if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(target_os = "linux")]
fn rename_noreplace(from_dir: &Dir, from: &str, to_dir: &Dir, to: &str) -> io::Result<()> {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    let (from_c, to_c) = (CString::new(from)?, CString::new(to)?);
    // SAFETY: both strings are NUL-terminated and both descriptors are open folders we hold.
    let rc = unsafe {
        libc::renameat2(
            from_dir.as_raw_fd(),
            from_c.as_ptr(),
            to_dir.as_raw_fd(),
            to_c.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        return Ok(());
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        // Some file systems don't support the flag.
        Some(libc::EINVAL | libc::ENOSYS) => check_then_rename(from_dir, from, to_dir, to),
        _ => Err(error),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn rename_noreplace(from_dir: &Dir, from: &str, to_dir: &Dir, to: &str) -> io::Result<()> {
    check_then_rename(from_dir, from, to_dir, to)
}

/// The fallback where the OS has no no-replace rename: check, then rename. Only a file created at
/// the destination in between could be replaced.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn check_then_rename(from_dir: &Dir, from: &str, to_dir: &Dir, to: &str) -> io::Result<()> {
    match to_dir.symlink_metadata(to) {
        Ok(_) => Err(io::Error::from(ErrorKind::AlreadyExists)),
        Err(e) if e.kind() == ErrorKind::NotFound => from_dir.rename(from, to_dir, to),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    #[cfg(unix)]
    #[test]
    fn a_folder_swapped_for_an_outside_symlink_before_trashing_is_not_followed() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join("chapters")).unwrap();
        fs::write(project.path().join("chapters/intro.tex"), "mine").unwrap();
        fs::write(outside.path().join("intro.tex"), "secret").unwrap();
        let scope = Scope::new(project.path()).unwrap();
        let given = std::sync::Mutex::new(None);
        scope
            .trash_after(
                "chapters/intro.tex",
                || {
                    fs::rename(project.path().join("chapters"), project.path().join("moved")).unwrap();
                    symlink(outside.path(), project.path().join("chapters")).unwrap();
                },
                |path| {
                    *given.lock().unwrap() = Some(path.to_path_buf());
                    assert_eq!(fs::read_to_string(path).unwrap(), "mine", "the checked file, staged");
                    fs::remove_file(path)
                },
            )
            .unwrap();
        let path = given.into_inner().unwrap().unwrap();
        assert_eq!(path.parent().unwrap().parent().unwrap(), scope.root(), "staged directly inside the root");
        assert_eq!(fs::read_to_string(outside.path().join("intro.tex")).unwrap(), "secret");
        assert!(!project.path().join("moved/intro.tex").exists());
        assert!(!path.parent().unwrap().exists(), "the staging folder is removed");
    }

    #[test]
    fn a_failed_trash_puts_the_entry_back() {
        let project = tempfile::tempdir().unwrap();
        fs::create_dir(project.path().join("chapters")).unwrap();
        fs::write(project.path().join("chapters/intro.tex"), "mine").unwrap();
        let scope = Scope::new(project.path()).unwrap();
        let err = scope.trash_entry("chapters/intro.tex", |_| Err(io::Error::other("no Trash here"))).unwrap_err();
        assert_eq!(err.code, ErrorCode::Io);
        assert_eq!(fs::read_to_string(project.path().join("chapters/intro.tex")).unwrap(), "mine");
        let left: Vec<_> = fs::read_dir(project.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, vec![std::ffi::OsString::from("chapters")], "no staging folder left behind");
    }

    #[test]
    fn only_the_folder_that_is_open_counts_as_the_staging_folder() {
        let project = tempfile::tempdir().unwrap();
        let scope = Scope::new(project.path()).unwrap();
        let (name, stage) = scope.create_stage().unwrap();
        let (other_name, _other) = scope.create_stage().unwrap();
        assert!(is_folder_at(&scope.root().join(&name), &stage));
        assert!(!is_folder_at(&scope.root().join(&other_name), &stage), "another real folder");
        assert!(!is_folder_at(&scope.root().join("missing"), &stage));
    }

    #[cfg(unix)]
    #[test]
    fn a_staging_folder_swapped_for_a_symlink_is_not_trusted() {
        let project = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let scope = Scope::new(project.path()).unwrap();
        let (name, dir) = scope.create_stage().unwrap();
        assert!(is_hidden(&name), "staging folders are not listed");
        let path = scope.root().join(&name);
        assert!(is_folder_at(&path, &dir));
        fs::rename(&path, project.path().join("elsewhere")).unwrap();
        symlink(outside.path(), &path).unwrap();
        assert!(!is_folder_at(&path, &dir), "a symlink at the staging path is not the staging folder");
    }
}
