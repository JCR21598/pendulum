//! Several running apps share the files in the app's data folder.

#[path = "support/process.rs"]
mod process;

use pendulum_core::recent::{MAX_RECENT, RECENT_FILE, RecentStore};
use pendulum_core::trust::TrustStore;
use std::fs;
use std::path::Path;

const EACH: usize = 3;

/// Another app that opens and trusts projects, starting when the test says so.
#[test]
fn part_opens_projects() {
    let Some(args) = process::args() else { return };
    let [data, projects, go] = &args[..] else { panic!("{args:?}") };
    process::say("ready");
    while !go.exists() {
        std::thread::yield_now();
    }
    for i in 0..EACH {
        let project = projects.join(i.to_string());
        fs::create_dir_all(&project).unwrap();
        RecentStore::new(data).record(&project, "p").unwrap();
        TrustStore::new(data).set(&project, true).unwrap();
    }
}

/// Another app that never stops changing the list.
#[test]
fn part_never_stops() {
    let Some(args) = process::args() else { return };
    let store = RecentStore::new(&args[0]);
    let mut change = |i: usize| store.record(&args[0].join(i.to_string()), &"long name ".repeat(5_000)).unwrap();
    (0..3).for_each(&mut change);
    process::say("busy");
    loop {
        (0..5).for_each(&mut change);
    }
}

#[test]
fn apps_that_change_the_lists_at_the_same_time_lose_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("app data");
    let go = dir.path().join("go");
    let homes = ["a", "b", "c"].map(|name| dir.path().join(name));
    const { assert!(3 * EACH <= MAX_RECENT) };
    let mut apps: Vec<_> =
        homes.iter().map(|home| process::start("part_opens_projects", &[&data, home, &go])).collect();
    for app in &mut apps {
        assert_eq!(app.hear(), "ready");
    }
    fs::write(&go, "").unwrap();
    apps.into_iter().for_each(process::App::finish);

    let (recent, trust) = (RecentStore::new(&data), TrustStore::new(&data));
    assert_eq!(recent.list().len(), 3 * EACH);
    for project in homes.iter().flat_map(|home| (0..EACH).map(|i| home.join(i.to_string()))) {
        assert!(recent.contains(project.to_str().unwrap()), "{} is missing", project.display());
        assert!(trust.is_trusted(&project), "{} is not trusted", project.display());
    }
}

#[test]
fn an_app_that_dies_while_changing_a_list_leaves_it_whole_and_free() {
    let dir = tempfile::tempdir().unwrap();
    let store = RecentStore::new(dir.path());
    for pause in 0..8 {
        let mut app = process::start("part_never_stops", &[dir.path()]);
        assert_eq!(app.hear(), "busy");
        std::thread::sleep(std::time::Duration::from_micros(pause * 700));
        app.kill();
        let text = fs::read(dir.path().join(RECENT_FILE)).unwrap();
        serde_json::from_slice::<serde_json::Value>(&text).expect("the list is whole");
        store.record(&dir.path().join("mine"), "mine").unwrap();
        assert!(store.list().len() > 1, "what the other app had saved is still there");
        assert!(temporary_files(dir.path()).is_empty(), "what it left half-written is gone");
    }
}

#[test]
fn a_change_by_another_app_shows_without_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let (one, two) = (RecentStore::new(dir.path()), RecentStore::new(dir.path()));
    one.record(dir.path(), "p").unwrap();
    assert_eq!(two.list().len(), 1);
    two.forget(dir.path().to_str().unwrap()).unwrap();
    assert!(one.list().is_empty());
}

#[cfg(unix)]
#[test]
fn a_list_that_cannot_be_read_now_is_not_replaced() {
    use pendulum_core::trust::TRUST_FILE;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let store = TrustStore::new(dir.path());
    store.set(dir.path(), true).unwrap();
    let file = dir.path().join(TRUST_FILE);
    let before = fs::read(&file).unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
    if fs::read(&file).is_ok() {
        return; // root can read everything
    }
    store.set(dir.path(), false).unwrap_err();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(fs::read(&file).unwrap(), before);
}

fn temporary_files(dir: &Path) -> Vec<String> {
    let names = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
    names.filter(|name| name.ends_with(".tmp")).collect()
}
