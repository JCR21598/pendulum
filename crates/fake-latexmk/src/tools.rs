//! Locate TeX and Poppler executables for the real-TeX test suites.

use std::fs;
use std::path::{Path, PathBuf};

/// Find `name` (with `.exe` on Windows) as an executable file in the first absolute folder of
/// `dirs` that has it.
pub fn find_tool(name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let file_name = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    dirs.iter().filter(|d| d.is_absolute()).map(|d| d.join(&file_name)).find(|p| is_executable(p))
}

/// Find every tool in `names`, in order, or return the names that are missing.
pub fn find_tools(names: &[&'static str], dirs: &[PathBuf]) -> Result<Vec<PathBuf>, Vec<&'static str>> {
    let mut missing = Vec::new();
    let mut found = Vec::new();
    for &name in names {
        match find_tool(name, dirs) {
            Some(path) => found.push(path),
            None => missing.push(name),
        }
    }
    if missing.is_empty() { Ok(found) } else { Err(missing) }
}

/// Whether `PENDULUM_REQUIRE_TEX=1` asks real-TeX tests to fail instead of skipping.
pub fn tex_required() -> bool {
    std::env::var("PENDULUM_REQUIRE_TEX").as_deref() == Ok("1")
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}
