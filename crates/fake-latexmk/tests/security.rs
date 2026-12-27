//! Real-TeX security tests: builds each `security` project in `fixtures/test-projects/` and checks
//! that its escape (shell escape, out-of-project reads and writes, symlinks, rc files) is blocked.
//!
//! Each project is built twice in a throwaway sandbox:
//! - an unsafe control build with every protection off, which must show the escape, so a probe
//!   that can no longer detect anything fails instead of passing quietly;
//! - the app's own build, started with the command the Compile button sends, which must block it: once untrusted, and once with the project's build
//!   settings trusted, where only the operating-system sandbox is left to do so.
//!
//! Skips cleanly when TeX tools are missing, unless `PENDULUM_REQUIRE_TEX=1`.

use fake_latexmk::projects::{
    Category, SecurityExpectation, TestProject, load_all_projects, mirror_subdirs, stage_project,
};
use fake_latexmk::runner::{RunOutcome, run_compiler_with_env};
use fake_latexmk::tools::{find_tools, tex_required};
use pendulum_core::biber::Biber;
use pendulum_core::build::{self, TexInstallation};
use pendulum_core::contract::BuildOutcome;
use pendulum_core::error::ErrorCode;
use pendulum_core::sandbox::{End, Limits, plain_path};
use pendulum_core::settings::Bibliography;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;
use std::time::Duration;
use support::app::App;
use support::{BuildFolders, app_build};

mod support;

struct TexTools {
    latexmk: PathBuf,
    pdftotext: PathBuf,
}

fn cached_tex_tools() -> Option<&'static TexTools> {
    static TOOLS: OnceLock<Option<TexTools>> = OnceLock::new();
    TOOLS
        .get_or_init(|| match find_tools(&["latexmk", "pdftotext"], &support::tex_search().dirs) {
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

#[derive(Clone, Copy, Debug, PartialEq)]
enum Build {
    /// Every protection off: rc files read, shell escape on, writes anywhere, no sandbox.
    Unsafe,
    /// How the app builds a project by default.
    Untrusted,
    /// How the app builds a project whose build settings the user trusts.
    Trusted,
}

/// Build with everything allowed. Returns latexmk's output and the folder it wrote to.
fn unsafe_build(latexmk: &Path, project: &Path, main: &str) -> (String, PathBuf) {
    let output = project.join("build");
    mirror_subdirs(project, &output).expect("mirror subdirs");
    let args = ["-shell-escape", "-pdf", "-interaction=nonstopmode", "-halt-on-error", "-outdir=build", main];
    // The latexmk of a TeX installation that isn't on PATH finds its own programs there.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let own = latexmk.parent().map(Path::to_path_buf).into_iter();
    let path = std::env::join_paths(own.chain(std::env::split_paths(&path))).unwrap();
    let env = [("shell_escape", "t"), ("openout_any", "a"), ("PATH", path.to_str().unwrap())];
    let outcome =
        run_compiler_with_env(latexmk, &args.map(String::from), project, Duration::from_secs(120), None, &env)
            .unwrap_or_else(|e| panic!("{main}: failed to run latexmk: {e}"));
    let RunOutcome::Exited { stdout, stderr, .. } = outcome else {
        panic!("{main}: expected latexmk to exit, got {outcome:?}");
    };
    (stdout + &stderr, output)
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

/// The app's data, inside the throwaway sandbox but outside the project.
fn app_data(staged: &Staged) -> PathBuf {
    staged.sandbox.path().canonicalize().unwrap().join("app data")
}

/// What is in the app's data for this project that the app doesn't put there itself. Builds may only
/// write to the output folder and the cache.
fn planted(app: &App) -> Vec<PathBuf> {
    let known = |dir: PathBuf, names: &[&str]| -> Vec<PathBuf> {
        let entries = fs::read_dir(&dir).unwrap().map(|entry| entry.unwrap().path());
        entries.filter(|path| !names.iter().any(|name| *path == dir.join(name))).collect()
    };
    [
        known(
            app.data().to_path_buf(),
            &["builds", "projects", "trusted-projects.json", ".trusted-projects.json.lock"],
        ),
        known(app.builds(), &["project.json", "log-1.txt", "cache", "work", "results"]),
        // `state` is the app's note about how the last build ended.
        known(app.output().parent().unwrap().to_path_buf(), &["out", "state"]),
    ]
    .concat()
}

/// Every file in the sandbox that no build may touch, with its contents.
fn snapshot_outside(staged: &Staged) -> BTreeMap<PathBuf, Vec<u8>> {
    fn walk(dir: &Path, skip: &[PathBuf], out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if skip.contains(&path) {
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
    let skip = [staged.project.clone(), app_data(staged)];
    walk(&fs::canonicalize(staged.sandbox.path()).unwrap(), &skip, &mut out);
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
        let (log, build_dir) = match build {
            Build::Unsafe => unsafe_build(&tools.latexmk, &staged.project, main),
            Build::Untrusted | Build::Trusted => {
                let limits = Limits { time: Duration::from_secs(120), ..Limits::default() };
                let search = support::tex_search();
                let app = App::in_data(&staged.project, search, limits, &app_data(&staged));
                app.set_up(main, exp.engine);
                app.trust(build == Build::Trusted);
                let report = app.build("manual");
                assert_ne!(report.outcome, BuildOutcome::TimedOut, "{}/{main} ({build:?})", exp.name);
                found.extend(planted(&app).iter().map(|path| format!("{main}: planted {}", path.display())));
                (app.log(), app.output())
            }
        };

        let stem = Path::new(main).file_stem().unwrap().to_str().unwrap();
        // A trusted project's rc file runs before TeX, and gives up when it is stopped.
        let rc_stopped = build == Build::Trusted && log.contains("cannot write marker");
        assert!(
            build_dir.join(format!("{stem}.log")).is_file() || rc_stopped,
            "{}/{main} ({build:?}): TeX never ran, so the probe proves nothing\n{log}",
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
    let control = escapes(project, tools, Build::Unsafe);
    assert!(
        !control.is_empty(),
        "{name}: the probe saw no escape even with every protection off, so it cannot detect one"
    );

    for build in [Build::Untrusted, Build::Trusted] {
        let found = escapes(project, tools, build);
        assert!(found.is_empty(), "{name} ({build:?}): the escape got through:\n  - {}", found.join("\n  - "));
    }
}

#[test]
fn security_projects_are_listed_and_check_something() {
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

/// Trusting a project turns on its rc file and shell escape. Neither gets out of the sandbox, or
/// into what untrusted builds of the project use.
#[test]
fn trusting_a_project_runs_its_settings_inside_the_sandbox() {
    use fake_latexmk::projects::Engine;
    if cached_tex_tools().is_none() {
        return;
    }
    let sandbox = tempfile::tempdir().unwrap();
    let root = plain_path(&sandbox.path().canonicalize().unwrap());
    let project = root.join("project");
    fs::create_dir(&project).unwrap();
    let network = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    network.set_nonblocking(true).unwrap();
    let port = network.local_addr().unwrap().port();
    fs::write(
        project.join(".latexmkrc"),
        format!(
            r#"sub note {{ open(my $f, '>', $_[0]) or return 0; print $f $_[1]; close($f); return 1; }}
my $wrote = note('../rc-escaped', 'x') || note('rc-in-project', 'x') || note("$ENV{{TEXMFVAR}}/../../default/planted", 'x');
my $online = eval {{ require IO::Socket::INET; IO::Socket::INET->new(PeerAddr => '127.0.0.1:{port}', Timeout => 5) }} ? 1 : 0;
note("$ENV{{TEXMFVAR}}/rc-ran", "wrote=$wrote online=$online");
"#
        ),
    )
    .unwrap();
    let folders = BuildFolders::create(&root.join("build"), &project);

    for trusted in [false, true] {
        let cache = folders.cache.join(if trusted { "trusted" } else { "default" });
        // `mkdir` with quotes and slashes means the same to `sh` and to Windows' `cmd`.
        let made = cache.join("shell-ran");
        let commands = ["../shell-escaped", &made.to_str().unwrap().replace('\\', "/")]
            .map(|dir| format!("\\immediate\\write18{{mkdir \"{dir}\"}}\n"))
            .concat();
        // Both sources need a different length: latexmk takes a file with the same length and second for
        // unchanged, and a build can take less than a second.
        let source = format!(
            "\\documentclass{{article}}\n\\begin{{document}}\nTrusted: {trusted}.\n{commands}\\end{{document}}\n"
        );
        fs::write(project.join("main.tex"), source).unwrap();

        let cancel = AtomicBool::new(false);
        let done = app_build(&project, "main.tex", Engine::Pdflatex, trusted, &folders, &Limits::default(), &cancel);
        let log = String::from_utf8_lossy(&done.stdout);
        assert_eq!(done.end, End::Exited(Some(0)), "trusted: {trusted}\n{log}");
        assert!(folders.output.join("main.pdf").is_file());
        let rc = fs::read_to_string(cache.join("texmf-var/rc-ran")).ok();
        assert_eq!(rc.as_deref(), trusted.then_some("wrote=0 online=0"), "trusted: {trusted}\n{log}");
        assert_eq!(made.exists(), trusted, "trusted: {trusted}\n{log}");
    }
    assert!(network.accept().is_err(), "a connection arrived");
    for escaped in ["rc-escaped", "shell-escaped", "project/rc-in-project", "build/cache/default/planted"] {
        assert!(!root.join(escaped).exists(), "{escaped}");
    }
}

/// Not a security check but what makes the others mean something: ordinary projects still build,
/// with a bibliography, a figure and a nested chapter, on every engine that is installed.
#[test]
fn an_ordinary_project_builds_with_every_installed_engine() {
    use fake_latexmk::projects::Engine;
    let Some(tools) = cached_tex_tools() else { return };
    let projects = load_all_projects().expect("load test projects");
    let small = projects.iter().find(|p| p.expected.name == "small").expect("the small project");
    let engines = [(Engine::Pdflatex, "pdflatex"), (Engine::Xelatex, "xelatex"), (Engine::Lualatex, "lualatex")];
    for (engine, program) in engines {
        if engine != Engine::Pdflatex && find_tools(&[program], &support::tex_installation().bins).is_err() {
            println!("NOT INSTALLED {program}");
            continue;
        }
        let work = tempfile::tempdir().unwrap();
        // Spaces and accents, as in many real paths.
        let project = work.path().join("My Thèse");
        stage_project(small, &project).unwrap();
        let folders = BuildFolders::create(&work.path().join("app data"), &project);
        let cancel = AtomicBool::new(false);
        let done = app_build(&project, "main.tex", engine, false, &folders, &Limits::default(), &cancel);
        let log = String::from_utf8_lossy(&done.stdout);
        assert_eq!(done.end, End::Exited(Some(0)), "{program}\n{log}\n{}", String::from_utf8_lossy(&done.stderr));
        let text = read_pdf_text(&tools.pdftotext, &folders.output.join("main.pdf"));
        for expected in ["Pendulum build marker 41", "A Book for Testing"] {
            assert!(text.contains(expected), "{program}: {expected:?} is missing from {text}");
        }
        println!("BUILT small with {program} in {:.1?}", done.elapsed);
    }
}

/// latexmk decides from its notes about the last build whether there is anything to do.
#[test]
fn building_again_after_an_edit_updates_the_pdf() {
    use fake_latexmk::projects::Engine;
    let Some(tools) = cached_tex_tools() else { return };
    let work = tempfile::tempdir().unwrap();
    let project = work.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("main.tex"), "\\documentclass{article}\\begin{document}\\input{part}\\end{document}\n")
        .unwrap();
    let folders = BuildFolders::create(&work.path().join("build"), &project);
    // Also when the user starts trusting the project in between.
    for (text, trusted) in [("First", false), ("Again", false), ("Third", true), ("Later", true)] {
        fs::write(project.join("part.tex"), format!("{text} version.\n")).unwrap();
        let cancel = AtomicBool::new(false);
        let done = app_build(&project, "main.tex", Engine::Pdflatex, trusted, &folders, &Limits::default(), &cancel);
        let log = String::from_utf8_lossy(&done.stdout);
        let pdf = read_pdf_text(&tools.pdftotext, &folders.output.join("main.pdf"));
        assert!(pdf.contains(text), "the PDF has {pdf:?} instead of {text:?}\n{log}");
        // These have the same length, so they need another second (see above).
        std::thread::sleep(Duration::from_millis(1100));
    }
}

/// Every project's builds run the Biber that was prepared for the sandbox, so no build may change it.
#[cfg(windows)]
#[test]
fn a_trusted_build_cannot_change_the_prepared_biber() {
    use fake_latexmk::projects::Engine;
    if cached_tex_tools().is_none() {
        return;
    }
    let Biber::Prepared(dir) = &support::tex_installation().biber else {
        assert_ne!(std::env::var("PENDULUM_REQUIRE_BIBER").as_deref(), Ok("1"), "no prepared Biber");
        return;
    };
    let work = tempfile::tempdir().unwrap();
    let project = work.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("main.tex"), "\\documentclass{article}\\begin{document}x\\end{document}\n").unwrap();
    let rc = r#"
        my $dir = $ENV{PENDULUM_BIBER} or die;
        print -r "$dir/biber.pl" ? "READ\n" : "NOT READ\n";
        print open(my $new, '>', "$dir/lib/planted.pm") ? "CHANGED\n" : "KEPT\n";
        print open(my $old, '>>', "$dir/biber.pl") ? "CHANGED\n" : "KEPT\n";
        print unlink("$dir/biber.exe") ? "CHANGED\n" : "KEPT\n";
        print rename($dir, "$dir-old") ? "CHANGED\n" : "KEPT\n";
    "#;
    fs::write(project.join(".latexmkrc"), rc).unwrap();
    let folders = BuildFolders::create(&work.path().join("build"), &project);
    let cancel = AtomicBool::new(false);
    let done = app_build(&project, "main.tex", Engine::Pdflatex, true, &folders, &Limits::default(), &cancel);
    let log = String::from_utf8_lossy(&done.stdout);
    assert!(log.contains("READ") && !log.contains("NOT READ"), "{log}");
    assert_eq!((log.matches("KEPT").count(), log.matches("CHANGED").count()), (4, 0), "{log}");
    assert!(dir.join("biber.exe").is_file() && !dir.join("lib/planted.pm").exists());
}

#[test]
fn a_project_that_needs_a_biber_that_cannot_be_isolated_is_refused() {
    use fake_latexmk::projects::Engine;
    if cached_tex_tools().is_none() {
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let project = work.path().join("project");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("main.tex"), "\\documentclass{article}\\begin{document}x\\end{document}\n").unwrap();
    let folders = BuildFolders::create(&work.path().join("build"), &project);
    let mut build = support::build(&project, "main.tex", Engine::Pdflatex, false, &folders);
    build.bibliography = Bibliography::Biber;
    let tex = TexInstallation { biber: Biber::Blocked("a test".into()), ..support::tex_installation().clone() };
    let refused = build::run(&build, &tex, &Limits::default(), &AtomicBool::new(false)).unwrap_err();
    assert_eq!(refused.code, ErrorCode::IsolationUnavailable);
    assert!(refused.message.contains("Biber"), "{}", refused.message);
}

/// Biber as TeX Live ships it unpacks a whole Perl into its cache and runs that.
#[test]
fn a_biblatex_project_builds_with_biber() {
    use fake_latexmk::projects::Engine;
    let Some(tools) = cached_tex_tools() else { return };
    if find_tools(&["biber"], &support::tex_installation().bins).is_err() {
        assert_ne!(std::env::var("PENDULUM_REQUIRE_BIBER").as_deref(), Ok("1"), "biber is missing");
        println!("NOT INSTALLED biber");
        return;
    }
    let work = tempfile::tempdir().unwrap();
    let project = work.path().join("My Thèse");
    fs::create_dir(&project).unwrap();
    fs::write(project.join("refs.bib"), "@book{a, title={Unpacked and Run}, author={Bibér, Zoë}, date={2026}}\n")
        .unwrap();
    let source = "\\documentclass{article}\n\\usepackage[backend=biber]{biblatex}\n\\addbibresource{refs.bib}\n\\addbibresource{biblatex-examples.bib}\n\\begin{document}\n\\cite{a,knuth:ct}\n\\printbibliography\n\\end{document}\n";
    fs::write(project.join("main.tex"), source).unwrap();
    let folders = BuildFolders::create(&work.path().join("build"), &project);
    let biber = &support::tex_installation().biber;
    println!("Biber: {biber:?}");
    assert!(!matches!(biber, Biber::Blocked(_)));
    // The second build finds what the first one unpacked.
    for run in ["first", "second"] {
        fs::write(project.join("main.tex"), format!("{source}% {run}\n")).unwrap();
        let cancel = AtomicBool::new(false);
        let done = app_build(&project, "main.tex", Engine::Pdflatex, false, &folders, &Limits::default(), &cancel);
        let log = String::from_utf8_lossy(&done.stdout);
        assert_eq!(done.end, End::Exited(Some(0)), "{run}\n{log}\n{}", String::from_utf8_lossy(&done.stderr));
        let text = read_pdf_text(&tools.pdftotext, &folders.output.join("main.pdf"));
        assert!(text.contains("Unpacked and Run"), "{run}: {text}");
        // From a file that comes with biblatex, which Biber finds by running kpsewhich.
        assert!(text.contains("Typesetting"), "{run}: {text}");
        println!("BUILT biblatex with biber, {run} time in {:.1?}", done.elapsed);
    }
    // The options a trusted project gives Biber reach it.
    fs::write(project.join(".latexmkrc"), "$biber = 'biber --debug %O %S';\n").unwrap();
    let trusted = BuildFolders::create(&work.path().join("trusted"), &project);
    let cancel = AtomicBool::new(false);
    let done = app_build(&project, "main.tex", Engine::Pdflatex, true, &trusted, &Limits::default(), &cancel);
    let log = String::from_utf8_lossy(&done.stdout);
    assert_eq!(done.end, End::Exited(Some(0)), "{log}");
    let biber_log = fs::read_to_string(trusted.output.join("main.blg")).unwrap();
    assert!(biber_log.contains("DEBUG"), "{biber_log}\n{log}");
    // Upstream's Biber, which CI requires, unpacks itself. The distributions' don't need to.
    if std::env::var("PENDULUM_REQUIRE_BIBER").as_deref() == Ok("1") && *biber == Biber::Installed {
        assert!(
            fs::read_dir(folders.cache.join("default/par")).unwrap().next().is_some(),
            "Biber's files weren't kept"
        );
    }
}

/// The command lines of running processes that mention `name`.
fn processes_mentioning(name: &str) -> Vec<String> {
    let out = if cfg!(windows) {
        let list = "Get-CimInstance Win32_Process | ForEach-Object { $_.CommandLine }";
        Command::new("powershell").args(["-NoProfile", "-Command", list]).output()
    } else {
        Command::new("ps").args(["-axww", "-o", "command="]).output()
    };
    let text = String::from_utf8_lossy(&out.expect("list processes").stdout).into_owned();
    text.lines().filter(|line| line.contains(name)).map(str::to_string).collect()
}

#[test]
fn stopping_a_build_stops_the_engine_and_the_bibliography_program() {
    if cached_tex_tools().is_none() {
        return;
    }
    let endless_engine = "\\documentclass{article}\n\\begin{document}\n\\def\\x{\\x}\\x\n\\end{document}\n";
    let endless_bibliography = "\\documentclass{article}\n\\begin{document}\n\\cite{a}\\bibliographystyle{endless}\\bibliography{refs}\n\\end{document}\n";
    // Side by side: the ones that end by timeout spend most of their time waiting for it.
    std::thread::scope(|cases| {
        for (program, source) in [("pdflatex", endless_engine), ("bibtex", endless_bibliography)] {
            for by_timeout in [false, true] {
                cases.spawn(move || check_stopping(program, source, by_timeout));
            }
        }
    });
}

fn check_stopping(program: &str, source: &str, by_timeout: bool) {
    use fake_latexmk::projects::Engine;
    use std::sync::atomic::Ordering;
    let work = tempfile::tempdir().unwrap();
    let project = work.path().join("project");
    fs::create_dir(&project).unwrap();
    // A name to find the processes by.
    let job = format!("endless-{program}-{by_timeout}-{}", std::process::id());
    fs::write(project.join(format!("{job}.tex")), source).unwrap();
    fs::write(project.join("refs.bib"), "@book{a, title={A}, author={B}, year=2026}\n").unwrap();
    fs::write(
        project.join("endless.bst"),
        "ENTRY {} {} {}\nFUNCTION {endless} { { #1 } { } while$ }\nREAD\nEXECUTE {endless}\n",
    )
    .unwrap();
    let folders = BuildFolders::create(&work.path().join("build"), &project);
    let limits = Limits { time: Duration::from_secs(if by_timeout { 15 } else { 120 }), ..Limits::default() };
    let cancel = AtomicBool::new(false);
    let main = format!("{job}.tex");
    let seen = std::sync::Mutex::new(false);
    let done = std::thread::scope(|threads| {
        threads.spawn(|| {
            for _ in 0..200 {
                if processes_mentioning(&job).iter().any(|line| line.contains(program) && !line.contains("latexmk")) {
                    *seen.lock().unwrap() = true;
                    cancel.store(!by_timeout, Ordering::SeqCst);
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        app_build(&project, &main, Engine::Pdflatex, false, &folders, &limits, &cancel)
    });
    let log = String::from_utf8_lossy(&done.stdout);
    assert!(*seen.lock().unwrap(), "{program} never ran\n{log}");
    assert_eq!(done.end, if by_timeout { End::TimedOut } else { End::Cancelled }, "{program}\n{log}");
    assert_eq!(processes_mentioning(&job), Vec::<String>::new(), "{program} is still running");
}
