//! Opening projects and changing their structure through the dispatcher: the folder picker, recent
//! projects, folder listings, create/move/trash and the settings file.

use pendulum_core::contract::{FolderListing, Reply, Response, WorkspaceInfo};
use pendulum_core::dispatch::{Core, CoreConfig};
use pendulum_core::error::ErrorCode;
use pendulum_core::process::ToolchainSearch;
use pendulum_core::recent::RecentStore;
use pendulum_core::scope::EntryKind;
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tempfile::TempDir;

struct Fixture {
    sample: TempDir,
    data: TempDir,
    picks: Arc<Mutex<Vec<Option<PathBuf>>>>,
    trashed: Arc<Mutex<Vec<PathBuf>>>,
    core: Core,
}

fn fixture() -> Fixture {
    let sample = tempfile::tempdir().unwrap();
    fs::write(sample.path().join("main.tex"), "sample").unwrap();
    let data = tempfile::tempdir().unwrap();
    let picks: Arc<Mutex<Vec<Option<PathBuf>>>> = Arc::default();
    let trashed: Arc<Mutex<Vec<PathBuf>>> = Arc::default();
    let (pick, trash) = (picks.clone(), trashed.clone());
    let core = Core::new(CoreConfig::for_folder(sample.path(), ToolchainSearch::new(vec![])))
        .unwrap()
        .with_recent(RecentStore::new(data.path()))
        .with_folder_picker(Box::new(move || pick.lock().unwrap().remove(0)))
        .with_trash(Box::new(move |path: &Path| {
            // Stand in for the OS Trash: move the entry out of the project, as the Trash does.
            let bin = std::env::temp_dir().join(format!("pendulum-test-trash-{}", std::process::id()));
            fs::create_dir_all(&bin).unwrap();
            fs::rename(path, bin.join(format!("{}", trash.lock().unwrap().len())))?;
            trash.lock().unwrap().push(path.to_path_buf());
            Ok(())
        }));
    Fixture { sample, data, picks, trashed, core }
}

fn call(core: &Core, value: Value) -> Result<Response, ErrorCode> {
    match core.handle_value(value) {
        Ok(Reply::Json(response)) => Ok(response),
        Ok(Reply::Bytes(_)) => panic!("expected JSON"),
        Err(e) => Err(e.code),
    }
}

fn workspace(response: Result<Response, ErrorCode>) -> WorkspaceInfo {
    match response {
        Ok(Response::Workspace(info)) => info,
        other => panic!("expected a workspace, got {other:?}"),
    }
}

fn listing(core: &Core, path: &str) -> FolderListing {
    match call(core, json!({ "command": "folder.list", "args": { "path": path } })) {
        Ok(Response::Folder(listing)) => listing,
        other => panic!("expected a listing, got {other:?}"),
    }
}

/// A user project with spaces, Unicode and nesting deeper than four levels.
fn user_project(parent: &Path) -> PathBuf {
    let dir = parent.join("My Thèse 2026");
    fs::create_dir_all(dir.join("parts/a/b/c/d/e")).unwrap();
    fs::write(dir.join("thesis.tex"), "\\documentclass{book}").unwrap();
    fs::write(dir.join("parts/a/b/c/d/e/deep é.tex"), "deep").unwrap();
    dir
}

#[test]
fn choosing_a_folder_opens_it_and_remembers_it() {
    let f = fixture();
    let projects = tempfile::tempdir().unwrap();
    let dir = user_project(projects.path());
    f.picks.lock().unwrap().push(Some(dir.clone()));
    let info = workspace(call(&f.core, json!({ "command": "project.choose" })));
    assert_eq!(info.name, "My Thèse 2026");
    assert_eq!(info.main_file.as_deref(), Some("thesis.tex"));
    assert_eq!(info.pdf_file.as_deref(), Some("thesis.pdf"));
    let deep = listing(&f.core, "parts/a/b/c/d/e");
    assert_eq!(deep.entries[0].path, "parts/a/b/c/d/e/deep é.tex");
    let Ok(Response::Text(file)) =
        call(&f.core, json!({ "command": "file.readText", "args": { "path": "parts/a/b/c/d/e/deep é.tex" } }))
    else {
        panic!("deep file should open")
    };
    assert_eq!(file.text, "deep");

    let Ok(Response::RecentProjects(recent)) = call(&f.core, json!({ "command": "project.recent" })) else { panic!() };
    assert_eq!(recent[0].path, dir.to_str().unwrap());
    assert!(f.data.path().join("recent-projects.json").is_file(), "kept in app data");
    assert!(!dir.join("recent-projects.json").exists(), "not in the project");
}

#[test]
fn cancelling_the_picker_keeps_the_current_project() {
    let f = fixture();
    f.picks.lock().unwrap().push(None);
    assert_eq!(call(&f.core, json!({ "command": "project.choose" })), Ok(Response::Cancelled));
    assert_eq!(
        workspace(call(&f.core, json!({ "command": "workspace.open" }))).name,
        f.sample.path().file_name().unwrap().to_str().unwrap()
    );
}

#[test]
fn the_picker_is_forbidden_unless_the_host_installs_one() {
    let sample = tempfile::tempdir().unwrap();
    let core = Core::new(CoreConfig::for_folder(sample.path(), ToolchainSearch::new(vec![]))).unwrap();
    assert_eq!(call(&core, json!({ "command": "project.choose" })), Err(ErrorCode::Forbidden));
    assert_eq!(call(&core, json!({ "command": "project.recent" })), Ok(Response::RecentProjects(vec![])));
}

#[test]
fn reopening_restores_the_recorded_folder() {
    let f = fixture();
    let projects = tempfile::tempdir().unwrap();
    let dir = user_project(projects.path());
    f.picks.lock().unwrap().push(Some(dir.clone()));
    workspace(call(&f.core, json!({ "command": "project.choose" })));

    // A new session with the same app data, as after a restart.
    let restarted = Core::new(CoreConfig::for_folder(f.sample.path(), ToolchainSearch::new(vec![])))
        .unwrap()
        .with_recent(RecentStore::new(f.data.path()));
    assert!(restarted.reopen_recent());
    let info = workspace(call(&restarted, json!({ "command": "workspace.open" })));
    assert_eq!(info.location, dir.to_str().unwrap(), "the folder as the user picked it");

    let again = workspace(call(
        &restarted,
        json!({ "command": "project.openRecent", "args": { "path": dir.to_str().unwrap() } }),
    ));
    assert_eq!(again.name, "My Thèse 2026");
}

#[test]
fn only_recorded_folders_can_be_reopened() {
    let f = fixture();
    let elsewhere = tempfile::tempdir().unwrap();
    let path = elsewhere.path().to_str().unwrap();
    assert_eq!(
        call(&f.core, json!({ "command": "project.openRecent", "args": { "path": path } })),
        Err(ErrorCode::PathRejected)
    );
    assert_eq!(
        call(&f.core, json!({ "command": "project.openRecent", "args": { "path": "/" } })),
        Err(ErrorCode::PathRejected)
    );
}

#[test]
fn missing_recent_folders_are_reported_and_can_be_forgotten() {
    let f = fixture();
    let projects = tempfile::tempdir().unwrap();
    let dir = user_project(projects.path());
    f.picks.lock().unwrap().push(Some(dir.clone()));
    workspace(call(&f.core, json!({ "command": "project.choose" })));
    let other = tempfile::tempdir().unwrap();
    f.picks.lock().unwrap().push(Some(other.path().to_path_buf()));
    workspace(call(&f.core, json!({ "command": "project.choose" })));
    fs::remove_dir_all(&dir).unwrap();

    let path = dir.to_str().unwrap();
    let Ok(Response::RecentProjects(recent)) = call(&f.core, json!({ "command": "project.recent" })) else { panic!() };
    assert!(!recent.iter().find(|p| p.path == path).unwrap().available);
    assert_eq!(
        call(&f.core, json!({ "command": "project.openRecent", "args": { "path": path } })),
        Err(ErrorCode::NotFound)
    );
    let Ok(Response::RecentProjects(recent)) =
        call(&f.core, json!({ "command": "project.forgetRecent", "args": { "path": path } }))
    else {
        panic!()
    };
    assert_eq!(recent.len(), 1);
}

#[test]
fn lists_folders_with_their_project_paths() {
    let f = fixture();
    fs::create_dir_all(f.sample.path().join("chapters/one")).unwrap();
    let root = listing(&f.core, "");
    assert_eq!(root.path, "");
    let names: Vec<_> = root.entries.iter().map(|e| (e.path.as_str(), e.kind)).collect();
    assert_eq!(names, [("chapters", EntryKind::Folder), ("main.tex", EntryKind::File)]);
    assert_eq!(listing(&f.core, "chapters").entries[0].path, "chapters/one");
    assert_eq!(
        call(&f.core, json!({ "command": "folder.list", "args": { "path": "../" } })),
        Err(ErrorCode::PathRejected)
    );
}

#[test]
fn creates_moves_and_trashes_entries() {
    let f = fixture();
    let ok = |value: Value| workspace(call(&f.core, value));
    ok(json!({ "command": "folder.create", "args": { "path": "chapters" } }));
    ok(json!({ "command": "file.create", "args": { "path": "chapters/intro.tex" } }));
    assert_eq!(
        call(&f.core, json!({ "command": "file.create", "args": { "path": "chapters/intro.tex" } })),
        Err(ErrorCode::AlreadyExists)
    );
    ok(json!({ "command": "entry.move", "args": { "from": "chapters/intro.tex", "to": "intro.tex" } }));
    assert!(f.sample.path().join("intro.tex").is_file());
    ok(json!({ "command": "entry.trash", "args": { "path": "chapters" } }));
    assert!(!f.sample.path().join("chapters").exists());
    assert_eq!(f.trashed.lock().unwrap().len(), 1);
    assert_eq!(
        call(&f.core, json!({ "command": "entry.trash", "args": { "path": "" } })),
        Err(ErrorCode::InvalidRequest)
    );
    for path in ["..", ".git", "../x", "/etc"] {
        assert_eq!(
            call(&f.core, json!({ "command": "entry.trash", "args": { "path": path } })),
            Err(ErrorCode::PathRejected)
        );
    }
    assert_eq!(f.trashed.lock().unwrap().len(), 1, "nothing else was trashed");
}

#[test]
fn trash_failures_are_reported_and_leave_the_entry_in_place() {
    let sample = tempfile::tempdir().unwrap();
    fs::write(sample.path().join("main.tex"), "x").unwrap();
    let core = Core::new(CoreConfig::for_folder(sample.path(), ToolchainSearch::new(vec![])))
        .unwrap()
        .with_trash(Box::new(|_| Err(std::io::Error::other("no trash on this volume"))));
    assert_eq!(call(&core, json!({ "command": "entry.trash", "args": { "path": "main.tex" } })), Err(ErrorCode::Io));
    assert!(sample.path().join("main.tex").is_file());
}

#[test]
fn settings_updates_and_moves_keep_the_main_file_current() {
    let f = fixture();
    fs::write(f.sample.path().join("thesis.tex"), "").unwrap();
    let info = workspace(call(
        &f.core,
        json!({ "command": "project.updateSettings", "args": { "mainFile": "thesis.tex", "engine": "lualatex" } }),
    ));
    assert_eq!(info.main_file.as_deref(), Some("thesis.tex"));
    assert_eq!(info.settings.engine, pendulum_core::settings::Engine::Lualatex);

    workspace(call(&f.core, json!({ "command": "folder.create", "args": { "path": "src" } })));
    let info = workspace(call(
        &f.core,
        json!({ "command": "entry.move", "args": { "from": "thesis.tex", "to": "src/Thesis.tex" } }),
    ));
    assert_eq!(info.main_file.as_deref(), Some("src/Thesis.tex"), "pendulum.json follows the move");
    assert_eq!(info.pdf_file.as_deref(), Some("Thesis.pdf"));
    let info = workspace(call(&f.core, json!({ "command": "entry.move", "args": { "from": "src", "to": "source" } })));
    assert_eq!(info.main_file.as_deref(), Some("source/Thesis.tex"), "and a move of a folder above it");
    assert!(info.settings.issues.is_empty());
}

#[cfg(unix)]
#[test]
fn a_main_file_named_through_a_linked_folder_follows_a_move_of_the_real_file() {
    let f = fixture();
    fs::create_dir(f.sample.path().join("src")).unwrap();
    fs::write(f.sample.path().join("src/thesis.tex"), "").unwrap();
    std::os::unix::fs::symlink("src", f.sample.path().join("alias")).unwrap();
    fs::write(f.sample.path().join("pendulum.json"), r#"{ "version": 1, "mainFile": "alias/thesis.tex" }"#).unwrap();
    let info = workspace(call(&f.core, json!({ "command": "workspace.open" })));
    assert_eq!(
        info.main_file.as_deref(),
        Some("src/thesis.tex"),
        "reported at its real location, as the tree shows it"
    );
    assert_eq!(
        call(&f.core, json!({ "command": "entry.move", "args": { "from": "alias/thesis.tex", "to": "alias/t.tex" } })),
        Err(ErrorCode::PathRejected),
        "moves go through the folder's own path"
    );
    let info = workspace(call(
        &f.core,
        json!({ "command": "entry.move", "args": { "from": "src/thesis.tex", "to": "src/final.tex" } }),
    ));
    assert_eq!(info.main_file.as_deref(), Some("src/final.tex"));
    assert!(info.settings.issues.is_empty(), "{:?}", info.settings.issues);
}

#[test]
fn a_recent_list_that_cannot_be_saved_does_not_fail_the_open() {
    let sample = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let blocked = data.path().join("not-a-folder");
    fs::write(&blocked, "a file where the app data folder should be").unwrap();
    let projects = tempfile::tempdir().unwrap();
    let dir = user_project(projects.path());
    let pick = dir.clone();
    let core = Core::new(CoreConfig::for_folder(sample.path(), ToolchainSearch::new(vec![])))
        .unwrap()
        .with_recent(RecentStore::new(&blocked))
        .with_folder_picker(Box::new(move || Some(pick.clone())));
    let info = workspace(call(&core, json!({ "command": "project.choose" })));
    assert_eq!(info.name, "My Thèse 2026");
    assert_eq!(workspace(call(&core, json!({ "command": "workspace.open" }))).name, "My Thèse 2026");
}

#[test]
fn concurrent_settings_updates_all_land() {
    let f = Arc::new(fixture());
    for _ in 0..20 {
        fs::remove_file(f.sample.path().join("pendulum.json")).ok();
        let threads: Vec<_> =
            [json!({ "engine": "xelatex" }), json!({ "bibliography": "biber" }), json!({ "mainFile": "main.tex" })]
                .into_iter()
                .map(|args| {
                    let f = Arc::clone(&f);
                    std::thread::spawn(move || {
                        workspace(call(&f.core, json!({ "command": "project.updateSettings", "args": args })))
                    })
                })
                .collect();
        threads.into_iter().for_each(|t| drop(t.join().unwrap()));
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(f.sample.path().join("pendulum.json")).unwrap()).unwrap();
        assert_eq!(
            saved,
            json!({ "version": 1, "engine": "xelatex", "bibliography": "biber", "mainFile": "main.tex" })
        );
    }
}
