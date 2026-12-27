//! Process policy: the core only starts allowlisted programs with fixed argument lists, found in
//! known folders, never through a shell.

use pendulum_core::error::ErrorCode;
use pendulum_core::process::{Program, authorize, find_program, parse_latexmk_version, parse_version};
use std::path::PathBuf;

mod support;

#[test]
fn authorizes_the_allowlisted_invocation() {
    let inv = authorize("latexmk", &["-norc", "-v"]).unwrap();
    assert_eq!(inv.program, Program::Latexmk);
    assert_eq!(inv.args, vec!["-norc".to_string(), "-v".to_string()]);
}

#[test]
fn every_program_may_only_print_its_version() {
    for program in Program::ALL {
        let inv = authorize(program.name(), program.version_args()).unwrap();
        assert_eq!(inv.program, program);
        for args in [&["main.tex"][..], &["-shell-escape", "main.tex"], &["--version", "main.tex"], &[]] {
            assert_eq!(
                authorize(program.name(), args).unwrap_err().code,
                ErrorCode::ProcessRejected,
                "{program:?} {args:?}"
            );
        }
    }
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
fn parses_version_banners() {
    let cases = [
        (
            "pdfTeX 3.141592653-2.6-1.40.29 (TeX Live 2026/Homebrew)\nkpathsea version 6.4.2\n",
            "3.141592653-2.6-1.40.29",
        ),
        ("MiKTeX-pdfTeX 4.19 (MiKTeX 24.1)\n", "4.19"),
        ("XeTeX 3.141592653-2.6-0.999998 (TeX Live 2026)\n", "3.141592653-2.6-0.999998"),
        ("This is LuaHBTeX, Version 1.24.0 (TeX Live 2026)\n", "1.24.0"),
        ("BibTeX 0.99e (TeX Live 2026)\n", "0.99e"),
        ("biber version: 2.22\n", "2.22"),
        ("This is SyncTeX command line utility, version 1.5\nusage: ...", "1.5"),
        ("\nLatexmk, John Collins, 15 June 2025. Version 4.87\n", "4.87"),
    ];
    for (banner, version) in cases {
        assert_eq!(parse_version(banner).as_deref(), Some(version), "{banner}");
    }
    assert_eq!(parse_version("usage: something\n"), None);
}

#[test]
fn parses_latexmk_version_output() {
    assert_eq!(parse_latexmk_version("Latexmk, John Collins, 7 Apr. 2025. Version 4.86a\n"), Some("4.86a".to_string()));
    // What it prints first on Windows, where the console has another code page than the system.
    let on_windows = "Initial Win CP for (console input, console output, system): (CP437, CP437, CP1252)\r\n\
        I changed them all to CP1252\r\nLatexmk, John Collins, 15 June 2025. Version 4.87\r\n";
    assert_eq!(parse_latexmk_version(on_windows), Some("4.87".to_string()));
    assert_eq!(parse_latexmk_version("something else\n"), None);
    assert_eq!(parse_latexmk_version(""), None);
}

#[cfg(unix)]
mod running {
    use super::*;
    use pendulum_core::process::ToolchainSearch;
    use pendulum_core::toolchain::{ToolState, ToolStatus, detect};
    use std::time::Duration;

    fn fake_latexmk(script: &str) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        support::write_script(&dir.path().join("latexmk"), script);
        dir
    }

    fn latexmk(search: &ToolchainSearch) -> ToolStatus {
        support::starting(|| detect(search)).tool_status(Program::Latexmk)
    }

    #[test]
    fn detects_a_working_latexmk() {
        let dir = fake_latexmk("echo 'Latexmk, John Collins, 7 Apr. 2025. Version 4.86a'");
        let status = latexmk(&ToolchainSearch::new(vec![dir.path().to_path_buf()]));
        assert_eq!(status.state, ToolState::Ready);
        assert_eq!(status.version.as_deref(), Some("4.86a"));
    }

    #[test]
    fn runs_with_a_cleared_environment_and_shell_escape_off() {
        // The fake prints what it can see; nothing from the parent environment may leak through.
        let dir = fake_latexmk("echo \"Version 9-env:${PENDULUM_TEST_SECRET:-none}:${shell_escape:-unset}\"");
        // SAFETY: tests in this binary don't read this variable concurrently.
        unsafe { std::env::set_var("PENDULUM_TEST_SECRET", "leaked") };
        let status = latexmk(&ToolchainSearch::new(vec![dir.path().to_path_buf()]));
        assert_eq!(status.version.as_deref(), Some("9-env:none:f"));
    }

    #[test]
    fn probes_the_version_without_reading_rc_files() {
        let dir = fake_latexmk("IFS=_; echo \"Version 9-args:$*\"");
        let status = latexmk(&ToolchainSearch::new(vec![dir.path().to_path_buf()]));
        assert_eq!(status.version.as_deref(), Some("9-args:-norc_-v"));
    }

    #[test]
    fn reports_missing_latexmk_as_not_found() {
        let empty = tempfile::tempdir().unwrap();
        let status = latexmk(&ToolchainSearch::new(vec![empty.path().to_path_buf()]));
        assert_eq!(status.state, ToolState::Missing);
        assert_eq!(status.version, None);
    }

    #[test]
    fn stops_a_program_that_hangs() {
        // A child that outlives the shell and holds stdout open: the whole process group must go.
        let dir = fake_latexmk("/bin/sleep 30");
        let mut search = ToolchainSearch::new(vec![dir.path().to_path_buf()]);
        search.timeout = Duration::from_millis(200);
        let started = std::time::Instant::now();
        let status = latexmk(&search);
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(status.state, ToolState::Failed);
        assert_eq!(status.problem.as_deref(), Some("latexmk timed out"));
        assert_eq!(status.version, None);
    }

    #[test]
    fn stops_a_program_when_told_to() {
        // The second one is done itself, but left a child holding its output open.
        for script in ["/bin/sleep 30", "/bin/sleep 30 &"] {
            let dir = fake_latexmk(script);
            let search = ToolchainSearch::new(vec![dir.path().to_path_buf()]);
            let started = std::time::Instant::now();
            let status = std::thread::scope(|threads| {
                threads.spawn(|| {
                    std::thread::sleep(Duration::from_millis(300));
                    search.cancel.cancel();
                });
                latexmk(&search)
            });
            assert!(started.elapsed() < Duration::from_secs(5), "{script}");
            assert_eq!(status.problem.as_deref(), Some("latexmk was stopped"), "{script}");
            assert_eq!(latexmk(&search).problem.as_deref(), Some("latexmk was stopped"), "none starts after that");
        }
    }

    #[test]
    fn programs_run_in_their_own_folder() {
        use pendulum_core::process::run_at;
        let dir = fake_latexmk("pwd -P");
        let search = ToolchainSearch::new(vec![dir.path().to_path_buf()]);
        let inv = authorize("latexmk", &["-norc", "-v"]).unwrap();
        let ran_in = run_at(&dir.path().join("latexmk"), &inv, &search).unwrap();
        assert_eq!(PathBuf::from(ran_in.trim()), dir.path().canonicalize().unwrap());
    }

    #[test]
    fn runs_only_the_program_it_was_given() {
        use pendulum_core::process::run_at;
        let dir = fake_latexmk("echo 'Version 1'");
        let search = ToolchainSearch::new(vec![dir.path().to_path_buf()]);
        let inv = authorize("pdflatex", &["--version"]).unwrap();
        // A latexmk path can't be passed off as pdflatex, and relative paths are refused.
        for exe in [dir.path().join("latexmk"), PathBuf::from("pdflatex")] {
            assert_eq!(run_at(&exe, &inv, &search).unwrap_err().code, ErrorCode::ProcessRejected, "{exe:?}");
        }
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
