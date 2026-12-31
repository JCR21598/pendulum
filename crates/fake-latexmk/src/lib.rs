//! Test-only fake `latexmk` compiler and test-project verification helpers.
//!
//! This crate is never a runtime dependency of `pendulum-core` or `pendulum-desktop`, so it is
//! excluded from release builds.

pub mod projects;
pub mod runner;
pub mod scenario;
pub mod tools;
pub mod typeset;

use scenario::FakeScenario;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// A staged `latexmk` (or `latexmk.exe`) test binary in its own temporary directory, paired with
/// a `fake-latexmk.json` scenario file.
pub struct FakeLatexmk {
    dir: TempDir,
    exe_path: PathBuf,
}

impl FakeLatexmk {
    /// Stage `fake-latexmk` as `latexmk` (or `latexmk.exe` on Windows) in a fresh temporary folder.
    ///
    /// Pass `env!("CARGO_BIN_EXE_fake-latexmk")` from integration tests in this crate, or call
    /// [`Self::stage`] to resolve the binary automatically from the Cargo target directory.
    pub fn stage_from(source_bin: &Path, scenario: &FakeScenario) -> io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let bin_name = if cfg!(windows) { "latexmk.exe" } else { "latexmk" };
        let exe_path = dir.path().join(bin_name);
        stage_executable(source_bin, &exe_path)?;
        let staged = Self { dir, exe_path };
        staged.update_scenario(scenario)?;
        Ok(staged)
    }

    /// Stage `fake-latexmk` by locating the built `fake-latexmk` binary next to the running test
    /// executable (works across workspace integration tests).
    pub fn stage(scenario: &FakeScenario) -> io::Result<Self> {
        let bin = find_fake_binary()?;
        Self::stage_from(&bin, scenario)
    }

    /// Stage a whole TeX installation around the fake `latexmk`, enough for the app to find and use it.
    pub fn stage_installation_from(source_bin: &Path, scenario: &FakeScenario) -> io::Result<Self> {
        let staged = Self::stage_from(source_bin, scenario)?;
        for name in ["pdflatex", "xelatex", "lualatex", "kpsewhich"] {
            let name = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            stage_executable(source_bin, &staged.dir.path().join(name))?;
        }
        Ok(staged)
    }

    /// Replace the staged scenario JSON without re-copying the binary.
    pub fn update_scenario(&self, scenario: &FakeScenario) -> io::Result<()> {
        let json = serde_json::to_string_pretty(scenario).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        fs::write(self.dir.path().join("fake-latexmk.json"), json)
    }

    /// Directory containing the staged `latexmk` executable (ready for `ToolchainSearch::new`).
    pub fn bin_dir(&self) -> PathBuf {
        self.dir.path().to_path_buf()
    }

    /// Full path to the staged `latexmk` executable.
    pub fn exe_path(&self) -> &Path {
        &self.exe_path
    }
}

fn find_fake_binary() -> io::Result<PathBuf> {
    if let Ok(path) = std::env::var("CARGO_BIN_EXE_fake-latexmk") {
        let p = PathBuf::from(path);
        if p.is_file() {
            return Ok(p);
        }
    }
    let bin_name = if cfg!(windows) { "fake-latexmk.exe" } else { "fake-latexmk" };
    let current = std::env::current_exe()?;
    // Cargo places test binaries in `target/<profile>/deps/<test>`, and workspace binaries in `target/<profile>/<bin>`.
    for ancestor in current.ancestors().skip(1).take(3) {
        let candidate = ancestor.join(bin_name);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    Err(io::Error::new(io::ErrorKind::NotFound, format!("could not locate {bin_name} near {}", current.display())))
}

/// Every staged `latexmk` is a symlink to the one built binary, so a test deleting its folder never
/// removes a name of the file other tests are launching.
///
/// Don't hard-link here. macOS checks an executable by path before letting it run. Hard links share
/// one file, so it can check a launch under another test's path, and it kills or freezes the launch
/// if that path was just deleted. Copies avoid that, but each new copy waits in line for its own
/// check, which makes launches several times slower.
#[cfg(unix)]
fn stage_executable(source_bin: &Path, exe_path: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(std::path::absolute(source_bin)?, exe_path)
}

/// Windows only lets privileged users create symlinks, so hard-link there, or copy across drives.
#[cfg(not(unix))]
fn stage_executable(source_bin: &Path, exe_path: &Path) -> io::Result<()> {
    fs::hard_link(source_bin, exe_path).or_else(|_| fs::copy(source_bin, exe_path).map(drop))
}
