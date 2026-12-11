//! Listing folders and changing a project's structure through a [`Scope`]: nested, spaced and
//! Unicode names work at any depth, nothing is ever overwritten, and no path leads outside.

use pendulum_core::error::ErrorCode;
use pendulum_core::scope::{EntryKind, Scope};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

/// Deeper than four levels, with spaces and Unicode on the way.
const DEEP: &str = "Thèse finale/第 1 章/part a/section b/sub c/deepest";

fn project() -> (TempDir, Scope) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(DEEP)).unwrap();
    fs::write(dir.path().join(format!("{DEEP}/notes é.tex")), "Deep").unwrap();
    fs::create_dir_all(dir.path().join("chapters/figures")).unwrap();
    fs::write(dir.path().join("main.tex"), "Main").unwrap();
    fs::write(dir.path().join("chapters/intro.tex"), "Intro").unwrap();
    fs::create_dir_all(dir.path().join(".git")).unwrap();
    fs::write(dir.path().join(".git/config"), "[core]").unwrap();
    fs::write(dir.path().join(".DS_Store"), "").unwrap();
    fs::write(dir.path().join(".main.tex.pendulum-1-0.tmp"), "").unwrap();
    let scope = Scope::new(dir.path()).unwrap();
    (dir, scope)
}

fn names(scope: &Scope, rel: &str) -> Vec<(String, EntryKind)> {
    scope.list(rel).unwrap().entries
}

fn code<T: std::fmt::Debug>(result: Result<T, pendulum_core::error::CoreError>) -> ErrorCode {
    result.expect_err("should fail").code
}

#[test]
fn lists_the_root_without_git_or_temporary_files() {
    let (_dir, scope) = project();
    assert_eq!(
        names(&scope, ""),
        vec![
            ("Thèse finale".to_string(), EntryKind::Folder),
            ("chapters".to_string(), EntryKind::Folder),
            ("main.tex".to_string(), EntryKind::File),
        ]
    );
}

#[test]
fn lists_folders_at_any_depth_with_spaces_and_unicode() {
    let (_dir, scope) = project();
    assert_eq!(names(&scope, DEEP), vec![("notes é.tex".to_string(), EntryKind::File)]);
    assert_eq!(
        names(&scope, "chapters"),
        vec![("figures".into(), EntryKind::Folder), ("intro.tex".into(), EntryKind::File)]
    );
}

#[test]
fn listing_rejects_files_traversal_and_git() {
    let (_dir, scope) = project();
    assert_eq!(code(scope.list("main.tex")), ErrorCode::NotFound);
    assert_eq!(code(scope.list("missing")), ErrorCode::NotFound);
    for path in ["..", "chapters/../..", ".git", "/etc", "chapters\\figures"] {
        assert_eq!(code(scope.list(path)), ErrorCode::PathRejected, "{path}");
    }
}

#[test]
fn creates_files_and_folders_deep_in_the_tree() {
    let (dir, scope) = project();
    scope.create_folder(&format!("{DEEP}/new folder")).unwrap();
    scope.create_file(&format!("{DEEP}/new folder/résumé 2.tex")).unwrap();
    assert_eq!(fs::read_to_string(dir.path().join(format!("{DEEP}/new folder/résumé 2.tex"))).unwrap(), "");
}

#[test]
fn creating_never_replaces_an_existing_entry() {
    let (dir, scope) = project();
    assert_eq!(code(scope.create_file("main.tex")), ErrorCode::AlreadyExists);
    assert_eq!(code(scope.create_file("chapters")), ErrorCode::AlreadyExists);
    assert_eq!(code(scope.create_folder("chapters/intro.tex")), ErrorCode::AlreadyExists);
    assert_eq!(fs::read_to_string(dir.path().join("main.tex")).unwrap(), "Main");
}

#[test]
fn creating_checks_the_name_and_the_parent() {
    let (_dir, scope) = project();
    assert_eq!(code(scope.create_file("chapters/a:b.tex")), ErrorCode::PathRejected);
    assert_eq!(code(scope.create_file("chapters/what?.tex")), ErrorCode::InvalidName);
    assert_eq!(code(scope.create_folder("chapters/CON")), ErrorCode::InvalidName);
    assert_eq!(code(scope.create_file("missing/new.tex")), ErrorCode::NotFound);
    assert_eq!(code(scope.create_file("main.tex/new.tex")), ErrorCode::NotFound);
    assert_eq!(code(scope.create_file("../escape.tex")), ErrorCode::PathRejected);
    assert_eq!(code(scope.create_folder(".git/hooks2")), ErrorCode::PathRejected);
}

#[test]
fn renames_and_moves_files_and_folders() {
    let (dir, scope) = project();
    scope.move_entry("chapters/intro.tex", "chapters/introduction.tex").unwrap();
    scope.move_entry("chapters/introduction.tex", &format!("{DEEP}/introduction.tex")).unwrap();
    assert_eq!(fs::read_to_string(dir.path().join(format!("{DEEP}/introduction.tex"))).unwrap(), "Intro");
    scope.move_entry("chapters", "Thèse finale/chapters").unwrap();
    assert!(dir.path().join("Thèse finale/chapters/figures").is_dir());
    assert!(!dir.path().join("chapters").exists());
}

#[test]
fn moving_never_replaces_an_existing_entry() {
    let (dir, scope) = project();
    fs::write(dir.path().join("chapters/main.tex"), "Other").unwrap();
    assert_eq!(code(scope.move_entry("main.tex", "chapters/main.tex")), ErrorCode::AlreadyExists);
    assert_eq!(code(scope.move_entry("chapters/intro.tex", "chapters/figures")), ErrorCode::AlreadyExists);
    assert_eq!(fs::read_to_string(dir.path().join("main.tex")).unwrap(), "Main");
    assert_eq!(fs::read_to_string(dir.path().join("chapters/main.tex")).unwrap(), "Other");
}

#[test]
fn a_rename_that_only_changes_case_works() {
    let (dir, scope) = project();
    scope.move_entry("main.tex", "Main.tex").unwrap();
    let listed: Vec<String> =
        fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert!(listed.contains(&"Main.tex".to_string()), "{listed:?}");
    assert!(!listed.contains(&"main.tex".to_string()), "{listed:?}");
}

#[test]
fn moving_to_the_same_path_changes_nothing() {
    let (dir, scope) = project();
    scope.move_entry("main.tex", "main.tex").unwrap();
    assert_eq!(fs::read_to_string(dir.path().join("main.tex")).unwrap(), "Main");
}

#[test]
fn a_folder_cannot_move_into_itself() {
    let (_dir, scope) = project();
    assert_eq!(code(scope.move_entry("chapters", "chapters/figures/chapters")), ErrorCode::InvalidRequest);
    assert_eq!(code(scope.move_entry("Thèse finale", &format!("{DEEP}/x"))), ErrorCode::InvalidRequest);
}

#[test]
fn moving_checks_both_ends() {
    let (_dir, scope) = project();
    assert_eq!(code(scope.move_entry("missing.tex", "x.tex")), ErrorCode::NotFound);
    assert_eq!(code(scope.move_entry("main.tex", "missing/main.tex")), ErrorCode::NotFound);
    assert_eq!(code(scope.move_entry("main.tex", "../main.tex")), ErrorCode::PathRejected);
    assert_eq!(code(scope.move_entry("../outside.tex", "main2.tex")), ErrorCode::PathRejected);
    assert_eq!(code(scope.move_entry("main.tex", ".git/main.tex")), ErrorCode::PathRejected);
    assert_eq!(code(scope.move_entry(".git/config", "config")), ErrorCode::PathRejected);
    assert_eq!(code(scope.move_entry("main.tex", "main?.tex")), ErrorCode::InvalidName);
}

/// A stand-in for the OS Trash: records the path it is given and deletes what is there.
fn trash_into(given: &std::cell::RefCell<Vec<std::path::PathBuf>>) -> impl FnOnce(&Path) -> std::io::Result<()> + '_ {
    move |path| {
        given.borrow_mut().push(path.to_path_buf());
        let meta = fs::symlink_metadata(path)?;
        if meta.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }
    }
}

fn never(_: &Path) -> std::io::Result<()> {
    panic!("nothing should reach the Trash")
}

#[test]
fn trashing_hands_over_an_entry_inside_the_root_and_never_the_root() {
    let (dir, scope) = project();
    let given = std::cell::RefCell::new(Vec::new());
    scope.trash_entry("chapters/intro.tex", trash_into(&given)).unwrap();
    scope.trash_entry("Thèse finale", trash_into(&given)).unwrap();
    let given = given.into_inner();
    assert_eq!(
        given.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect::<Vec<_>>(),
        ["intro.tex", "Thèse finale"]
    );
    assert!(given.iter().all(|p| p.parent().unwrap().parent().unwrap() == scope.root()));
    assert!(!dir.path().join("chapters/intro.tex").exists() && !dir.path().join("Thèse finale").exists());
    assert_eq!(names(&scope, "").len(), 2, "no staging folder left: {:?}", names(&scope, ""));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 5, "nothing hidden left behind either");
    assert_eq!(code(scope.trash_entry("", never)), ErrorCode::PathRejected);
    assert_eq!(code(scope.trash_entry("..", never)), ErrorCode::PathRejected);
    assert_eq!(code(scope.trash_entry(".git", never)), ErrorCode::PathRejected);
    assert_eq!(code(scope.trash_entry("missing.tex", never)), ErrorCode::NotFound);
}

#[cfg(unix)]
mod symlinks {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn linked() -> (TempDir, TempDir, Scope) {
        let (dir, _) = project();
        let outside = tempfile::tempdir().unwrap();
        fs::write(outside.path().join("secret.tex"), "secret").unwrap();
        symlink(outside.path(), dir.path().join("out")).unwrap();
        symlink(outside.path().join("secret.tex"), dir.path().join("secret.tex")).unwrap();
        symlink("chapters", dir.path().join("chapters-link")).unwrap();
        symlink("main.tex", dir.path().join("main-link.tex")).unwrap();
        symlink("missing.tex", dir.path().join("broken.tex")).unwrap();
        symlink(".git", dir.path().join("git-link")).unwrap();
        let scope = Scope::new(dir.path()).unwrap();
        (dir, outside, scope)
    }

    #[test]
    fn links_list_as_what_they_lead_to_inside_the_project_only() {
        let (_dir, _outside, scope) = linked();
        let listed = names(&scope, "");
        let kind = |n: &str| listed.iter().find(|(name, _)| name == n).unwrap().1;
        assert_eq!(kind("chapters-link"), EntryKind::Unavailable, "folders are only listed at their own path");
        assert_eq!(kind("main-link.tex"), EntryKind::File);
        assert_eq!(kind("out"), EntryKind::Unavailable);
        assert_eq!(kind("secret.tex"), EntryKind::Unavailable);
        assert_eq!(kind("broken.tex"), EntryKind::Unavailable);
        assert_eq!(kind("git-link"), EntryKind::Unavailable);
    }

    #[test]
    fn nothing_is_listed_created_or_moved_through_a_link_that_leads_outside() {
        let (dir, outside, scope) = linked();
        assert_eq!(code(scope.list("out")), ErrorCode::PathRejected);
        assert_eq!(code(scope.create_file("out/new.tex")), ErrorCode::PathRejected);
        assert_eq!(code(scope.create_folder("out/new")), ErrorCode::PathRejected);
        assert_eq!(code(scope.move_entry("main.tex", "out/main.tex")), ErrorCode::PathRejected);
        assert_eq!(code(scope.move_entry("out/secret.tex", "stolen.tex")), ErrorCode::PathRejected);
        assert_eq!(code(scope.move_entry("main.tex", "git-link/main.tex")), ErrorCode::PathRejected);
        assert_eq!(code(scope.trash_entry("out/secret.tex", never)), ErrorCode::PathRejected);
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 1, "nothing was created outside");
        assert!(dir.path().join("main.tex").is_file());
    }

    #[test]
    fn renaming_or_trashing_a_link_acts_on_the_link_not_its_target() {
        let (dir, outside, scope) = linked();
        scope.move_entry("secret.tex", "renamed-link.tex").unwrap();
        assert!(fs::symlink_metadata(dir.path().join("renamed-link.tex")).unwrap().file_type().is_symlink());
        assert_eq!(fs::read_to_string(outside.path().join("secret.tex")).unwrap(), "secret");
        let given = std::cell::RefCell::new(Vec::new());
        scope.trash_entry("out", trash_into(&given)).unwrap();
        assert_eq!(given.into_inner()[0].file_name().unwrap(), "out");
        assert!(fs::symlink_metadata(dir.path().join("out")).is_err(), "the link is gone");
        assert_eq!(fs::read_to_string(outside.path().join("secret.tex")).unwrap(), "secret");
    }

    #[test]
    fn moving_onto_a_hard_link_of_the_same_file_is_refused() {
        let (dir, scope) = project();
        fs::hard_link(dir.path().join("main.tex"), dir.path().join("copy.tex")).unwrap();
        assert_eq!(code(scope.move_entry("main.tex", "copy.tex")), ErrorCode::AlreadyExists);
        assert!(dir.path().join("main.tex").is_file() && dir.path().join("copy.tex").is_file());
    }

    #[test]
    fn folders_are_not_reached_through_inside_links() {
        // Each file has one path, so a move can't leave another path to it (an open file, the
        // main-file setting) pointing at where it no longer is.
        let (dir, _outside, scope) = linked();
        assert_eq!(code(scope.list("chapters-link")), ErrorCode::PathRejected);
        assert_eq!(code(scope.create_file("chapters-link/new.tex")), ErrorCode::PathRejected);
        assert_eq!(code(scope.move_entry("chapters-link/intro.tex", "intro.tex")), ErrorCode::PathRejected);
        assert_eq!(code(scope.move_entry("main.tex", "chapters-link/main.tex")), ErrorCode::PathRejected);
        assert_eq!(code(scope.trash_entry("chapters-link/intro.tex", never)), ErrorCode::PathRejected);
        assert!(dir.path().join("chapters/intro.tex").is_file() && dir.path().join("main.tex").is_file());
        scope.move_entry("chapters-link", "renamed-link").unwrap();
        assert!(fs::symlink_metadata(dir.path().join("renamed-link")).unwrap().file_type().is_symlink());
        assert_eq!(scope.physical_path("renamed-link/intro.tex").as_deref(), Some("chapters/intro.tex"));
    }

    #[test]
    fn a_case_only_rename_onto_a_distinct_hard_link_is_refused() {
        let (dir, scope) = project();
        let _ = fs::hard_link(dir.path().join("main.tex"), dir.path().join("MAIN.tex"));
        let names: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        if !names.iter().any(|n| n == "MAIN.tex") {
            return; // a case-insensitive disk can't hold both names; the plain case rename test covers it
        }
        assert_eq!(code(scope.move_entry("main.tex", "MAIN.tex")), ErrorCode::AlreadyExists);
        assert!(dir.path().join("main.tex").is_file() && dir.path().join("MAIN.tex").is_file());
    }

    #[test]
    fn a_read_only_folder_reports_permission_denied() {
        let (dir, scope) = project();
        let folder = dir.path().join("chapters");
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        let create = scope.create_file("chapters/new.tex");
        let rename = scope.move_entry("chapters/intro.tex", "chapters/renamed.tex");
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        if nix_is_root() {
            return; // root ignores folder permissions
        }
        assert_eq!(code(create), ErrorCode::PermissionDenied);
        assert_eq!(code(rename), ErrorCode::PermissionDenied);
        assert!(dir.path().join("chapters/intro.tex").is_file(), "a failed rename leaves the file in place");
    }

    fn nix_is_root() -> bool {
        // SAFETY: geteuid has no preconditions.
        unsafe { libc::geteuid() == 0 }
    }
}
