//! Configurable scenarios and saved TeX Live logs for [`crate::FakeLatexmk`].

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

pub const LOG_TYPO_COMMAND: &str = include_str!("../fixtures/typo-command.log");
pub const LOG_MISSING_PACKAGE: &str = include_str!("../fixtures/missing-package.log");
pub const LOG_MISSING_FIGURE: &str = include_str!("../fixtures/missing-figure.log");
pub const LOG_BAD_REFERENCE: &str = include_str!("../fixtures/bad-reference.log");
pub const BLG_BROKEN_BIB: &str = include_str!("../fixtures/broken-bib.blg");
pub const STDOUT_BROKEN_BIB: &str = include_str!("../fixtures/broken-bib.stdout.txt");

/// Minimal valid PDF payload used by fake-compiler success/warning scenarios.
pub const MINIMAL_FAKE_PDF: &str = "%PDF-1.4\n1 0 obj<<>>endobj\ntrailer<<>>\n%%EOF\n";

/// A PDF with one empty page and `text` in a comment. Viewers can open it.
pub fn fake_pdf(text: &str) -> String {
    let mut pdf = String::from("%PDF-1.4\n");
    for line in text.lines() {
        pdf += &format!("%{line}\n");
    }
    let objects = [
        "<</Type/Catalog/Pages 2 0 R>>",
        "<</Type/Pages/Kids[3 0 R]/Count 1>>",
        "<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>",
    ];
    let mut table = String::from("xref\n0 4\n0000000000 65535 f \n");
    for (i, object) in objects.iter().enumerate() {
        table += &format!("{:010} 00000 n \n", pdf.len());
        pdf += &format!("{} 0 obj{object}endobj\n", i + 1);
    }
    let start = pdf.len();
    pdf + &table + &format!("trailer<</Size 4/Root 1 0 R>>\nstartxref\n{start}\n%%EOF\n")
}

/// Configuration read from `fake-latexmk.json` next to the staged `latexmk` binary.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FakeScenario {
    /// Version printed when invoked with `-v` (e.g. `latexmk -norc -v`). Without one that is a build too.
    pub version: Option<String>,
    /// Delay in milliseconds before writing outputs and exiting.
    #[serde(default)]
    pub delay_ms: u64,
    /// Process exit code (0 for success, non-zero for failure).
    #[serde(default)]
    pub exit_code: i32,
    /// Text written to stdout.
    #[serde(default)]
    pub stdout: String,
    /// Text written to stderr.
    #[serde(default)]
    pub stderr: String,
    /// Files written into `-outdir` (or cwd if `-outdir` is absent).
    #[serde(default)]
    pub output_files: BTreeMap<String, String>,
    /// Hang forever (optionally spawning a child process whose PID is written to `pid_file`).
    #[serde(default)]
    pub hang: bool,
    /// Path, from the output folder unless it is absolute, where a hanging child process writes its PID
    /// so tests can assert it was killed.
    pub pid_file: Option<String>,
    /// Before anything else, wait until this file is there (relative to the folder it runs in, which is
    /// the project's), so a test decides how long a build takes.
    #[serde(default)]
    pub wait_for: Option<String>,
    /// Make the PDF and its SyncTeX data out of the main file's text, so a test can tell what was built.
    #[serde(default)]
    pub pdf_from_main: bool,
    /// Typeset the document instead: see [`crate::typeset`].
    #[serde(default)]
    pub typesets: bool,
    /// Fail while this file is in the output folder, blaming the `.aux` file in there.
    #[serde(default)]
    pub fails_with: Option<String>,
    /// Print this many KiB to each stream.
    #[serde(default)]
    pub chatter_kib: usize,
    /// Path where invocations are appended as JSON lines for assertions.
    pub record_file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RecordedInvocation {
    pub args: Vec<String>,
    pub cwd: Option<String>,
    pub shell_escape: Option<String>,
}

impl FakeScenario {
    pub fn version_only(version: impl Into<String>) -> Self {
        Self { version: Some(version.into()), ..Self::default() }
    }

    pub fn success() -> Self {
        let mut s = Self::version_only("4.87-fake");
        s.stdout = "Latexmk: All targets (build/main.pdf) are up-to-date\n".to_string();
        s.output_files.insert(
            "main.log".to_string(),
            "This is pdfTeX (fake)\nOutput written on build/main.pdf (1 page).\n".to_string(),
        );
        s.output_files.insert("main.pdf".to_string(), MINIMAL_FAKE_PDF.to_string());
        s
    }

    /// A document that builds into a PDF with the main file's text in it.
    pub fn document() -> Self {
        Self { pdf_from_main: true, ..Self::version_only("4.87-fake") }
    }

    pub fn typo_command() -> Self {
        let mut s = Self::version_only("4.87-fake");
        s.exit_code = 12;
        s.stdout = LOG_TYPO_COMMAND.to_string();
        s.output_files.insert("main.log".to_string(), LOG_TYPO_COMMAND.to_string());
        s
    }

    pub fn missing_package() -> Self {
        let mut s = Self::version_only("4.87-fake");
        s.exit_code = 12;
        s.stdout = LOG_MISSING_PACKAGE.to_string();
        s.output_files.insert("main.log".to_string(), LOG_MISSING_PACKAGE.to_string());
        s
    }

    pub fn missing_figure() -> Self {
        let mut s = Self::version_only("4.87-fake");
        s.exit_code = 12;
        s.stdout = LOG_MISSING_FIGURE.to_string();
        s.output_files.insert("main.log".to_string(), LOG_MISSING_FIGURE.to_string());
        s
    }

    pub fn bad_reference() -> Self {
        let mut s = Self::version_only("4.87-fake");
        s.exit_code = 0;
        s.stdout = LOG_BAD_REFERENCE.to_string();
        s.output_files.insert("main.log".to_string(), LOG_BAD_REFERENCE.to_string());
        s.output_files.insert("main.pdf".to_string(), MINIMAL_FAKE_PDF.to_string());
        s
    }

    pub fn broken_bib() -> Self {
        let mut s = Self::version_only("4.87-fake");
        s.exit_code = 12;
        s.stdout = STDOUT_BROKEN_BIB.to_string();
        s.output_files.insert("main.blg".to_string(), BLG_BROKEN_BIB.to_string());
        s
    }

    pub fn never_ends(pid_file: &Path) -> Self {
        let mut s = Self::version_only("4.87-fake");
        s.hang = true;
        s.pid_file = Some(pid_file.display().to_string());
        s
    }

    pub fn with_delay_ms(mut self, delay_ms: u64) -> Self {
        self.delay_ms = delay_ms;
        self
    }

    pub fn with_exit_code(mut self, exit_code: i32) -> Self {
        self.exit_code = exit_code;
        self
    }

    pub fn with_record_file(mut self, path: &Path) -> Self {
        self.record_file = Some(path.display().to_string());
        self
    }

    pub fn with_output_file(mut self, rel: impl Into<String>, content: impl Into<String>) -> Self {
        self.output_files.insert(rel.into(), content.into());
        self
    }
}
