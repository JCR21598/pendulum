//! A TeX Live of the app's own, for people who have none that works: installed for this user only,
//! without an administrator, kept up to date with the app, and extended when a document needs more.
//!
//! ```text
//! tex/
//!   managed.json       which installation is in use, and every package in it with its checksum
//!   2025-1/            the installation (a TeX Live tree)
//!   downloads/         archives, until they are installed; those of an interrupted download stay
//!   work/              the setup programs' own files, while they run
//!   setup.log          what they printed last
//!   *.lock             see [`crate::locks`]
//! ```
//!
//! **Everything has a checksum the app knows** (see [`snapshot`]), so it doesn't matter who a download comes
//! from. **An installation counts only once it is recorded** in `managed.json`, which happens after its
//! programs have run. Whatever is interrupted before that is deleted or started over, and the archives that
//! were downloaded are used again. An update is a new installation next to the old one, which stays in use
//! until then.
//!
//! **Only this folder is ever changed.** Other TeX installations, the user's own packages, `PATH` and
//! projects are left alone. Setup and downloads never run for a document: builds have no network and can't
//! change the installation (see [`crate::sandbox`]), and only the user can ask for a package.
//!
//! One running app works on it at a time, and the others see what it did.

mod database;
mod download;
mod setup;
pub mod snapshot;

use crate::appdata;
use crate::error::{CoreError, ErrorCode};
use crate::locks::{self, Held};
use crate::process::{CancelToken, Program, ToolchainSearch};
use crate::sandbox::{path_for_programs, plain_path, release_paths_for_programs, system_dirs};
use crate::toolchain::detect;
use database::{Database, SCHEME};
use download::{Downloads, bytes_there, cancelled, disk, kept_at};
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
    /// Its programs are gone, so it has to be installed again.
    pub damaged: bool,
    /// Packages that were being added when that was interrupted. Adding them again finishes it.
    pub unfinished: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ManagedTexWork {
    pub kind: ManagedTexTask,
    pub step: ManagedTexStep,
    /// Bytes downloaded, or packages installed. Zero of zero while that can't be told.
    #[ts(type = "number")]
    pub done: u64,
    #[ts(type = "number")]
    pub total: u64,
    /// The packages being added.
    pub packages: Vec<String>,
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

#[derive(Default)]
struct State {
    work: Option<Work>,
    problem: Option<CoreError>,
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

    fn record(&self) -> Option<Record> {
        let record: Record = appdata::read(&self.dir, RECORD_FILE)?;
        // The folder is deleted one day, so it has to be one of ours.
        (record.version == RECORD_VERSION && is_tree(&record.folder)).then_some(record)
    }

    fn save(&self, record: &Record) -> Result<(), CoreError> {
        appdata::update(&self.dir, RECORD_FILE, "the TeX installation's record", |_: Option<Record>| record.clone())
    }

    fn programs(&self, record: &Record) -> PathBuf {
        setup::programs(&self.dir.join(&record.folder), &record.platform)
    }

    fn is_there(&self, record: &Record) -> bool {
        self.programs(record).join(Program::Pdflatex.file_name()).is_file()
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

    /// Keep the installation from being deleted until this is dropped. `None` if that is happening now.
    pub fn in_use(&self) -> Option<Held> {
        if !self.dir.is_dir() {
            return Some(Held::nothing());
        }
        locks::try_share(&self.dir.join(USE_LOCK))
    }

    /// Whether the app can install TeX Live on this kind of computer.
    pub fn is_available(&self) -> bool {
        snapshot::platform().is_some()
    }

    pub fn status(&self) -> ManagedTexStatus {
        let record = self.record();
        // Read before looking whether someone else is at it, which this app's own work would seem to be.
        let (work, problem) = {
            let state = lock(&self.state);
            (state.work.as_ref().map(|work| work.shown.clone()), state.problem.clone())
        };
        let work_lock = self.dir.join(WORK_LOCK);
        let busy_elsewhere = work.is_none()
            && fs::File::open(work_lock).is_ok_and(|file| locks::is_claimed(&file))
            && !self.is_working();
        let size = self.snapshot.size;
        let downloads = self.dir.join("downloads");
        // The list of packages stays there on purpose.
        let kept = folder_size(&downloads).saturating_sub(bytes_there(&downloads, &self.snapshot.database));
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
                damaged: !self.is_there(&record),
                packages: record.packages.len() as u32,
                release: record.release,
                disk_bytes: record.disk_bytes,
                unfinished: if work.is_none() { record.adding } else { Vec::new() },
            }),
            work,
            busy_elsewhere,
            problem,
        }
    }

    pub fn is_working(&self) -> bool {
        lock(&self.state).work.is_some()
    }

    /// Install TeX Live in the background, or replace the installation there is with this version of the
    /// app's. [`Self::status`] says how it goes.
    pub fn install(self: &Arc<Self>) -> Result<(), CoreError> {
        let platform = platform()?;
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
        if let Some(unknown) = packages.iter().find(|name| database.get(name).is_none()) {
            return Err(CoreError::new(ErrorCode::NotFound, format!("TeX Live has no package named {unknown:?}")));
        }
        self.start(ManagedTexTask::AddPackages, packages.clone(), move |tex, cancel| tex.do_add(&packages, cancel))
    }

    /// Delete the installation, and what is left of downloads, in the background.
    pub fn remove(self: &Arc<Self>) -> Result<(), CoreError> {
        self.start(ManagedTexTask::Remove, Vec::new(), |tex, _| tex.do_remove())
    }

    /// Stop what is being done. Removing can't be stopped.
    pub fn cancel(&self) {
        if let Some(work) = lock(&self.state).work.as_mut().filter(|work| work.shown.kind != ManagedTexTask::Remove) {
            work.cancel.cancel();
            work.shown.cancelling = true;
        }
    }

    /// Stop, and wait up to `limit` for that. The app is about to end.
    pub fn shut_down(&self, limit: Duration) -> bool {
        self.cancel();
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

    /// Delete what an interrupted app left behind: unfinished installations and old downloads. Does nothing
    /// while anyone is working.
    pub fn tidy(&self) {
        if !self.dir.is_dir() || self.is_working() {
            return;
        }
        let Some(_alone) = locks::try_hold(&self.dir.join(WORK_LOCK)) else { return };
        let current = self.record().map(|record| record.folder);
        let _ = self.delete_trees_except(current.as_deref(), Duration::ZERO);
        let _ = remove(&self.dir.join("work"));
        for file in fs::read_dir(self.dir.join("downloads")).into_iter().flatten().flatten() {
            let changed = file.metadata().and_then(|file| file.modified());
            if changed.is_ok_and(|at| SystemTime::now().duration_since(at).is_ok_and(|age| age > KEEP_DOWNLOADS)) {
                let _ = fs::remove_file(file.path());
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
        // Taken before saying yes, so another window's work is reported at once.
        let alone = locks::try_hold(&self.dir.join(WORK_LOCK)).ok_or_else(busy)?;
        let cancel = CancelToken::default();
        let shown = ManagedTexWork {
            kind,
            step: if kind == ManagedTexTask::Remove { ManagedTexStep::Finishing } else { ManagedTexStep::Downloading },
            done: 0,
            total: 0,
            packages,
            cancelling: false,
        };
        *state = State { work: Some(Work { shown, cancel: cancel.clone() }), problem: None };
        drop(state);
        let tex = Arc::clone(self);
        std::thread::spawn(move || {
            let done = catch_unwind(AssertUnwindSafe(|| work(&tex, &cancel)))
                .unwrap_or_else(|_| Err(CoreError::new(ErrorCode::Io, "Pendulum hit an unexpected problem.")));
            drop(alone);
            *lock(&tex.database) = None; // it is large, and seldom needed again soon
            let mut state = lock(&tex.state);
            state.work = None;
            state.problem = done.err().filter(|_| !cancel.is_cancelled());
            tex.idle.notify_all();
        });
        Ok(())
    }

    fn show(&self, step: ManagedTexStep, done: u64, total: u64) {
        if let Some(work) = &mut lock(&self.state).work {
            work.shown = ManagedTexWork { step, done, total, ..work.shown.clone() };
        }
    }

    fn do_install(&self, platform: &'static str, cancel: &CancelToken) -> Result<(), CoreError> {
        let before = self.record();
        // What an earlier attempt left. The installation in use stays until the new one works.
        let _ = self.delete_trees_except(before.as_ref().map(|record| record.folder.as_str()), Duration::ZERO);
        let work = self.fresh_work_folder()?;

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
        let folder = self.free_tree_name();
        let tree = self.dir.join(&folder);
        let installed = self
            .with_setup(&database, &self.snapshot, platform, &work, cancel, |setup, root, heard| {
                setup.install(&root.join(&folder), &wanted, &packages, heard)
            })
            .and_then(|()| {
                self.show(ManagedTexStep::Finishing, 0, 0);
                self.check(&tree, &folder, platform, &database, &packages, cancel)
            })
            .and_then(|()| {
                if cancel.is_cancelled() {
                    return Err(cancelled());
                }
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
        let _ = remove(&work);
        if let Err(e) = installed {
            let _ = remove(&tree);
            return Err(e);
        }
        // From here on it is installed. What can't be deleted now is next time.
        self.discard_archives();
        let _ = self.delete_trees_except(Some(&folder), BUILDS_END);
        Ok(())
    }

    fn do_add(&self, packages: &[String], cancel: &CancelToken) -> Result<(), CoreError> {
        let mut record = self.record().ok_or_else(not_installed)?;
        let work = self.fresh_work_folder()?;
        let database = self.known_database(&record)?;
        let there: BTreeSet<String> = record
            .packages
            .iter()
            .map(|package| package.name.clone())
            .filter(|name| !packages.contains(name))
            .collect();
        let all = database.with_dependencies(packages.iter().map(String::as_str), &record.platform);
        let new: BTreeSet<String> = all.difference(&there).cloned().collect();
        let archives = archives(&database, &new);
        self.download(&archives, cancel, &AtomicU64::new(0), archives.iter().map(|file| file.bytes).sum())?;

        self.show(ManagedTexStep::Installing, 0, new.len() as u64);
        // From here until it is done, the installation may have half of a package.
        record.adding = [&record.adding[..], packages].concat();
        record.adding.sort();
        record.adding.dedup();
        self.save(&record)?;
        let folder = record.folder.clone();
        let platform = record.platform.clone();
        let done = self
            .with_setup(&database, &self.snapshot, &platform, &work, cancel, |setup, root, heard| {
                setup.add(&root.join(&folder), &new, heard)
            })
            .and_then(|()| self.check_packages(&self.dir.join(&folder), &database, &new));
        let _ = remove(&work);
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
        let _unused = self.wait_for_builds(BUILDS_END)?;
        release_paths_for_programs();
        match fs::remove_file(self.dir.join(RECORD_FILE)) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(disk(&e)),
            _ => {}
        }
        for entry in fs::read_dir(&self.dir).map_err(|e| disk(&e))?.flatten() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if is_tree(&name) || matches!(&*name, "work" | "downloads" | SETUP_LOG) {
                remove(&entry.path()).map_err(|e| disk(&e))?;
            }
        }
        Ok(())
    }

    /// Download `files`, counting from `done` bytes on.
    fn download(
        &self,
        files: &[RemoteFile],
        cancel: &CancelToken,
        done: &AtomicU64,
        total: u64,
    ) -> Result<(), CoreError> {
        let dir = self.dir.join("downloads");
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
        work: &Path,
        cancel: &CancelToken,
        run: impl FnOnce(&Setup, &Path, setup::Installed) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        let root = path_for_programs(&self.dir).map_err(|e| disk(&e))?;
        let setup = Setup {
            snapshot,
            platform,
            database,
            downloads: &self.dir.join("downloads"),
            work: &root.join(work.file_name().unwrap_or_default()),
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
        let packed = kept_at(&self.dir.join("downloads"), file);
        if !packed.is_file() {
            return Err(CoreError::new(
                ErrorCode::NotFound,
                "Pendulum's list of LaTeX packages is missing. Install LaTeX again in Compile Settings.",
            ));
        }
        let wrong = || CoreError::new(ErrorCode::Io, "Pendulum's list of LaTeX packages is damaged.");
        let mut text = Vec::new();
        let unpacked = lzma_rust2::XzReader::new(fs::File::open(&packed).map_err(|e| disk(&e))?, false);
        // Far more than it has. What is in there is only trusted after the check.
        unpacked.take(256 * 1024 * 1024).read_to_end(&mut text).map_err(|_| wrong())?;
        let sum: String = Sha512::digest(&text).iter().map(|byte| format!("{byte:02x}")).collect();
        if sum != unpacked_sha512 {
            return Err(wrong());
        }
        let database = Arc::new(Database::new(String::from_utf8(text).map_err(|_| wrong())?));
        *known = Some((sum, Arc::clone(&database)));
        Ok(database)
    }

    fn fresh_work_folder(&self) -> Result<PathBuf, CoreError> {
        let work = self.dir.join("work");
        remove(&work).and_then(|()| fs::create_dir_all(&work)).map_err(|e| disk(&e))?;
        Ok(work)
    }

    /// Delete the archives that are installed now. The list of packages stays, to find more in it.
    fn discard_archives(&self) {
        let list = kept_at(&self.dir.join("downloads"), &self.snapshot.database);
        for file in fs::read_dir(self.dir.join("downloads")).into_iter().flatten().flatten() {
            if file.path() != list {
                let _ = fs::remove_file(file.path());
            }
        }
    }

    /// A name that no folder has, not even one that couldn't be deleted yet.
    fn free_tree_name(&self) -> String {
        let names = (1..).map(|n| format!("{}-{n}", self.snapshot.release));
        names
            .into_iter()
            .find(|name| fs::symlink_metadata(self.dir.join(name)).is_err())
            .expect("numbers don't run out")
    }

    fn wait_for_builds(&self, limit: Duration) -> Result<Held, CoreError> {
        locks::hold_within(&self.dir.join(USE_LOCK), limit).map_err(|_| {
            CoreError::new(ErrorCode::Io, "A document is being compiled with it. Try again once that is done.")
        })
    }

    fn delete_trees_except(&self, current: Option<&str>, limit: Duration) -> Result<(), CoreError> {
        let old: Vec<PathBuf> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(|entry| entry.file_name().to_str().is_some_and(|name| is_tree(name) && Some(name) != current))
            .map(|entry| entry.path())
            .collect();
        if old.is_empty() {
            return Ok(());
        }
        let _unused = self.wait_for_builds(limit)?;
        old.iter().try_for_each(|tree| remove(tree)).map_err(|e| disk(&e))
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

/// Whether a folder is called like the app's installations: `2025-1`.
fn is_tree(name: &str) -> bool {
    let number = |part: &str| !part.is_empty() && part.len() < 10 && part.bytes().all(|b| b.is_ascii_digit());
    name.split_once('-').is_some_and(|(release, n)| number(release) && number(n))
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

/// Delete a file or folder, if it is there. Links in it are deleted, not followed.
fn remove(path: &Path) -> std::io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(entry) if entry.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
    }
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
