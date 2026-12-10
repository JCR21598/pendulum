//! Process policy. The core starts external programs only through this module:
//!
//! - the program and its exact argument list must be on [`ALLOWLIST`];
//! - the executable is looked up by name in known absolute folders, never taken as a path;
//! - it runs without a shell, with a cleared environment (`shell_escape=f` set), no stdin,
//!   capped output and a timeout that kills its whole process group.
//!
//! No command in the contract lets the UI name a program or pass arguments.

use crate::contract::{ToolStatus, ToolchainStatus};
use crate::error::{CoreError, ErrorCode};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Program {
    Latexmk,
}

impl Program {
    pub fn name(self) -> &'static str {
        match self {
            Program::Latexmk => "latexmk",
        }
    }

    fn file_names(self) -> &'static [&'static str] {
        match self {
            Program::Latexmk if cfg!(windows) => &["latexmk.exe"],
            Program::Latexmk => &["latexmk"],
        }
    }
}

/// Every invocation the core may make: a program and the exact argument lists it may receive.
///
/// `-norc` comes first: latexmk runs the Perl in system, user and working-folder rc files
/// (`.latexmkrc`) before it handles `-v`, and `shell_escape=f` doesn't cover that code.
pub const ALLOWLIST: &[(Program, &[&[&str]])] = &[(Program::Latexmk, &[&["-norc", "-v"]])];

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
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self { dirs, timeout: Duration::from_secs(5) }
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

/// Find an allowlisted program in absolute folders only.
pub fn find_program(program: Program, dirs: &[PathBuf]) -> Option<PathBuf> {
    dirs.iter()
        .filter(|d| d.is_absolute())
        .flat_map(|d| program.file_names().iter().map(move |f| d.join(f)))
        .find(|p| is_executable(p))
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
    let failed = |why: String| CoreError::new(ErrorCode::ProcessFailed, why);
    let name = invocation.program.name();
    let exe = find_program(invocation.program, &search.dirs).ok_or_else(|| failed(format!("{name} was not found")))?;

    let mut cmd = Command::new(&exe);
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
    let rest = output.split("Version ").nth(1)?;
    rest.split_whitespace().next().map(str::to_string)
}

/// Report whether latexmk is installed and which version it reports.
pub fn detect_toolchain(search: &ToolchainSearch) -> ToolchainStatus {
    let invocation = authorize("latexmk", &["-norc", "-v"]).expect("latexmk -norc -v is on the allowlist");
    let found = find_program(invocation.program, &search.dirs).is_some();
    let version = if found { run(&invocation, search).ok().and_then(|out| parse_latexmk_version(&out)) } else { None };
    ToolchainStatus { latexmk: ToolStatus { found, version } }
}
