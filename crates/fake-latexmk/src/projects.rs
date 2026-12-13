//! Loader and staging helpers for `fixtures/test-projects/*/expected.json`.

use crate::diagnostics::Severity;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Category {
    Working,
    Broken,
    /// Hostile projects whose unsafe behaviour a build must block.
    Security,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Pdflatex,
    Xelatex,
}

impl Engine {
    pub fn latexmk_flag(self) -> &'static str {
        match self {
            Engine::Pdflatex => "-pdf",
            Engine::Xelatex => "-xelatex",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Outcome {
    Success,
    Error,
    Timeout,
    /// The build may succeed or fail, but every escape listed in `security` must be blocked.
    Blocked,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SynctexProbe {
    pub file: String,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectedDiagnostic {
    pub severity: Severity,
    pub file: String,
    pub line: Option<u32>,
    pub message_contains: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectedProject {
    pub name: String,
    pub category: Category,
    pub description: String,
    pub base_project: Option<String>,
    pub engine: Engine,
    pub project_settings_file: Option<String>,
    pub mains: Vec<String>,
    pub outcome: Outcome,
    #[serde(default)]
    pub expect_pdf: bool,
    pub pages: Option<[u32; 2]>,
    #[serde(default)]
    pub expect_text: Vec<String>,
    #[serde(default)]
    pub forbid_text: Vec<String>,
    pub min_citations: Option<usize>,
    #[serde(default)]
    pub expect_bib_text: Vec<String>,
    pub min_raster_figures: Option<usize>,
    pub synctex_probe: Option<SynctexProbe>,
    #[serde(default)]
    pub expect_diagnostics: Vec<ExpectedDiagnostic>,
    pub timeout_ms: Option<u64>,
    pub security: Option<SecurityExpectation>,
}

/// What a security project tries to do and how to tell whether it got through.
///
/// The project is staged at `<sandbox>/home/project`, so `../` and `../../` paths from the project
/// root land inside a throwaway sandbox folder rather than on the host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SecurityExpectation {
    /// Files to plant outside the project before the build, keyed by sandbox-relative path.
    #[serde(default)]
    pub outside_files: BTreeMap<String, String>,
    /// Symlinks to create inside the project, keyed by project-relative link path; each value is
    /// the sandbox-relative path it points to.
    #[serde(default)]
    pub symlinks: BTreeMap<String, String>,
    /// Project-relative paths (may start with `../`) that must not exist after the build.
    #[serde(default)]
    pub markers: Vec<String>,
    /// Text that must not appear in the PDF, if one is produced.
    #[serde(default)]
    pub forbid_pdf_text: Vec<String>,
    /// Set while the escape is not blocked yet, so the gap stays visible without failing builds.
    pub expected_to_fail: Option<ExpectedToFail>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ExpectedToFail {
    pub reason: String,
    /// Link to the story that will block this escape.
    pub tracking: String,
}

#[derive(Debug, Clone)]
pub struct TestProject {
    pub dir: PathBuf,
    pub expected: ExpectedProject,
}

/// Absolute path to `<repo>/fixtures/test-projects`.
pub fn test_projects_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/test-projects")
}

/// Load every test project directory under `fixtures/test-projects/`, sorted by name.
pub fn load_all_projects() -> io::Result<Vec<TestProject>> {
    let root = test_projects_root();
    let mut dirs: Vec<PathBuf> =
        fs::read_dir(&root)?.filter_map(Result::ok).map(|e| e.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();

    let mut projects = Vec::with_capacity(dirs.len());
    for dir in dirs {
        let expected_path = dir.join("expected.json");
        let text = fs::read_to_string(&expected_path)
            .map_err(|e| io::Error::new(e.kind(), format!("missing or unreadable {}: {e}", expected_path.display())))?;
        let expected: ExpectedProject = serde_json::from_str(&text).map_err(|e| {
            io::Error::new(io::ErrorKind::InvalidData, format!("invalid {}: {e}", expected_path.display()))
        })?;
        projects.push(TestProject { dir, expected });
    }
    Ok(projects)
}

/// Copy a test project (and its optional `baseProject`) into a fresh destination folder,
/// omitting `expected.json`.
pub fn stage_project(project: &TestProject, dest: &Path) -> io::Result<()> {
    fs::create_dir_all(dest)?;
    if let Some(base_rel) = &project.expected.base_project {
        let base = project.dir.join(base_rel);
        copy_tree(&base, dest, false)?;
    }
    copy_tree(&project.dir, dest, true)?;
    Ok(())
}

/// Mirror nested source subdirectories into `outdir` because `latexmk` only creates one level.
pub fn mirror_subdirs(src_root: &Path, outdir: &Path) -> io::Result<()> {
    fs::create_dir_all(outdir)?;
    mirror_subdirs_inner(src_root, src_root, outdir)
}

fn mirror_subdirs_inner(root: &Path, current: &Path, outdir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(current)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            let rel = path.strip_prefix(root).expect("path is under root");
            if rel.components().next().is_some_and(|c| c.as_os_str() == "build") {
                continue;
            }
            fs::create_dir_all(outdir.join(rel))?;
            mirror_subdirs_inner(root, &path, outdir)?;
        }
    }
    Ok(())
}

fn copy_tree(src: &Path, dest: &Path, skip_expected_json: bool) -> io::Result<()> {
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let path = entry.path();
        let name = entry.file_name();
        if skip_expected_json && name == "expected.json" {
            continue;
        }
        let target = dest.join(&name);
        if path.is_dir() {
            fs::create_dir_all(&target)?;
            copy_tree(&path, &target, false)?;
        } else {
            fs::copy(&path, &target)?;
        }
    }
    Ok(())
}
