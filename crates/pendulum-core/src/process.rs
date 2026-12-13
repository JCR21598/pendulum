//! Process policy. The core starts external programs only through this module:
//!
//! - the program and its exact argument list must be on [`ALLOWLIST`];
//! - the executable is looked up by name in known absolute folders, never taken as a path;
//! - it runs without a shell, with a cleared environment (`shell_escape=f` set), no stdin,
//!   capped output and a timeout that kills its whole process group.
//!
//! No command in the contract lets the UI name a program or pass arguments.

use crate::error::{CoreError, ErrorCode};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use ts_rs::TS;

/// The TeX programs the core knows how to find and run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Program {
    Latexmk,
    Pdflatex,
    Xelatex,
    Lualatex,
    Bibtex,
    Biber,
    Synctex,
}

impl Program {
    pub const ALL: [Program; 7] = [
        Program::Latexmk,
        Program::Pdflatex,
        Program::Xelatex,
        Program::Lualatex,
        Program::Bibtex,
        Program::Biber,
        Program::Synctex,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Program::Latexmk => "latexmk",
            Program::Pdflatex => "pdflatex",
            Program::Xelatex => "xelatex",
            Program::Lualatex => "lualatex",
            Program::Bibtex => "bibtex",
            Program::Biber => "biber",
            Program::Synctex => "synctex",
        }
    }

    /// The file name to look for: `<name>.exe` on Windows (TeX Live and MiKTeX both ship `.exe`
    /// launchers), the bare name elsewhere.
    pub fn file_name(self) -> String {
        if cfg!(windows) { format!("{}.exe", self.name()) } else { self.name().to_string() }
    }

    /// The arguments that make the program print its version and exit without reading a document.
    pub fn version_args(self) -> &'static [&'static str] {
        match self {
            Program::Latexmk => &["-norc", "-v"],
            Program::Synctex => &["version"],
            _ => &["--version"],
        }
    }
}

/// Every invocation the core may make: a program and the exact argument lists it may receive.
///
/// `-norc` comes first: latexmk runs the Perl in system, user and working-folder rc files
/// (`.latexmkrc`) before it handles `-v`, and `shell_escape=f` doesn't cover that code. The other
/// programs only print their version: none of these argument lists names a document.
pub const ALLOWLIST: &[(Program, &[&[&str]])] = &[
    (Program::Latexmk, &[&["-norc", "-v"]]),
    (Program::Pdflatex, &[&["--version"]]),
    (Program::Xelatex, &[&["--version"]]),
    (Program::Lualatex, &[&["--version"]]),
    (Program::Bibtex, &[&["--version"]]),
    (Program::Biber, &[&["--version"]]),
    (Program::Synctex, &[&["version"]]),
];

/// Environment variables passed through to child processes. Everything else is cleared.
const PASSTHROUGH_ENV: &[&str] = &["HOME", "USERPROFILE", "SystemRoot", "TEMP", "TMP", "TMPDIR", "LANG", "LC_ALL"];

/// Largest stdout the core keeps from a child process.
const MAX_OUTPUT_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Invocation {
    pub program: Program,
    pub args: Vec<String>,
}

/// Check a program name and argument list against [`ALLOWLIST`].
pub fn authorize(program: &str, args: &[&str]) -> Result<Invocation, CoreError> {
    let rejected = |why: &str| CoreError::new(ErrorCode::ProcessRejected, why.to_string());
    let (program, allowed) = ALLOWLIST
        .iter()
        .find(|(p, _)| p.name() == program)
        .ok_or_else(|| rejected("program is not on the allowlist"))?;
    if !allowed.contains(&args) {
        return Err(rejected("arguments are not on the allowlist"));
    }
    Ok(Invocation { program: *program, args: args.iter().map(|a| a.to_string()).collect() })
}

/// Where the core looks for tools, and how long it lets them run.
#[derive(Debug, Clone)]
pub struct ToolchainSearch {
    pub dirs: Vec<PathBuf>,
    pub timeout: Duration,
}

impl ToolchainSearch {
    /// The timeout allows for Biber, a packed Perl program that unpacks itself on its first run.
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self { dirs, timeout: Duration::from_secs(20) }
    }

    /// `PATH` plus the usual TeX install folders. Desktop apps on macOS don't get the login shell's
    /// `PATH`, so the TeX folders are listed explicitly.
    pub fn from_environment() -> Self {
        let mut dirs: Vec<PathBuf> =
            std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        if cfg!(target_os = "macos") {
            dirs.extend(["/Library/TeX/texbin", "/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        }
        if cfg!(unix) {
            dirs.extend(texlive_bin_dirs(Path::new("/usr/local/texlive")));
            dirs.extend(["/usr/bin", "/usr/local/bin"].map(PathBuf::from));
        }
        if cfg!(windows) {
            dirs.extend(texlive_bin_dirs(Path::new("C:\\texlive")));
            dirs.extend(miktex_bin_dirs());
        }
        dirs.retain(|d| d.is_absolute());
        let mut seen = std::collections::HashSet::new();
        dirs.retain(|d| seen.insert(d.clone()));
        Self::new(dirs)
    }
}

/// `<root>/<year>/bin/<platform>` folders of TeX Live installs.
fn texlive_bin_dirs(root: &Path) -> Vec<PathBuf> {
    let Ok(years) = std::fs::read_dir(root) else { return vec![] };
    let mut dirs: Vec<PathBuf> = years
        .flatten()
        .filter_map(|year| std::fs::read_dir(year.path().join("bin")).ok())
        .flat_map(|platforms| platforms.flatten().map(|p| p.path()))
        .collect();
    dirs.sort();
    dirs.reverse(); // newest year first
    dirs
}

/// MiKTeX's `bin` folders: the per-user install, then the all-users one.
fn miktex_bin_dirs() -> Vec<PathBuf> {
    let mut roots = Vec::new();
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        roots.push(PathBuf::from(local).join("Programs").join("MiKTeX"));
    }
    for key in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(programs) = std::env::var_os(key) {
            roots.push(PathBuf::from(programs).join("MiKTeX"));
        }
    }
    roots.into_iter().flat_map(|root| [root.join("miktex/bin/x64"), root.join("miktex/bin")]).collect()
}

/// Find an allowlisted program in absolute folders only.
pub fn find_program(program: Program, dirs: &[PathBuf]) -> Option<PathBuf> {
    let file_name = program.file_name();
    dirs.iter().filter(|d| d.is_absolute()).map(|d| d.join(&file_name)).find(|p| is_executable(p))
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.is_file() && meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    meta.is_file()
}

/// Run an authorized invocation and return its stdout.
pub fn run(invocation: &Invocation, search: &ToolchainSearch) -> Result<String, CoreError> {
    let name = invocation.program.name();
    let exe = find_program(invocation.program, &search.dirs)
        .ok_or_else(|| CoreError::new(ErrorCode::ProcessFailed, format!("{name} was not found")))?;
    run_at(&exe, invocation, search)
}

/// Run an authorized invocation with the executable at `exe`, which must be what
/// [`find_program`] found for it. The path and arguments go to the OS as separate values, never
/// through a shell, so spaces and non-ASCII characters in them need no quoting.
pub fn run_at(exe: &Path, invocation: &Invocation, search: &ToolchainSearch) -> Result<String, CoreError> {
    let failed = |why: String| CoreError::new(ErrorCode::ProcessFailed, why);
    let name = invocation.program.name();
    let file_name = invocation.program.file_name();
    if !exe.is_absolute() || exe.file_name().and_then(|n| n.to_str()) != Some(file_name.as_str()) {
        return Err(CoreError::new(ErrorCode::ProcessRejected, format!("{} is not {name}", exe.display())));
    }

    let mut cmd = Command::new(exe);
    cmd.args(&invocation.args).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    if let Ok(path) = std::env::join_paths(&search.dirs) {
        cmd.env("PATH", path);
    }
    for key in PASSTHROUGH_ENV {
        if let Some(value) = std::env::var_os(key) {
            cmd.env(key, value);
        }
    }
    // Untrusted projects must never run shell commands from TeX (\write18).
    cmd.env("shell_escape", "f");
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut child = cmd.spawn().map_err(|_| failed(format!("{name} could not be started")))?;
    let stdout = child.stdout.take().expect("stdout is piped");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.take(MAX_OUTPUT_BYTES).read_to_end(&mut out);
        let _ = tx.send(out);
    });

    let deadline = Instant::now() + search.timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                kill_tree(&mut child);
                return Err(failed(format!("{name} timed out")));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => {
                kill_tree(&mut child);
                return Err(failed(format!("{name} could not be waited on")));
            }
        }
    };
    // Grandchildren may still hold stdout open; don't wait on them past the deadline.
    let remaining = deadline.saturating_duration_since(Instant::now()).max(Duration::from_millis(100));
    let out = rx.recv_timeout(remaining).unwrap_or_default();
    if !status.success() {
        return Err(failed(format!("{name} exited with {status}")));
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

fn kill_tree(child: &mut std::process::Child) {
    #[cfg(unix)]
    {
        // The child leads its own process group (see `process_group(0)`), so this reaches its children.
        if let Ok(pid) = i32::try_from(child.id()) {
            // SAFETY: killpg only sends a signal; the group id comes from a child we spawned.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
    }
    // Windows: Job Objects are needed for whole-tree kill; tracked for the compile story.
    let _ = child.kill();
    let _ = child.wait();
}

/// Extract the version from `latexmk -norc -v` output (`... Version 4.86a`).
pub fn parse_latexmk_version(output: &str) -> Option<String> {
    parse_version(output)
}

/// Extract a version from a program's version banner: the word after "version" when the first
/// line has one (`biber version: 2.22`, `This is LuaHBTeX, Version 1.24.0 (...)`), otherwise the
/// word after the program name (`pdfTeX 3.141592653-2.6-1.40.29 (TeX Live 2026)`).
pub fn parse_version(output: &str) -> Option<String> {
    let line = output.lines().map(str::trim).find(|l| !l.is_empty())?;
    let lower = line.to_ascii_lowercase();
    let word = match lower.find("version") {
        Some(at) => line[at + "version".len()..].trim_start_matches([':', ' ']).split_whitespace().next(),
        None => line.split_whitespace().nth(1),
    }?;
    let word = word.trim_end_matches([',', ';']);
    (!word.is_empty() && word.chars().any(|c| c.is_ascii_digit())).then(|| word.to_string())
}
