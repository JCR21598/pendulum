//! Fast tests for the test-project manifests and the fake `latexmk` compiler.
//!
//! None of these tests require TeX Live; they exercise error, warning, delay, cancel, and timeout
//! paths in milliseconds.

use fake_latexmk::FakeLatexmk;
use fake_latexmk::projects::{Category, Engine, Outcome, load_all_projects, stage_project};
use fake_latexmk::runner::{RunOutcome, is_pid_alive, run_compiler};
use fake_latexmk::scenario::{FakeScenario, RecordedInvocation};
use pendulum_core::diagnostics;
use pendulum_core::process::{Program, ToolchainSearch};
use pendulum_core::scope::Scope;
use pendulum_core::toolchain::Severity;
use pendulum_core::toolchain::{ToolState, detect};
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

const FAKE_BIN: &str = env!("CARGO_BIN_EXE_fake-latexmk");

fn stage(scenario: &FakeScenario) -> FakeLatexmk {
    FakeLatexmk::stage_from(Path::new(FAKE_BIN), scenario).expect("stage fake-latexmk")
}

#[test]
fn every_test_project_has_valid_expected_result_and_sources() {
    let projects = load_all_projects().expect("load all test projects");
    let names: Vec<&str> = projects.iter().map(|p| p.expected.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "bad-reference",
            "broken-bib",
            "evil-latexmkrc",
            "missing-figure",
            "missing-package",
            "never-ends",
            "paper",
            "read-outside",
            "shell-escape",
            "small",
            "special-names",
            "symlink-escape",
            "thesis",
            "typo-command",
            "write-outside",
        ]
    );

    for project in &projects {
        assert!(!project.expected.mains.is_empty(), "{} has no mains", project.expected.name);
        let tmp = tempfile::tempdir().unwrap();
        stage_project(project, tmp.path()).expect("stage project");
        for main in &project.expected.mains {
            assert!(
                tmp.path().join(main).is_file(),
                "{}: main file {main} missing after staging",
                project.expected.name
            );
        }
        if let Some(settings_file) = &project.expected.project_settings_file {
            let text = fs::read_to_string(tmp.path().join(settings_file)).expect("read project settings");
            let val: serde_json::Value = serde_json::from_str(&text).expect("valid project settings json");
            if project.expected.engine == Engine::Xelatex {
                assert_eq!(val["engine"], "xelatex");
            }
        }
        if project.expected.outcome == Outcome::Timeout {
            assert!(project.expected.timeout_ms.is_some(), "{} should specify timeoutMs", project.expected.name);
        }
        let is_security = project.expected.category == Category::Security;
        assert_eq!(
            project.expected.security.is_some(),
            is_security,
            "{}: only security projects have a security block",
            project.expected.name
        );
        assert_eq!(
            project.expected.outcome == Outcome::Blocked,
            is_security,
            "{}: security projects, and only they, expect outcome \"blocked\"",
            project.expected.name
        );
    }
}

#[test]
fn detects_fake_latexmk_through_core_process_policy() {
    let fake = stage(&FakeScenario::version_only("4.87-fake"));
    let status = detect(&ToolchainSearch::new(vec![fake.bin_dir()])).tool_status(Program::Latexmk);
    assert_eq!(status.state, ToolState::Ready);
    assert_eq!(status.version.as_deref(), Some("4.87-fake"));
}

#[test]
fn core_process_policy_times_out_hanging_fake_latexmk() {
    let tmp = tempfile::tempdir().unwrap();
    let pid_file = tmp.path().join("child.pid");
    let fake = stage(&FakeScenario { version: None, ..FakeScenario::never_ends(&pid_file) });

    let mut search = ToolchainSearch::new(vec![fake.bin_dir()]);
    search.timeout = Duration::from_millis(200);
    let started = Instant::now();
    let status = detect(&search).tool_status(Program::Latexmk);

    assert!(started.elapsed() < Duration::from_secs(3), "timeout took too long: {:?}", started.elapsed());
    assert_eq!(status.state, ToolState::Failed);
    assert_eq!(status.version, None);
    if pid_file.is_file() {
        assert_child_dead(&pid_file);
    }
}

/// TeX Live's latexmk on Windows is a launcher, so what it started has to go with it.
#[test]
fn core_process_policy_ends_what_a_cancelled_program_started() {
    let tmp = tempfile::tempdir().unwrap();
    let pid_file = tmp.path().join("child.pid");
    let fake = stage(&FakeScenario { version: None, ..FakeScenario::never_ends(&pid_file) });
    let search = ToolchainSearch::new(vec![fake.bin_dir()]);

    thread::scope(|threads| {
        threads.spawn(|| {
            let started = Instant::now();
            while !pid_file.is_file() && started.elapsed() < Duration::from_secs(5) {
                thread::sleep(Duration::from_millis(10));
            }
            search.cancel.cancel();
        });
        let status = detect(&search).tool_status(Program::Latexmk);
        assert_eq!(status.problem.as_deref(), Some("latexmk was stopped"));
    });
    assert_child_dead(&pid_file);
}

#[test]
fn fake_compiler_replays_saved_error_and_warning_scenarios() {
    let projects = load_all_projects().unwrap();
    let cases = [
        ("typo-command", FakeScenario::typo_command(), Some(12), false),
        ("missing-package", FakeScenario::missing_package(), Some(12), false),
        ("missing-figure", FakeScenario::missing_figure(), Some(12), false),
        ("bad-reference", FakeScenario::bad_reference(), Some(0), true),
        ("broken-bib", FakeScenario::broken_bib(), Some(12), false),
    ];

    for (name, scenario, expected_code, expect_pdf) in cases {
        let project = projects.iter().find(|p| p.expected.name == name).unwrap();
        let work = tempfile::tempdir().unwrap();
        stage_project(project, work.path()).unwrap();
        let outdir = work.path().join("build");
        fs::create_dir_all(&outdir).unwrap();

        let record_file = work.path().join("invocations.jsonl");
        let fake = stage(&scenario.with_record_file(&record_file));
        let args = vec![
            "-norc".to_string(),
            "-pdf".to_string(),
            "-interaction=nonstopmode".to_string(),
            "-halt-on-error".to_string(),
            "-file-line-error".to_string(),
            format!("-outdir={}", outdir.display()),
            "main.tex".to_string(),
        ];

        let outcome = run_compiler(fake.exe_path(), &args, work.path(), Duration::from_secs(5), None).unwrap();
        let RunOutcome::Exited { code, stdout, elapsed, .. } = outcome else {
            panic!("{name}: expected Exited, got {outcome:?}");
        };
        assert_eq!(code, expected_code, "{name}: exit code");
        assert!(elapsed < Duration::from_secs(2), "{name}: fake compiler should be fast, took {elapsed:?}");
        assert_eq!(outdir.join("main.pdf").is_file(), expect_pdf, "{name}: pdf presence");

        let log = fs::read_to_string(outdir.join("main.log")).unwrap_or_default();
        let blg = fs::read_to_string(outdir.join("main.blg")).unwrap_or_default();
        let sources = Scope::new(work.path()).unwrap();
        let diags = diagnostics::parse(&log, &blg, &stdout, work.path(), Some(&sources));

        if project.expected.outcome == Outcome::Success {
            assert!(diags.iter().all(|d| d.severity != Severity::Error), "{name}: unexpected errors: {diags:#?}");
            assert_eq!(
                diags.len(),
                project.expected.expect_diagnostics.len(),
                "{name}: diagnostic count mismatch; got {diags:#?}"
            );
        } else {
            assert!(
                diags.iter().any(|d| d.severity == Severity::Error),
                "{name}: expected at least one error; got {diags:#?}"
            );
        }
        for exp in &project.expected.expect_diagnostics {
            assert!(
                diags.iter().any(|d| d.severity == exp.severity
                    && d.file.as_ref() == Some(&exp.file)
                    && d.line == exp.line
                    && d.message.contains(&exp.message_contains)),
                "{name}: expected {exp:?} in {diags:#?}"
            );
        }

        let recorded: RecordedInvocation =
            serde_json::from_str(fs::read_to_string(&record_file).unwrap().trim()).unwrap();
        assert_eq!(recorded.args, args);
        assert_eq!(recorded.shell_escape.as_deref(), Some("f"));
    }
}

#[test]
fn fake_compiler_honors_configured_delay() {
    let work = tempfile::tempdir().unwrap();
    let outdir = work.path().join("build");
    fs::create_dir_all(&outdir).unwrap();

    let fake = stage(&FakeScenario::success().with_delay_ms(80));
    let args = vec![format!("-outdir={}", outdir.display()), "main.tex".to_string()];
    let outcome = run_compiler(fake.exe_path(), &args, work.path(), Duration::from_secs(5), None).unwrap();

    let RunOutcome::Exited { code, elapsed, .. } = outcome else {
        panic!("expected Exited, got {outcome:?}");
    };
    assert_eq!(code, Some(0));
    assert!(elapsed >= Duration::from_millis(60), "expected configured delay, elapsed={elapsed:?}");
    assert!(outdir.join("main.pdf").is_file());
}

#[test]
fn fake_compiler_timeout_kills_process_tree_without_strays() {
    let work = tempfile::tempdir().unwrap();
    let pid_file = work.path().join("child.pid");
    let fake = stage(&FakeScenario::never_ends(&pid_file));

    let outcome = run_compiler(
        fake.exe_path(),
        &["-norc".to_string(), "main.tex".to_string()],
        work.path(),
        Duration::from_millis(900),
        None,
    )
    .unwrap();

    let RunOutcome::TimedOut { elapsed, .. } = outcome else {
        panic!("expected TimedOut, got {outcome:?}");
    };
    assert!(elapsed < Duration::from_secs(3), "timeout took {elapsed:?}");
    assert_child_dead(&pid_file);
}

#[test]
fn fake_compiler_cancel_kills_process_tree_without_strays() {
    let work = tempfile::tempdir().unwrap();
    let pid_file = work.path().join("child.pid");
    let fake = stage(&FakeScenario::never_ends(&pid_file));

    let cancel = Arc::new(AtomicBool::new(false));
    let cancel_trigger = Arc::clone(&cancel);
    let pid_file_wait = pid_file.clone();
    let trigger_thread = thread::spawn(move || {
        // Wait until the grandchild PID is recorded (or at most 3s), then cancel.
        let start = Instant::now();
        while !pid_file_wait.is_file() && start.elapsed() < Duration::from_secs(3) {
            thread::sleep(Duration::from_millis(10));
        }
        cancel_trigger.store(true, Ordering::SeqCst);
    });

    let outcome = run_compiler(
        fake.exe_path(),
        &["-norc".to_string(), "main.tex".to_string()],
        work.path(),
        Duration::from_secs(10),
        Some(cancel),
    )
    .unwrap();
    trigger_thread.join().unwrap();

    let RunOutcome::Cancelled { elapsed, .. } = outcome else {
        panic!("expected Cancelled, got {outcome:?}");
    };
    assert!(elapsed < Duration::from_secs(3), "cancel took {elapsed:?}");
    assert_child_dead(&pid_file);
}

#[test]
fn bad_reference_has_two_warnings_not_errors() {
    let diags = diagnostics::parse(fake_latexmk::scenario::LOG_BAD_REFERENCE, "", "", Path::new("/project"), None);
    assert_eq!(diags.len(), 2);
    assert!(diags.iter().all(|d| d.severity == Severity::Warning));
}

/// Guards against macOS killing a launch because another test deleted its own folder: see
/// `stage_executable`.
#[cfg(unix)]
#[test]
fn staged_compilers_run_the_built_binary_without_adding_names_to_it() {
    use std::os::unix::fs::MetadataExt;
    let names_before = fs::metadata(FAKE_BIN).unwrap().nlink();
    let first = stage(&FakeScenario::version_only("1.0-first"));
    let second = stage(&FakeScenario::version_only("2.0-second"));

    for fake in [&first, &second] {
        assert_eq!(fs::canonicalize(fake.exe_path()).unwrap(), fs::canonicalize(FAKE_BIN).unwrap());
    }
    assert_eq!(fs::metadata(FAKE_BIN).unwrap().nlink(), names_before, "staging added a hard link");

    // Sharing one binary, each still reads the scenario in its own folder.
    drop(first);
    let work = tempfile::tempdir().unwrap();
    let outcome =
        run_compiler(second.exe_path(), &["-v".to_string()], work.path(), Duration::from_secs(5), None).unwrap();
    let RunOutcome::Exited { code, stdout, .. } = outcome else {
        panic!("expected Exited, got {outcome:?}");
    };
    assert_eq!(code, Some(0));
    assert!(stdout.contains("2.0-second"), "{stdout}");
}

fn assert_child_dead(pid_file: &Path) {
    let text = fs::read_to_string(pid_file)
        .unwrap_or_else(|e| panic!("expected descendant PID file at {}: {e}", pid_file.display()));
    let pid: u32 = text.trim().parse().unwrap_or_else(|e| panic!("invalid descendant PID {:?}: {e}", text.trim()));
    let deadline = Instant::now() + Duration::from_millis(500);
    while is_pid_alive(pid) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!is_pid_alive(pid), "stray child process {pid} survived kill");
}
