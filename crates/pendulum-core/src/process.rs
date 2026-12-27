//! Process policy. The core starts external programs only through this module:
//!
//! - the program and its exact argument list must be on [`ALLOWLIST`];
//! - the executable is looked up by name in known absolute folders, never taken as a path;
//! - it runs without a shell, with a cleared environment (`shell_escape=f` set), no stdin,
//!   capped output and a timeout that ends it and everything it started.
//!
//! Builds are one exception to the fixed arguments: [`crate::build`] makes up latexmk's, and runs
//! it inside [`crate::sandbox`]. The programs run here only print versions or folder names and never
//! read a project, so they run outside it.
//!
//! Installing TeX Live is the other exception ([`run_setup`]): its programs come with a checksum the app
//! knows, and [`crate::managed`] makes up their arguments.
//!
//! No command in the contract lets the UI name a program or pass arguments.

use crate::error::{CoreError, ErrorCode};
#[cfg(unix)]
use crate::sandbox::unix::Watchdog;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::Read;
#[cfg(windows)]
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use ts_rs::TS;
#[cfg(windows)]
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;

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

/// Environment variables passed through to child processes. Everything else is cleared. TeX Live's
/// script launcher on Windows, which starts latexmk, fails without `windir`.
const PASSTHROUGH_ENV: &[&str] =
    &["HOME", "USERPROFILE", "SystemRoot", "windir", "TEMP", "TMP", "TMPDIR", "LANG", "LC_ALL"];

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

/// Tells work under way to stop. Clones share the signal, which can't be taken back.
#[derive(Debug, Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// The signal itself, as builds take it.
    pub fn flag(&self) -> &AtomicBool {
        &self.0
    }

    /// Whether these are clones of each other.
    pub(crate) fn same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// Where the core looks for tools, how long it lets them run, and what stops them before that.
#[derive(Debug, Clone)]
pub struct ToolchainSearch {
    pub dirs: Vec<PathBuf>,
    pub timeout: Duration,
    pub cancel: CancelToken,
}

impl ToolchainSearch {
    /// The timeout allows for Biber, a packed Perl program that unpacks itself on its first run.
    pub fn new(dirs: Vec<PathBuf>) -> Self {
        Self { dirs, timeout: Duration::from_secs(20), cancel: CancelToken::default() }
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
    let name = invocation.program.name();
    let file_name = invocation.program.file_name();
    if !exe.is_absolute() || exe.file_name().and_then(|n| n.to_str()) != Some(file_name.as_str()) {
        return Err(CoreError::new(ErrorCode::ProcessRejected, format!("{} is not {name}", exe.display())));
    }

    let args: Vec<&str> = invocation.args.iter().map(String::as_str).collect();
    run_program(exe, name, &args, &[], search)
}

/// Have Biber unpack itself into `dir`, which it does before it prints its version.
#[cfg(windows)]
pub(crate) fn print_version_unpacking_to(biber: &Path, dir: &Path) -> Result<String, CoreError> {
    // Not cancelled with the project it was needed for: every project uses the result, which is made
    // only once, and stopping halfway would count as Biber not working.
    let search = ToolchainSearch { timeout: Duration::from_secs(120), ..ToolchainSearch::new(Vec::new()) };
    run_program(biber, "biber", &["--version"], &[("PAR_GLOBAL_TMPDIR", dir)], &search)
}

/// Where a TeX installation keeps its packages, fonts and settings.
#[derive(Debug, Default)]
pub(crate) struct TexmfTrees {
    /// Folders of the installation itself.
    pub shared: Vec<PathBuf>,
    /// The user's own packages (`TEXMFHOME`), which need not exist.
    pub home: Option<PathBuf>,
}

/// Ask `kpsewhich`, from the first of `bins` that has it, for the folders TeX reads.
pub(crate) fn texmf_trees(bins: &[PathBuf], search: &ToolchainSearch) -> Result<TexmfTrees, CoreError> {
    let file_name = if cfg!(windows) { "kpsewhich.exe" } else { "kpsewhich" };
    let exe = bins.iter().map(|d| d.join(file_name)).find(|p| is_executable(p)).ok_or_else(|| {
        CoreError::new(
            ErrorCode::ProcessFailed,
            "kpsewhich, which says where LaTeX packages are, isn't in the TeX installation",
        )
    })?;
    // The answer is a search path: names it doesn't know come back as they were asked.
    let expand = |variables: &str| -> Result<Vec<PathBuf>, CoreError> {
        let out = run_program(&exe, "kpsewhich", &[&format!("--expand-braces={variables}")], &[], search)?;
        let dirs = std::env::split_paths(out.trim()).map(|p| match p.to_str().and_then(|p| p.strip_prefix("!!")) {
            Some(rest) => PathBuf::from(rest),
            None => p,
        });
        Ok(dirs.filter(|p| p.is_absolute()).collect())
    };
    let separator = if cfg!(windows) { ";" } else { ":" };
    let shared = ["TEXMFROOT", "TEXMFDIST", "TEXMFLOCAL", "TEXMFSYSVAR", "TEXMFSYSCONFIG", "TEXMFDEBIAN"]
        .map(|v| format!("${v}"))
        .join(separator);
    Ok(TexmfTrees { shared: expand(&shared)?, home: expand("$TEXMFHOME")?.into_iter().next() })
}

/// Run one of TeX Live's own setup programs, outside the sandbox: [`crate::managed`] checked that it is
/// the one it expects, and it sees no project. Its environment is exactly `env`. `heard` gets each line it
/// prints. It ends when it is cancelled, when it takes longer than `limit`, and with the app, however that ends.
pub(crate) fn run_setup(
    exe: &Path,
    args: &[OsString],
    env: &[(OsString, OsString)],
    cwd: &Path,
    limit: Duration,
    cancel: &CancelToken,
    heard: &mut dyn FnMut(&str),
) -> Result<(), CoreError> {
    let failed = |why: String| CoreError::new(ErrorCode::ProcessFailed, why);
    let not_started = |e: std::io::Error| failed(format!("TeX Live's setup could not be started ({e})"));
    let (out, out_end) = std::io::pipe().map_err(not_started)?;
    let mut cmd = Command::new(exe);
    cmd.args(args).env_clear().envs(env.iter().map(|(key, value)| (key, value))).current_dir(cwd);
    cmd.stdin(Stdio::null()).stderr(out_end.try_clone().map_err(not_started)?).stdout(out_end);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, CREATE_NO_WINDOW);
    let mut tree = Tree::spawn_guarded(&mut cmd).map_err(not_started)?;
    drop(cmd); // and with it this side's copies of the pipe's end
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut lines = std::io::BufReader::new(out);
        let mut line = Vec::new();
        while std::io::BufRead::read_until(&mut lines, b'\n', &mut line).is_ok_and(|n| n > 0) {
            if tx.send(String::from_utf8_lossy(&line).trim_end().to_string()).is_err() {
                return;
            }
            line.clear();
        }
    });
    let started = Instant::now();
    let status = loop {
        if cancel.is_cancelled() {
            tree.kill();
            return Err(failed("TeX Live's setup was stopped".into()));
        }
        if started.elapsed() > limit {
            tree.kill();
            return Err(failed("TeX Live's setup took too long".into()));
        }
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => heard(&line),
            Err(mpsc::RecvTimeoutError::Timeout | mpsc::RecvTimeoutError::Disconnected) => {
                match tree.child.try_wait() {
                    Ok(Some(status)) => break status,
                    Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                    Err(_) => {
                        tree.kill();
                        return Err(failed("TeX Live's setup could not be waited on".into()));
                    }
                }
            }
        }
    };
    tree.kill(); // what it may have left running
    rx.try_iter().for_each(|line| heard(&line));
    if status.success() { Ok(()) } else { Err(failed(format!("TeX Live's setup ended with {status}"))) }
}

/// Start `exe` outside the sandbox with a cleared environment apart from `env`, and return its stdout.
fn run_program(
    exe: &Path,
    name: &str,
    args: &[&str],
    env: &[(&str, &Path)],
    search: &ToolchainSearch,
) -> Result<String, CoreError> {
    let failed = |why: String| CoreError::new(ErrorCode::ProcessFailed, why);
    let cancelled = || failed(format!("{name} was stopped"));
    if search.cancel.is_cancelled() {
        return Err(cancelled());
    }
    let mut cmd = Command::new(exe);
    cmd.args(args).env_clear().stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    // Not wherever the app was started: Windows locks the folder a program runs in until it ends.
    if let Some(dir) = exe.parent() {
        cmd.current_dir(dir);
    }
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
    cmd.envs(env.iter().copied());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let mut tree = Tree::spawn(&mut cmd).map_err(|_| failed(format!("{name} could not be started")))?;
    let stdout = tree.child.stdout.take().expect("stdout is piped");
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut out = Vec::new();
        let _ = stdout.take(MAX_OUTPUT_BYTES).read_to_end(&mut out);
        let _ = tx.send(out);
    });

    let deadline = Instant::now() + search.timeout;
    let status = loop {
        match tree.child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if search.cancel.is_cancelled() => {
                tree.kill();
                return Err(cancelled());
            }
            Ok(None) if Instant::now() >= deadline => {
                tree.kill();
                return Err(failed(format!("{name} timed out")));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(10)),
            Err(_) => {
                tree.kill();
                return Err(failed(format!("{name} could not be waited on")));
            }
        }
    };
    // Grandchildren may still hold stdout open; don't wait on them past the deadline.
    let deadline = deadline.max(Instant::now() + Duration::from_millis(100));
    let out = loop {
        match rx.recv_timeout(Duration::from_millis(10)) {
            Ok(out) => break out,
            Err(mpsc::RecvTimeoutError::Timeout) if search.cancel.is_cancelled() => {
                tree.kill();
                return Err(cancelled());
            }
            Err(mpsc::RecvTimeoutError::Timeout) if Instant::now() < deadline => {}
            Err(_) => break Vec::new(),
        }
    };
    if !status.success() {
        return Err(failed(format!("{name} exited with {status}")));
    }
    Ok(String::from_utf8_lossy(&out).into_owned())
}

/// A program and everything it started: TeX Live's latexmk, for one, is a launcher for Perl.
struct Tree {
    child: Child,
    /// Leads the process group, and ends it with the app. Without one, `child` leads it.
    #[cfg(unix)]
    watchdog: Option<Watchdog>,
    /// Holds the processes. Closing it ends any that are left. Without one, only `child` can be ended.
    #[cfg(windows)]
    job: Option<OwnedHandle>,
}

impl Tree {
    /// Start `cmd`, which on Unix must lead a process group of its own.
    fn spawn(cmd: &mut Command) -> std::io::Result<Self> {
        let child = cmd.spawn()?;
        // It joins the job right after starting, long before it is loaded and can start others.
        #[cfg(windows)]
        let job = job_with(&child);
        Ok(Self {
            child,
            #[cfg(unix)]
            watchdog: None,
            #[cfg(windows)]
            job,
        })
    }

    /// The same for programs that must not outlive the app, not even when it crashes.
    fn spawn_guarded(cmd: &mut Command) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            let watchdog = Watchdog::start()?;
            std::os::unix::process::CommandExt::process_group(cmd, watchdog.group());
            Ok(Self { watchdog: Some(watchdog), ..Self::spawn(cmd)? })
        }
        #[cfg(windows)]
        {
            let mut tree = Self::spawn(cmd)?;
            // The system closes the job with the app.
            if tree.job.is_none() {
                tree.kill();
                return Err(std::io::Error::other("it couldn't be tied to the app"));
            }
            Ok(tree)
        }
    }

    /// End all of it, also what is left once `child` itself has ended.
    fn kill(&mut self) {
        #[cfg(unix)]
        if self.watchdog.is_some() {
            drop(self.watchdog.take());
        } else if let Ok(pid) = i32::try_from(self.child.id()) {
            // SAFETY: killpg only sends a signal; the group id comes from a child we spawned.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
        #[cfg(windows)]
        drop(self.job.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A Job Object with `child` in it, which ends its processes when it is closed.
#[cfg(windows)]
fn job_with(child: &Child) -> Option<OwnedHandle> {
    // SAFETY: no name and default security. The returned handle is new and ours.
    let job = unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return None;
        }
        OwnedHandle::from_raw_handle(raw)
    };
    // SAFETY: a plain struct, valid as zeros.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: both handles are open, and `limits` is the struct the class names, of the size given.
    let holds = unsafe {
        SetInformationJobObject(
            job.as_raw_handle(),
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of_val(&limits) as u32,
        ) != 0
            && AssignProcessToJobObject(job.as_raw_handle(), child.as_raw_handle()) != 0
    };
    holds.then_some(job)
}

/// Extract the version from `latexmk -norc -v` output (`... Version 4.86a`).
pub fn parse_latexmk_version(output: &str) -> Option<String> {
    parse_version(output)
}

/// Extract a version from a program's version banner: the word after "version" when the first
/// line has one (`biber version: 2.22`, `This is LuaHBTeX, Version 1.24.0 (...)`), otherwise the
/// word after the program name (`pdfTeX 3.141592653-2.6-1.40.29 (TeX Live 2026)`).
pub fn parse_version(output: &str) -> Option<String> {
    let mut lines = output.lines().map(str::trim).filter(|l| !l.is_empty());
    // On Windows, latexmk may first say that it changed the console's code page.
    let line = lines.clone().find(|l| l.starts_with("Latexmk")).or_else(|| lines.next())?;
    let lower = line.to_ascii_lowercase();
    let word = match lower.find("version") {
        Some(at) => line[at + "version".len()..].trim_start_matches([':', ' ']).split_whitespace().next(),
        None => line.split_whitespace().nth(1),
    }?;
    let word = word.trim_end_matches([',', ';']);
    (!word.is_empty() && word.chars().any(|c| c.is_ascii_digit())).then(|| word.to_string())
}
