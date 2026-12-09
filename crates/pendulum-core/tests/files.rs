//! Reading files through a scope: size limits and content checks.

use pendulum_core::error::ErrorCode;
use pendulum_core::files::{read_pdf, read_text};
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
