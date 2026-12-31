//! Every opening of a project is a session of its own, and nothing sent from one that has ended
//! reaches the project open now.

use pendulum_core::artifacts;
use pendulum_core::contract::{Reply, Response, SessionId};
use pendulum_core::dispatch::{Core, CoreConfig};
use pendulum_core::error::ErrorCode;
use pendulum_core::files::version_of;
use pendulum_core::process::ToolchainSearch;
use pendulum_core::recovery::RecoveryStore;
use pendulum_core::trust::TrustStore;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

mod support;

const MAIN: &str = "\\documentclass{article}";

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.tex"), MAIN).unwrap();
    fs::write(dir.path().join("main.pdf"), "%PDF-1.7\n%%EOF").unwrap();
    dir
}

fn config(dir: &Path) -> CoreConfig {
    CoreConfig::for_folder(dir, ToolchainSearch::new(vec![]))
}

/// The session of the project that is open, as the UI learns it.
fn opened(core: &Core) -> SessionId {
    match core.handle_value(None, json!({ "command": "workspace.open" })) {
        Ok(Reply::Json(Response::Workspace(info))) => info.session,
        other => panic!("expected a workspace, got {other:?}"),
    }
}

fn code(result: Result<Reply, pendulum_core::error::CoreError>) -> Option<ErrorCode> {
    result.err().map(|e| e.code)
}

#[test]
fn every_opening_is_a_new_session_even_of_the_same_folder() {
    let (a, b) = (project(), project());
    let core = Core::new(config(a.path())).unwrap();
    let mut sessions = vec![opened(&core)];
    assert_eq!(opened(&core), sessions[0], "asking again opens nothing");
    for dir in [&b, &a, &a] {
        core.open_project(config(dir.path())).unwrap();
        sessions.push(opened(&core));
    }
    let mut distinct = sessions.clone();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), 4, "{sessions:?}");
}

#[test]
fn a_project_that_cannot_be_opened_leaves_the_session_running() {
    let a = project();
    let core = Core::new(config(a.path())).unwrap();
    let session = opened(&core);
    assert!(core.open_project(config(&a.path().join("gone"))).is_err());
    assert_eq!(opened(&core), session);
}

/// Commands that are not about the open project, and so need no session.
const APP_COMMANDS: &[&str] = &[
    "workspace.open",
    "recovery.discard",
    "project.choose",
    "project.recent",
    "project.openRecent",
    "project.forgetRecent",
    "app.close",
    "diagnostics.report",
    "qa.reply",
    // The app's own TeX Live is every project's.
    "tex.status",
    "tex.install",
    "tex.findPackages",
    "tex.addPackages",
    "tex.cancel",
    "tex.remove",
];

/// Every command in the contract.
fn commands() -> Vec<String> {
    let schema: Value = serde_json::from_str(&artifacts::json_schema()).unwrap();
    let variants = schema["$defs"]["Request"]["oneOf"].as_array().unwrap();
    variants.iter().map(|v| v["properties"]["command"]["const"].as_str().unwrap().to_string()).collect()
}

/// A request that would work in a project from [`project`]. Commands new to the contract need one.
fn project_request(command: &str) -> Value {
    let id = "0".repeat(32);
    let version = version_of(MAIN.as_bytes());
    let args = match command {
        "file.readText" | "entry.trash" => json!({ "path": "main.tex" }),
        "file.readPdf" => json!({ "path": "main.pdf" }),
        "folder.list" => json!({ "path": "" }),
        "file.writeText" => json!({ "path": "main.tex", "text": "late", "version": version }),
        "file.writeCopy" => json!({ "path": "copy.tex", "text": "late" }),
        "file.create" => json!({ "path": "late.tex" }),
        "folder.create" => json!({ "path": "late" }),
        "entry.move" => json!({ "from": "main.tex", "to": "late.tex" }),
        "entry.putBack" => json!({ "id": "stage/late.tex" }),
        "recovery.read" => json!({ "id": id }),
        "recovery.write" => json!({ "id": id, "path": "main.tex", "text": "late", "version": version }),
        "project.updateSettings" => json!({ "mainFile": null, "engine": "lualatex", "bibliography": null }),
        "project.setBuildTrust" => json!({ "trusted": true }),
        "toolchain.detect" | "project.watch" | "build.cancel" => json!({ "task": 1 }),
        "build.start" => json!({ "task": 1, "trigger": "manual" }),
        "build.readPdf" => json!({ "build": 1 }),
        "build.readLog" => json!({ "log": null, "offset": 0 }),
        "recovery.list" | "project.claim" => return json!({ "command": command }),
        other => panic!("{other} is new: add it here, or to APP_COMMANDS if it isn't about the open project"),
    };
    json!({ "command": command, "args": args })
}

/// A→B→A: the same paths, in the same folder, but another session.
#[test]
fn requests_from_an_ended_session_are_refused_and_change_nothing() {
    let (a, b, data) = (project(), project(), tempfile::tempdir().unwrap());
    let core = Core::new(config(a.path()))
        .unwrap()
        .with_trust(TrustStore::new(data.path()))
        .with_recovery(RecoveryStore::new(data.path()))
        .with_trash(Box::new(|path| fs::remove_file(path)));
    let old = opened(&core);
    core.open_project(config(b.path())).unwrap();
    core.open_project(config(a.path())).unwrap();
    let info = |core: &Core| match core.handle_value(None, json!({ "command": "workspace.open" })) {
        Ok(Reply::Json(Response::Workspace(info))) => info,
        other => panic!("{other:?}"),
    };
    let before = info(&core);

    let all = commands();
    assert!(APP_COMMANDS.iter().all(|c| all.iter().any(|a| a == c)));
    for command in all.iter().filter(|c| !APP_COMMANDS.contains(&c.as_str())) {
        let request = project_request(command);
        assert_eq!(code(core.handle_value(Some(old), request.clone())), Some(ErrorCode::SessionEnded), "{command}");
        assert_eq!(code(core.handle_value(None, request)), Some(ErrorCode::InvalidRequest), "{command}");
    }
    let asked = core.handle_value(Some(old), json!({ "command": "workspace.open" }));
    assert_eq!(code(asked), Some(ErrorCode::SessionEnded), "an old session isn't told about the new project");

    assert_eq!(info(&core), before);
    for dir in [&a, &b] {
        let mut names: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        names.sort();
        assert_eq!(names, ["main.pdf", "main.tex"]);
        assert_eq!(fs::read_to_string(dir.path().join("main.tex")).unwrap(), MAIN);
    }
    let kept = core.handle_value(Some(opened(&core)), json!({ "command": "recovery.list" })).unwrap();
    assert!(matches!(kept, Reply::Json(Response::Recovery(r)) if r.edits.is_empty()));
}

/// Opening another project is how the user loses changes, so their recovery copies go after it.
#[test]
fn unsaved_text_of_an_ended_session_can_still_be_discarded() {
    let (a, b, data) = (project(), project(), tempfile::tempdir().unwrap());
    let core = Core::new(config(a.path())).unwrap().with_recovery(RecoveryStore::new(data.path()));
    let first = opened(&core);
    core.handle_value(Some(first), project_request("recovery.write")).unwrap();
    core.open_project(config(b.path())).unwrap();
    let discard = json!({ "command": "recovery.discard", "args": { "id": "0".repeat(32) } });
    core.handle_value(None, discard).unwrap();
    core.open_project(config(a.path())).unwrap();
    let left = core.handle_value(Some(opened(&core)), json!({ "command": "recovery.list" })).unwrap();
    assert!(matches!(left, Reply::Json(Response::Recovery(r)) if r.edits.is_empty()));
}

/// Background work, with TeX programs that hang until they are stopped.
#[cfg(unix)]
mod tasks {
    use super::*;
    use crate::support;
    use pendulum_core::contract::{ProjectEvent, SessionEvent};
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::mpsc::{Receiver, channel};
    use std::time::{Duration, Instant};

    const LIMIT: Duration = Duration::from_secs(20);

    struct Machine {
        project: tempfile::TempDir,
        bin: tempfile::TempDir,
        core: Core,
        events: Receiver<SessionEvent>,
    }

    /// A latexmk that notes its process id and then hangs, with a child of its own that does too.
    fn machine() -> Machine {
        let (project, bin) = (project(), tempfile::tempdir().unwrap());
        support::write_script(&bin.path().join("latexmk"), "/bin/sleep 300 &\necho $$ $! > \"$0.$$.pids\"\nwait");
        let mut search = ToolchainSearch::new(vec![bin.path().to_path_buf()]);
        search.timeout = Duration::from_secs(300);
        let (tx, events) = channel();
        let tx = Mutex::new(tx);
        let core = Core::new(CoreConfig::for_folder(project.path(), search))
            .unwrap()
            .with_events(Box::new(move |event| tx.lock().unwrap().send(event.clone()).unwrap()));
        Machine { project, bin, core, events }
    }

    impl Machine {
        fn detect(&self, task: u32) {
            let request = json!({ "command": "toolchain.detect", "args": { "task": task } });
            support::starting(|| {
                self.core.handle_value(Some(self.core.session()), request).unwrap();
                self.wait_for(|| !self.started().is_empty());
            });
        }

        fn wait_for(&self, done: impl Fn() -> bool) {
            let started = Instant::now();
            while !done() {
                assert!(started.elapsed() < LIMIT, "took too long");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        /// The process ids each hanging program noted, by the file they are in.
        fn started(&self) -> Vec<(PathBuf, Vec<i32>)> {
            let files = fs::read_dir(self.bin.path()).unwrap().map(|e| e.unwrap().path());
            files
                .filter(|p| p.extension().is_some_and(|e| e == "pids"))
                .map(|p| (p.clone(), fs::read_to_string(p).unwrap()))
                .filter(|(_, text)| text.ends_with('\n'))
                .map(|(p, text)| (p, text.split_whitespace().map(|pid| pid.parse().unwrap()).collect()))
                .collect()
        }

        /// Wait until every program started so far is gone, with its child, and forget them.
        fn assert_all_stopped(&self) {
            for (file, pids) in self.started() {
                assert_eq!(pids.len(), 2);
                // SAFETY: signal 0 only asks whether the process is there.
                self.wait_for(|| pids.iter().all(|pid| unsafe { libc::kill(*pid, 0) } != 0));
                fs::remove_file(file).unwrap();
            }
        }

        fn reopen(&self) {
            self.core.open_project(config(self.project.path())).unwrap();
        }
    }

    fn finished(event: &SessionEvent) -> bool {
        !matches!(event.event, ProjectEvent::ToolchainProgress(_))
    }

    #[test]
    fn opening_a_project_again_stops_its_background_work() {
        let m = machine();
        let old = m.core.session();
        m.detect(1);
        assert_eq!(m.core.running_tasks(), 1);
        m.reopen();
        assert!(m.core.shut_down(LIMIT));
        m.assert_all_stopped();
        assert_eq!(m.core.running_tasks(), 0);
        let events: Vec<_> = m.events.try_iter().collect();
        assert!(events.iter().all(|e| e.session == old && !finished(e)), "{events:?}");
    }

    #[test]
    fn many_openings_leave_no_programs_or_tasks_behind() {
        let m = machine();
        for task in 1..=5 {
            m.core
                .open_project(CoreConfig {
                    toolchain: ToolchainSearch {
                        timeout: LIMIT * 10,
                        ..ToolchainSearch::new(vec![m.bin.path().into()])
                    },
                    ..config(m.project.path())
                })
                .unwrap();
            m.detect(task);
            m.reopen();
            m.assert_all_stopped();
        }
        m.wait_for(|| m.core.running_tasks() == 0);
        assert!(!m.events.try_iter().any(|e| finished(&e)));
    }

    #[test]
    fn checking_again_stops_the_check_before_it() {
        let m = machine();
        m.detect(1);
        let first = m.started();
        // From now on latexmk answers.
        support::write_script(&m.bin.path().join("latexmk"), "echo 'Version 4.87'");
        let request = json!({ "command": "toolchain.detect", "args": { "task": 2 } });
        support::starting(|| {
            m.core.handle_value(Some(m.core.session()), request).unwrap();
            let last = loop {
                let event = m.events.recv_timeout(LIMIT).unwrap();
                if finished(&event) {
                    break event;
                }
            };
            assert_eq!(last.task, 2);
            assert!(matches!(last.event, ProjectEvent::ToolchainDetected(_)), "{last:?}");
        });
        assert_eq!(m.started(), first);
        m.assert_all_stopped();
        m.wait_for(|| m.core.running_tasks() == 0);
        assert!(m.events.try_recv().is_err());
    }

    #[test]
    fn shutting_down_stops_everything_and_starts_nothing_more() {
        let m = machine();
        m.detect(1);
        assert!(m.core.shut_down(LIMIT));
        m.assert_all_stopped();
        let request = json!({ "command": "toolchain.detect", "args": { "task": 2 } });
        assert_eq!(code(m.core.handle_value(Some(m.core.session()), request)), Some(ErrorCode::SessionEnded));
    }
}
