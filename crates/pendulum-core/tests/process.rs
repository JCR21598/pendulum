//! Process policy: the core only starts allowlisted programs with fixed argument lists, found in
//! known folders, never through a shell.

use pendulum_core::error::ErrorCode;
use pendulum_core::process::{Program, authorize, find_program, parse_latexmk_version};
use std::path::PathBuf;

#[test]
fn authorizes_the_allowlisted_invocation() {
    let inv = authorize("latexmk", &["-norc", "-v"]).unwrap();
    assert_eq!(inv.program, Program::Latexmk);
    assert_eq!(inv.args, vec!["-norc".to_string(), "-v".to_string()]);
}

#[test]
fn rejects_programs_outside_the_allowlist() {
    for program in ["sh", "bash", "cmd.exe", "powershell", "rm", "python3", "pdflatex", ""] {
        assert_eq!(authorize(program, &["-v"]).unwrap_err().code, ErrorCode::ProcessRejected, "{program}");
    }
}

#[test]
fn rejects_program_paths_instead_of_names() {
    for program in ["/usr/bin/latexmk", "./latexmk", "bin/latexmk", "..\\latexmk", "C:\\texlive\\latexmk.exe"] {
        assert_eq!(authorize(program, &["-v"]).unwrap_err().code, ErrorCode::ProcessRejected, "{program}");
    }
}

#[test]
fn rejects_arguments_outside_the_allowlist() {
    let cases: &[&[&str]] = &[
        &[],
        &["-e", "system('touch /tmp/pwned')"],
        &["-v", "-e", "x"],
        // Without -norc, latexmk runs the Perl in any .latexmkrc it finds before printing its version.
        &["-v"],
        &["-r", "evil.rc"],
        &["-shell-escape", "main.tex"],
        &["main.tex"],
    ];
    for args in cases {
        assert_eq!(authorize("latexmk", args).unwrap_err().code, ErrorCode::ProcessRejected, "{args:?}");
    }
}

#[test]
fn finds_programs_only_in_the_given_folders() {
    let dir = tempfile::tempdir().unwrap();
    let name = if cfg!(windows) { "latexmk.exe" } else { "latexmk" };
    std::fs::write(dir.path().join(name), "").unwrap();
    make_executable(&dir.path().join(name));
    let empty = tempfile::tempdir().unwrap();

    assert_eq!(
        find_program(Program::Latexmk, &[empty.path().to_path_buf(), dir.path().to_path_buf()]),
        Some(dir.path().join(name))
    );
    assert_eq!(find_program(Program::Latexmk, &[empty.path().to_path_buf()]), None);
    assert_eq!(find_program(Program::Latexmk, &[PathBuf::from("relative/dir"), PathBuf::new()]), None);
}

#[test]
fn parses_latexmk_version_output() {
    assert_eq!(parse_latexmk_version("Latexmk, John Collins, 7 Apr. 2025. Version 4.86a\n"), Some("4.86a".to_string()));
    assert_eq!(parse_latexmk_version("something else\n"), None);
    assert_eq!(parse_latexmk_version(""), None);
}

#[cfg(unix)]
mod running {
    use super::*;
    use pendulum_core::process::{ToolchainSearch, detect_toolchain};
    use std::time::Duration;

    fn fake_latexmk(script: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("latexmk");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        make_executable(&path);
        dir
    }

    #[test]
    fn detects_a_working_latexmk() {
        let dir = fake_latexmk("echo 'Latexmk, John Collins, 7 Apr. 2025. Version 4.86a'");
        let status = detect_toolchain(&ToolchainSearch::new(vec![dir.path().to_path_buf()]));
        assert!(status.latexmk.found);
        assert_eq!(status.latexmk.version.as_deref(), Some("4.86a"));
    }

    #[test]
    fn runs_with_a_cleared_environment_and_shell_escape_off() {
        // The fake prints what it can see; nothing from the parent environment may leak through.
        let dir = fake_latexmk("echo \"Version env:${PENDULUM_TEST_SECRET:-none}:${shell_escape:-unset}\"");
        // SAFETY: tests in this binary don't read this variable concurrently.
        unsafe { std::env::set_var("PENDULUM_TEST_SECRET", "leaked") };
        let status = detect_toolchain(&ToolchainSearch::new(vec![dir.path().to_path_buf()]));
        assert_eq!(status.latexmk.version.as_deref(), Some("env:none:f"));
    }

    #[test]
    fn probes_the_version_without_reading_rc_files() {
        let dir = fake_latexmk("IFS=_; echo \"Version args:$*\"");
        let status = detect_toolchain(&ToolchainSearch::new(vec![dir.path().to_path_buf()]));
        assert_eq!(status.latexmk.version.as_deref(), Some("args:-norc_-v"));
    }

    #[test]
    fn reports_missing_latexmk_as_not_found() {
        let empty = tempfile::tempdir().unwrap();
        let status = detect_toolchain(&ToolchainSearch::new(vec![empty.path().to_path_buf()]));
        assert!(!status.latexmk.found);
        assert_eq!(status.latexmk.version, None);
    }

    #[test]
    fn stops_a_program_that_hangs() {
        // A child that outlives the shell and holds stdout open: the whole process group must go.
        let dir = fake_latexmk("/bin/sleep 30");
        let mut search = ToolchainSearch::new(vec![dir.path().to_path_buf()]);
        search.timeout = Duration::from_millis(200);
        let started = std::time::Instant::now();
        let status = detect_toolchain(&search);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert!(status.latexmk.found);
        assert_eq!(status.latexmk.version, None);
    }
}

fn make_executable(path: &std::path::Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    #[cfg(not(unix))]
    let _ = path;
}
