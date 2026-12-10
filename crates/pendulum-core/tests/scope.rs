//! File access is confined to a root folder: every path the UI sends is project-relative and must
//! resolve, after following symlinks, to a file inside that root.

use pendulum_core::error::ErrorCode;
use pendulum_core::scope::Scope;
use std::fs;
use tempfile::TempDir;

fn project() -> (TempDir, Scope) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join("chapters/deep")).unwrap();
    fs::write(dir.path().join("main.tex"), "\\documentclass{article}").unwrap();
    fs::write(dir.path().join("chapters/deep/intro.tex"), "Intro").unwrap();
    fs::create_dir_all(dir.path().join(".git")).unwrap();
    fs::write(dir.path().join(".git/config"), "[core]").unwrap();
    let scope = Scope::new(dir.path()).unwrap();
    (dir, scope)
}

fn rejected(scope: &Scope, path: &str) -> ErrorCode {
    scope.resolve(path).expect_err(&format!("{path:?} should be rejected")).code
}

#[test]
fn resolves_files_inside_the_root() {
    let (dir, scope) = project();
    let resolved = scope.resolve("chapters/deep/intro.tex").unwrap();
    assert!(resolved.starts_with(dir.path().canonicalize().unwrap()));
    assert_eq!(fs::read_to_string(resolved).unwrap(), "Intro");
}

#[test]
fn rejects_parent_traversal() {
    let (_dir, scope) = project();
    for path in ["../secret.txt", "chapters/../../secret.txt", "chapters/../main.tex", ".."] {
        assert_eq!(rejected(&scope, path), ErrorCode::PathRejected, "{path}");
    }
}

#[test]
fn rejects_absolute_and_platform_specific_forms() {
    let (dir, scope) = project();
    let absolute = dir.path().join("main.tex").to_string_lossy().into_owned();
    for path in [
        absolute.as_str(),
        "/etc/passwd",
        "C:/Windows/win.ini",
        "C:main.tex",
        "\\\\server\\share\\x",
        "chapters\\deep\\intro.tex",
        "main.tex:stream",
        "~/main.tex",
    ] {
        assert_eq!(rejected(&scope, path), ErrorCode::PathRejected, "{path}");
    }
}

#[test]
fn rejects_dot_segments_empty_segments_and_control_characters() {
    let (_dir, scope) = project();
    for path in ["./main.tex", "chapters//deep/intro.tex", "chapters/", "main.tex\0", "main\n.tex", ""] {
        assert_eq!(rejected(&scope, path), ErrorCode::PathRejected, "{path:?}");
    }
}

#[test]
fn rejects_git_internals_in_any_case() {
    let (_dir, scope) = project();
    for path in [".git/config", ".GIT/config", "chapters/.git/x"] {
        assert_eq!(rejected(&scope, path), ErrorCode::PathRejected, "{path}");
    }
}

#[test]
fn reports_missing_files_and_folders_as_not_found() {
    let (_dir, scope) = project();
    assert_eq!(rejected(&scope, "missing.tex"), ErrorCode::NotFound);
    assert_eq!(rejected(&scope, "chapters"), ErrorCode::NotFound);
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_that_escape_the_root() {
    let (dir, scope) = project();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.txt"), "secret").unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.txt"), dir.path().join("link.tex")).unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("linked-dir")).unwrap();
    assert_eq!(rejected(&scope, "link.tex"), ErrorCode::PathRejected);
    assert_eq!(rejected(&scope, "linked-dir/secret.txt"), ErrorCode::PathRejected);
}

#[cfg(unix)]
#[test]
fn allows_symlinks_that_stay_inside_the_root() {
    let (dir, scope) = project();
    std::os::unix::fs::symlink(dir.path().join("main.tex"), dir.path().join("alias.tex")).unwrap();
    assert!(scope.resolve("alias.tex").is_ok());
    assert!(scope.open("alias.tex").is_ok());
}

#[cfg(unix)]
#[test]
fn rejects_symlinks_that_lead_into_a_git_folder() {
    let (dir, scope) = project();
    std::os::unix::fs::symlink(dir.path().join(".git/config"), dir.path().join("alias.tex")).unwrap();
    std::os::unix::fs::symlink(dir.path().join(".git"), dir.path().join("history")).unwrap();
    std::os::unix::fs::symlink(".git/config", dir.path().join("relative.tex")).unwrap();
    for path in ["alias.tex", "history/config", "relative.tex"] {
        assert_eq!(rejected(&scope, path), ErrorCode::PathRejected, "{path}");
        assert_eq!(scope.open(path).unwrap_err().code, ErrorCode::PathRejected, "{path}");
    }
}

#[test]
fn opens_files_inside_the_root() {
    use std::io::Read;
    let (_dir, scope) = project();
    let mut text = String::new();
    scope.open("chapters/deep/intro.tex").unwrap().read_to_string(&mut text).unwrap();
    assert_eq!(text, "Intro");
    assert_eq!(scope.open("../main.tex").unwrap_err().code, ErrorCode::PathRejected);
    assert_eq!(scope.open("chapters").unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn refuses_a_root_that_is_not_a_folder() {
    let (dir, _scope) = project();
    assert!(Scope::new(dir.path().join("main.tex")).is_err());
    assert!(Scope::new(dir.path().join("nope")).is_err());
}
