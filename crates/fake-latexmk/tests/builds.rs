//! The app's build commands, from `build.start` to the published PDF, with a fake latexmk in the real
//! sandbox. `tests/real_tex.rs` and `tests/security.rs` go through the same commands with real TeX.

use fake_latexmk::FakeLatexmk;
use fake_latexmk::runner::is_pid_alive;
use fake_latexmk::scenario::{FakeScenario, fake_pdf};
use pendulum_core::contract::{BuildOutcome, BuildReport, ProjectEvent, Reply};
use pendulum_core::error::{CoreError, ErrorCode};
use pendulum_core::process::ToolchainSearch;
use pendulum_core::sandbox::Limits;
use pendulum_core::toolchain::Severity;
use serde_json::json;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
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
fn hanging_child(data: &Path) -> u32 {
    let deadline = Instant::now() + LIMIT;
    loop {
        if let Some(pid) = find(data, "child.pid").and_then(|file| fs::read_to_string(file).ok()) {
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
    assert_eq!(pdf(&app, build).unwrap(), fake_pdf(&source));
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
    assert_eq!(pdf(&app, build).unwrap(), fake_pdf(MAIN));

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
    assert_eq!(pdf(&app, next).unwrap(), fake_pdf("two"));
    assert_eq!(pdf(&app, build).unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn a_newer_build_ends_the_one_under_way_and_only_its_result_counts() {
    let tex = install(&never_ends());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let first = app.start("manual").unwrap();
    let child = hanging_child(app.data());
    assert!(matches!(app.next(first), ProjectEvent::BuildStarted(_)));

    // Several at once: each takes the place of the one before, and the last builds what is there then.
    tex.update_scenario(&FakeScenario { wait_for: Some("go".into()), ..FakeScenario::document() }).unwrap();
    let tasks: Vec<u32> = (0..5).map(|_| app.start("manual").unwrap()).collect();
    fs::write(dir.join("main.tex"), "latest").unwrap();
    fs::write(dir.join("go"), "").unwrap();
    let report = app.finish(*tasks.last().unwrap());
    assert_eq!(pdf(&app, published(&app, &report)).unwrap(), fake_pdf("latest"));
    assert_ends(child);
    app.idle();
    let others = app.heard_from(&tasks[..4]);
    assert!(others.iter().all(|event| matches!(event, ProjectEvent::BuildStarted(_))), "{others:?}");
    assert_eq!(app.info().built_pdf, report.built);
}

#[test]
fn a_cancelled_build_ends_with_all_it_started_and_the_next_one_works() {
    let tex = install(&never_ends());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let task = app.start("manual").unwrap();
    let child = hanging_child(app.data());
    assert!(matches!(app.next(task), ProjectEvent::BuildStarted(_)));
    app.cancel(task - 1); // of an earlier build, and late
    assert!(is_pid_alive(child));
    app.cancel(task);
    app.idle();
    assert_ends(child);
    assert!(app.heard_from(&[task]).is_empty());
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
    let child = hanging_child(app.data());
    let report = app.finish(task);
    assert_eq!((report.outcome, report.built), (BuildOutcome::TimedOut, None));
    assert_eq!(report.message.as_deref(), Some("The build was stopped because it took longer than 1 second."));
    assert_ends(child);
}

#[test]
fn closing_a_project_ends_its_build_and_opening_it_again_waits_for_that() {
    let tex = install(&never_ends());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let old = app.start("manual").unwrap();
    let child = hanging_child(app.data());
    tex.update_scenario(&FakeScenario::document()).unwrap();
    app.reopen(&dir);
    published(&app, &app.build("manual"));
    assert!(!is_pid_alive(child), "the two overlapped");
    assert!(app.heard_from(&[old]).len() <= 1, "at most that it started");
}

/// Another running app can have the project only once nothing of this one's build is left.
#[test]
fn a_closed_project_is_owned_until_its_build_has_ended() {
    let tex = install(&never_ends());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let (_other, elsewhere) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let search = ToolchainSearch::new(vec![tex.bin_dir().canonicalize().unwrap()]);
    let second = App::in_data(&dir, search, Limits::default(), app.data());
    assert!(second.info().read_only);
    app.start("manual").unwrap();
    let child = hanging_child(app.data());
    app.reopen(&elsewhere);
    let deadline = Instant::now() + LIMIT;
    while second.call(json!({ "command": "project.claim" })).is_err() {
        assert!(Instant::now() < deadline, "the project was never let go");
    }
    assert!(!is_pid_alive(child), "it was let go too early");
}

/// Not a test: the app that `a_crash_ends_the_build` starts, and kills.
#[test]
#[ignore = "run by another test as a child process"]
fn app_that_crashes() {
    let path = |name| PathBuf::from(std::env::var_os(name).unwrap());
    let search = ToolchainSearch::new(vec![path("TEST_BIN")]);
    let app = App::in_data(&path("TEST_PROJECT"), search, Limits::default(), &path("TEST_DATA"));
    let task = app.start("manual").unwrap();
    app.finish(task);
}

#[test]
fn a_crash_ends_the_build_and_the_next_one_works_elsewhere() {
    let tex = install(&never_ends());
    let bin = tex.bin_dir().canonicalize().unwrap();
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let data = tempfile::tempdir().unwrap();
    let mut crashing = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "app_that_crashes"])
        .envs([("TEST_BIN", &*bin), ("TEST_PROJECT", &*dir), ("TEST_DATA", data.path())])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let child = hanging_child(data.path());
    // Only now, or it would be the one that owns the project.
    let app = App::in_data(&dir, ToolchainSearch::new(vec![bin]), Limits::default(), data.path());
    let output = app.output();
    crashing.kill().unwrap();
    crashing.wait().unwrap();
    assert_ends(child);

    tex.update_scenario(&FakeScenario::document()).unwrap();
    app.call(json!({ "command": "project.claim" })).expect("the crashed app owns nothing any more");
    // Also when it was built with other settings in between.
    for engine in ["lualatex", "pdflatex"] {
        app.set(json!({ "mainFile": null, "engine": engine, "bibliography": null }));
        published(&app, &app.build("manual"));
        assert_ne!(app.output(), output);
        assert!(!output.exists());
    }
}

/// Synctex data that isn't of the new PDF is worse than none.
#[test]
fn a_pdf_is_never_published_with_the_synctex_data_of_another() {
    let tex = install(&FakeScenario::document());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    published(&app, &app.build("manual"));
    let synctex = || find(&app.builds().join("results"), "main.synctex.gz");
    assert!(synctex().is_some());
    let only_pdf = FakeScenario::version_only("4.87-fake").with_output_file("main.pdf", fake_pdf("other"));
    tex.update_scenario(&only_pdf).unwrap();
    let build = published(&app, &app.build("manual"));
    assert_eq!((pdf(&app, build).unwrap(), synctex()), (fake_pdf("other"), None));

    let broken = FakeScenario::version_only("4.87-fake").with_output_file("main.pdf", &fake_pdf("three")[..90]);
    tex.update_scenario(&broken).unwrap();
    let task = app.start("manual").unwrap();
    assert!(matches!(app.next(task), ProjectEvent::BuildStarted(_)));
    let ProjectEvent::BuildFailed(error) = app.next(task) else { panic!("it was published") };
    assert_eq!(error.code, ErrorCode::NotPdf);
    assert_eq!(app.info().built_pdf.unwrap().build, build);
}

/// Each build's PDF has SyncTeX data of its own.
#[test]
fn places_in_a_pdf_and_its_sources_lead_to_each_other() {
    let (_temp, dir) = project(&[("main.tex", MAIN), ("capítulos y más/uno dos.tex", "One.\n\nTwo.\n")]);
    let nested = "capítulos y más/uno dos.tex";
    let made = |line: u32| {
        let data = format!(
            "SyncTeX Version:1\nInput:1:{0}/./main.tex\nInput:2:{0}/./{nested}\nInput:3:/elsewhere/article.cls\n\
             Unit:65782\nContent:\n{{1\n[1,1:0,200:200,200,0\n(2,{line}:20,50:100,10,0\ng2,{line}:60,50\n)\n\
             (3,7:20,90:100,10,0\ng3,7:60,90\n)\n]\n}}1\n",
            dir.to_str().unwrap()
        );
        FakeScenario::version_only("4.87-fake")
            .with_output_file("main.pdf", fake_pdf(&format!("from line {line}")))
            .with_output_file("main.synctex.gz", data)
    };
    let tex = install(&made(3));
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let first = published(&app, &app.build("manual"));
    let place = app.forward(first, nested, 3).unwrap().unwrap();
    assert_eq!((place.page, place.x.round(), place.y.round()), (1, 20.0, 40.0));
    assert_eq!((place.width.round(), place.height.round()), (100.0, 10.0));
    assert_eq!(app.forward(first, "main.tex", 1).unwrap(), None, "it made nothing");
    let there = |line| Ok(Some((nested.to_string(), line)));
    assert_eq!(app.reverse(first, 1, 30.0, 45.0), there(3));

    tex.update_scenario(&made(1)).unwrap();
    let second = published(&app, &app.build("manual"));
    assert_eq!(app.reverse(second, 1, 30.0, 45.0), there(1));

    let code = |result: Result<_, CoreError>| result.unwrap_err().code;
    assert_eq!(code(app.forward(first, nested, 1)), ErrorCode::NotFound, "that PDF was replaced");
    assert_eq!(code(app.forward(second, "gone.tex", 1)), ErrorCode::NotFound);
    assert_eq!(code(app.forward(second, "../main.tex", 1)), ErrorCode::PathRejected);
    let none = FakeScenario::version_only("4.87-fake").with_output_file("main.pdf", fake_pdf("no data"));
    tex.update_scenario(&none).unwrap();
    let third = published(&app, &app.build("manual"));
    let error = app.reverse(third, 1, 30.0, 45.0).unwrap_err();
    assert_eq!(error.code, ErrorCode::NotFound);
    assert!(error.message.contains("no SyncTeX data"), "{error}");
}

/// The fake engine that the checks of the whole app rely on.
#[test]
fn a_typeset_document_leads_to_its_lines() {
    let nested = "Kapitel eins/Einführung.tex";
    let main = format!("\\begin{{document}}\nFirst\n\\newpage\nSecond\n\\input{{{nested}}}\n\\end{{document}}\n");
    let (_temp, dir) = project(&[("main.tex", &main), (nested, "Eins\n\nZwei (ü)\n")]);
    let tex = install(&FakeScenario { typesets: true, ..FakeScenario::version_only("4.87-fake") });
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let build = published(&app, &app.build("manual"));
    for (path, line, page, y) in
        [("main.tex", 2, 1, 92.0), ("main.tex", 4, 2, 92.0), (nested, 1, 2, 112.0), (nested, 3, 2, 132.0)]
    {
        let place = app.forward(build, path, line).unwrap().unwrap();
        assert_eq!((place.page, (place.y + 9.0).round()), (page, y), "{path}:{line}");
        assert_eq!(app.reverse(build, page, 80.0, y - 4.0), Ok(Some((path.to_string(), line))));
    }
}

/// However often a build starts over, it has one time limit and one log.
#[test]
fn starting_over_counts_towards_the_same_limit_and_log() {
    let tex = install(&never_ends());
    let (_temp, dir) = project(&[("main.tex", MAIN)]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    let task = app.start("manual").unwrap();
    hanging_child(app.data());
    app.cancel(task);
    app.idle();
    let leftovers = FakeScenario { fails_with: Some("child.pid".into()), ..FakeScenario::document() };
    tex.update_scenario(&leftovers.with_delay_ms(300)).unwrap();
    let report = app.build("manual");
    published(&app, &report);
    let log = app.log();
    let [first, over, last] =
        ["File ended while", "Starting over", "This is a fake engine"].map(|text| log.find(text).unwrap());
    assert!(first < over && over < last, "{log}");
    assert!(report.elapsed_ms >= 600, "{}", report.elapsed_ms);
}

#[test]
fn automatic_builds_are_only_for_trusted_projects() {
    let tex = install(&FakeScenario::document());
    let (_temp, dir) = project(&[("main.tex", MAIN), (".latexmkrc", "")]);
    let app = App::open(&dir, &tex.bin_dir(), Limits::default());
    assert_eq!(app.start("automatic").unwrap_err().code, ErrorCode::Forbidden);
    assert_eq!(find(app.data(), "log-1.txt"), None, "nothing ran");
    published(&app, &app.build("manual"));

    app.trust(true);
    published(&app, &app.build("automatic"));
    // Its own programs may be running, so no longer trusting it stops them.
    tex.update_scenario(&never_ends()).unwrap();
    app.start("automatic").unwrap();
    let child = hanging_child(app.data());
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
    assert_eq!(pdf(&app, slides).unwrap(), fake_pdf("slides"));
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
