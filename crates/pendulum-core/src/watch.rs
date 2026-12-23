//! Notices when files of the open project change, whoever changes them.
//!
//! What this tells the UI is where to look, never what is there: the UI then compares versions of
//! contents (see [`crate::files::version_of`]). So Pendulum's own saves, and notices that come late,
//! twice or in another order, lead to a look that finds nothing new. A notice that may have been lost is
//! made up for by one that says to look everywhere: after the system drops some, when watching breaks,
//! and once watching has started, since files may have changed between reading and that. A folder that
//! can't be watched is looked at every few seconds instead.

use crate::contract::ProjectChanges;
use crate::process::CancelToken;
use crate::recent::RECENT_FILE;
use crate::scope::is_hidden;
use crate::trust::TRUST_FILE;
use notify::event::{EventKind, ModifyKind};
use notify::{Config, Event, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// More paths than this are not told apart: the UI looks everywhere.
const MAX_PATHS: usize = 200;
/// How often a watch looks whether it was cancelled.
const TICK: Duration = Duration::from_millis(200);

#[derive(Debug, Clone)]
struct Timing {
    /// Notices are passed on together, once none has come for this long,
    quiet: Duration,
    /// or the first of them has waited this long.
    limit: Duration,
    /// A new folder is looked at again after this long. What is put in it at once may go unnoticed:
    /// some systems watch each folder separately, and this one was not watched yet.
    settle: Duration,
    /// How long until watching is tried again. Until it works, the UI looks everywhere each time.
    retry: Duration,
    /// How often to look whether the project folder is still there. Its own disappearance is not
    /// noticed everywhere.
    presence: Duration,
}

const TIMING: Timing = Timing {
    quiet: Duration::from_millis(120),
    limit: Duration::from_secs(1),
    settle: Duration::from_secs(1),
    retry: Duration::from_secs(10),
    presence: Duration::from_secs(5),
};

type Notice = notify::Result<Event>;

/// The folders to watch, by the paths notices will name them.
#[derive(Debug, Clone)]
pub(crate) struct Folders {
    project: PathBuf,
    app_data: Option<PathBuf>,
}

/// Where a notice is about.
#[derive(Debug, PartialEq)]
enum Place {
    /// A project-relative path, `""` for the project folder.
    Project(String),
    /// A file that every running app shares.
    Shared,
}

impl Folders {
    /// `project` is canonical; `app_data` holds the files that running apps share.
    pub fn new(project: &Path, app_data: Option<&Path>) -> Self {
        let app_data = app_data.and_then(|dir| {
            fs::create_dir_all(dir).ok()?;
            dir.canonicalize().ok()
        });
        Self { project: project.to_path_buf(), app_data }
    }

    fn watch(&self, notices: Sender<Notice>) -> notify::Result<RecommendedWatcher> {
        // Only what changes files: reading them must not lead to reading them again. Links are not
        // followed, since folders are only reached by their own path here.
        let config = Config::default().with_follow_symlinks(false).with_event_kinds(EventKindMask::CORE);
        let tell = move |notice| drop(notices.send(notice));
        let mut watcher = RecommendedWatcher::new(tell, config)?;
        watcher.watch(&self.project, RecursiveMode::Recursive)?;
        if let Some(dir) = &self.app_data {
            // Best effort: the UI also asks for what is in there when its window is used again.
            let _ = watcher.watch(dir, RecursiveMode::NonRecursive);
        }
        Ok(watcher)
    }

    /// `None`: nothing the UI shows. That is Git's files, Pendulum's own temporary ones, and all it
    /// keeps in its data folder, wherever that is.
    fn place(&self, path: &Path) -> Option<Place> {
        if let Some(app_data) = &self.app_data {
            if path.parent() == Some(app_data)
                && path.file_name().is_some_and(|name| name == RECENT_FILE || name == TRUST_FILE)
            {
                return Some(Place::Shared);
            }
            if app_data.starts_with(&self.project) && path.starts_with(app_data) {
                return None;
            }
        }
        let inner = path.strip_prefix(&self.project).ok()?;
        let mut names = Vec::new();
        for name in inner {
            // A name that can't be sent is not shown either, but the folder it is in may be.
            let Some(name) = name.to_str() else { break };
            if is_hidden(name) {
                return None;
            }
            names.push(name);
        }
        Some(Place::Project(names.join("/")))
    }
}

/// Changes to tell the UI about, collected until it is worth telling.
#[derive(Default)]
struct Collected {
    paths: BTreeSet<String>,
    all: bool,
    shared: bool,
    /// When the first and the last of them were noticed.
    times: Option<(Instant, Instant)>,
}

impl Collected {
    fn add(&mut self, place: Place) {
        match place {
            Place::Shared => self.shared = true,
            Place::Project(path) if path.is_empty() => self.all = true,
            Place::Project(path) => {
                self.paths.insert(path);
                self.all |= self.paths.len() > MAX_PATHS;
            }
        }
        if self.all {
            self.paths.clear();
        }
        let now = Instant::now();
        self.times = Some((self.times.map_or(now, |(first, _)| first), now));
    }

    fn add_everything(&mut self) {
        self.shared = true;
        self.add(Place::Project(String::new()));
    }

    /// When to tell the UI, if there is anything to tell.
    fn due(&self, timing: &Timing) -> Option<Instant> {
        self.times.map(|(first, last)| (last + timing.quiet).min(first + timing.limit))
    }

    fn take(&mut self) -> ProjectChanges {
        let Self { paths, all, shared, .. } = std::mem::take(self);
        ProjectChanges { paths: paths.into_iter().collect(), all, shared }
    }
}

/// Watch until cancelled, handing changes to `tell`.
pub(crate) fn watch(folders: &Folders, cancel: &CancelToken, tell: impl FnMut(ProjectChanges)) {
    watch_with(folders, &TIMING, cancel, |notices| folders.watch(notices), tell);
}

/// `start` has notices sent until what it returns is dropped.
fn watch_with<W>(
    folders: &Folders,
    timing: &Timing,
    cancel: &CancelToken,
    mut start: impl FnMut(Sender<Notice>) -> notify::Result<W>,
    mut tell: impl FnMut(ProjectChanges),
) {
    let (sender, notices) = channel();
    let mut watching: Option<W> = None;
    let mut start_at = Some(Instant::now());
    let mut collected = Collected::default();
    let mut new_folders: Vec<(Instant, String)> = Vec::new();
    let mut present = true;
    let mut look_at = Instant::now() + timing.presence;

    while !cancel.is_cancelled() {
        let now = Instant::now();
        if look_at <= now {
            look_at = now + timing.presence;
            let was_present = std::mem::replace(&mut present, folders.project.is_dir());
            if present != was_present {
                start_at = Some(now); // a watch on a folder that went away doesn't come back with it
            }
        }
        if start_at.is_some_and(|at| at <= now) {
            drop(watching.take()); // never two at once: the system may only allow so many
            watching = start(sender.clone()).ok();
            start_at = watching.is_none().then(|| now + timing.retry);
            collected.add_everything(); // nobody was watching until now
        }
        new_folders.retain(|(at, path)| {
            let settled = *at <= now;
            if settled {
                collected.add(Place::Project(path.clone()));
            }
            !settled
        });
        if collected.due(timing).is_some_and(|due| due <= now) {
            tell(collected.take());
        }

        let next = [collected.due(timing), start_at, new_folders.first().map(|(at, _)| *at), Some(look_at)];
        let wait = next.into_iter().flatten().min().map_or(TICK, |at| at.saturating_duration_since(Instant::now()));
        let mut notice = match notices.recv_timeout(wait.min(TICK)) {
            Ok(notice) => Some(notice),
            Err(RecvTimeoutError::Timeout) => None,
            Err(RecvTimeoutError::Disconnected) => unreachable!("`sender` is still here"),
        };
        // All that is waiting, but in a storm not without looking up now and then.
        for _ in 0..1_000 {
            let Some(current) = notice else { break };
            match current {
                Ok(event) if event.need_rescan() => collected.add_everything(),
                Ok(event) if event.kind.is_access() => {}
                Ok(event) => {
                    let moved = matches!(event.kind, EventKind::Modify(ModifyKind::Name(_)));
                    for path in &event.paths {
                        let Some(place) = folders.place(path) else { continue };
                        if is_folder_upkeep(&event.kind, path) {
                            continue;
                        }
                        if let Place::Project(rel) = &place {
                            if rel.is_empty() && (moved || event.kind.is_remove()) {
                                start_at = Some(start_at.map_or(now, |at| at.min(now + timing.quiet)));
                            } else if (moved || event.kind.is_create()) && is_folder(path) {
                                // Beyond the limit, once more for the whole project.
                                let rel = if new_folders.len() < MAX_PATHS { rel.clone() } else { String::new() };
                                new_folders.retain(|(_, known)| *known != rel);
                                new_folders.push((Instant::now() + timing.settle, rel));
                            }
                        }
                        collected.add(place);
                    }
                }
                Err(_) => {
                    // Part of the project may not be watched any more. The rest still is until then.
                    collected.add_everything();
                    start_at = start_at.or(Some(now + timing.retry));
                }
            }
            notice = notices.try_recv().ok();
        }
    }
}

/// Windows also tells when a folder's own entry is brought up to date, which may be as late as when
/// someone reads the folder. What changed in the folder is told apart from that, so looking again
/// would find nothing, and looking must not lead to more of it.
fn is_folder_upkeep(kind: &EventKind, path: &Path) -> bool {
    cfg!(windows) && matches!(kind, EventKind::Modify(ModifyKind::Any)) && is_folder(path)
}

fn is_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|entry| entry.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;
    use notify::event::{CreateKind, DataChange, Flag, RemoveKind, RenameMode};
    use std::sync::mpsc::Receiver;
    use std::sync::{Arc, Mutex};

    const LIMIT: Duration = Duration::from_secs(10);
    const FAST: Timing = Timing {
        quiet: Duration::from_millis(20),
        limit: Duration::from_millis(100),
        settle: Duration::from_millis(100),
        retry: Duration::from_millis(100),
        presence: Duration::from_millis(20),
    };

    /// A watch whose notices the test makes up.
    struct Fake {
        dir: tempfile::TempDir,
        project: PathBuf,
        cancel: CancelToken,
        /// Where each watch started so far wants its notices. Starting fails while this is `None`.
        started: Arc<Mutex<Option<Vec<Sender<Notice>>>>>,
        changes: Receiver<ProjectChanges>,
        thread: Option<std::thread::JoinHandle<()>>,
    }

    fn fake(timing: Timing, works: bool) -> Fake {
        let dir = tempfile::tempdir().unwrap();
        let project = dir.path().canonicalize().unwrap().join("project");
        fs::create_dir(&project).unwrap();
        let folders = Folders::new(&project, Some(&dir.path().join("app data")));
        let started = Arc::new(Mutex::new(works.then(Vec::new)));
        let (cancel, (tell, changes)) = (CancelToken::default(), channel());
        let thread = {
            let (cancel, started) = (cancel.clone(), Arc::clone(&started));
            let start = move |notices| match &mut *started.lock().unwrap() {
                Some(all) => {
                    all.push(notices);
                    Ok(())
                }
                None => Err(notify::Error::generic("no")),
            };
            std::thread::spawn(move || {
                watch_with(&folders, &timing, &cancel, start, |changes| drop(tell.send(changes)));
            })
        };
        Fake { dir, project, cancel, started, changes, thread: Some(thread) }
    }

    impl Fake {
        fn notice(&self, notice: Notice) {
            self.started.lock().unwrap().as_ref().unwrap().last().unwrap().send(notice).unwrap();
        }

        fn event(&self, kind: EventKind, path: &str) {
            self.notice(Ok(Event::new(kind).add_path(self.project.join(path))));
        }

        fn next(&self) -> ProjectChanges {
            self.changes.recv_timeout(LIMIT).unwrap()
        }

        fn starts(&self) -> usize {
            self.started.lock().unwrap().as_ref().map_or(0, Vec::len)
        }
    }

    impl Drop for Fake {
        fn drop(&mut self) {
            self.cancel.cancel();
            let ended = self.thread.take().unwrap().join();
            assert!(ended.is_ok() || std::thread::panicking());
        }
    }

    const EDIT: EventKind = EventKind::Modify(ModifyKind::Data(DataChange::Any));

    fn everything() -> ProjectChanges {
        ProjectChanges { paths: vec![], all: true, shared: true }
    }

    fn at(paths: &[&str]) -> ProjectChanges {
        ProjectChanges { paths: paths.iter().map(|p| p.to_string()).collect(), ..Default::default() }
    }

    #[test]
    fn notices_that_come_together_are_told_together_once() {
        let fake = fake(Timing { quiet: Duration::from_millis(200), limit: LIMIT, ..FAST }, true);
        assert_eq!(fake.next(), everything(), "what changed before the watch started");
        for path in ["b.tex", "parts/a.tex", "b.tex"] {
            fake.event(EDIT, path);
        }
        assert_eq!(fake.next(), at(&["b.tex", "parts/a.tex"]));
        assert!(fake.changes.recv_timeout(Duration::from_millis(400)).is_err());
    }

    #[test]
    fn changes_that_never_pause_are_told_all_the_same() {
        let fake = fake(Timing { quiet: Duration::from_millis(80), ..FAST }, true);
        fake.next();
        let started = Instant::now();
        while fake.changes.try_recv().is_err() {
            fake.event(EDIT, "log.tex");
            assert!(started.elapsed() < LIMIT);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn lost_notices_and_too_many_lead_to_a_look_everywhere() {
        let fake = fake(FAST, true);
        fake.next();
        fake.notice(Ok(Event::new(EventKind::Other).set_flag(Flag::Rescan)));
        assert_eq!(fake.next(), everything());
        for i in 0..=MAX_PATHS {
            fake.event(EDIT, &format!("{i}.tex"));
        }
        while !fake.next().all {}
        assert_eq!(fake.starts(), 1, "the watch still works");
    }

    #[test]
    fn a_watch_that_breaks_is_started_again() {
        let fake = fake(FAST, true);
        fake.next();
        fake.notice(Err(notify::Error::new(notify::ErrorKind::MaxFilesWatch)));
        assert_eq!(fake.next(), everything());
        assert_eq!(fake.next(), everything(), "again, now that it works");
        assert_eq!(fake.starts(), 2);
        fake.event(EDIT, "a.tex");
        assert_eq!(fake.next(), at(&["a.tex"]));
    }

    #[test]
    fn a_project_that_cannot_be_watched_is_looked_at_until_it_can() {
        let fake = fake(FAST, false);
        for _ in 0..3 {
            assert_eq!(fake.next(), everything());
        }
        *fake.started.lock().unwrap() = Some(vec![]);
        while fake.starts() == 0 {
            fake.next();
        }
        while fake.changes.recv_timeout(FAST.retry * 4).is_ok() {}
        assert_eq!(fake.starts(), 1);
    }

    #[test]
    fn a_project_folder_that_goes_away_is_watched_again_once_it_is_back() {
        let fake = fake(FAST, true);
        fake.next();
        let away = fake.dir.path().join("away");
        fs::rename(&fake.project, &away).unwrap();
        assert_eq!(fake.next(), everything());
        let before = fake.starts();
        fs::rename(&away, &fake.project).unwrap();
        assert_eq!(fake.next(), everything());
        assert!(fake.starts() > before);

        for kind in [EventKind::Remove(RemoveKind::Folder), EventKind::Modify(ModifyKind::Name(RenameMode::From))] {
            let before = fake.starts();
            fake.event(kind, "");
            while fake.starts() == before {
                assert_eq!(fake.next(), everything());
            }
        }
    }

    #[test]
    fn a_new_folder_is_looked_at_again_once_it_has_settled() {
        let timing = Timing { settle: Duration::from_millis(400), ..FAST };
        let fake = fake(timing.clone(), true);
        fake.next();
        fs::create_dir(fake.project.join("new")).unwrap();
        fake.event(EventKind::Create(CreateKind::Folder), "new");
        assert_eq!(fake.next(), at(&["new"]));
        assert_eq!(fake.next(), at(&["new"]));
        assert!(fake.changes.recv_timeout(timing.settle * 2).is_err());
    }

    #[test]
    fn a_cancelled_watch_ends_soon() {
        let mut fake = fake(TIMING, true);
        fake.next();
        let started = Instant::now();
        fake.cancel.cancel();
        fake.thread.take().unwrap().join().unwrap();
        assert!(started.elapsed() < Duration::from_millis(900), "before the app gives up waiting for it");
        fake.thread = Some(std::thread::spawn(|| {}));
    }

    #[test]
    fn only_what_the_ui_shows_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let place = |folders: &Folders, path: &str| folders.place(&root.join(path));
        let shown = |path: &str| Some(Place::Project(path.to_string()));

        let apart = Folders::new(&root.join("p"), Some(&root.join("data")));
        assert_eq!(place(&apart, "p/a/b.tex"), shown("a/b.tex"));
        assert_eq!(place(&apart, "p"), shown(""));
        for ignored in [
            "p/.git/index",
            "p/a/.GIT/HEAD",
            "p/.main.tex.pendulum-1-2.tmp",
            "p/.pendulum-trash-1/a.tex",
            "p/.DS_Store",
            "p2/a.tex",
            "data/recovery/1.json",
            "data/.recent-projects.json.lock",
        ] {
            assert_eq!(place(&apart, ignored), None, "{ignored}");
        }
        assert_eq!(place(&apart, "data/recent-projects.json"), Some(Place::Shared));

        // Someone may open a folder that has the app's data folder in it, or one that is in there.
        let around = Folders::new(&root, Some(&root.join("data")));
        assert_eq!(place(&around, "data/builds/main.log"), None);
        assert_eq!(place(&around, "data/trusted-projects.json"), Some(Place::Shared));
        assert_eq!(place(&around, "p/a.tex"), shown("p/a.tex"));
        let within = Folders::new(&root.join("data/p"), Some(&root.join("data")));
        assert_eq!(place(&within, "data/p/a.tex"), shown("a.tex"));
    }
}
