//! The recovery journal: copies of unsaved editor text, kept in the app's data folder so that a
//! crash, a forced quit or a failed save doesn't lose them. Nothing is ever kept in the project.
//!
//! Each open file with unsaved changes has one entry, which the UI replaces as the user types and
//! discards once the text is saved. What an app left behind when it died is offered to the user the
//! next time the project is opened, compared with what is on disk by then.
//!
//! One entry is one file, `<project>.<session>.<id>.json`, written whole (see [`crate::atomic`]).
//! `project` is a hash of the project folder's real path, `session` one run of the app and `id` one
//! open file. While it has entries, a running app holds a lock on `<session>.lock`, which the
//! operating system lets go when the app ends, however it ends. So one running app never offers, or
//! makes room by deleting, what another is still editing.
//!
//! # Limits
//!
//! [`Limits`] bounds what is kept, over all projects. Entries of running apps are never deleted: a
//! write that would push them over the limits fails, and the entry it would have replaced stays. Of
//! the rest, the oldest go first. Limits are only applied after a write has succeeded, so a full
//! disk never costs an older entry.

use crate::atomic;
use crate::contract::TextFile;
use crate::error::{CoreError, ErrorCode};
use crate::files::{MAX_TEXT_BYTES, read_bytes, version_of};
use crate::locks;
use crate::scope::Scope;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use ts_rs::TS;

pub const RECOVERY_FOLDER: &str = "recovery";
const ENTRY_VERSION: u32 = 1;
/// Leftovers of interrupted writes, and locks of apps that ended, are removed after this long.
const LEFTOVER_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// How much the journal keeps, over all projects.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Total size of the entries' files.
    pub bytes: u64,
    pub entries: usize,
    /// How long an entry nobody recovered is kept.
    pub age: Duration,
}

pub const LIMITS: Limits =
    Limits { bytes: 256 * 1024 * 1024, entries: 500, age: Duration::from_secs(90 * 24 * 60 * 60) };

/// Unsaved text to keep, as the UI sends it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecoveryWrite {
    /// The entry to create or replace: 32 lowercase hex digits, chosen by the UI per open file.
    pub id: String,
    /// The file's project-relative path.
    pub path: String,
    pub text: String,
    /// The version of the file on disk that the text was edited from.
    pub version: String,
}

/// How the file on disk compares with the version an entry's text was edited from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DiskState {
    /// Still that version: recovering replaces nothing newer.
    Unchanged,
    /// Something else wrote it since, so there are two versions.
    Changed,
    /// There is no file at that path any more.
    Missing,
    /// It can't be read as text.
    Unreadable,
}

/// Unsaved text an earlier session left behind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct RecoveryEdit {
    pub id: String,
    pub path: String,
    /// When the text was last kept, in Unix milliseconds.
    pub saved_at: f64,
    pub disk: DiskState,
    /// The version on disk now, if it is text.
    pub disk_version: Option<String>,
    /// When the file on disk was last written, in Unix milliseconds, if known.
    pub disk_saved_at: Option<f64>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    /// The entry format's version.
    format: u32,
    /// The project folder, for a person looking at the file.
    project: String,
    path: String,
    /// The version on disk the text was edited from.
    version: String,
    saved_at: u64,
    text: String,
}

/// An entry's file, as far as its name and metadata tell.
struct EntryFile {
    file: PathBuf,
    project: String,
    session: String,
    id: String,
    bytes: u64,
    modified: SystemTime,
}

/// The journal in an app data folder, as one running app uses it.
#[derive(Debug)]
pub struct RecoveryStore {
    dir: PathBuf,
    limits: Limits,
    session: String,
    /// Held while entries change. Holds this session's lock file once there has been an entry.
    lock: Mutex<Option<File>>,
}

impl RecoveryStore {
    pub fn new(app_data_dir: impl AsRef<Path>) -> Self {
        Self::with_limits(app_data_dir, LIMITS)
    }

    pub fn with_limits(app_data_dir: impl AsRef<Path>, limits: Limits) -> Self {
        static COUNTER: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let started = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let session = format!("{started:x}-{:x}-{n:x}", std::process::id());
        Self { dir: app_data_dir.as_ref().join(RECOVERY_FOLDER), limits, session, lock: Mutex::new(None) }
    }

    /// Keep unsaved text, replacing the entry with the same id. On failure that entry stays.
    pub fn write(&self, scope: &Scope, write: &RecoveryWrite) -> Result<(), CoreError> {
        check_id(&write.id)?;
        let failed = |why: &str| CoreError::new(ErrorCode::Io, format!("a recovery copy could not be written: {why}"));
        let entry = Stored {
            format: ENTRY_VERSION,
            project: scope.root().to_string_lossy().into_owned(),
            path: write.path.clone(),
            version: write.version.clone(),
            saved_at: millis(SystemTime::now()) as u64,
            text: write.text.clone(),
        };
        let bytes = serde_json::to_vec(&entry).map_err(|_| failed("it did not serialize"))?;
        let file = self.dir.join(format!("{}.{}.{}.json", project_key(scope), self.session, write.id));

        let mut lock = self.lock();
        if lock.is_none() {
            *lock = Some(self.lock_session().map_err(|_| failed("the recovery folder can't be used"))?);
        }
        let kept: Vec<EntryFile> =
            self.entries().into_iter().filter(|e| e.file != file && self.in_use(&e.session)).collect();
        let total = kept.iter().map(|e| e.bytes).sum::<u64>() + bytes.len() as u64;
        if total > self.limits.bytes || kept.len() >= self.limits.entries {
            return Err(failed("too much unsaved text is open"));
        }
        atomic::write(&file, &bytes).map_err(|e| {
            failed(match e.kind() {
                std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => "the disk is full",
                std::io::ErrorKind::PermissionDenied => "permission denied",
                _ => "the recovery folder can't be written",
            })
        })?;
        self.prune();
        Ok(())
    }

    /// Unsaved text kept for the project, compared with the files on disk, leaving out that of other
    /// apps still running. The UI knows which of the rest it is editing itself. An entry whose text
    /// is what the file holds has nothing to recover and is removed. One that can't be read is
    /// skipped, and stays until the limits remove it.
    pub fn list(&self, scope: &Scope) -> Vec<RecoveryEdit> {
        let _guard = self.lock();
        let key = project_key(scope);
        let mut edits = Vec::new();
        for entry in self.entries() {
            if entry.project != key || (entry.session != self.session && self.in_use(&entry.session)) {
                continue;
            }
            let Some(stored) = read_entry(&entry.file) else { continue };
            let (disk, disk_version) = match read_bytes(scope, &stored.path, MAX_TEXT_BYTES) {
                Ok(bytes) if bytes == stored.text.as_bytes() => {
                    let _ = fs::remove_file(&entry.file);
                    continue;
                }
                Ok(bytes) if std::str::from_utf8(&bytes).is_ok() => {
                    let version = version_of(&bytes);
                    let unchanged = version == stored.version;
                    (if unchanged { DiskState::Unchanged } else { DiskState::Changed }, Some(version))
                }
                Err(e) if e.code == ErrorCode::NotFound => (DiskState::Missing, None),
                _ => (DiskState::Unreadable, None),
            };
            let modified = scope.open(&stored.path).and_then(|f| {
                f.metadata().and_then(|m| m.modified()).map_err(|_| CoreError::new(ErrorCode::Io, "no time"))
            });
            edits.push(RecoveryEdit {
                id: entry.id,
                path: stored.path,
                saved_at: stored.saved_at as f64,
                disk,
                disk_version,
                disk_saved_at: modified.ok().map(millis),
            });
        }
        edits.sort_by(|a, b| a.path.cmp(&b.path).then(b.saved_at.total_cmp(&a.saved_at)));
        edits
    }

    /// An entry's text, path, and the version on disk it was edited from.
    pub fn read(&self, scope: &Scope, id: &str) -> Result<TextFile, CoreError> {
        check_id(id)?;
        let _guard = self.lock();
        let key = project_key(scope);
        self.entries()
            .into_iter()
            .find(|e| e.id == id && e.project == key)
            .and_then(|e| read_entry(&e.file))
            .map(|stored| TextFile { path: stored.path, text: stored.text, version: stored.version })
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "that recovery copy no longer exists"))
    }

    /// Delete an entry, whichever project it belongs to: ids are unique, and by the time the UI has
    /// closed a project's files another project may be open. One that is already gone is fine.
    pub fn discard(&self, id: &str) -> Result<(), CoreError> {
        check_id(id)?;
        let _guard = self.lock();
        for entry in self.entries().into_iter().filter(|e| e.id == id) {
            fs::remove_file(&entry.file).or_else(|e| match e.kind() {
                std::io::ErrorKind::NotFound => Ok(()),
                _ => Err(CoreError::new(ErrorCode::Io, "a recovery copy could not be deleted")),
            })?;
        }
        Ok(())
    }

    fn lock(&self) -> MutexGuard<'_, Option<File>> {
        self.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn lock_file(&self, session: &str) -> PathBuf {
        self.dir.join(format!("{session}.lock"))
    }

    fn lock_session(&self) -> std::io::Result<File> {
        fs::create_dir_all(&self.dir)?;
        let file = File::create(self.lock_file(&self.session))?;
        locks::claim(&file);
        Ok(file)
    }

    /// Whether a running app, this one included, is using the session's entries.
    fn in_use(&self, session: &str) -> bool {
        session == self.session || File::open(self.lock_file(session)).is_ok_and(|file| locks::is_claimed(&file))
    }

    /// Every entry's file, of all projects and sessions.
    fn entries(&self) -> Vec<EntryFile> {
        let Ok(files) = fs::read_dir(&self.dir) else { return Vec::new() };
        files
            .flatten()
            .filter_map(|file| {
                let name = file.file_name().into_string().ok()?;
                let mut parts = name.strip_suffix(".json")?.split('.');
                let (project, session, id) = (parts.next()?, parts.next()?, parts.next()?);
                let meta = file.metadata().ok()?;
                if project.is_empty() || parts.next().is_some() || check_id(id).is_err() || !meta.is_file() {
                    return None;
                }
                Some(EntryFile {
                    file: file.path(),
                    project: project.into(),
                    session: session.into(),
                    id: id.into(),
                    bytes: meta.len(),
                    modified: meta.modified().unwrap_or(UNIX_EPOCH),
                })
            })
            .collect()
    }

    /// Bring the journal back within its limits: see the module's documentation.
    fn prune(&self) {
        let older = |time: SystemTime, age| SystemTime::now().duration_since(time).is_ok_and(|past| past > age);
        let mut in_use: HashMap<String, bool> = HashMap::new();
        let mut entries = self.entries();
        entries.sort_by_key(|e| std::cmp::Reverse(e.modified));
        let (used, mut left): (Vec<_>, Vec<_>) = entries
            .into_iter()
            .partition(|e| *in_use.entry(e.session.clone()).or_insert_with(|| self.in_use(&e.session)));
        let mut bytes: u64 = used.iter().map(|e| e.bytes).sum();
        let mut count = used.len();
        left.retain(|entry| {
            bytes += entry.bytes;
            count += 1;
            let keep =
                bytes <= self.limits.bytes && count <= self.limits.entries && !older(entry.modified, self.limits.age);
            if !keep {
                bytes -= entry.bytes;
                count -= 1;
                let _ = fs::remove_file(&entry.file);
            }
            keep
        });

        let Ok(files) = fs::read_dir(&self.dir) else { return };
        for file in files.flatten() {
            let name = file.file_name().to_string_lossy().into_owned();
            if !file.metadata().and_then(|m| m.modified()).is_ok_and(|time| older(time, LEFTOVER_AGE)) {
                continue;
            }
            let ended = name
                .strip_suffix(".lock")
                .is_some_and(|session| !left.iter().any(|e| e.session == session) && !self.in_use(session));
            if ended || (name.starts_with('.') && name.ends_with(".tmp")) {
                let _ = fs::remove_file(file.path());
            }
        }
    }
}

fn read_entry(file: &Path) -> Option<Stored> {
    let stored: Stored = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
    (stored.format == ENTRY_VERSION).then_some(stored)
}

/// Names the project by its folder's real path, so every way to open the folder finds its entries.
fn project_key(scope: &Scope) -> String {
    version_of(scope.root().as_os_str().as_encoded_bytes())[..32].to_string()
}

pub(crate) fn check_id(id: &str) -> Result<(), CoreError> {
    if id.len() == 32 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        Ok(())
    } else {
        Err(CoreError::invalid("a recovery id is 32 lowercase hex digits"))
    }
}

fn millis(time: SystemTime) -> f64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as f64).unwrap_or(0.0)
}
