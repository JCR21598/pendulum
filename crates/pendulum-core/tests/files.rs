//! Reading and writing files through a scope: size limits and content checks.

use pendulum_core::error::{CoreError, ErrorCode};
use pendulum_core::files::{read_pdf, read_text, version_of, write_text};
use pendulum_core::scope::Scope;
use std::fs;

fn scope_with(files: &[(&str, &[u8])]) -> (tempfile::TempDir, Scope) {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in files {
        fs::write(dir.path().join(name), bytes).unwrap();
    }
    let scope = Scope::new(dir.path()).unwrap();
    (dir, scope)
}

/// Write as the editor does when it has the file as it is on disk.
fn save(scope: &Scope, path: &str, text: &str, max_bytes: u64) -> Result<String, CoreError> {
    let version = read_text(scope, path, 4096).map(|text| version_of(text.as_bytes())).unwrap_or_default();
    write_text(scope, path, text, &version, max_bytes)
}

#[test]
fn reads_utf8_text() {
    let (_d, scope) = scope_with(&[("main.tex", "Ünïcode \\LaTeX".as_bytes())]);
    assert_eq!(read_text(&scope, "main.tex", 1024).unwrap(), "Ünïcode \\LaTeX");
}

#[test]
fn rejects_text_that_is_not_utf8() {
    let (_d, scope) = scope_with(&[("blob.tex", &[0xff, 0xfe, 0x00, 0x41])]);
    assert_eq!(read_text(&scope, "blob.tex", 1024).unwrap_err().code, ErrorCode::NotText);
}

#[test]
fn rejects_text_over_the_limit() {
    let (_d, scope) = scope_with(&[("big.tex", &[b'a'; 2048])]);
    assert_eq!(read_text(&scope, "big.tex", 1024).unwrap_err().code, ErrorCode::FileTooLarge);
}

#[test]
fn reads_a_pdf() {
    let (_d, scope) = scope_with(&[("out.pdf", b"%PDF-1.7\n...")]);
    assert_eq!(read_pdf(&scope, "out.pdf", 1024).unwrap(), b"%PDF-1.7\n...");
}

#[test]
fn rejects_pdf_requests_for_other_files() {
    let (_d, scope) = scope_with(&[("main.tex", b"%PDF-1.7 but a tex file"), ("fake.pdf", b"not a pdf")]);
    assert_eq!(read_pdf(&scope, "main.tex", 1024).unwrap_err().code, ErrorCode::NotPdf);
    assert_eq!(read_pdf(&scope, "fake.pdf", 1024).unwrap_err().code, ErrorCode::NotPdf);
}

#[test]
fn rejects_pdf_over_the_limit() {
    let mut big = b"%PDF-1.7\n".to_vec();
    big.resize(4096, b' ');
    let (_d, scope) = scope_with(&[("big.pdf", &big)]);
    assert_eq!(read_pdf(&scope, "big.pdf", 1024).unwrap_err().code, ErrorCode::FileTooLarge);
}

#[test]
fn file_reads_still_enforce_the_scope() {
    let (_d, scope) = scope_with(&[("main.tex", b"x")]);
    assert_eq!(read_text(&scope, "../main.tex", 1024).unwrap_err().code, ErrorCode::PathRejected);
    assert_eq!(read_pdf(&scope, "/etc/hosts.pdf", 1024).unwrap_err().code, ErrorCode::PathRejected);
}

#[test]
fn writes_replace_an_existing_file_and_keep_its_permissions() {
    let (dir, scope) = scope_with(&[("main.tex", b"old")]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path().join("main.tex"), fs::Permissions::from_mode(0o640)).unwrap();
    }
    save(&scope, "main.tex", "new Ünïcode", 1024).unwrap();
    assert_eq!(fs::read_to_string(dir.path().join("main.tex")).unwrap(), "new Ünïcode");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(dir.path().join("main.tex")).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o640);
    }
    let names: Vec<_> = fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(names, ["main.tex"], "no temporary files are left behind");
}

#[test]
fn writes_reach_files_in_subfolders() {
    let (dir, scope) = scope_with(&[]);
    fs::create_dir_all(dir.path().join("sections/01")).unwrap();
    fs::write(dir.path().join("sections/01/index.tex"), "old").unwrap();
    save(&scope, "sections/01/index.tex", "new", 1024).unwrap();
    assert_eq!(fs::read_to_string(dir.path().join("sections/01/index.tex")).unwrap(), "new");
}

#[test]
fn writes_never_create_files() {
    let (dir, scope) = scope_with(&[("main.tex", b"x")]);
    assert_eq!(save(&scope, "new.tex", "x", 1024).unwrap_err().code, ErrorCode::NotFound);
    assert!(!dir.path().join("new.tex").exists());
}

#[test]
fn writes_enforce_the_scope_and_the_size_limit() {
    let (dir, scope) = scope_with(&[("main.tex", b"x")]);
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::write(dir.path().join(".git/config"), "[core]").unwrap();
    for path in ["../main.tex", "/etc/hosts", ".git/config", "sections/../main.tex"] {
        assert_eq!(save(&scope, path, "x", 1024).unwrap_err().code, ErrorCode::PathRejected, "{path}");
    }
    assert_eq!(fs::read_to_string(dir.path().join(".git/config")).unwrap(), "[core]");
    assert_eq!(save(&scope, "main.tex", &"a".repeat(2048), 1024).unwrap_err().code, ErrorCode::FileTooLarge);
    assert_eq!(fs::read_to_string(dir.path().join("main.tex")).unwrap(), "x");
}

#[cfg(unix)]
#[test]
fn writes_do_not_follow_symlinks_out_of_the_scope() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.tex"), "secret").unwrap();
    let (dir, scope) = scope_with(&[]);
    std::os::unix::fs::symlink(outside.path().join("secret.tex"), dir.path().join("link.tex")).unwrap();
    assert_eq!(save(&scope, "link.tex", "x", 1024).unwrap_err().code, ErrorCode::PathRejected);
    assert_eq!(fs::read_to_string(outside.path().join("secret.tex")).unwrap(), "secret");
}

#[cfg(unix)]
#[test]
fn a_write_refused_by_the_os_says_why() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, scope) = scope_with(&[]);
    fs::create_dir(dir.path().join("locked")).unwrap();
    fs::write(dir.path().join("locked/main.tex"), "old").unwrap();
    fs::set_permissions(dir.path().join("locked"), fs::Permissions::from_mode(0o555)).unwrap();
    let result = save(&scope, "locked/main.tex", "new", 1024);
    fs::set_permissions(dir.path().join("locked"), fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: geteuid has no preconditions.
    if unsafe { libc::geteuid() } == 0 {
        return; // root ignores folder permissions
    }
    let error = result.unwrap_err();
    assert_eq!(error.code, ErrorCode::PermissionDenied);
    assert_eq!(error.message, "locked/main.tex could not be written: permission denied");
    assert_eq!(fs::read_to_string(dir.path().join("locked/main.tex")).unwrap(), "old");
}

#[test]
fn writes_only_replace_the_version_they_were_edited_from() {
    let (dir, scope) = scope_with(&[("main.tex", b"old")]);
    let main = dir.path().join("main.tex");
    let old = version_of(b"old");
    let mine = write_text(&scope, "main.tex", "mine", &old, 1024).unwrap();
    assert_eq!(mine, version_of(b"mine"));

    fs::write(&main, "theirs").unwrap();
    let error = write_text(&scope, "main.tex", "mine 2", &mine, 1024).unwrap_err();
    assert_eq!(error.code, ErrorCode::ChangedOnDisk);
    assert_eq!(fs::read_to_string(&main).unwrap(), "theirs");

    // The disk already holds this text, so there is nothing to lose or to do.
    assert_eq!(write_text(&scope, "main.tex", "theirs", &mine, 1024).unwrap(), version_of(b"theirs"));
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "no temporary files are left behind");
}

#[test]
fn copies_never_replace_anything_and_find_a_place_when_the_folder_is_gone() {
    let (dir, scope) = scope_with(&[("main.tex", b"old")]);
    let copy = |path: &str| scope.create_copy(path, b"copy").unwrap();
    assert_eq!(copy("main.tex"), "main-recovered.tex");
    assert_eq!(copy("main.tex"), "main-recovered-2.tex");
    assert_eq!(copy("notes"), "notes");
    assert_eq!(copy("notes"), "notes-recovered");
    assert_eq!(copy("gone/deeper/intro.tex"), "intro.tex");
    fs::create_dir(dir.path().join("chapters")).unwrap();
    assert_eq!(copy("chapters/gone/intro.tex"), "chapters/intro.tex");
    assert_eq!(fs::read_to_string(dir.path().join("main.tex")).unwrap(), "old");
    assert_eq!(fs::read_to_string(dir.path().join("chapters/intro.tex")).unwrap(), "copy");
    assert_eq!(scope.create_copy("../main.tex", b"x").unwrap_err().code, ErrorCode::PathRejected);
}
