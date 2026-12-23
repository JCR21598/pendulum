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
        "recovery.list" | "toolchain.detect" => return json!({ "command": command }),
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
