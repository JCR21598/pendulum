//! The open project is watched: the UI hears where files change, from the system's own notices.

use pendulum_core::contract::{ProjectChanges, ProjectEvent, SessionEvent};
use pendulum_core::dispatch::{Core, CoreConfig};
use pendulum_core::files::version_of;
use pendulum_core::process::ToolchainSearch;
use pendulum_core::recent::RecentStore;
use pendulum_core::trust::TrustStore;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(20);
/// Longer than any notice takes: a new folder is told about again after a second.
const SILENCE: Duration = Duration::from_millis(1_500);

struct App {
    dir: tempfile::TempDir,
    core: Core,
    events: Receiver<SessionEvent>,
}

fn config(dir: &Path) -> CoreConfig {
    CoreConfig::for_folder(dir, ToolchainSearch::new(vec![]))
}

/// An app with a project of nested folders open, and its data folder next to the project.
fn app() -> App {
    let dir = tempfile::tempdir().unwrap();
    for project in ["project", "other"] {
        fs::create_dir_all(dir.path().join(project).join("parts/one")).unwrap();
        fs::write(dir.path().join(project).join("main.tex"), "Main").unwrap();
        fs::write(dir.path().join(project).join("parts/one/a.tex"), "A").unwrap();
    }
    let (tx, events) = channel();
    let tx = Mutex::new(tx);
    let core = Core::new(config(&dir.path().join("project")))
        .unwrap()
        .with_trust(TrustStore::new(dir.path().join("data")))
        .with_recent(RecentStore::new(dir.path().join("data")))
        .with_events(Box::new(move |event| drop(tx.lock().unwrap().send(event.clone()))));
    App { dir, core, events }
}

impl App {
    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join("project").join(rel)
    }

    fn call(&self, command: &str, args: Value) {
        self.core.handle_value(Some(self.core.session()), json!({ "command": command, "args": args })).unwrap();
    }

    /// Start watching, and wait until it is quiet.
    fn watch(&self, task: u32) {
        self.call("project.watch", json!({ "task": task }));
        self.wait_for("the first look", |changes| changes.all);
        while self.events.recv_timeout(Duration::from_millis(500)).is_ok() {}
    }

    fn changes(&self, limit: Duration) -> Option<ProjectChanges> {
        match self.events.recv_timeout(limit).ok()? {
            SessionEvent { session, event: ProjectEvent::FilesChanged(changes), .. } => {
                assert_eq!(session, self.core.session());
                Some(changes)
            }
            other => panic!("{other:?}"),
        }
    }

    fn wait_for(&self, what: &str, done: impl Fn(&ProjectChanges) -> bool) {
        let started = Instant::now();
        while let Some(changes) = self.changes(LIMIT.saturating_sub(started.elapsed())) {
            if done(&changes) {
                return;
            }
        }
        panic!("{what} was not noticed");
    }

    /// Wait until each of `paths`, or a folder it is in, was told about.
    fn notices(&self, what: &str, paths: &[&str]) {
        let left = std::cell::RefCell::new(paths.to_vec());
        self.wait_for(what, |changes| {
            let covers = |path: &str, told: &String| path == told || path.starts_with(&format!("{told}/"));
            left.borrow_mut().retain(|path| !changes.all && !changes.paths.iter().any(|told| covers(path, told)));
            left.borrow().is_empty()
        });
    }

    fn assert_silent(&self, what: &str) {
        if let Some(changes) = self.changes(SILENCE) {
            panic!("{what} was told as {changes:?}");
        }
    }
}

#[test]
fn every_kind_of_change_in_nested_folders_is_noticed() {
    let app = app();
    app.watch(1);
    fs::write(app.path("parts/one/new.tex"), "new").unwrap();
    app.notices("a new file", &["parts/one/new.tex"]);
    fs::write(app.path("parts/one/a.tex"), "changed").unwrap();
    app.notices("an edit", &["parts/one/a.tex"]);
    fs::rename(app.path("parts/one/a.tex"), app.path("parts/b.tex")).unwrap();
    app.notices("a move", &["parts/one/a.tex", "parts/b.tex"]);
    fs::write(app.path("parts/one/.temporary"), "saved another way").unwrap();
    fs::rename(app.path("parts/one/.temporary"), app.path("parts/one/new.tex")).unwrap();
    app.notices("a file that was replaced", &["parts/one/new.tex"]);
    fs::remove_file(app.path("parts/b.tex")).unwrap();
    app.notices("a deletion", &["parts/b.tex"]);
    fs::rename(app.path("parts/one"), app.path("parts/two")).unwrap();
    app.notices("a renamed folder", &["parts/one", "parts/two"]);
    fs::write(app.path("parts/two/new.tex"), "in a renamed folder").unwrap();
    app.notices("an edit in a renamed folder", &["parts/two/new.tex"]);
    fs::remove_dir_all(app.path("parts")).unwrap();
    app.notices("a deleted folder", &["parts"]);
}

#[test]
fn files_in_folders_made_while_watching_are_noticed() {
    let app = app();
    app.watch(1);
    fs::create_dir_all(app.path("new/deep/er")).unwrap();
    fs::write(app.path("new/deep/er/x.tex"), "x").unwrap();
    app.notices("a file in new folders", &["new/deep/er/x.tex"]);
    while app.changes(SILENCE).is_some() {}
    fs::write(app.path("new/deep/er/x.tex"), "y").unwrap();
    app.notices("an edit in new folders", &["new/deep/er/x.tex"]);
}

#[test]
fn reading_the_project_and_files_the_ui_never_shows_are_no_changes() {
    let app = app();
    fs::create_dir(app.path(".git")).unwrap();
    app.watch(1);
    app.call("file.readText", json!({ "path": "parts/one/a.tex" }));
    app.call("folder.list", json!({ "path": "parts/one" }));
    app.core.handle_value(None, json!({ "command": "workspace.open" })).unwrap();
    app.assert_silent("reading");
    fs::write(app.path(".git/index"), "git").unwrap();
    fs::write(app.path("parts/.a.tex.pendulum-1-1.tmp"), "temporary").unwrap();
    fs::create_dir_all(app.dir.path().join("data/builds")).unwrap();
    fs::write(app.dir.path().join("data/builds/main.log"), "output").unwrap();
    // Adding to a folder changes the folder too, which some systems tell about.
    while let Some(changes) = app.changes(SILENCE) {
        assert!(!changes.all && !changes.shared && changes.paths.iter().all(|p| p == "parts"), "{changes:?}");
    }
}

/// The UI can't tell its own save by the notice, but by the version, which is the one it saved.
#[test]
fn a_save_is_told_and_leads_to_the_version_the_ui_has() {
    let app = app();
    app.watch(1);
    let save = json!({ "path": "main.tex", "text": "Saved", "version": version_of(b"Main") });
    app.call("file.writeText", save);
    app.notices("a save", &["main.tex"]);
    assert_eq!(fs::read_to_string(app.path("main.tex")).unwrap(), "Saved");
    let started = Instant::now();
    while let Some(changes) = app.changes(SILENCE) {
        assert_eq!(changes.paths, ["main.tex"], "nothing else is told, such as the temporary file");
        assert!(started.elapsed() < LIMIT, "a save is not told for ever");
    }
}

#[test]
fn another_app_changing_the_shared_files_is_noticed() {
    let app = app();
    app.watch(1);
    RecentStore::new(app.dir.path().join("data")).record(app.dir.path(), "elsewhere").unwrap();
    app.wait_for("a recent project", |changes| changes.shared);
    while app.changes(SILENCE).is_some() {}
    TrustStore::new(app.dir.path().join("data")).set(app.dir.path(), true).unwrap();
    app.wait_for("a trusted project", |changes| changes.shared);
}

#[test]
fn a_closed_project_is_not_watched_any_more() {
    let app = app();
    app.watch(1);
    app.core.open_project(config(&app.dir.path().join("other"))).unwrap();
    while app.events.try_recv().is_ok() {}
    fs::write(app.path("main.tex"), "late").unwrap();
    app.assert_silent("a change in the closed project");
    app.watch(2);
    fs::write(app.dir.path().join("other/parts/one/a.tex"), "now").unwrap();
    app.notices("a change in the open project", &["parts/one/a.tex"]);
    assert_eq!(app.core.running_tasks(), 1);
    assert!(app.core.shut_down(Duration::from_secs(1)), "in the time the app gives it");
}

#[test]
fn asking_again_replaces_the_watch() {
    let app = app();
    app.watch(1);
    app.watch(2);
    fs::write(app.path("main.tex"), "changed").unwrap();
    let event = app.events.recv_timeout(LIMIT).unwrap();
    assert_eq!(event.task, 2);
}
