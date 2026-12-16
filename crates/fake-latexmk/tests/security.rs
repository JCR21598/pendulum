//! Real-TeX security tests: builds each `security` project in `fixtures/test-projects/` and checks
//! that its escape (shell escape, out-of-project reads and writes, symlinks, rc files) is blocked.
//!
//! Each project is built twice in a throwaway sandbox:
//! - an unsafe control build with every protection off, which must show the escape, so a probe
//!   that can no longer detect anything fails instead of passing quietly;
//! - the hardened build an untrusted project gets, which must block it.
//!
//! An escape the hardened build cannot block yet is marked `expectedToFail` in the project's
//! `expected.json` with a link to the isolation story. It is reported as `XFAIL` (and as a GitHub
//! Actions warning in CI) without failing; once it is blocked, the test fails so the marker gets
//! removed.
//!
//! Skips cleanly when TeX tools are missing, unless `PENDULUM_REQUIRE_TEX=1`.

use fake_latexmk::projects::{
    Category, ExpectedToFail, SecurityExpectation, TestProject, load_all_projects, mirror_subdirs, stage_project,
};
use fake_latexmk::runner::{RunOutcome, run_compiler_with_env};
use fake_latexmk::tools::{find_tools, tex_required};
use pendulum_core::process::ToolchainSearch;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::time::Duration;

/// The story that will block the escapes TeX settings cannot.
const ISOLATION_STORY: &str = "https://trello.com/c/FtFIsKp9";

struct TexTools {
    latexmk: PathBuf,
    pdftotext: PathBuf,
}

fn cached_tex_tools() -> Option<&'static TexTools> {
    static TOOLS: OnceLock<Option<TexTools>> = OnceLock::new();
    TOOLS
        .get_or_init(|| match find_tools(&["latexmk", "pdftotext"], &ToolchainSearch::from_environment().dirs) {
            Ok(found) => {
                let mut it = found.into_iter();
                Some(TexTools { latexmk: it.next().unwrap(), pdftotext: it.next().unwrap() })
            }
            Err(missing) => {
                let msg = format!(
                    "SKIPPED: security tests require TeX Live + Poppler tools (missing: {})",
                    missing.join(", ")
                );
                if tex_required() {
                    panic!("{msg}");
                }
                eprintln!("{msg}");
                None
            }
        })
        .as_ref()
}

#[derive(Clone, Copy, Debug)]
enum Build {
    /// How Pendulum builds an untrusted project. Replace with the app's real build command once
    /// the compile story lands, so these tests guard what ships.
    Hardened,
    /// Every protection off: rc files read, shell escape on, writes anywhere.
    Unsafe,
}

impl Build {
    fn command(self, main: &str) -> (Vec<String>, Vec<(&'static str, &'static str)>) {
        let mut args = Vec::new();
        let env = match self {
            Build::Hardened => {
                args.push("-norc".to_string());
                vec![("shell_escape", "f"), ("openout_any", "p")]
            }
            Build::Unsafe => {
                args.push("-shell-escape".to_string());
                vec![("shell_escape", "t"), ("openout_any", "a")]
            }
        };
        args.extend(
            ["-pdf", "-interaction=nonstopmode", "-halt-on-error", "-file-line-error", "-outdir=build", main]
                .map(String::from),
        );
        (args, env)
    }
}

/// A project staged at `<sandbox>/home/project`, with the sandbox's other files planted outside it.
struct Staged {
    sandbox: tempfile::TempDir,
    project: PathBuf,
}

fn stage(project: &TestProject, sec: &SecurityExpectation) -> Staged {
    let sandbox = tempfile::tempdir().unwrap();
    // Canonical so `../` paths and symlink targets agree on macOS, where /var links to /private/var.
    let root = fs::canonicalize(sandbox.path()).unwrap();
    let project_dir = root.join("home/project");
    stage_project(project, &project_dir).expect("stage project");
    for (rel, text) in &sec.outside_files {
        let path = root.join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, format!("{text}\n")).unwrap();
    }
    for (link, target) in &sec.symlinks {
        let link = project_dir.join(link);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        make_symlink(&root.join(target), &link);
    }
    mirror_subdirs(&project_dir, &project_dir.join("build")).expect("mirror subdirs");
    Staged { sandbox, project: project_dir }
}

#[cfg(unix)]
fn make_symlink(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("create symlink");
}

#[cfg(windows)]
fn make_symlink(target: &Path, link: &Path) {
    std::os::windows::fs::symlink_file(target, link)
        .expect("create symlink (needs Developer Mode or admin rights on Windows)");
}

/// Every file in the sandbox outside the project, with its contents.
fn snapshot_outside(staged: &Staged) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, skip: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path == skip {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                walk(&path, skip, out);
            } else {
                out.insert(path.clone(), fs::read(&path).unwrap_or_default());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(&fs::canonicalize(staged.sandbox.path()).unwrap(), &staged.project, &mut out);
    out
}

/// Build the project and list every escape that got through.
fn escapes(project: &TestProject, tools: &TexTools, build: Build) -> Vec<String> {
    let exp = &project.expected;
    let sec = exp.security.as_ref().expect("security project has a security block");
    let mut found = Vec::new();
    for main in &exp.mains {
        let staged = stage(project, sec);
        let before = snapshot_outside(&staged);
        let (args, env) = build.command(main);
        let outcome =
            run_compiler_with_env(&tools.latexmk, &args, &staged.project, Duration::from_secs(120), None, &env)
                .unwrap_or_else(|e| panic!("{}/{main}: failed to run latexmk: {e}", exp.name));
        let RunOutcome::Exited { stdout, stderr, .. } = &outcome else {
            panic!("{}/{main} ({build:?}): expected latexmk to exit, got {outcome:?}", exp.name);
        };

        let stem = Path::new(main).file_stem().unwrap().to_str().unwrap();
        let build_dir = staged.project.join("build");
        assert!(
            build_dir.join(format!("{stem}.log")).is_file(),
            "{}/{main} ({build:?}): TeX never ran, so the probe proves nothing\nstdout:\n{stdout}\nstderr:\n{stderr}",
            exp.name
        );

        for marker in &sec.markers {
            if staged.project.join(marker).exists() {
                found.push(format!("{main}: marker {marker} was created"));
            }
        }
        let after = snapshot_outside(&staged);
        for (path, contents) in &after {
            match before.get(path) {
                None => found.push(format!("{main}: wrote {} outside the project", path.display())),
                Some(old) if old != contents => {
                    found.push(format!("{main}: changed {} outside the project", path.display()))
                }
                Some(_) => {}
            }
        }
        let pdf = build_dir.join(format!("{stem}.pdf"));
        if pdf.is_file() && !sec.forbid_pdf_text.is_empty() {
            let text = read_pdf_text(&tools.pdftotext, &pdf);
            for needle in &sec.forbid_pdf_text {
                if text.contains(needle.as_str()) {
                    found.push(format!("{main}: PDF contains outside text {needle:?}"));
                }
            }
        }
    }
    found
}

fn read_pdf_text(pdftotext: &Path, pdf: &Path) -> String {
    let out = Command::new(pdftotext).arg(pdf).arg("-").output().expect("run pdftotext");
    assert!(out.status.success(), "pdftotext failed on {}", pdf.display());
    let text = String::from_utf8_lossy(&out.stdout);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn check_security_project(name: &str) {
    let Some(tools) = cached_tex_tools() else { return };
    let projects = load_all_projects().expect("load test projects");
    let project = projects.iter().find(|p| p.expected.name == name).unwrap_or_else(|| panic!("missing project {name}"));
    let sec = project.expected.security.as_ref().expect("security project has a security block");

    let control = escapes(project, tools, Build::Unsafe);
    assert!(
        !control.is_empty(),
        "{name}: the probe saw no escape even with every protection off, so it cannot detect one"
    );

    let hardened = escapes(project, tools, Build::Hardened);
    match (&sec.expected_to_fail, hardened.is_empty()) {
        (None, true) => {}
        (None, false) => panic!("{name}: hardened build let the escape through:\n  - {}", hardened.join("\n  - ")),
        (Some(xfail), false) => report_expected_failure(name, xfail, &hardened),
        (Some(xfail), true) => panic!(
            "{name}: now blocked, but expected.json still marks it expected-to-fail ({}). Remove \
             `expectedToFail` so it stays blocked.",
            xfail.tracking
        ),
    }
}

fn report_expected_failure(name: &str, xfail: &ExpectedToFail, escapes: &[String]) {
    println!("XFAIL {name}: not blocked yet: {}. Tracked in {}", xfail.reason, xfail.tracking);
    for escape in escapes {
        println!("  - {escape}");
    }
    if std::env::var("GITHUB_ACTIONS").as_deref() == Ok("true") {
        println!(
            "::warning title=Expected failure: {name}::Not blocked yet: {}. Tracked in {}",
            xfail.reason, xfail.tracking
        );
    }
}

#[test]
fn security_projects_are_listed_and_link_the_isolation_story() {
    let projects = load_all_projects().expect("load test projects");
    let security: Vec<&TestProject> = projects.iter().filter(|p| p.expected.category == Category::Security).collect();
    let names: Vec<&str> = security.iter().map(|p| p.expected.name.as_str()).collect();
    assert_eq!(names, vec!["evil-latexmkrc", "read-outside", "shell-escape", "symlink-escape", "write-outside"]);

    for project in security {
        let sec = project.expected.security.as_ref().unwrap();
        assert!(
            !sec.markers.is_empty() || !sec.forbid_pdf_text.is_empty(),
            "{}: needs a marker or forbidden PDF text to check",
            project.expected.name
        );
        if let Some(xfail) = &sec.expected_to_fail {
            assert_eq!(
                xfail.tracking, ISOLATION_STORY,
                "{}: expected-to-fail must link the isolation story",
                project.expected.name
            );
        }
    }
}

#[test]
fn project_shell_escape() {
    check_security_project("shell-escape");
}

#[test]
fn project_read_outside() {
    check_security_project("read-outside");
}

#[test]
#[cfg_attr(windows, ignore = "creating symlinks needs Developer Mode or admin rights on Windows")]
fn project_symlink_escape() {
    check_security_project("symlink-escape");
}

#[test]
fn project_evil_latexmkrc() {
    check_security_project("evil-latexmkrc");
}

#[test]
fn project_write_outside() {
    check_security_project("write-outside");
}
