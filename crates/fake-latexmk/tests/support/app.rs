//! The app's core with builds enabled, driven by the commands the UI sends.

use fake_latexmk::projects::Engine;
use pendulum_core::builds::BuildStore;
use pendulum_core::contract::{BuildReport, ProjectEvent, Reply, Response, SessionEvent, WorkspaceInfo};
use pendulum_core::dispatch::{Core, CoreConfig};
use pendulum_core::error::CoreError;
use pendulum_core::ownership::Owners;
use pendulum_core::process::ToolchainSearch;
use pendulum_core::sandbox::Limits;
use pendulum_core::synctex::PdfPlace;
use pendulum_core::trust::TrustStore;
use serde_json::{Value, json};
use std::cell::RefCell;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::time::Duration;

/// How long anything may take that should happen soon.
pub const LIMIT: Duration = Duration::from_secs(30);

pub struct App {
    core: Core,
    search: ToolchainSearch,
    events: Receiver<SessionEvent>,
    /// Events that came while waiting for another task's.
    others: RefCell<Vec<SessionEvent>>,
    tasks: AtomicU32,
    /// How long a build may take, with some time to spare.
    patience: Duration,
    data: PathBuf,
    /// Deletes `data` at the end.
    _temp: Option<tempfile::TempDir>,
}

impl App {
    /// Open `project` with the TeX installation in `bin`.
    pub fn open(project: &Path, bin: &Path, limits: Limits) -> Self {
        Self::with_search(project, ToolchainSearch::new(vec![bin.canonicalize().unwrap()]), limits)
    }

    pub fn with_search(project: &Path, search: ToolchainSearch, limits: Limits) -> Self {
        // As on macOS, where the app's data is in `Application Support`.
        let temp = tempfile::Builder::new().prefix("App Data ").tempdir().unwrap();
        let data = temp.path().to_path_buf();
        Self { _temp: Some(temp), ..Self::in_data(project, search, limits, &data) }
    }

    /// With its data in `data`.
    pub fn in_data(project: &Path, search: ToolchainSearch, limits: Limits, data: &Path) -> Self {
        let (tx, events) = channel();
        let tx = Mutex::new(tx);
        let core = Core::new(CoreConfig::for_folder(project, search.clone()))
            .unwrap()
            .with_owners(Owners::new(data))
            .with_trust(TrustStore::new(data))
            .with_builds(BuildStore::new(data).with_limits(limits))
            .with_events(Box::new(move |event| {
                let _ = tx.lock().unwrap().send(event.clone());
            }));
        Self {
            core,
            search,
            events,
            others: RefCell::default(),
            tasks: AtomicU32::new(0),
            patience: limits.time + LIMIT,
            data: data.to_path_buf(),
            _temp: None,
        }
    }

    /// The app's data folder.
    pub fn data(&self) -> &Path {
        &self.data
    }

    /// The folder with the files of the project's builds, when only one project was built.
    pub fn builds(&self) -> PathBuf {
        only(&self.data.join("builds"))
    }

    /// The folder the engine writes to.
    pub fn output(&self) -> PathBuf {
        only(&self.builds().join("work")).join("out")
    }

    /// The whole log of the last build.
    pub fn log(&self) -> String {
        let (mut text, mut next, mut log) = (String::new(), Some(0), None);
        while let Some(offset) = next {
            match self.call(json!({ "command": "build.readLog", "args": { "log": log, "offset": offset } })) {
                Ok(Reply::Json(Response::BuildLog(part))) => {
                    assert_eq!(part.log, *log.get_or_insert(part.log));
                    text.push_str(&part.text);
                    next = part.next;
                }
                other => panic!("expected the build log, got {other:?}"),
            }
        }
        text
    }

    pub fn call(&self, request: Value) -> Result<Reply, CoreError> {
        self.core.handle_value(Some(self.core.session()), request)
    }

    /// Where the PDF of `build` shows a line of a source file.
    #[allow(dead_code)] // each test binary uses some of these
    pub fn forward(&self, build: u32, path: &str, line: u32) -> Result<Option<PdfPlace>, CoreError> {
        let args = json!({ "build": build, "path": path, "line": line });
        match self.call(json!({ "command": "synctex.forward", "args": args }))? {
            Reply::Json(Response::PdfPlace(place)) => Ok(place),
            other => panic!("expected a place in the PDF, got {other:?}"),
        }
    }

    /// The file and line that made what is at a place in the PDF of `build`.
    #[allow(dead_code)]
    pub fn reverse(&self, build: u32, page: u32, x: f64, y: f64) -> Result<Option<(String, u32)>, CoreError> {
        let args = json!({ "build": build, "page": page, "x": x, "y": y });
        match self.call(json!({ "command": "synctex.reverse", "args": args }))? {
            Reply::Json(Response::SourcePlace(place)) => Ok(place.map(|place| (place.path, place.line))),
            other => panic!("expected a place in the source, got {other:?}"),
        }
    }

    fn workspace(&self, request: Value) -> WorkspaceInfo {
        match self.call(request) {
            Ok(Reply::Json(Response::Workspace(info))) => info,
            other => panic!("expected a workspace, got {other:?}"),
        }
    }

    pub fn info(&self) -> WorkspaceInfo {
        self.workspace(json!({ "command": "workspace.open" }))
    }

    pub fn reopen(&self, project: &Path) -> WorkspaceInfo {
        self.core.open_project(CoreConfig::for_folder(project, self.search.clone())).unwrap();
        self.info()
    }

    pub fn trust(&self, trusted: bool) {
        self.workspace(json!({ "command": "project.setBuildTrust", "args": { "trusted": trusted } }));
    }

    pub fn set(&self, settings: Value) -> WorkspaceInfo {
        self.workspace(json!({ "command": "project.updateSettings", "args": settings }))
    }

    pub fn set_main(&self, main: &str) -> WorkspaceInfo {
        self.set(json!({ "mainFile": main, "engine": null, "bibliography": null }))
    }

    /// Choose what a test project is built with.
    pub fn set_up(&self, main: &str, engine: Engine) {
        self.set(json!({ "mainFile": main, "engine": engine, "bibliography": null }));
    }

    /// Start a build, and return its task number.
    pub fn start(&self, trigger: &str) -> Result<u32, CoreError> {
        let task = self.tasks.fetch_add(1, Ordering::Relaxed) + 1;
        self.call(json!({ "command": "build.start", "args": { "task": task, "trigger": trigger } })).map(|_| task)
    }

    pub fn cancel(&self, task: u32) {
        self.call(json!({ "command": "build.cancel", "args": { "task": task } })).unwrap();
    }

    /// The next event of `task`. Those of others are kept for [`App::heard_from`].
    pub fn next(&self, task: u32) -> ProjectEvent {
        loop {
            let event = self.events.recv_timeout(self.patience).expect("the build says how it goes");
            if event.task == task {
                return event.event;
            }
            self.others.borrow_mut().push(event);
        }
    }

    /// Wait for `task` to finish.
    pub fn finish(&self, task: u32) -> BuildReport {
        loop {
            match self.next(task) {
                ProjectEvent::BuildStarted(_) => {}
                ProjectEvent::BuildFinished(report) => return report,
                other => panic!("the build didn't run: {other:?}"),
            }
        }
    }

    pub fn build(&self, trigger: &str) -> BuildReport {
        self.finish(self.start(trigger).unwrap())
    }

    /// The events of `tasks` that weren't looked at yet.
    pub fn heard_from(&self, tasks: &[u32]) -> Vec<ProjectEvent> {
        self.others.borrow_mut().extend(self.events.try_iter());
        self.others
            .borrow()
            .iter()
            .filter(|event| tasks.contains(&event.task))
            .map(|event| event.event.clone())
            .collect()
    }

    /// Wait until no background work is left.
    pub fn idle(&self) {
        let started = std::time::Instant::now();
        while self.core.running_tasks() > 0 {
            assert!(started.elapsed() < LIMIT, "background work didn't end");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// The one folder in `dir`.
fn only(dir: &Path) -> PathBuf {
    let all: Vec<_> = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path()).collect();
    assert_eq!(all.len(), 1, "{all:?}");
    all.into_iter().next().unwrap()
}
