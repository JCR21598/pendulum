//! The app's build commands, from `build.start` to the published PDF, with a fake latexmk in the real
//! sandbox. `tests/real_tex.rs` and `tests/security.rs` go through the same commands with real TeX.

use fake_latexmk::FakeLatexmk;
use fake_latexmk::runner::is_pid_alive;
use fake_latexmk::scenario::FakeScenario;
use pendulum_core::contract::{BuildOutcome, BuildReport, ProjectEvent, Reply};
use pendulum_core::error::{CoreError, ErrorCode};
use pendulum_core::sandbox::Limits;
use pendulum_core::toolchain::Severity;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use support::app::{App, LIMIT};

mod support;

const FAKE_BIN: &str = env!("CARGO_BIN_EXE_fake-latexmk");
const MAIN: &str = "\\documentclass{article} one";

fn install(scenario: &FakeScenario) -> FakeLatexmk {
    FakeLatexmk::stage_installation_from(Path::new(FAKE_BIN), scenario).unwrap()
}

/// A project with `files`, in a folder whose name has spaces and accents.
fn project(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().canonicalize().unwrap().join("Mi tesis ñ");
    for (path, text) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    (temp, dir)
}

fn pdf(app: &App, build: u32) -> Result<String, CoreError> {
    match app.call(json!({ "command": "build.readPdf", "args": { "build": build } }))? {
        Reply::Bytes(bytes) => Ok(String::from_utf8(bytes).unwrap()),
        other => panic!("{other:?}"),
    }
}

/// The number of the published PDF, which must be the workspace's.
#[track_caller]
fn published(app: &App, report: &BuildReport) -> u32 {
    assert_eq!(report.outcome, BuildOutcome::Succeeded, "{report:?}");
    assert_eq!(app.info().built_pdf, report.built);
    report.built.unwrap().build
}

/// The one file called `name` anywhere in the app's data folder.
fn find(dir: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(dir).into_iter().flatten().flatten().find_map(|entry| {
        let path = entry.path();
        let real = entry.file_type().is_ok_and(|kind| kind.is_dir());
        if real { find(&path, name) } else { (entry.file_name() == *name).then_some(path) }
    })
}

/// Wait until the hanging build's child runs, and return its process id.
fn hanging_child(app: &App) -> u32 {
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(pid) = find(app.data(), "child.pid").and_then(|file| fs::read_to_string(file).ok()) {
            return pid.parse().unwrap();
        }
        assert!(Instant::now() < deadline, "the build didn't start");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[track_caller]
fn assert_ends(pid: u32) {
    let deadline = Instant::now() + LIMIT;
    while is_pid_alive(pid) {
        assert!(Instant::now() < deadline, "{pid} outlived its build");
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn never_ends() -> FakeScenario {
    FakeScenario::never_ends(Path::new("child.pid"))
}

#[test]
fn a_build_publishes_the_pdf_with_its_synctex_data_and_leaves_the_project_alone() {
    let tex = install(&FakeScenario::document());
    let source = format!("{MAIN} \\include{{parts/one/two}}");
    let (_temp, dir) = project(&[("main.tex", &source), ("parts/one/two.tex", ""), (".git/x/y", "")]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    assert_eq!(app.info().built_pdf, None);

    let build = published(&app, &app.build("manual"));
    assert_eq!(pdf(&app, build).unwrap(), format!("%PDF-1.4\n{source}"));
    let synctex = find(&app.data().join("builds"), "result.json").unwrap().with_file_name("main.synctex.gz");
    assert_eq!(fs::read_to_string(synctex).unwrap(), format!("synctex of {source}"));
    let mut names: Vec<_> = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name()).collect();
    names.sort();
    assert_eq!(names, [".git", "main.tex", "parts"]);
    assert!(app.log().contains("===== main.log =====\nThis is a fake engine"));

    // The same again changes nothing, so there is nothing new to show.
    assert_eq!(published(&app, &app.build("manual")), build);
    // It is there the next time the project is opened, and in no other project.
    let again = app.reopen(&dir);
    assert_eq!(again.built_pdf.unwrap().build, build);
    let (_other, elsewhere) = project(&[("main.tex", MAIN)]);
    assert_eq!(app.reopen(&elsewhere).built_pdf, None);
}

#[test]
fn a_failed_build_keeps_the_last_good_pdf() {
    let tex = install(&FakeScenario::document());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let build = published(&app, &app.build("manual"));

    // It wrote half a PDF before it failed.
    let broken = FakeScenario::typo_command().with_output_file("main.pdf", "%PDF-1.4 half");
    tex.update_scenario(&broken).unwrap();
    let report = app.build("manual");
    assert_eq!((report.outcome, report.built, &report.message), (BuildOutcome::Failed, None, &None));
    let error = report.diagnostics.iter().find(|d| d.severity == Severity::Error).unwrap();
    assert_eq!((error.file.as_deref(), error.line), (Some("chapters/intro.tex"), Some(12)));
    assert_eq!(app.info().built_pdf.unwrap().build, build);
    assert_eq!(pdf(&app, build).unwrap(), format!("%PDF-1.4\n{MAIN}"));

    // One that says nothing useful still gets an explanation.
    let mut silent = FakeScenario::version_only("4.87-fake").with_exit_code(9);
    silent.stderr = "perl: something broke\n".into();
    tex.update_scenario(&silent).unwrap();
    let message = app.build("manual").message.unwrap();
    assert!(message.contains("exit code 9") && message.contains("something broke"), "{message}");

    // A later one that works replaces it.
    tex.update_scenario(&FakeScenario::document()).unwrap();
    fs::write(dir.join("main.tex"), "two").unwrap();
    let next = published(&app, &app.build("manual"));
    assert!(next > build);
    assert_eq!(pdf(&app, next).unwrap(), "%PDF-1.4\ntwo");
    assert_eq!(pdf(&app, build).unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn a_newer_build_ends_the_one_under_way_and_only_its_result_counts() {
    let tex = install(&never_ends());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let first = app.start("manual").unwrap();
    let child = hanging_child(&app);
    assert!(matches!(app.next(first), ProjectEvent::BuildStarted(_)));

    // Several at once: each takes the place of the one before, and the last builds what is there then.
    tex.update_scenario(&FakeScenario { wait_for: Some("go".into()), ..FakeScenario::document() }).unwrap();
    let tasks: Vec<u32> = (0..5).map(|_| app.start("manual").unwrap()).collect();
    fs::write(dir.join("main.tex"), "latest").unwrap();
    fs::write(dir.join("go"), "").unwrap();
    let report = app.finish(*tasks.last().unwrap());
    assert_eq!(pdf(&app, published(&app, &report)).unwrap(), "%PDF-1.4\nlatest");
    assert_ends(child);
    app.idle();
    assert_eq!(app.heard_from(&tasks[..4]), 0, "builds that were replaced say nothing more");
    assert_eq!(app.info().built_pdf, report.built);
}

#[test]
fn a_cancelled_build_ends_with_all_it_started_and_the_next_one_works() {
    let tex = install(&never_ends());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let task = app.start("manual").unwrap();
    let child = hanging_child(&app);
    assert!(matches!(app.next(task), ProjectEvent::BuildStarted(_)));
    app.call(json!({ "command": "build.cancel" })).unwrap();
    app.idle();
    assert_ends(child);
    assert_eq!(app.heard_from(&[task]), 0);
    assert_eq!(app.info().built_pdf, None);

    // What it left half written makes the next one fail, which then starts from scratch.
    let leftovers = FakeScenario { fails_with: Some("child.pid".into()), ..FakeScenario::document() };
    tex.update_scenario(&leftovers).unwrap();
    let report = app.build("manual");
    published(&app, &report);
}

#[test]
fn a_build_that_takes_too_long_is_ended_and_says_so() {
    let tex = install(&never_ends());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits { time: Duration::from_secs(1), ..Limits::default() });
    let task = app.start("manual").unwrap();
    let child = hanging_child(&app);
    let report = app.finish(task);
    assert_eq!((report.outcome, report.built), (BuildOutcome::TimedOut, None));
    assert_eq!(report.message.as_deref(), Some("The build was stopped because it took longer than 1 minute."));
    assert_ends(child);
}

#[test]
fn closing_a_project_ends_its_build_and_opening_it_again_waits_for_that() {
    let tex = install(&never_ends());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let old = app.start("manual").unwrap();
    let child = hanging_child(&app);
    tex.update_scenario(&FakeScenario::document()).unwrap();
    app.reopen(&dir);
    published(&app, &app.build("manual"));
    assert!(!is_pid_alive(child), "the two overlapped");
    assert!(app.heard_from(&[old]) <= 1, "at most that it started");
}

#[test]
fn automatic_builds_are_only_for_trusted_projects() {
    let tex = install(&FakeScenario::document());
    let (_temp, dir) = project(&[("main.tex", MAIN), (".latexmkrc", "")]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    assert_eq!(app.start("automatic").unwrap_err().code, ErrorCode::Forbidden);
    assert_eq!(find(app.data(), "log.txt"), None, "nothing ran");
    published(&app, &app.build("manual"));

    app.trust(true);
    published(&app, &app.build("automatic"));
    // Its own programs may be running, so no longer trusting it stops them.
    tex.update_scenario(&never_ends()).unwrap();
    app.start("automatic").unwrap();
    let child = hanging_child(&app);
    app.trust(false);
    app.idle();
    assert_ends(child);
}

#[test]
fn a_build_that_cannot_run_says_why() {
    let nothing = tempfile::tempdir().unwrap();
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, nothing.path(), Limits::default());
    let failure = |app: &App| {
        let task = app.start("manual").unwrap();
        loop {
            match app.next(task) {
                ProjectEvent::BuildStarted(_) => {}
                ProjectEvent::BuildFailed(error) => return error,
                other => panic!("{other:?}"),
            }
        }
    };
    assert!(failure(&app).message.contains("latexmk"));
    let (_temp, empty) = project(&[("notes.txt", "")]);
    app.reopen(&empty);
    assert!(failure(&app).message.contains("no main file"));
}

#[test]
fn a_long_log_is_kept_in_full_and_doesnt_hold_up_the_build() {
    let mut chatty = FakeScenario { chatter_kib: 6 * 1024, ..FakeScenario::document() };
    chatty.stdout = "the last line, después de todo\n".into();
    let tex = install(&chatty);
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    published(&app, &app.build("manual"));
    let log = app.log();
    assert_eq!(log.bytes().filter(|&b| b == b'x').count(), 2 * 6 * 1024 * 1024);
    assert!(log.contains("the last line, después de todo"));
}

#[test]
fn each_main_file_has_a_pdf_of_its_own() {
    let tex = install(&FakeScenario::document());
    let (_temp, dir) = project(&[("main.tex", MAIN), ("slides/main.tex", "slides")]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let paper = published(&app, &app.build("manual"));
    let info = app.set_main("slides/main.tex");
    assert_eq!(info.built_pdf, None, "it isn't shown another document's PDF");
    let slides = published(&app, &app.build("manual"));
    assert_eq!(pdf(&app, slides).unwrap(), "%PDF-1.4\nslides");
    assert_eq!(app.set_main("main.tex").built_pdf.unwrap().build, paper);
}

#[cfg(unix)]
#[test]
fn links_a_build_leaves_in_its_output_lead_nowhere() {
    let tex = install(&FakeScenario::document());
    let (_temp, dir) = project(&[("main.tex", MAIN), ("parts/one/two.tex", "")]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    published(&app, &app.build("manual"));
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret.pdf"), "%PDF-1.4 secret").unwrap();
    let output = app.output();
    let parts = output.join("parts");
    fs::remove_dir_all(&parts).unwrap();
    std::os::unix::fs::symlink(outside.path(), &parts).unwrap();
    fs::remove_file(output.join("main.pdf")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("secret.pdf"), output.join("main.pdf")).unwrap();

    let before = app.info().built_pdf;
    tex.update_scenario(&FakeScenario::version_only("4.87-fake")).unwrap(); // "succeeds", and writes nothing
    let task = app.start("manual").unwrap();
    assert!(matches!(app.next(task), ProjectEvent::BuildStarted(_)));
    let ProjectEvent::BuildFailed(error) = app.next(task) else { panic!("a link was published") };
    assert_eq!(error.code, ErrorCode::PathRejected);
    assert_eq!(app.info().built_pdf, before);
    assert!(!outside.path().join("one").exists(), "a folder was made outside");
}
