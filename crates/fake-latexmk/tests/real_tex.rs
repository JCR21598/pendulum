//! Integration test that compiles every project in `fixtures/test-projects/` with real TeX Live
//! (`latexmk`) and verifies its `expected.json` (PDF text, page count, citations, raster figures,
//! SyncTeX, diagnostics, and timeout/cancel process cleanup). Security projects run in
//! `tests/security.rs` instead.
//!
//! Skips cleanly with a clear message when TeX tools are not installed, unless
//! `PENDULUM_REQUIRE_TEX=1` is set in the environment. Each document prints `VERIFIED
//! <project>/<main>` once checked, so `scripts/tex/verify.mjs` (the CI job) can tell that none was skipped.

use fake_latexmk::diagnostics::{Severity, parse_diagnostics};
use fake_latexmk::projects::{Category, Outcome, TestProject, load_all_projects, mirror_subdirs, stage_project};
use fake_latexmk::runner::{RunOutcome, is_process_group_alive, run_compiler};
use fake_latexmk::tools::{find_tools, tex_required};
use pendulum_core::process::ToolchainSearch;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

struct TexTools {
    latexmk: PathBuf,
    pdftotext: PathBuf,
    pdfinfo: PathBuf,
    pdfimages: PathBuf,
    synctex: PathBuf,
}

/// Programs latexmk starts for the test projects. Checked up front so a missing one is named.
const LATEXMK_PROGRAMS: [&str; 4] = ["pdflatex", "xelatex", "bibtex", "biber"];

fn discover_tex_tools(dirs: &[PathBuf]) -> Result<TexTools, Vec<&'static str>> {
    let direct = ["latexmk", "pdftotext", "pdfinfo", "pdfimages", "synctex"];
    let mut it = find_tools(&[&direct[..], &LATEXMK_PROGRAMS[..]].concat(), dirs)?.into_iter();
    Ok(TexTools {
        latexmk: it.next().unwrap(),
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
    let toolchain = detect(&ToolchainSearch::from_environment());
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
    let status = toolchain.status(&settings);
    eprintln!("{}", serde_json::to_string_pretty(&status).unwrap());
    assert!(status.compatible, "{:?}", status.issues);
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

fn verify_project(project: &TestProject, tools: &TexTools) {
    let exp = &project.expected;
    for main in &exp.mains {
        let work = tempfile::tempdir().unwrap();
        stage_project(project, work.path()).expect("stage project");
        let build_dir = work.path().join("build");
        mirror_subdirs(work.path(), &build_dir).expect("mirror subdirs");

        let args = vec![
            "-norc".to_string(),
            exp.engine.latexmk_flag().to_string(),
            "-synctex=1".to_string(),
            "-interaction=nonstopmode".to_string(),
            "-halt-on-error".to_string(),
            "-file-line-error".to_string(),
            "-outdir=build".to_string(),
            main.clone(),
        ];

        let timeout = Duration::from_millis(exp.timeout_ms.unwrap_or(180_000));
        let outcome = run_compiler(&tools.latexmk, &args, work.path(), timeout, None)
            .unwrap_or_else(|e| panic!("{}/{main}: failed to run latexmk: {e}", exp.name));

        let stem = Path::new(main).file_stem().unwrap().to_str().unwrap();
        let pdf_path = build_dir.join(format!("{stem}.pdf"));

        match exp.outcome {
            Outcome::Blocked => panic!("{}: security projects run in tests/security.rs", exp.name),
            Outcome::Timeout => {
                let RunOutcome::TimedOut { pgid, elapsed, .. } = outcome else {
                    panic!("{}/{main}: expected TimedOut, got {outcome:?}", exp.name);
                };
                assert!(elapsed < timeout + Duration::from_secs(3), "{}/{main}: timeout took {elapsed:?}", exp.name);
                assert_process_group_dead(pgid, &exp.name);
                assert!(!pdf_path.is_file(), "{}/{main}: should not produce PDF on timeout", exp.name);

                // Also verify explicit cancellation kills the real TeX process group cleanly.
                let cancel = Arc::new(AtomicBool::new(false));
                let flag = Arc::clone(&cancel);
                let stopper = thread::spawn(move || {
                    thread::sleep(Duration::from_millis(300));
                    flag.store(true, Ordering::SeqCst);
                });
                let cancelled =
                    run_compiler(&tools.latexmk, &args, work.path(), Duration::from_secs(10), Some(cancel)).unwrap();
                stopper.join().unwrap();
                let RunOutcome::Cancelled { pgid: cancel_pgid, .. } = cancelled else {
                    panic!("{}/{main}: expected Cancelled, got {cancelled:?}", exp.name);
                };
                assert_process_group_dead(cancel_pgid, &exp.name);
            }
            Outcome::Error => {
                let RunOutcome::Exited { code, stdout, .. } = outcome else {
                    panic!("{}/{main}: expected Exited error, got {outcome:?}", exp.name);
                };
                assert_ne!(code, Some(0), "{}/{main}: expected non-zero exit code", exp.name);
                if !exp.expect_pdf {
                    // Note: broken-bib fails on bibtex after pdflatex pass 1, which may leave a partial PDF.
                    if exp.name != "broken-bib" {
                        assert!(!pdf_path.is_file(), "{}/{main}: expected no PDF on error", exp.name);
                    }
                }
                let log = fs::read_to_string(build_dir.join(format!("{stem}.log"))).unwrap_or_default();
                let blg = fs::read_to_string(build_dir.join(format!("{stem}.blg"))).unwrap_or_default();
                let diags = parse_diagnostics(&log, &blg, &stdout, main, Some(work.path()));
                assert!(
                    diags.iter().any(|d| d.severity == Severity::Error),
                    "{}/{main}: expected at least one error diagnostic, got {diags:#?}",
                    exp.name
                );
                for want in &exp.expect_diagnostics {
                    assert!(
                        diags.iter().any(|d| d.severity == want.severity
                            && d.file == want.file
                            && d.line == want.line
                            && d.message.contains(&want.message_contains)),
                        "{}/{main}: missing expected diagnostic {want:?} in {diags:#?}",
                        exp.name
                    );
                }
            }
            Outcome::Success => {
                let RunOutcome::Exited { code, stdout, stderr, .. } = outcome else {
                    panic!("{}/{main}: expected Exited success, got {outcome:?}", exp.name);
                };
                assert_eq!(
                    code,
                    Some(0),
                    "{}/{main}: latexmk failed (code={code:?})\nstdout tail:\n{}\nstderr:\n{}",
                    exp.name,
                    &stdout[stdout.len().saturating_sub(2000)..],
                    stderr
                );
                assert!(pdf_path.is_file(), "{}/{main}: expected PDF at {}", exp.name, pdf_path.display());

                let log = fs::read_to_string(build_dir.join(format!("{stem}.log"))).unwrap_or_default();
                let blg = fs::read_to_string(build_dir.join(format!("{stem}.blg"))).unwrap_or_default();
                let diags = parse_diagnostics(&log, &blg, &stdout, main, Some(work.path()));
                assert!(
                    diags.iter().all(|d| d.severity != Severity::Error),
                    "{}/{main}: unexpected error diagnostics: {diags:#?}",
                    exp.name
                );
                // One missing key in a group prints as `[?, 2]`, which `forbidText` can't catch. LaTeX,
                // natbib and biblatex all log `Warning: Citation ...` or `Warning: Reference ...`.
                if exp.category == Category::Working {
                    let unresolved: Vec<&str> = log
                        .lines()
                        .filter(|l| l.contains("Warning: Citation ") || l.contains("Warning: Reference "))
                        .collect();
                    assert!(unresolved.is_empty(), "{}/{main}: unresolved in the PDF: {unresolved:#?}", exp.name);
                }
                for want in &exp.expect_diagnostics {
                    assert!(
                        diags.iter().any(|d| d.severity == want.severity
                            && d.file == want.file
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
                    verify_synctex(&tools.synctex, work.path(), &build_dir, &pdf_path, &probe.file, probe.line);
                }
            }
        }
        println!("VERIFIED {}/{main}", exp.name);
    }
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

fn assert_process_group_dead(pgid: u32, name: &str) {
    let deadline = Instant::now() + Duration::from_millis(500);
    while is_process_group_alive(pgid) && Instant::now() < deadline {
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!is_process_group_alive(pgid), "{name}: stray process remained in process group {pgid}");
}
