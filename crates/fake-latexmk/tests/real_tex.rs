//! Integration test that compiles every project in `fixtures/test-projects/` with real TeX Live
//! (`latexmk`), with the command the app's Compile button sends, and verifies its `expected.json` (PDF
//! text, page count, citations, raster figures, SyncTeX, diagnostics, timeouts and cancelling). Security projects run in
//! `tests/security.rs` instead.
//!
//! Skips cleanly with a clear message when TeX tools are not installed, unless
//! `PENDULUM_REQUIRE_TEX=1` is set in the environment. Each document prints `VERIFIED
//! <project>/<main>` once checked, so `scripts/tex/verify.mjs` (the CI job) can tell that none was skipped.

use fake_latexmk::projects::{Category, Outcome, TestProject, load_all_projects, stage_project};
use fake_latexmk::tools::{find_tools, tex_required};
use pendulum_core::contract::{BuildOutcome, BuildReport};
use pendulum_core::diagnostics::{self, Diagnostic};
use pendulum_core::process::ToolchainSearch;
use pendulum_core::sandbox::Limits;
use pendulum_core::toolchain::Severity;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;
use std::thread;
use std::time::Duration;
use support::app::App;

mod support;

struct TexTools {
    pdftotext: PathBuf,
    pdfinfo: PathBuf,
    pdfimages: PathBuf,
    synctex: PathBuf,
}

/// What builds the test projects: latexmk and the programs it starts. Checked up front so a missing one is named.
const BUILD_PROGRAMS: [&str; 5] = ["latexmk", "pdflatex", "xelatex", "bibtex", "biber"];

fn discover_tex_tools(dirs: &[PathBuf]) -> Result<TexTools, Vec<&'static str>> {
    let direct = ["pdftotext", "pdfinfo", "pdfimages", "synctex"];
    let mut it = find_tools(&[&direct[..], &BUILD_PROGRAMS[..]].concat(), dirs)?.into_iter();
    Ok(TexTools {
        pdftotext: it.next().unwrap(),
        pdfinfo: it.next().unwrap(),
        pdfimages: it.next().unwrap(),
        synctex: it.next().unwrap(),
    })
}

#[test]
fn skips_clearly_when_tex_tools_are_missing() {
    let empty = tempfile::tempdir().unwrap();
    let missing = discover_tex_tools(&[empty.path().to_path_buf()]).err().expect("expected missing tools");
    assert!(missing.contains(&"latexmk"));
    assert!(missing.contains(&"pdftotext"));
    assert!(missing.contains(&"biber"));
}

fn cached_tex_tools() -> Option<&'static TexTools> {
    static TOOLS: OnceLock<Option<TexTools>> = OnceLock::new();
    TOOLS
        .get_or_init(|| {
            let search = ToolchainSearch::from_environment();
            match discover_tex_tools(&search.dirs) {
                Ok(t) => Some(t),
                Err(missing) => {
                    let msg = format!(
                        "SKIPPED: real TeX test requires TeX Live + Poppler tools (missing: {})",
                        missing.join(", ")
                    );
                    if tex_required() {
                        panic!("{msg}");
                    }
                    eprintln!("{msg}");
                    None
                }
            }
        })
        .as_ref()
}

#[test]
fn detects_the_installed_toolchain() {
    use pendulum_core::process::Program;
    use pendulum_core::settings::{Bibliography, Engine, ProjectSettings};
    use pendulum_core::toolchain::{ToolState, detect};
    if cached_tex_tools().is_none() {
        return;
    }
    let search = ToolchainSearch::from_environment();
    let toolchain = detect(&search);
    let settings = ProjectSettings {
        file: "pendulum.json".into(),
        main_file: Some("main.tex".into()),
        engine: Engine::Pdflatex,
        bibliography: Bibliography::Auto,
        main_candidates: vec![],
        has_file: false,
        writable: true,
        issues: vec![],
    };
    let status = toolchain.status(&settings, &toolchain.check_isolation(&search));
    eprintln!("{}", serde_json::to_string_pretty(&status).unwrap());
    assert!(status.compatible && status.isolated, "{:?}", status.issues);
    assert!(status.distribution.as_ref().is_some_and(|d| d.supported), "{:?}", status.distribution);
    for program in [Program::Latexmk, Program::Pdflatex, Program::Synctex] {
        let tool = toolchain.tool_status(program);
        assert_eq!(tool.state, ToolState::Ready, "{tool:?}");
        assert!(tool.version.is_some(), "{tool:?}");
    }
}

fn run_single_project(name: &str) {
    let Some(tools) = cached_tex_tools() else { return };
    let projects = load_all_projects().expect("load test projects");
    let project = projects.iter().find(|p| p.expected.name == name).unwrap_or_else(|| panic!("missing project {name}"));
    verify_project(project, tools);
}

#[test]
fn all_test_projects_are_listed_in_real_tex_suite() {
    let projects = load_all_projects().expect("load test projects");
    let names: Vec<&str> = projects
        .iter()
        .filter(|p| p.expected.category != Category::Security)
        .map(|p| p.expected.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "bad-reference",
            "broken-bib",
            "missing-figure",
            "missing-package",
            "never-ends",
            "paper",
            "small",
            "special-names",
            "thesis",
            "typo-command",
        ]
    );
}

/// The working projects are what shows that real TeX output is right, so none may lose its checks.
#[test]
fn working_projects_check_text_citations_references_and_synctex() {
    let projects = load_all_projects().expect("load test projects");
    for exp in projects.iter().map(|p| &p.expected).filter(|e| e.category == Category::Working) {
        assert!(!exp.expect_text.is_empty(), "{}: needs expectText", exp.name);
        assert!(exp.synctex_probe.is_some(), "{}: needs a synctexProbe", exp.name);
        for unresolved in ["??", "[?]"] {
            assert!(exp.forbid_text.iter().any(|t| t == unresolved), "{}: must forbid {unresolved:?}", exp.name);
        }
        // special-names has no bibliography.
        if exp.name != "special-names" {
            assert!(exp.min_citations.is_some_and(|n| n > 0), "{}: needs minCitations", exp.name);
            assert!(!exp.expect_bib_text.is_empty(), "{}: needs expectBibText", exp.name);
        }
    }
}

#[test]
fn project_small() {
    run_single_project("small");
}

#[test]
fn project_paper() {
    run_single_project("paper");
}

#[test]
fn project_thesis() {
    run_single_project("thesis");
}

#[test]
fn project_special_names() {
    run_single_project("special-names");
}

#[test]
fn project_typo_command() {
    run_single_project("typo-command");
}

#[test]
fn project_missing_package() {
    run_single_project("missing-package");
}

#[test]
fn project_missing_figure() {
    run_single_project("missing-figure");
}

#[test]
fn project_bad_reference() {
    run_single_project("bad-reference");
}

#[test]
fn project_broken_bib() {
    run_single_project("broken-bib");
}

#[test]
fn project_never_ends() {
    run_single_project("never-ends");
}

/// The document alone decides which bibliography program it works with. Choosing the other one says so.
#[test]
fn the_chosen_bibliography_program_is_the_one_that_runs() {
    if cached_tex_tools().is_none() {
        return;
    }
    let chapters = "\\documentclass{report}\n\\begin{document}\n\\include{chapter}\n\\end{document}\n";
    let [bibtex, biber] = [
        "\\documentclass{article}\n\\begin{document}\n\\cite{a}\n\\bibliographystyle{plain}\n\\bibliography{refs}\n\\end{document}\n",
        "\\documentclass{article}\n\\usepackage[backend=biber]{biblatex}\n\\addbibresource{refs.bib}\n\\begin{document}\n\\cite{a}\n\\printbibliography\n\\end{document}\n",
    ];
    for (source, right, wrong, needs) in [
        (bibtex, "bibtex", "biber", "needs BibTeX"),
        (chapters, "bibtex", "biber", "needs BibTeX"),
        (biber, "biber", "bibtex", "needs Biber"),
    ] {
        let work = tempfile::tempdir().unwrap();
        fs::write(work.path().join("main.tex"), source).unwrap();
        // With a bibliography of its own, as the chapterbib package makes them.
        let chapter = "One \\cite{a}.\n\\begingroup\\def\\jobname{chapter}\\bibliographystyle{plain}\\bibliography{refs}\\endgroup\n";
        fs::write(work.path().join("chapter.tex"), chapter).unwrap();
        fs::write(work.path().join("refs.bib"), "@misc{a, title={One}, author={Two, T.}, year={2026}}\n").unwrap();
        let app = App::with_search(work.path(), ToolchainSearch::from_environment(), Limits::default());
        let build = |bibliography: &str| {
            app.set(serde_json::json!({ "mainFile": "main.tex", "engine": null, "bibliography": bibliography }));
            app.build("manual")
        };
        for choice in [right, "auto", "none"] {
            let report = build(choice);
            assert_eq!(report.outcome, BuildOutcome::Succeeded, "{right} with {choice}: {report:?}\n{}", app.log());
            let unresolved = report.diagnostics.iter().any(|d| d.message.contains("Citation"));
            assert_eq!(unresolved, choice == "none", "{right} with {choice}: {:?}", report.diagnostics);
        }
        for _ in 0..2 {
            let report = build(wrong);
            assert_eq!((report.outcome, report.built), (BuildOutcome::Failed, None), "{right} with {wrong}");
            assert!(report.message.as_ref().is_some_and(|m| m.contains(needs)), "{right} with {wrong}: {report:?}");
        }
    }
}

/// What BibTeX, Biber and latexmk say about a bibliography that can't be made names the file to correct.
#[test]
fn bibliography_problems_say_which_file_to_correct() {
    if cached_tex_tools().is_none() {
        return;
    }
    let bibtex = |style: &str, files: &str| {
        format!(
            "\\documentclass{{article}}\n\\begin{{document}}\n\\cite{{a}}\n\\bibliographystyle{{{style}}}\n\\bibliography{{{files}}}\n\\end{{document}}\n"
        )
    };
    let biber = "\\documentclass{article}\n\\usepackage[backend=biber]{biblatex}\n\\addbibresource{bib/broken.bib}\n\\begin{document}\n\\cite{a}\n\\printbibliography\n\\end{document}\n";
    let cases = [
        (bibtex("plain", "bib/refs,nope"), BuildOutcome::Succeeded, "nope.bib was not found", None),
        (bibtex("nostyle", "bib/refs"), BuildOutcome::Failed, "couldn't open style file nostyle.bst", None),
        (bibtex("plain", "bib/refs"), BuildOutcome::Succeeded, "\"foo\" is undefined", Some(("bib/refs.bib", 2))),
        (biber.to_string(), BuildOutcome::Failed, "syntax error", Some(("bib/broken.bib", 3))),
    ];
    for (source, outcome, message, place) in cases {
        let work = tempfile::tempdir().unwrap();
        fs::create_dir(work.path().join("bib")).unwrap();
        fs::write(work.path().join("main.tex"), source).unwrap();
        let refs = "@article{a, title={One}, author={Two, T.}, year={2026},\n journal=foo}\n";
        fs::write(work.path().join("bib/refs.bib"), refs).unwrap();
        fs::write(work.path().join("bib/broken.bib"), "@misc{a,\n title={One}\n author={Two, T.}}\n").unwrap();
        let app = App::with_search(work.path(), ToolchainSearch::from_environment(), Limits::default());
        for _ in 0..2 {
            let report = app.build("manual");
            assert_eq!(report.outcome, outcome, "{message}: {report:?}\n{}", app.log());
            let found = report.diagnostics.iter().find(|d| d.message.contains(message));
            let found = found.unwrap_or_else(|| panic!("{message}: {:#?}\n{}", report.diagnostics, app.log()));
            assert_eq!(found.file.as_deref().zip(found.line), place, "{message}");
        }
    }
}

fn verify_project(project: &TestProject, tools: &TexTools) {
    let exp = &project.expected;
    for main in &exp.mains {
        let work = tempfile::tempdir().unwrap();
        // Spaces and accents, as in many real paths.
        let folder = work.path().canonicalize().unwrap().join("My Thèse");
        stage_project(project, &folder).expect("stage project");
        let files = files_in(&folder);
        let timeout = Duration::from_millis(exp.timeout_ms.unwrap_or(180_000));
        let limits = Limits { time: timeout, ..Limits::default() };
        let app = App::with_search(&folder, ToolchainSearch::from_environment(), limits);
        app.set_up(main, exp.engine);
        let report = app.build("manual");
        let log = app.log();
        let diags = &report.diagnostics;

        let stem = Path::new(main).file_stem().unwrap().to_str().unwrap();
        let settings = PathBuf::from("pendulum.json");
        let left: Vec<_> = files_in(&folder).into_iter().filter(|f| !files.contains(f) && *f != settings).collect();
        assert_eq!(left, Vec::<PathBuf>::new(), "{}/{main}: the build left files in the project", exp.name);

        match exp.outcome {
            Outcome::Blocked => panic!("{}: security projects run in tests/security.rs", exp.name),
            Outcome::Timeout => {
                assert_eq!(
                    (report.outcome, report.built),
                    (BuildOutcome::TimedOut, None),
                    "{}/{main}\n{log}",
                    exp.name
                );
                let elapsed = Duration::from_millis(report.elapsed_ms.into());
                assert!(elapsed < timeout + Duration::from_secs(3), "{}/{main}: timeout took {elapsed:?}", exp.name);

                // `tests/sandbox.rs` checks that stopping a build leaves no process behind.
                let task = app.start("manual").unwrap();
                thread::sleep(Duration::from_millis(300));
                app.cancel(task);
                app.idle();
                assert_eq!(app.heard_from(&[task]).len(), 1, "{}/{main}: only that it started", exp.name);
            }
            Outcome::Error => {
                assert_eq!((report.outcome, report.built), (BuildOutcome::Failed, None), "{}/{main}\n{log}", exp.name);
                assert!(
                    diags.iter().any(|d| d.severity == Severity::Error),
                    "{}/{main}: expected at least one error diagnostic, got {diags:#?}",
                    exp.name
                );
                // Building it again without a change says the same.
                let errors = |report: &BuildReport| -> Vec<Diagnostic> {
                    report.diagnostics.iter().filter(|d| d.severity == Severity::Error).cloned().collect()
                };
                let again = app.build("manual");
                assert_eq!(
                    (again.outcome, errors(&again)),
                    (BuildOutcome::Failed, errors(&report)),
                    "{}/{main}",
                    exp.name
                );
                for want in &exp.expect_diagnostics {
                    assert!(
                        diags.iter().any(|d| d.severity == want.severity
                            && d.file.as_ref() == Some(&want.file)
                            && d.line == want.line
                            && d.message.contains(&want.message_contains)),
                        "{}/{main}: missing expected diagnostic {want:?} in {diags:#?}",
                        exp.name
                    );
                }
            }
            Outcome::Success => {
                assert_eq!(report.outcome, BuildOutcome::Succeeded, "{}/{main}\n{log}", exp.name);
                let published = app.builds().join("results").join(report.built.unwrap().build.to_string());
                let pdf_path = published.join(format!("{stem}.pdf"));

                // The report calls these warnings, since there is a PDF.
                let engine_log = fs::read_to_string(app.output().join(format!("{stem}.log"))).unwrap_or_default();
                let errors: Vec<_> = diagnostics::parse(&engine_log, "", "", &folder, None)
                    .into_iter()
                    .filter(|d| d.severity == Severity::Error)
                    .collect();
                assert!(errors.is_empty(), "{}/{main}: unexpected error diagnostics: {errors:#?}", exp.name);
                // One missing key in a group prints as `[?, 2]`, which `forbidText` can't catch. LaTeX,
                // natbib and biblatex all log `Warning: Citation ...` or `Warning: Reference ...`.
                if exp.category == Category::Working {
                    let unresolved: Vec<&str> = engine_log
                        .lines()
                        .filter(|l| l.contains("Warning: Citation ") || l.contains("Warning: Reference "))
                        .collect();
                    assert!(unresolved.is_empty(), "{}/{main}: unresolved in the PDF: {unresolved:#?}", exp.name);
                }
                for want in &exp.expect_diagnostics {
                    assert!(
                        diags.iter().any(|d| d.severity == want.severity
                            && d.file.as_ref() == Some(&want.file)
                            && d.line == want.line
                            && d.message.contains(&want.message_contains)),
                        "{}/{main}: missing expected diagnostic {want:?} in {diags:#?}",
                        exp.name
                    );
                }
                if !exp.expect_diagnostics.is_empty() {
                    assert_eq!(
                        diags.len(),
                        exp.expect_diagnostics.len(),
                        "{}/{main}: expected exact diagnostic count, got {diags:#?}",
                        exp.name
                    );
                }

                // Page count check
                if let Some([min_pages, max_pages]) = exp.pages {
                    let pages = read_page_count(&tools.pdfinfo, &pdf_path);
                    assert!(
                        (min_pages..=max_pages).contains(&pages),
                        "{}/{main}: expected {min_pages}..={max_pages} pages, got {pages}",
                        exp.name
                    );
                }

                // Text extraction checks
                let text = read_pdf_text(&tools.pdftotext, &pdf_path);
                let flat_text: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
                for needle in &exp.expect_text {
                    assert!(
                        text.contains(needle) || flat_text.contains(needle),
                        "{}/{main}: PDF text missing {needle:?}",
                        exp.name
                    );
                }
                for forbidden in &exp.forbid_text {
                    assert!(
                        !text.contains(forbidden),
                        "{}/{main}: PDF text contains forbidden substring {forbidden:?}",
                        exp.name
                    );
                }
                if let Some(min_cites) = exp.min_citations {
                    let count = count_numeric_citations(&text);
                    assert!(
                        count >= min_cites,
                        "{}/{main}: expected >= {min_cites} numeric citations, found {count}",
                        exp.name
                    );
                }
                if !exp.expect_bib_text.is_empty() {
                    assert!(
                        exp.expect_bib_text.iter().any(|t| flat_text.contains(t)),
                        "{}/{main}: none of expectBibText {:?} found in PDF text",
                        exp.name,
                        exp.expect_bib_text
                    );
                }

                // Raster figure count check
                if let Some(min_figs) = exp.min_raster_figures {
                    let images = count_raster_images(&tools.pdfimages, &pdf_path);
                    assert!(
                        images >= min_figs,
                        "{}/{main}: expected >= {min_figs} raster figures, found {images}",
                        exp.name
                    );
                }

                // Forward + reverse SyncTeX check
                if let Some(probe) = &exp.synctex_probe {
                    verify_synctex(&tools.synctex, &folder, &published, &pdf_path, &probe.file, probe.line);
                }
            }
        }
        println!("VERIFIED {}/{main}", exp.name);
    }
}

/// Every file in `dir`, relative to it.
fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                folders.push(entry.path());
            } else {
                found.push(entry.path().strip_prefix(dir).unwrap().to_path_buf());
            }
        }
    }
    found
}

fn read_page_count(pdfinfo: &Path, pdf: &Path) -> u32 {
    let out = Command::new(pdfinfo).arg(pdf).output().expect("run pdfinfo");
    assert!(out.status.success(), "pdfinfo failed");
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines()
        .find_map(|l| l.strip_prefix("Pages:").and_then(|v| v.trim().parse::<u32>().ok()))
        .unwrap_or_else(|| panic!("could not parse page count from pdfinfo:\n{text}"))
}

fn read_pdf_text(pdftotext: &Path, pdf: &Path) -> String {
    let out = Command::new(pdftotext).args(["-layout"]).arg(pdf).arg("-").output().expect("run pdftotext");
    assert!(out.status.success(), "pdftotext failed");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn count_numeric_citations(text: &str) -> usize {
    // Count bracketed numeric citations like `[1]`, `[1, 2]`, `[3-5]`.
    let bytes = text.as_bytes();
    let mut count = 0;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'['
            && let Some(close) = bytes[i + 1..].iter().position(|&b| b == b']')
        {
            let inner = &text[i + 1..i + 1 + close];
            if !inner.is_empty()
                && inner.chars().next().is_some_and(|c| c.is_ascii_digit())
                && inner.chars().all(|c| c.is_ascii_digit() || matches!(c, ',' | ' ' | '-' | '\u{2013}' | '\u{2014}'))
            {
                count += 1;
            }
            i += close + 2;
            continue;
        }
        i += 1;
    }
    count
}

fn count_raster_images(pdfimages: &Path, pdf: &Path) -> usize {
    let out = Command::new(pdfimages).args(["-list"]).arg(pdf).output().expect("run pdfimages");
    assert!(out.status.success(), "pdfimages failed");
    let text = String::from_utf8_lossy(&out.stdout);
    text.lines().skip(2).filter(|l| !l.trim().is_empty()).count()
}

fn verify_synctex(synctex: &Path, work: &Path, build_dir: &Path, pdf: &Path, rel_file: &str, expected_line: u32) {
    let source_path = work.join(rel_file);
    let view = Command::new(synctex)
        .args(["view", "-i"])
        .arg(format!("{expected_line}:1:{}", source_path.display()))
        .arg("-o")
        .arg(pdf)
        .arg("-d")
        .arg(build_dir)
        .current_dir(work)
        .output()
        .expect("run synctex view");
    assert!(view.status.success(), "synctex view failed for {rel_file}:{expected_line}");
    let view_out = String::from_utf8_lossy(&view.stdout);
    let page = extract_field(&view_out, "Page:").unwrap_or_else(|| panic!("no Page in synctex view:\n{view_out}"));
    let x = extract_field(&view_out, "x:").unwrap_or_else(|| panic!("no x in synctex view:\n{view_out}"));
    let y = extract_field(&view_out, "y:").unwrap_or_else(|| panic!("no y in synctex view:\n{view_out}"));

    let edit = Command::new(synctex)
        .args(["edit", "-o"])
        .arg(format!("{page}:{x}:{y}:{}", pdf.display()))
        .arg("-d")
        .arg(build_dir)
        .current_dir(work)
        .output()
        .expect("run synctex edit");
    assert!(edit.status.success(), "synctex edit failed for {rel_file}:{expected_line}");
    let edit_out = String::from_utf8_lossy(&edit.stdout);
    let input = extract_field(&edit_out, "Input:").unwrap_or_else(|| panic!("no Input in synctex edit:\n{edit_out}"));
    let line: u32 = extract_field(&edit_out, "Line:")
        .and_then(|s| s.parse().ok())
        .unwrap_or_else(|| panic!("no Line in synctex edit:\n{edit_out}"));

    let canonical_work = fs::canonicalize(work).unwrap();
    let input_path = PathBuf::from(&input);
    let resolved = fs::canonicalize(if input_path.is_absolute() { input_path } else { build_dir.join(input_path) })
        .unwrap_or_else(|e| panic!("could not canonicalize synctex Input {input:?}: {e}"));
    let actual_rel = resolved
        .strip_prefix(&canonical_work)
        .unwrap_or_else(|_| panic!("synctex path {} outside {}", resolved.display(), canonical_work.display()))
        .to_string_lossy()
        .replace('\\', "/");

    assert_eq!(actual_rel, rel_file, "reverse SyncTeX file mismatch");
    assert_eq!(line, expected_line, "reverse SyncTeX line mismatch for {rel_file}");
}

fn extract_field<'a>(text: &'a str, prefix: &str) -> Option<&'a str> {
    text.lines().find_map(|l| l.strip_prefix(prefix).map(str::trim))
}
