//! A TeX Live of the app's own, for people who have none that works: installed for this user only,
//! without an administrator, kept up to date with the app, and extended when a document needs more.
//!
//! ```text
//! tex/
//!   managed.json       which installation is in use, and every package in it with its checksum
//!   folders.json       which of the folders here the app made (see [`folders`])
//!   2025-1/            the installation (a TeX Live tree)
//!   downloads/         archives, until they are installed; those of an interrupted download stay
//!   work-1/            the setup programs' own files, while they run
//!   setup.log          what they printed last
//!   *.lock             see [`crate::locks`]
//! ```
//!
//! **Everything has a checksum the app knows** (see [`snapshot`]), so it doesn't matter who a download comes
//! from. **An installation counts only once it is recorded** in `managed.json`, which happens after its
//! programs have run. Whatever is interrupted before that is deleted or started over, and the archives that
//! were downloaded are used again. An update is a new installation next to the old one, which stays in use
//! until then. A package is added to the installation in use, while no build runs. If that is cut short, it
//! is finished when the app starts next.
//!
//! **Only this folder is ever changed.** Other TeX installations, the user's own packages, `PATH` and
//! projects are left alone. Setup and downloads never run for a document: builds have no network and can't
//! change the installation (see [`crate::sandbox`]), and only the user can ask for a package.
//!
//! One running app works on it at a time, and the others see what it did.

mod database;
mod download;
mod folders;
mod setup;
pub mod snapshot;

use crate::appdata;
use crate::error::{CoreError, ErrorCode};
use crate::locks::{self, Held, Kind, NoLock};
use crate::process::{CancelToken, Program, ToolchainSearch};
use crate::sandbox::{path_for_programs, plain_path, release_paths_for_programs, system_dirs};
use crate::toolchain::detect;
use database::{Database, SCHEME};
use download::{Downloads, bytes_there, cancelled, disk, hex, is_right, kept_at};
use folders::{is_tree, remove_file};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use setup::{Setup, archive_of};
use snapshot::{RemoteFile, Snapshot};
use std::collections::BTreeSet;
use std::fs;
use std::io::{ErrorKind, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};
use ts_rs::TS;

const FOLDER: &str = "tex";
const RECORD_FILE: &str = "managed.json";
const RECORD_VERSION: u64 = 1;
const WORK_LOCK: &str = "work.lock";
const USE_LOCK: &str = "in-use.lock";
const SETUP_LOG: &str = "setup.log";
/// How long the archives of an interrupted download are kept.
const KEEP_DOWNLOADS: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How long the installation's programs may take to answer. Biber unpacks itself when it first runs, and
/// the system checks every file of it.
const PATIENCE: Duration = Duration::from_secs(120);
/// How long to wait for builds that use an installation before it is deleted.
const BUILDS_END: Duration = Duration::from_secs(10);
/// How long a build waits for a package to be added, or an installation to be deleted.
const CHANGE_ENDS: Duration = Duration::from_secs(60);
/// The most packages one request may ask for.
pub const MAX_PACKAGES: usize = 64;

/// The app's own TeX Live, as the UI shows it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManagedTexStatus {
    /// Whether the app can install TeX Live on this kind of computer.
    pub available: bool,
    /// What installing it takes.
    pub offer: ManagedTexOffer,
    pub installed: Option<ManagedTexInstallation>,
    /// What is being done right now.
    pub work: Option<ManagedTexWork>,
    /// Another running app is working on it.
    pub busy_elsewhere: bool,
    /// Why the last thing asked for wasn't done. `null` if it was, or was cancelled.
    pub problem: Option<CoreError>,
    /// How the last thing asked for here ended.
    pub finished: Option<ManagedTexFinished>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManagedTexFinished {
    /// The [`ManagedTexWork::id`] it had.
    pub id: u32,
    pub outcome: ManagedTexOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ManagedTexOutcome {
    Done,
    /// [`ManagedTexStatus::problem`] says why.
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManagedTexOffer {
    /// The TeX Live release, such as `2025`.
    pub release: String,
    /// About how much is downloaded.
    #[ts(type = "number")]
    pub download_bytes: u64,
    /// About how much space it takes once installed.
    #[ts(type = "number")]
    pub disk_bytes: u64,
    /// How much of an interrupted download is there already.
    #[ts(type = "number")]
    pub kept_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManagedTexInstallation {
    pub release: String,
    /// The folder it is in, to show.
    pub location: String,
    pub packages: u32,
    #[ts(type = "number")]
    pub disk_bytes: u64,
    /// This version of the app comes with another release.
    pub outdated: bool,
    /// Some of its files are gone, so it has to be installed again.
    pub damaged: bool,
    /// Packages that were being added when that was interrupted. Adding them again finishes it.
    pub unfinished: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManagedTexWork {
    /// Tells it from everything else asked for while this app runs.
    pub id: u32,
    pub kind: ManagedTexTask,
    pub step: ManagedTexStep,
    /// Bytes downloaded, or packages installed. Zero of zero while that can't be told.
    #[ts(type = "number")]
    pub done: u64,
    #[ts(type = "number")]
    pub total: u64,
    /// The packages being added.
    pub packages: Vec<String>,
    /// Whether it can be cancelled now. Not while an installation that is in use is being changed.
    pub cancellable: bool,
    /// It was cancelled and is about to stop.
    pub cancelling: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ManagedTexTask {
    /// Also when it takes the place of an older installation.
    Install,
    AddPackages,
    Remove,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ManagedTexStep {
    Downloading,
    /// For documents that are being compiled, before the installation they use is changed.
    Waiting,
    Installing,
    /// Preparing and trying out the programs, or cleaning up.
    Finishing,
}

/// A package that has a file a document needs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct TexPackage {
    pub name: String,
    /// One line on what it is for.
    pub summary: String,
    /// Which of the files asked for it has.
    pub files: Vec<String>,
    /// Its download, with what else it needs.
    #[ts(type = "number")]
    pub download_bytes: u64,
}

/// `managed.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    version: u64,
    snapshot: String,
    release: String,
    platform: String,
    /// The checksum of the package database that everything was checked against.
    database_sha512: String,
    /// In the same folder as this file.
    folder: String,
    /// The packages asked for, besides the app's own choice.
    added: Vec<String>,
    /// Those being added right now, or when that was interrupted.
    adding: Vec<String>,
    /// All that is installed.
    packages: Vec<RecordedPackage>,
    disk_bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct RecordedPackage {
    name: String,
    revision: String,
    bytes: u64,
    sha512: String,
}

/// What `managed.json` says.
enum Found {
    Nothing,
    Installed(Record),
    /// It makes no sense, so nothing is installed as far as the app is concerned.
    Damaged,
    /// It can't be read, or not by this version. What it stands for is left alone.
    Unknown(CoreError),
}

#[derive(Default)]
struct State {
    work: Option<Work>,
    problem: Option<CoreError>,
    finished: Option<ManagedTexFinished>,
    /// How many things were asked for.
    asked: u32,
}

struct Work {
    shown: ManagedTexWork,
    cancel: CancelToken,
}

/// The app's own TeX Live, in the user's local data folder.
pub struct ManagedTex {
    dir: PathBuf,
    snapshot: Snapshot,
    state: Mutex<State>,
    /// Told when work is done.
    idle: Condvar,
    /// The database last read, by its checksum. Reading it takes a moment.
    database: Mutex<Option<(String, Arc<Database>)>>,
}

/// A folder for setup's own files, deleted with this.
struct WorkFolder<'a> {
    dir: &'a Path,
    name: String,
}

impl Drop for WorkFolder<'_> {
    fn drop(&mut self) {
        let _ = folders::delete(self.dir, &self.name);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ManagedTex {
    /// `local_data_dir` should be on this computer: a folder that follows the user to others would take
    /// hundreds of megabytes along.
    pub fn new(local_data_dir: impl Into<PathBuf>) -> Arc<Self> {
        Self::with_snapshot(local_data_dir, Snapshot::pinned())
    }

    pub fn with_snapshot(local_data_dir: impl Into<PathBuf>, snapshot: Snapshot) -> Arc<Self> {
        Arc::new(Self {
            dir: local_data_dir.into().join(FOLDER),
            snapshot,
            state: Mutex::default(),
            idle: Condvar::new(),
            database: Mutex::default(),
        })
    }

    fn look(&self) -> Found {
        #[derive(Deserialize)]
        struct AnyVersion {
            version: u64,
        }
        match folders::is_there(&self.dir) {
            Ok(true) => {}
            Ok(false) => return Found::Nothing,
            Err(e) => return Found::Unknown(e),
        }
        let text = match appdata::contents(&self.dir.join(RECORD_FILE)) {
            Ok(Some(text)) => text,
            Ok(None) => return Found::Nothing,
            Err(e) => return Found::Unknown(disk(&e)),
        };
        if serde_json::from_slice(&text).is_ok_and(|AnyVersion { version }| version > RECORD_VERSION) {
            return Found::Unknown(CoreError::new(
                ErrorCode::Io,
                "A newer version of Pendulum installed LaTeX here. Use that version to change it.",
            ));
        }
        let record: Option<Record> = serde_json::from_slice(&text).ok();
        // Programs in there are run, and one day it is deleted. So it has to be one that the app made, for
        // this kind of computer.
        let ours = |record: &Record| {
            record.version == RECORD_VERSION
                && is_tree(&record.folder)
                && Some(&*record.platform) == snapshot::platform()
                && folders::owned(&self.dir).contains(&record.folder)
        };
        record.filter(ours).map_or(Found::Damaged, Found::Installed)
    }

    fn record(&self) -> Option<Record> {
        if let Found::Installed(record) = self.look() { Some(record) } else { None }
    }

    fn save(&self, record: &Record) -> Result<(), CoreError> {
        appdata::update(&self.dir, RECORD_FILE, "the TeX installation's record", |_: Option<Record>| record.clone())
    }

    /// The folder with the installation's programs, if it really is in the installation.
    fn programs(&self, record: &Record) -> Option<PathBuf> {
        let programs = setup::programs(&self.dir.join(&record.folder), &record.platform);
        let real = setup::programs(&self.dir.canonicalize().ok()?.join(&record.folder), &record.platform);
        (programs.canonicalize().ok()? == real).then_some(programs)
    }

    /// Whether it can be used at all.
    fn is_there(&self, record: &Record) -> bool {
        self.programs(record).is_some_and(|dir| dir.join(Program::Pdflatex.file_name()).is_file())
    }

    /// The folder for downloads, which need not be there. Nothing is read or deleted through a link in its place.
    fn downloads(&self) -> Result<PathBuf, CoreError> {
        let downloads = self.dir.join("downloads");
        folders::is_there(&self.dir)?;
        folders::is_there(&downloads)?;
        Ok(downloads)
    }

    /// Whether nothing is missing that installing it again would bring back.
    fn is_whole(&self, record: &Record) -> bool {
        let programs = self.programs(record);
        let list = &self.snapshot.database;
        let has_list = self.downloads().is_ok_and(|downloads| {
            fs::metadata(kept_at(&downloads, list)).is_ok_and(|file| file.is_file() && file.len() == list.bytes)
        });
        // The list of another release is of no use, and neither is a warning about that.
        programs.is_some_and(|dir| Program::ALL.iter().all(|program| dir.join(program.file_name()).is_file()))
            && (has_list || record.snapshot != self.snapshot.id)
    }

    /// `search`, looking at the app's own installation first, if there is one. The user asked for it, so
    /// it is used even if another one appeared since.
    pub fn search(&self, search: &ToolchainSearch) -> ToolchainSearch {
        let mut search = search.clone();
        if let Some(record) = self.record().filter(|record| self.is_there(record))
            && let Ok(root) = path_for_programs(&self.dir)
        {
            search.dirs.insert(0, setup::programs(&root.join(&record.folder), &record.platform));
            search.timeout = search.timeout.max(PATIENCE);
        }
        search
    }

    /// Whether `program` is of the app's own installation.
    pub fn has(&self, program: &Path) -> bool {
        let real = |path: &Path| path.canonicalize().ok().map(|path| plain_path(&path));
        // Its folder, since a program can be a link to a script elsewhere in the installation.
        let folder = program.parent().and_then(real);
        folder.zip(real(&self.dir)).is_some_and(|(folder, dir)| folder.starts_with(dir))
    }

    /// [`Self::search`], and what keeps the installation as it is until that is dropped. Waits while it is being
    /// changed, which doesn't take long. An error while it can't be relied on: the programs must not run then.
    pub fn use_in(&self, search: &ToolchainSearch) -> Result<(ToolchainSearch, Held), CoreError> {
        if self.record().is_none() {
            return Ok((search.clone(), Held::nothing()));
        }
        let wait = |waited| waited < CHANGE_ENDS && !search.cancel.is_cancelled();
        let held = locks::strictly(&self.dir.join(USE_LOCK), Kind::Shared, &wait).map_err(|e| match e {
            NoLock::Taken => CoreError::new(
                ErrorCode::ProcessFailed,
                "Pendulum's LaTeX is being replaced or removed. Compile again once that is done.",
            ),
            NoLock::Unusable(e) => disk(&e),
        })?;
        // It may be another one by now, or none.
        if let Some(record) = self.record().filter(|record| !record.adding.is_empty() && self.is_there(record)) {
            let message = format!(
                "Pendulum's LaTeX can't be used yet, because adding {} to it was interrupted. Finish that in Compile Settings.",
                record.adding.join(", ")
            );
            return Err(CoreError::new(ErrorCode::ProcessFailed, message));
        }
        Ok((self.search(search), held))
    }

    /// Whether the app can install TeX Live on this kind of computer.
    pub fn is_available(&self) -> bool {
        snapshot::platform().is_some()
    }

    pub fn status(&self) -> ManagedTexStatus {
        let (record, unusable) = match self.look() {
            Found::Nothing => (None, None),
            Found::Installed(record) => (Some(record), None),
            Found::Unknown(why) => (None, Some(why)),
            Found::Damaged => {
                let why = "Pendulum's record of its LaTeX is damaged. Install LaTeX again.";
                (None, Some(CoreError::new(ErrorCode::Io, why)))
            }
        };
        // Read before looking whether someone else is at it, which this app's own work would seem to be.
        let (work, problem, finished) = {
            let state = lock(&self.state);
            (state.work.as_ref().map(|work| work.shown.clone()), state.problem.clone(), state.finished)
        };
        let work_lock = self.dir.join(WORK_LOCK);
        let busy_elsewhere = work.is_none()
            && fs::File::open(work_lock).is_ok_and(|file| locks::is_claimed(&file))
            && !self.is_working();
        let size = self.snapshot.size;
        let kept = self.downloads().map_or(0, |downloads| {
            let files = folders::downloads(&downloads);
            let all: u64 = files.iter().filter_map(|file| fs::symlink_metadata(file).ok()).map(|file| file.len()).sum();
            // The list of packages stays there on purpose.
            all.saturating_sub(bytes_there(&downloads, &self.snapshot.database))
        });
        ManagedTexStatus {
            available: self.is_available(),
            offer: ManagedTexOffer {
                release: self.snapshot.release.clone(),
                download_bytes: size.download,
                disk_bytes: size.disk,
                kept_bytes: kept.min(size.download),
            },
            installed: record.map(|record| ManagedTexInstallation {
                location: self.dir.join(&record.folder).display().to_string(),
                outdated: record.snapshot != self.snapshot.id,
                damaged: !self.is_whole(&record),
                packages: record.packages.len() as u32,
                release: record.release,
                disk_bytes: record.disk_bytes,
                unfinished: if work.is_none() { record.adding } else { Vec::new() },
            }),
            work,
            busy_elsewhere,
            problem: problem.or(unusable),
            finished,
        }
    }

    pub fn is_working(&self) -> bool {
        lock(&self.state).work.is_some()
    }

    /// Install TeX Live in the background, or replace the installation there is with this version of the
    /// app's. [`Self::status`] says how it goes.
    pub fn install(self: &Arc<Self>) -> Result<(), CoreError> {
        let platform = platform()?;
        if let Found::Unknown(why) = self.look() {
            return Err(why);
        }
        if cfg!(unix) && setup::system_perl().is_none() {
            return Err(CoreError::new(
                ErrorCode::NotFound,
                "LaTeX needs Perl, which isn't installed. Install the perl package with your system's package manager, then try again.",
            ));
        }
        self.start(ManagedTexTask::Install, Vec::new(), move |tex, cancel| tex.do_install(platform, cancel))
    }

    /// Add packages to the installation in the background. They must be ones the database has.
    pub fn add_packages(self: &Arc<Self>, packages: Vec<String>) -> Result<(), CoreError> {
        let record = self.record().filter(|record| self.is_there(record)).ok_or_else(not_installed)?;
        let database = self.known_database(&record)?;
        if let Some(unknown) = packages.iter().find(|name| !database.has_for_documents(name)) {
            return Err(CoreError::new(ErrorCode::NotFound, format!("TeX Live has no package named {unknown:?}")));
        }
        self.start(ManagedTexTask::AddPackages, packages.clone(), move |tex, cancel| tex.do_add(&packages, cancel))
    }

    /// Delete the installation, and what is left of downloads, in the background.
    pub fn remove(self: &Arc<Self>) -> Result<(), CoreError> {
        self.check_removable()?;
        self.start(ManagedTexTask::Remove, Vec::new(), |tex, _| tex.do_remove())
    }

    /// Without a record that makes sense, nobody knows what would be deleted.
    fn check_removable(&self) -> Result<(), CoreError> {
        match self.look() {
            Found::Nothing | Found::Installed(_) => Ok(()),
            Found::Unknown(why) => Err(why),
            Found::Damaged => Err(CoreError::new(
                ErrorCode::Io,
                "Pendulum's record of its LaTeX is damaged. Install LaTeX again, then it can be removed.",
            )),
        }
    }

    /// Stop what is being done, if that can be stopped now.
    pub fn cancel(&self) {
        if let Some(work) = lock(&self.state).work.as_mut().filter(|work| work.shown.cancellable) {
            work.cancel.cancel();
            work.shown.cancelling = true;
        }
    }

    /// From here on it can't be cancelled, only end with the app.
    fn go_through(&self) -> Result<(), CoreError> {
        if let Some(work) = &mut lock(&self.state).work {
            if work.cancel.is_cancelled() {
                return Err(cancelled());
            }
            work.shown.cancellable = false;
        }
        Ok(())
    }

    /// Stop, and wait up to `limit` for that. The app is about to end.
    pub fn shut_down(&self, limit: Duration) -> bool {
        if let Some(work) = lock(&self.state).work.as_ref().filter(|work| work.shown.kind != ManagedTexTask::Remove) {
            work.cancel.cancel();
        }
        let waited = self.idle.wait_timeout_while(lock(&self.state), limit, |state| state.work.is_some());
        let idle = waited.unwrap_or_else(PoisonError::into_inner).0.work.is_none();
        release_paths_for_programs();
        idle
    }

    /// The packages with these files, which a build couldn't find. Files that no package has, or that are
    /// installed already, are left out.
    pub fn find_packages(&self, files: &[String]) -> Result<Vec<TexPackage>, CoreError> {
        let record = self.record().ok_or_else(not_installed)?;
        let database = self.known_database(&record)?;
        let there: BTreeSet<&str> = record.packages.iter().map(|package| package.name.as_str()).collect();
        let mut found: Vec<TexPackage> = Vec::new();
        for file in files {
            let Some(package) = database.package_with(file).filter(|package| !there.contains(package.name)) else {
                continue;
            };
            if let Some(known) = found.iter_mut().find(|known| known.name == package.name) {
                known.files.push(file.clone());
                continue;
            }
            let all = database.with_dependencies([package.name], &record.platform);
            let new = all.iter().filter(|name| !there.contains(name.as_str())).filter_map(|name| database.get(name));
            found.push(TexPackage {
                name: package.name.into(),
                summary: package.summary().into(),
                files: vec![file.clone()],
                download_bytes: new.map(|package| package.bytes()).sum(),
            });
        }
        Ok(found)
    }

    /// Put in order what an interrupted app left behind: delete unfinished installations and old downloads, and
    /// finish adding packages, if all of them are here. Does nothing while anyone is working.
    pub fn tidy(self: &Arc<Self>) {
        if !matches!(folders::is_there(&self.dir), Ok(true)) || self.is_working() {
            return;
        }
        let Ok(alone) = self.work_alone() else { return };
        let current = match self.look() {
            Found::Nothing => None,
            Found::Installed(record) => Some(record),
            // Who knows what the folders are for.
            Found::Damaged | Found::Unknown(_) => return,
        };
        let _ = self.delete_folders_except(current.as_ref().map(|record| &*record.folder), Duration::ZERO);
        let Ok(downloads) = self.downloads() else { return };
        let list = kept_at(&downloads, &self.snapshot.database);
        for file in folders::downloads(&downloads) {
            // What is installed needs it as long as it is there.
            if current.is_some() && file == list {
                continue;
            }
            let changed = fs::symlink_metadata(&file).and_then(|file| file.modified());
            if changed.is_ok_and(|at| SystemTime::now().duration_since(at).is_ok_and(|age| age > KEEP_DOWNLOADS)) {
                let _ = fs::remove_file(file);
            }
        }
        drop(alone);
        // The user asked for these, and it takes no download.
        if let Some(record) = current.filter(|record| !record.adding.is_empty() && self.is_there(record))
            && let Ok(database) = self.known_database(&record)
        {
            let archives = archives(&database, &missing(&record, &record.adding, &database));
            let is_here = |file: &RemoteFile| {
                let kept = kept_at(&downloads, file);
                kept.is_file() && is_right(&kept, file).unwrap_or(false)
            };
            if archives.iter().all(is_here) {
                let packages = record.adding;
                let _ = self.start(ManagedTexTask::AddPackages, packages.clone(), move |tex, cancel| {
                    tex.do_add(&packages, cancel)
                });
            }
        }
    }

    fn start(
        self: &Arc<Self>,
        kind: ManagedTexTask,
        packages: Vec<String>,
        work: impl FnOnce(&Self, &CancelToken) -> Result<(), CoreError> + Send + 'static,
    ) -> Result<(), CoreError> {
        let busy = || CoreError::new(ErrorCode::AlreadyExists, "Pendulum is already working on its TeX installation.");
        let mut state = lock(&self.state);
        if state.work.is_some() {
            return Err(busy());
        }
        folders::have(&self.dir)?;
        // Taken before saying yes, so another window's work is reported at once.
        let alone = self.work_alone().map_err(|e| match e {
            NoLock::Taken => busy(),
            NoLock::Unusable(e) => disk(&e),
        })?;
        let cancel = CancelToken::default();
        state.asked += 1;
        let id = state.asked;
        let shown = ManagedTexWork {
            id,
            kind,
            step: if kind == ManagedTexTask::Remove { ManagedTexStep::Finishing } else { ManagedTexStep::Downloading },
            done: 0,
            total: 0,
            packages,
            cancellable: kind != ManagedTexTask::Remove,
            cancelling: false,
        };
        state.work = Some(Work { shown, cancel: cancel.clone() });
        state.problem = None;
        drop(state);
        let tex = Arc::clone(self);
        std::thread::spawn(move || {
            let done = catch_unwind(AssertUnwindSafe(|| work(&tex, &cancel)))
                .unwrap_or_else(|_| Err(CoreError::new(ErrorCode::Io, "Pendulum hit an unexpected problem.")));
            drop(alone);
            *lock(&tex.database) = None; // it is large, and seldom needed again soon
            let mut state = lock(&tex.state);
            state.work = None;
            let outcome = match &done {
                Ok(()) => ManagedTexOutcome::Done,
                Err(_) if cancel.is_cancelled() => ManagedTexOutcome::Cancelled,
                Err(_) => ManagedTexOutcome::Failed,
            };
            state.finished = Some(ManagedTexFinished { id, outcome });
            state.problem = done.err().filter(|_| outcome == ManagedTexOutcome::Failed);
            tex.idle.notify_all();
        });
        Ok(())
    }

    fn work_alone(&self) -> Result<Held, NoLock> {
        locks::strictly(&self.dir.join(WORK_LOCK), Kind::Alone, &|_| false)
    }

    fn show(&self, step: ManagedTexStep, done: u64, total: u64) {
        if let Some(work) = &mut lock(&self.state).work {
            work.shown = ManagedTexWork { step, done, total, ..work.shown.clone() };
        }
    }

    fn do_install(&self, platform: &'static str, cancel: &CancelToken) -> Result<(), CoreError> {
        let before = match self.look() {
            Found::Unknown(why) => return Err(why),
            // Whatever is there stays until the new one works.
            Found::Damaged => None,
            Found::Nothing => {
                let _ = self.delete_folders_except(None, Duration::ZERO);
                None
            }
            Found::Installed(record) => {
                // What an earlier attempt left.
                let _ = self.delete_folders_except(Some(&record.folder), Duration::ZERO);
                Some(record)
            }
        };

        let base = [self.snapshot.database.clone(), self.snapshot.installer.clone()];
        let first = AtomicU64::new(0);
        self.download(&base, cancel, &first, self.snapshot.size.download)?;
        let database = self.database(&self.snapshot.database, &self.snapshot.database_sha512)?;

        let added = before.as_ref().map(|record| [&record.added[..], &record.adding[..]].concat()).unwrap_or_default();
        // One that another release doesn't have any more is left out.
        let added: BTreeSet<String> = added.into_iter().filter(|name| database.get(name).is_some()).collect();
        let added = Vec::from_iter(added);
        let wanted: Vec<String> = [&self.snapshot.packages[..], &added[..]].concat();
        let own = ["texlive.infra", "texlive-scripts", "kpathsea", "hyphen-base", SCHEME].into_iter();
        // The installer adds these on Windows whatever it is asked.
        let windows = ["tlperl.windows", "tlgs.windows"].into_iter().filter(|_| platform == "windows");
        let names = wanted.iter().map(String::as_str).chain(own).chain(windows);
        let packages = database.with_dependencies(names, platform);
        let archives = archives(&database, &packages);
        let total = base.iter().chain(&archives).map(|file| file.bytes).sum();
        self.download(&archives, cancel, &first, total)?;

        self.show(ManagedTexStep::Installing, 0, packages.len() as u64);
        let work = self.work_folder()?;
        let folder = folders::claim(&self.dir, &self.snapshot.release)?;
        let tree = self.dir.join(&folder);
        let installed = self
            .with_setup(&database, &self.snapshot, platform, &work.name, cancel, |setup, root, heard| {
                setup.install(&root.join(&folder), &wanted, &packages, heard)
            })
            .and_then(|()| {
                self.show(ManagedTexStep::Finishing, 0, 0);
                self.check(&tree, &folder, platform, &database, &packages, cancel)
            })
            .and_then(|()| {
                self.go_through()?;
                self.save(&Record {
                    version: RECORD_VERSION,
                    snapshot: self.snapshot.id.clone(),
                    release: self.snapshot.release.clone(),
                    platform: platform.into(),
                    database_sha512: self.snapshot.database_sha512.clone(),
                    folder: folder.clone(),
                    added,
                    adding: Vec::new(),
                    packages: recorded(&database, &packages),
                    disk_bytes: folder_size(&tree),
                })
            });
        drop(work);
        if let Err(e) = installed {
            let _ = folders::delete(&self.dir, &folder);
            return Err(e);
        }
        // From here on it is installed. What can't be deleted now is next time.
        self.discard_archives();
        let _ = self.delete_folders_except(Some(&folder), BUILDS_END);
        Ok(())
    }

    fn do_add(&self, packages: &[String], cancel: &CancelToken) -> Result<(), CoreError> {
        let mut record = self.record().ok_or_else(not_installed)?;
        let database = self.known_database(&record)?;
        let new = missing(&record, packages, &database);
        let archives = archives(&database, &new);
        self.download(&archives, cancel, &AtomicU64::new(0), archives.iter().map(|file| file.bytes).sum())?;

        let work = self.work_folder()?;
        // Builds that run now would see files change under them, and others wait until it is done.
        self.show(ManagedTexStep::Waiting, 0, 0);
        let _unused = self.wait_for_builds(&|_| !cancel.is_cancelled())?;
        self.go_through()?;
        self.show(ManagedTexStep::Installing, 0, new.len() as u64);
        // From here until it is done, the installation may have half of a package.
        record.adding = [&record.adding[..], packages].concat();
        record.adding.sort();
        record.adding.dedup();
        self.save(&record)?;
        let folder = record.folder.clone();
        let platform = record.platform.clone();
        let done = self
            .with_setup(&database, &self.snapshot, &platform, &work.name, cancel, |setup, root, heard| {
                setup.add(&root.join(&folder), &new, heard)
            })
            .and_then(|()| self.check_packages(&self.dir.join(&folder), &database, &new));
        drop(work);
        done?;
        self.show(ManagedTexStep::Finishing, 0, 0);
        record.adding.retain(|name| !packages.contains(name));
        record.added.extend(packages.iter().cloned());
        record.added.sort();
        record.added.dedup();
        record.packages.retain(|package| !new.contains(&package.name));
        record.packages.extend(recorded(&database, &new));
        record.packages.sort_by(|a, b| a.name.cmp(&b.name));
        record.disk_bytes = folder_size(&self.dir.join(&folder));
        self.save(&record)?;
        self.discard_archives();
        Ok(())
    }

    fn do_remove(&self) -> Result<(), CoreError> {
        // Builds that run now would fail halfway, and on Windows keep files from being deleted.
        let _unused = self.wait_for_builds(&|waited| waited < BUILDS_END)?;
        // Another window may have changed it since it was asked for.
        self.check_removable()?;
        release_paths_for_programs();
        remove_file(&self.dir.join(RECORD_FILE)).map_err(|e| disk(&e))?;
        for folder in folders::owned(&self.dir) {
            folders::delete(&self.dir, &folder)?;
        }
        folders::forget(&self.dir)?;
        // A link in its place isn't the app's.
        if let Ok(downloads) = self.downloads() {
            for file in folders::downloads(&downloads) {
                fs::remove_file(file).map_err(|e| disk(&e))?;
            }
            let _ = fs::remove_dir(downloads); // unless there is something else in it
        }
        match remove_file(&self.dir.join(SETUP_LOG)) {
            Err(e) if e.kind() != ErrorKind::IsADirectory => Err(disk(&e)),
            _ => Ok(()), // a folder of that name isn't the app's
        }
    }

    /// Download `files`, counting from `done` bytes on.
    fn download(
        &self,
        files: &[RemoteFile],
        cancel: &CancelToken,
        done: &AtomicU64,
        total: u64,
    ) -> Result<(), CoreError> {
        let dir = self.downloads()?;
        let progress = |more: i64| {
            let now = done.fetch_add(more as u64, Ordering::Relaxed).wrapping_add(more as u64);
            self.show(ManagedTexStep::Downloading, now, total);
        };
        self.show(ManagedTexStep::Downloading, done.load(Ordering::Relaxed), total);
        Downloads { mirrors: &self.snapshot.mirrors, dir: &dir, cancel, progress: &progress }.fetch(files)
    }

    /// Run TeX Live's setup programs, on the path they and builds use.
    fn with_setup(
        &self,
        database: &Database,
        snapshot: &Snapshot,
        platform: &str,
        work: &str,
        cancel: &CancelToken,
        run: impl FnOnce(&Setup, &Path, setup::Installed) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        let root = path_for_programs(&self.dir).map_err(|e| disk(&e))?;
        let setup = Setup {
            snapshot,
            platform,
            database,
            downloads: &self.downloads()?,
            work: &root.join(work),
            log: &self.dir.join(SETUP_LOG),
            cancel,
        };
        run(&setup, &root, &mut |done, total| {
            // The last ones are followed by the longest part, which says nothing.
            if done < total {
                self.show(ManagedTexStep::Installing, done.into(), total.into());
            } else {
                self.show(ManagedTexStep::Finishing, 0, 0);
            }
        })
    }

    /// Whether everything is in the new installation and its programs run.
    fn check(
        &self,
        tree: &Path,
        folder: &str,
        platform: &str,
        database: &Database,
        packages: &BTreeSet<String>,
        cancel: &CancelToken,
    ) -> Result<(), CoreError> {
        self.check_packages(tree, database, packages)?;
        let root = path_for_programs(&self.dir).map_err(|e| disk(&e))?;
        let bin = setup::programs(&root.join(folder), platform);
        // The system's Perl runs latexmk. Any other TeX there doesn't count.
        let dirs = std::iter::once(bin.clone()).chain(system_dirs()).collect();
        let found =
            detect(&ToolchainSearch { timeout: PATIENCE, cancel: cancel.clone(), ..ToolchainSearch::new(dirs) });
        for program in Program::ALL {
            if found.path(program).is_none_or(|path| !path.starts_with(&bin)) {
                let why = found.tool_status(program).problem.unwrap_or_else(|| "it is missing".into());
                let message = format!("LaTeX was installed, but {} doesn't work: {why}.", program.name());
                return Err(CoreError::new(ErrorCode::ProcessFailed, message));
            }
        }
        Ok(())
    }

    /// Whether the installation's own database has these packages, in the right versions.
    fn check_packages(&self, tree: &Path, database: &Database, packages: &BTreeSet<String>) -> Result<(), CoreError> {
        let path = tree.join("tlpkg").join("texlive.tlpdb");
        let there = Database::new(fs::read_to_string(path).map_err(|e| disk(&e))?);
        for package in packages.iter().filter_map(|name| database.get(name)) {
            if there.get(package.name).map(|found| found.revision()) != Some(package.revision()) {
                let message = format!("TeX Live's setup didn't install {} as expected.", package.name);
                return Err(CoreError::new(ErrorCode::ProcessFailed, message));
            }
        }
        Ok(())
    }

    /// The database that the installation in `record` came from.
    fn known_database(&self, record: &Record) -> Result<Arc<Database>, CoreError> {
        if record.snapshot != self.snapshot.id || record.database_sha512 != self.snapshot.database_sha512 {
            // Its packages can't be downloaded any more by what this version of the app knows.
            return Err(CoreError::new(
                ErrorCode::NotFound,
                "Update Pendulum's LaTeX first. Packages can be added to the new version.",
            ));
        }
        self.database(&self.snapshot.database, &self.snapshot.database_sha512)
    }

    fn database(&self, file: &RemoteFile, unpacked_sha512: &str) -> Result<Arc<Database>, CoreError> {
        use sha2::{Digest, Sha512};
        let mut known = lock(&self.database);
        if let Some((sum, database)) = known.as_ref()
            && sum == unpacked_sha512
        {
            return Ok(Arc::clone(database));
        }
        let packed = kept_at(&self.downloads()?, file);
        if !packed.is_file() {
            return Err(CoreError::new(
                ErrorCode::NotFound,
                "Pendulum's list of LaTeX packages is missing. Install LaTeX again in Compile Settings.",
            ));
        }
        let wrong = || {
            // Without it, the installation counts as damaged, and installing it again brings another.
            let _ = fs::remove_file(&packed);
            let why = "Pendulum's list of LaTeX packages is damaged. Install LaTeX again in Compile Settings.";
            CoreError::new(ErrorCode::Io, why)
        };
        let mut text = Vec::new();
        let unpacked = lzma_rust2::XzReader::new(fs::File::open(&packed).map_err(|e| disk(&e))?, false);
        // Far more than it has. What is in there is only trusted after the check.
        unpacked.take(256 * 1024 * 1024).read_to_end(&mut text).map_err(|_| wrong())?;
        let sum = hex(&Sha512::digest(&text));
        if sum != unpacked_sha512 {
            return Err(wrong());
        }
        let database = Arc::new(Database::new(String::from_utf8(text).map_err(|_| wrong())?));
        *known = Some((sum, Arc::clone(&database)));
        Ok(database)
    }

    fn work_folder(&self) -> Result<WorkFolder<'_>, CoreError> {
        let work = WorkFolder { dir: &self.dir, name: folders::claim(&self.dir, "work")? };
        fs::create_dir(self.dir.join(&work.name)).map_err(|e| disk(&e))?;
        Ok(work)
    }

    /// Delete the archives that are installed now. The list of packages stays, to find more in it.
    fn discard_archives(&self) {
        let Ok(downloads) = self.downloads() else { return };
        let list = kept_at(&downloads, &self.snapshot.database);
        for file in folders::downloads(&downloads) {
            if file != list {
                let _ = fs::remove_file(file);
            }
        }
    }

    /// Have the installation for this alone. `go_on` says how long to wait for the builds that use it.
    fn wait_for_builds(&self, go_on: &dyn Fn(Duration) -> bool) -> Result<Held, CoreError> {
        locks::strictly(&self.dir.join(USE_LOCK), Kind::Alone, go_on).map_err(|e| match e {
            NoLock::Taken => {
                CoreError::new(ErrorCode::Io, "A document is being compiled with it. Try again once that is done.")
            }
            NoLock::Unusable(e) => disk(&e),
        })
    }

    /// Delete the app's folders but the installation `current`.
    fn delete_folders_except(&self, current: Option<&str>, limit: Duration) -> Result<(), CoreError> {
        let old: Vec<String> = folders::owned(&self.dir).into_iter().filter(|name| Some(&**name) != current).collect();
        if old.is_empty() {
            return Ok(());
        }
        let _unused = self.wait_for_builds(&|waited| waited < limit)?;
        old.iter().try_for_each(|name| folders::delete(&self.dir, name))
    }
}

fn platform() -> Result<&'static str, CoreError> {
    snapshot::platform().ok_or_else(|| {
        CoreError::new(
            ErrorCode::Forbidden,
            "Pendulum can't install LaTeX on this kind of computer. Install TeX Live yourself.",
        )
    })
}

fn not_installed() -> CoreError {
    CoreError::new(ErrorCode::NotFound, "Pendulum's own LaTeX isn't installed.")
}

/// What has to be installed for `packages`: they and all they need, but for what is there. What was asked for is
/// installed again, in case an earlier attempt was cut short.
fn missing(record: &Record, packages: &[String], database: &Database) -> BTreeSet<String> {
    let there = record.packages.iter().map(|package| &package.name).filter(|name| !packages.contains(name));
    let there: BTreeSet<String> = there.cloned().collect();
    let all = database.with_dependencies(packages.iter().map(String::as_str), &record.platform);
    all.difference(&there).cloned().collect()
}

fn archives(database: &Database, packages: &BTreeSet<String>) -> Vec<RemoteFile> {
    let packages = packages.iter().filter_map(|name| database.get(name));
    packages.filter(|package| package.bytes() > 0).map(archive_of).collect()
}

fn recorded(database: &Database, packages: &BTreeSet<String>) -> Vec<RecordedPackage> {
    let packages = packages.iter().filter_map(|name| database.get(name));
    packages
        .map(|package| RecordedPackage {
            name: package.name.into(),
            revision: package.revision().into(),
            bytes: package.bytes(),
            sha512: package.sha512().into(),
        })
        .collect()
}

/// What the files in a folder add up to, without following links.
fn folder_size(dir: &Path) -> u64 {
    let entries = fs::read_dir(dir).into_iter().flatten().flatten();
    entries
        .map(|entry| match entry.metadata() {
            Ok(entry_is) if entry_is.is_dir() => folder_size(&entry.path()),
            Ok(file) if file.is_file() => file.len(),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
mod tests;
