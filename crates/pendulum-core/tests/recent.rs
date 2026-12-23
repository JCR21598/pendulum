//! Recent projects live in the app's data folder and record the exact folder the user picked.

use pendulum_core::recent::{MAX_RECENT, RECENT_FILE, RecentStore};
use std::fs;

#[test]
fn records_projects_most_recent_first_without_duplicates() {
    let data = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let a = projects.path().join("Paper A");
    let b = projects.path().join("Thèse 2026");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let store = RecentStore::new(data.path().join("nested/app data"));
    store.record(&a, "Paper A").unwrap();
    store.record(&b, "Thèse 2026").unwrap();
    store.record(&a, "Paper A").unwrap();
    let listed = store.list();
    assert_eq!(listed.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["Paper A", "Thèse 2026"]);
    assert_eq!(listed[1].path, b.to_str().unwrap());
    assert!(listed.iter().all(|p| p.available));
    assert!(store.contains(a.to_str().unwrap()));
    assert!(!store.contains(projects.path().to_str().unwrap()), "only exact recorded paths count");
}

#[test]
fn survives_a_restart_and_marks_missing_folders() {
    let data = tempfile::tempdir().unwrap();
    let projects = tempfile::tempdir().unwrap();
    let gone = projects.path().join("gone");
    fs::create_dir(&gone).unwrap();
    RecentStore::new(data.path()).record(&gone, "gone").unwrap();
    fs::remove_dir(&gone).unwrap();
    let listed = RecentStore::new(data.path()).list();
    assert_eq!(listed.len(), 1);
    assert!(!listed[0].available);
}

#[test]
fn keeps_only_the_most_recent_projects() {
    let data = tempfile::tempdir().unwrap();
    let store = RecentStore::new(data.path());
    for i in 0..MAX_RECENT + 3 {
        store.record(&data.path().join(format!("p{i}")), &format!("p{i}")).unwrap();
    }
    let listed = store.list();
    assert_eq!(listed.len(), MAX_RECENT);
    assert_eq!(listed[0].name, format!("p{}", MAX_RECENT + 2));
}

#[test]
fn forgets_projects_without_touching_their_folders() {
    let data = tempfile::tempdir().unwrap();
    let project = tempfile::tempdir().unwrap();
    let store = RecentStore::new(data.path());
    store.record(project.path(), "p").unwrap();
    store.forget(project.path().to_str().unwrap()).unwrap();
    assert!(store.list().is_empty());
    assert!(project.path().is_dir());
}

#[test]
fn a_damaged_file_reads_as_empty_and_is_replaced() {
    let data = tempfile::tempdir().unwrap();
    fs::write(data.path().join(RECENT_FILE), "{ damaged").unwrap();
    let store = RecentStore::new(data.path());
    assert!(store.list().is_empty());
    store.record(data.path(), "p").unwrap();
    assert_eq!(store.list().len(), 1);
    let names = fs::read_dir(data.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
    assert!(!names.into_iter().any(|name| name.ends_with(".tmp")), "no temporary file is left behind");
}
