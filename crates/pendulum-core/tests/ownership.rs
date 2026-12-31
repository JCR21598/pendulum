//! A project that is open in two running apps can only be changed in the one that opened it first.

#[path = "support/process.rs"]
mod process;

use pendulum_core::artifacts;
use pendulum_core::contract::{Reply, Request, Response, WorkspaceInfo, parse_request};
use pendulum_core::dispatch::{Core, CoreConfig};
use pendulum_core::error::{CoreError, ErrorCode};
use pendulum_core::files::version_of;
use pendulum_core::ownership::Owners;
use pendulum_core::process::ToolchainSearch;
use pendulum_core::recovery::RecoveryStore;
use pendulum_core::trust::TrustStore;
use serde_json::{Value, json};
use std::fs;
use std::path::Path;

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("main.tex"), "Main").unwrap();
    dir
}

fn config(dir: &Path) -> CoreConfig {
    CoreConfig::for_folder(dir, ToolchainSearch::new(vec![]))
}

/// A running app. Its locks are its own, as if it was another process, since [`Owners`] is what
/// makes an app know its own.
fn app(data: &Path, project: &Path) -> Core {
    Core::new(config(project))
        .unwrap()
        .with_trust(TrustStore::new(data))
        .with_recovery(RecoveryStore::new(data))
        .with_owners(Owners::new(data))
        .with_trash(Box::new(|path| fs::remove_file(path)))
}

fn call(core: &Core, request: Value) -> Result<Reply, CoreError> {
    core.handle_value(Some(core.session()), request)
}

fn info(core: &Core) -> WorkspaceInfo {
    match call(core, json!({ "command": "workspace.open" })) {
        Ok(Reply::Json(Response::Workspace(info))) => info,
        other => panic!("{other:?}"),
    }
}

fn claim(core: &Core) -> Result<bool, ErrorCode> {
    match call(core, json!({ "command": "project.claim" })) {
        Ok(Reply::Json(Response::Workspace(info))) => Ok(info.read_only),
        Err(error) => Err(error.code),
        other => panic!("{other:?}"),
    }
}

/// Another app that opens a project, says whether it may change it, and stays.
#[test]
fn part_has_the_project_open() {
    let Some(args) = process::args() else { return };
    let core = app(&args[0], &args[1]);
    process::say(if info(&core).read_only { "read-only" } else { "owner" });
    std::thread::sleep(std::time::Duration::from_secs(60));
}

#[test]
fn a_second_app_can_read_the_project_but_not_change_it_until_the_owner_dies() {
    let (data, dir) = (tempfile::tempdir().unwrap(), project());
    let mut owner = process::start("part_has_the_project_open", &[data.path(), dir.path()]);
    assert_eq!(owner.hear(), "owner");

    let second = app(data.path(), dir.path());
    assert!(info(&second).read_only);
    let mut third = process::start("part_has_the_project_open", &[data.path(), dir.path()]);
    assert_eq!(third.hear(), "read-only");
    third.kill();
    assert_eq!(claim(&second), Err(ErrorCode::ReadOnly));
    let read = json!({ "command": "file.readText", "args": { "path": "main.tex" } });
    assert!(call(&second, read).is_ok());

    owner.kill();
    assert!(info(&second).read_only, "nothing changes under the user's hands");
    assert_eq!(claim(&second), Ok(false));
    assert!(!info(&second).read_only);
    let create = json!({ "command": "file.create", "args": { "path": "new.tex" } });
    assert!(call(&second, create).is_ok());

    let mut late = process::start("part_has_the_project_open", &[data.path(), dir.path()]);
    assert_eq!(late.hear(), "read-only", "the project has a new owner");
}

#[test]
fn a_crashed_owner_leaves_nothing_in_the_way_of_opening_the_project() {
    let (data, dir) = (tempfile::tempdir().unwrap(), project());
    for _ in 0..3 {
        let mut owner = process::start("part_has_the_project_open", &[data.path(), dir.path()]);
        assert_eq!(owner.hear(), "owner");
        owner.kill();
    }
    assert!(!info(&app(data.path(), dir.path())).read_only);
}

#[test]
fn an_app_owns_a_project_for_as_long_as_it_has_it_open() {
    let (data, a, b) = (tempfile::tempdir().unwrap(), project(), project());
    let one = app(data.path(), a.path());
    let two = app(data.path(), b.path());
    one.open_project(config(a.path())).unwrap();
    assert!(!info(&one).read_only, "opening it again takes it from nobody");
    two.open_project(config(a.path())).unwrap();
    assert!(info(&two).read_only);
    one.open_project(config(b.path())).unwrap();
    assert!(!info(&one).read_only, "the other app has left it");
    assert_eq!(claim(&two), Ok(false));
}

#[test]
fn every_path_to_a_folder_is_the_same_project() {
    let (data, dir, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), project());
    let folder = dir.path().join("Thesis");
    fs::create_dir_all(folder.join("parts")).unwrap();
    fs::write(folder.join("main.tex"), "").unwrap();
    let mut aliases = vec![folder.join("parts/..")];
    // Only where the disk takes both spellings for one folder.
    aliases.extend(Some(dir.path().join("THESIS")).filter(|path| path.is_dir()));
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&folder, dir.path().join("link")).unwrap();
        std::os::unix::fs::symlink(dir.path(), dir.path().join("up")).unwrap();
        aliases.extend([dir.path().join("link"), dir.path().join("up/link")]);
    }

    for owned in [&folder, aliases.last().unwrap()] {
        let _owner = app(data.path(), owned);
        for alias in aliases.iter().chain([&folder]) {
            let second = app(data.path(), other.path());
            second.open_project(config(alias)).unwrap();
            assert!(info(&second).read_only, "{} while {} is open", alias.display(), owned.display());
        }
    }
}

#[cfg(unix)]
#[test]
fn a_renamed_folder_is_still_the_project_its_owner_has_open() {
    let (data, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    fs::create_dir(dir.path().join("Thesis")).unwrap();
    let _owner = app(data.path(), &dir.path().join("Thesis"));
    fs::rename(dir.path().join("Thesis"), dir.path().join("Renamed")).unwrap();
    assert!(info(&app(data.path(), &dir.path().join("Renamed"))).read_only);
}

#[test]
fn another_folder_with_the_same_name_is_another_project() {
    let (data, a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let folders = [a, b].map(|dir| {
        fs::create_dir(dir.path().join("Paper")).unwrap();
        dir
    });
    let apps = folders.each_ref().map(|dir| app(data.path(), &dir.path().join("Paper")));
    assert!(apps.iter().all(|core| !info(core).read_only));
}

/// A well-formed request for every command there is, so that a new one can't be forgotten here.
fn requests() -> Vec<Value> {
    let schema: Value = serde_json::from_str(&artifacts::json_schema()).unwrap();
    let variants = schema["$defs"]["Request"]["oneOf"].as_array().unwrap();
    let (id, version) = ("0".repeat(32), version_of(b"Main"));
    let args = json!({
        "id": id, "path": "main.tex", "text": "new", "version": version, "from": "main.tex", "to": "new.tex",
        "trusted": true, "task": 1, "step": "ready", "mainFile": null, "engine": "lualatex", "bibliography": null,
        "trigger": "manual", "build": 1, "offset": 0, "files": ["units.sty"], "packages": ["units"],
    });
    variants
        .iter()
        .map(|variant| {
            let properties = &variant["properties"];
            let command = &properties["command"]["const"];
            let Some(name) = properties["args"]["$ref"].as_str() else { return json!({ "command": command }) };
            let fields = schema["$defs"][name.rsplit('/').next().unwrap()]["properties"].as_object().unwrap();
            let args: serde_json::Map<_, _> =
                fields.keys().map(|field| (field.clone(), args[field.as_str()].clone())).collect();
            json!({ "command": command, "args": args })
        })
        .collect()
}

#[test]
fn nothing_that_changes_a_project_works_without_owning_it() {
    let (data, dir) = (tempfile::tempdir().unwrap(), project());
    let _owner = app(data.path(), dir.path());
    let second = app(data.path(), dir.path());
    let before = info(&second);
    let mut refused = Vec::new();
    for request in requests() {
        let Ok(parsed) = parse_request(request.clone()) else {
            assert!(
                matches!(request["command"].as_str(), Some("diagnostics.report" | "qa.reply" | "app.close")),
                "no test request for {request}"
            );
            continue;
        };
        let result = call(&second, request);
        let read_only = result.is_err_and(|error| error.code == ErrorCode::ReadOnly);
        assert_eq!(read_only, parsed.needs_ownership() || parsed == Request::ProjectClaim, "{parsed:?}");
        refused.extend(read_only.then_some(parsed));
    }
    assert_eq!(refused.len(), 15);
    assert_eq!(info(&second), before);
    let names: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, ["main.tex"]);
    assert_eq!(fs::read_to_string(dir.path().join("main.tex")).unwrap(), "Main");
}
