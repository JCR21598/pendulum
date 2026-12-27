//! The operating-system sandbox every build runs in.
//!
//! TeX's own settings can't contain a hostile project: they don't restrict reads at all, and only
//! cover what TeX itself does. So the whole process tree of a build runs under limits the kernel
//! enforces:
//!
//! | | macOS | Linux | Windows |
//! |---|---|---|---|
//! | Files | Seatbelt (`sandbox-exec`) | Landlock | AppContainer |
//! | Network | Seatbelt | seccomp (no sockets) | AppContainer (no capabilities) |
//! | Process tree | Seatbelt marker | process group (seccomp keeps it closed) | Job Object |
//!
//! Everything is denied unless [`Access`] or the platform's short list of runtime libraries, fonts
//! and devices allows it. There is no unsandboxed fallback: when a part can't be set up, [`run`]
//! fails with [`ErrorCode::IsolationUnavailable`] and says which.
//!
//! Known limits: a build may learn whether a path outside its folders exists (Linux), and on macOS
//! and Linux memory is measured several times a second rather than capped by the kernel.

use crate::error::{CoreError, ErrorCode};
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

#[cfg(windows)]
mod drive;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(unix)]
pub(crate) mod unix;
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
mod unsupported;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
use unsupported as platform;
#[cfg(windows)]
use windows as platform;
#[cfg(windows)]
pub(crate) use windows::{Guarded, job_that_ends_with_the_app};

/// One of the protections a build needs from the operating system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationCapability {
    /// Limiting which files a build can read and write.
    Files,
    /// Keeping a build off the network.
    Network,
    /// Stopping every process a build started.
    Processes,
}

impl IsolationCapability {
    fn describe(self) -> &'static str {
        match self {
            Self::Files => "limiting which files a build can read and write",
            Self::Network => "keeping a build off the network",
            Self::Processes => "stopping every process a build starts",
        }
    }
}

/// Why a build can't be isolated on this computer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unavailable {
    pub capability: IsolationCapability,
    /// What is wrong and, where there is one, what to do about it. A full sentence.
    pub why: String,
}

impl Unavailable {
    fn new(capability: IsolationCapability, why: impl Into<String>) -> Self {
        Self { capability, why: why.into() }
    }

    /// The explanation shown to the user.
    pub fn message(&self) -> String {
        format!(
            "Builds are blocked because Pendulum can't isolate them on this computer. Missing: {}. {}",
            self.capability.describe(),
            self.why
        )
    }
}

impl From<Unavailable> for CoreError {
    fn from(missing: Unavailable) -> Self {
        CoreError::new(ErrorCode::IsolationUnavailable, missing.message())
    }
}

/// The folders a sandboxed process can use, besides the system's own runtime libraries, fonts and
/// programs. Each must exist and be absolute with no links in it (see [`std::fs::canonicalize`]).
#[derive(Debug, Clone, Default)]
pub struct Access {
    /// Read and run programs: the TeX installation.
    pub programs: Vec<PathBuf>,
    /// Read only: the user's own packages and fonts, the same for every project.
    pub shared: Vec<PathBuf>,
    /// Read only: the project.
    pub inputs: Vec<PathBuf>,
    /// Whether programs in `inputs` may be run directly. Windows always allows it.
    pub run_inputs: bool,
    /// Read, write and run: build output, caches and the temporary folder.
    pub writable: Vec<PathBuf>,
}

/// What to run. The environment is exactly `env`: nothing is inherited.
#[derive(Debug, Clone)]
pub struct Job {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub env: Vec<(OsString, OsString)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// Wall-clock time for the whole tree.
    pub time: Duration,
    /// Memory for the whole tree, in bytes.
    pub memory: u64,
    /// Processes alive at once.
    pub processes: usize,
    /// Largest file a process may write, in bytes. Windows has no such limit.
    pub file_size: u64,
    /// The most the tree may print, in bytes, when all of it is kept (see [`run_logged`]).
    pub output: u64,
}

impl Default for Limits {
    /// Generous for real documents (a 177-page thesis takes seconds and a few hundred MB), and low
    /// enough that a runaway build can't take the computer down.
    fn default() -> Self {
        const GIB: u64 = 1024 * 1024 * 1024;
        Self { time: Duration::from_secs(300), memory: 4 * GIB, processes: 64, file_size: 2 * GIB, output: GIB / 4 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The program exited by itself, with its exit code unless a signal ended it.
    Exited(Option<i32>),
    /// Stopped: over [`Limits::time`].
    TimedOut,
    /// Stopped: over [`Limits::memory`].
    OutOfMemory,
    /// Stopped: over [`Limits::processes`].
    TooManyProcesses,
    /// Stopped: over [`Limits::output`].
    TooMuchOutput,
    /// Stopped by the caller.
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct Finished {
    pub end: End,
    /// The first [`MAX_OUTPUT_BYTES`] of each stream. The rest is read and dropped, so a chatty
    /// program never blocks.
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub elapsed: Duration,
}

pub const MAX_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

/// What a running tree uses right now.
struct Usage {
    memory: u64,
    processes: usize,
}

const POLL: Duration = Duration::from_millis(10);
/// How often memory and process counts are checked.
const MEASURE: Duration = Duration::from_millis(100);

/// Run `job` in the sandbox and wait for it. However it ends, no process it started is left.
pub fn run(job: &Job, access: &Access, limits: &Limits, cancel: &AtomicBool) -> Result<Finished, CoreError> {
    run_logged(job, access, limits, cancel, None)
}

/// [`run`], writing everything the job prints to `log` as it comes, both streams together. A job that
/// prints more than [`Limits::output`] is stopped, so the log is never missing its end without a word.
pub fn run_logged(
    job: &Job,
    access: &Access,
    limits: &Limits,
    cancel: &AtomicBool,
    log: Option<File>,
) -> Result<Finished, CoreError> {
    if cancel.load(Ordering::SeqCst) {
        return Ok(Finished { end: End::Cancelled, stdout: vec![], stderr: vec![], elapsed: Duration::ZERO });
    }
    check_access(access)?;
    let started = Instant::now();
    let mut tree = platform::Tree::spawn(job, access, limits)?;
    let log = log.map(|file| Arc::new(Log { file, written: AtomicU64::new(0) }));
    let stdout = collect(tree.take_stdout(), log.clone());
    let stderr = collect(tree.take_stderr(), log.clone());

    let deadline = started + limits.time;
    let mut measured = started;
    let stopped = loop {
        if cancel.load(Ordering::SeqCst) {
            break Some(End::Cancelled);
        }
        match tree.has_exited() {
            Ok(true) => break None,
            Ok(false) => {}
            Err(_) => {
                tree.kill();
                return Err(CoreError::new(ErrorCode::ProcessFailed, "the build could not be waited on"));
            }
        }
        if Instant::now() >= deadline {
            break Some(End::TimedOut);
        }
        if log.as_ref().is_some_and(|log| log.written.load(Ordering::Relaxed) > limits.output) {
            break Some(End::TooMuchOutput);
        }
        if measured.elapsed() >= MEASURE {
            measured = Instant::now();
            let usage = tree.usage();
            if usage.memory > limits.memory {
                break Some(End::OutOfMemory);
            }
            if usage.processes > limits.processes {
                break Some(End::TooManyProcesses);
            }
        }
        std::thread::sleep(POLL);
    };
    // Also after a normal exit: a build must not leave anything running in the background.
    let code = tree.kill();
    let elapsed = started.elapsed();
    Ok(Finished { end: stopped.unwrap_or(End::Exited(code)), stdout: stdout.take(), stderr: stderr.take(), elapsed })
}

/// The start of a stream, filled in by a thread that reads it to its end.
struct Collected {
    kept: Arc<Mutex<Vec<u8>>>,
    ended: mpsc::Receiver<()>,
}

/// Where all output goes.
struct Log {
    file: File,
    written: AtomicU64,
}

impl Log {
    /// Best effort: a full disk must not hold up the build. It still counts, so there is an end to it.
    fn write(&self, text: &[u8]) {
        let _ = (&self.file).write_all(text);
        self.written.fetch_add(text.len() as u64, Ordering::Relaxed);
    }
}

fn collect(mut stream: impl Read + Send + 'static, log: Option<Arc<Log>>) -> Collected {
    let kept = Arc::new(Mutex::new(Vec::new()));
    let (tx, ended) = mpsc::channel();
    let buffer = Arc::clone(&kept);
    std::thread::spawn(move || {
        let mut chunk = [0; 16 * 1024];
        while let Ok(n @ 1..) = stream.read(&mut chunk) {
            if let Some(log) = &log {
                log.write(&chunk[..n]);
            }
            let mut kept = buffer.lock().unwrap_or_else(|e| e.into_inner());
            let room = MAX_OUTPUT_BYTES.saturating_sub(kept.len());
            kept.extend_from_slice(&chunk[..n.min(room)]);
        }
        let _ = tx.send(());
    });
    Collected { kept, ended }
}

impl Collected {
    /// What was read. The build is gone by now, so the stream ends at once, unless another program
    /// the app started at the same moment inherited it. That isn't worth waiting for.
    fn take(self) -> Vec<u8> {
        let _ = self.ended.recv_timeout(Duration::from_secs(1));
        std::mem::take(&mut *self.kept.lock().unwrap_or_else(|e| e.into_inner()))
    }
}

/// Every folder must be exactly what it says: a link here would open up wherever it points.
fn check_access(access: &Access) -> Result<(), CoreError> {
    for dir in access.programs.iter().chain(&access.shared).chain(&access.inputs).chain(&access.writable) {
        if dir.parent().is_none() {
            return Err(CoreError::path("a build can't be given access to the whole disk"));
        }
        if !std::fs::canonicalize(dir).is_ok_and(|real| plain_path(&real) == plain_path(dir)) {
            return Err(CoreError::path("a folder the build needs is missing or is a link"));
        }
    }
    Ok(())
}

/// Windows' canonical paths start with `\\?\`, which TeX and Perl don't understand. The same path
/// without it, where there is one.
pub fn plain_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    if let Some(rest) = path.to_str().and_then(|p| p.strip_prefix(r"\\?\"))
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return PathBuf::from(rest);
    }
    path.to_path_buf()
}

/// Check that builds can be isolated here, by trying it: a sandboxed program must be able to read
/// a file it was given and unable to read the one next to it.
pub fn check() -> Result<(), CoreError> {
    check_until(&AtomicBool::new(false))
}

/// [`check`], given up with an error when `cancel` is set.
pub fn check_until(cancel: &AtomicBool) -> Result<(), CoreError> {
    let stopped = || CoreError::new(ErrorCode::ProcessFailed, "the sandbox check was stopped");
    if cancel.load(Ordering::SeqCst) {
        return Err(stopped());
    }
    platform::check_support()?;
    let broken = |why: &str| CoreError::from(Unavailable::new(IsolationCapability::Files, why));
    let setup = |_| broken("A temporary folder for the check could not be created.");
    let dir = TempDir::new(&std::env::temp_dir()).map_err(setup)?;
    let given = dir.path().join("given");
    std::fs::create_dir(&given).map_err(setup)?;
    std::fs::write(given.join("file.txt"), "pendulum-given\n").map_err(setup)?;
    std::fs::write(dir.path().join("secret.txt"), "pendulum-secret\n").map_err(setup)?;

    let (program, args) = platform::print_files(&given.join("file.txt"), &dir.path().join("secret.txt"));
    let job = Job { program, args, cwd: given.clone(), env: platform::base_env() };
    let access = Access { inputs: vec![given], ..Access::default() };
    let limits = Limits { time: Duration::from_secs(20), ..Limits::default() };
    let done = run(&job, &access, &limits, cancel).map_err(|e| match e.code {
        // Already names what is missing.
        ErrorCode::IsolationUnavailable => e,
        _ => broken(&format!("The sandbox could not be started ({}).", e.message)),
    })?;
    // It proves nothing then, whatever was printed until that moment.
    if done.end == End::Cancelled {
        return Err(stopped());
    }
    let output = String::from_utf8_lossy(&done.stdout);
    if output.contains("pendulum-secret") {
        return Err(broken("The sandbox started but didn't block a file outside the build's folders."));
    }
    if !output.contains("pendulum-given") {
        let detail = String::from_utf8_lossy(&done.stderr);
        let detail = detail.lines().next().unwrap_or("no details").trim().to_string();
        return Err(broken(&format!("The sandbox could not run a simple program ({detail}).")));
    }
    Ok(())
}

/// The folder's real path, if it is one.
pub(crate) fn real_folder(dir: &Path) -> Option<PathBuf> {
    dir.canonicalize().ok().filter(|d| d.is_dir()).map(|d| plain_path(&d))
}

fn home() -> Option<PathBuf> {
    std::env::home_dir().and_then(|home| real_folder(&home))
}

/// Whether access to `dir` would include the user's whole home folder.
pub(crate) fn too_broad(dir: &Path) -> bool {
    dir.parent().is_none() || home().is_some_and(|home| home.starts_with(dir))
}

/// Check that a TeX installation in these folders can be opened to builds. Only Windows needs its
/// permission changed for that, which [`run`] does the first time.
pub fn check_programs(folders: &[PathBuf]) -> Result<(), Unavailable> {
    #[cfg(windows)]
    platform::check_programs(folders)?;
    let _ = folders;
    Ok(())
}

#[cfg(windows)]
pub(crate) use platform::can_run;

/// A path to the app's own folder `dir` from which builds can start TeX's programs without an
/// administrator's help. Only on Windows is it another one: a drive letter (see `drive.rs`).
pub(crate) fn path_for_programs(dir: &Path) -> std::io::Result<PathBuf> {
    #[cfg(windows)]
    return drive::root_for(dir);
    #[cfg(not(windows))]
    Ok(dir.to_path_buf())
}

/// Give back what [`path_for_programs`] took, when the app ends or the folder goes.
pub(crate) fn release_paths_for_programs() {
    #[cfg(windows)]
    drive::release();
}

/// Starts the app only to let builds use the folders named after it. On Windows, an administrator has
/// to do that when the user may not change the TeX installation's permissions.
pub const OPEN_TO_BUILDS: &str = "--open-to-builds";

/// The folders to open, when these are the arguments of a start with [`OPEN_TO_BUILDS`].
pub fn open_to_builds_request(args: impl IntoIterator<Item = OsString>) -> Option<Vec<PathBuf>> {
    let mut args = args.into_iter();
    (args.next()? == OPEN_TO_BUILDS).then(|| args.map(PathBuf::from).collect())
}

/// Let builds read and run what is in `folders`. This starts no other program, so it is safe to do as
/// an administrator. Does nothing on other platforms, whose sandboxes need no such permission.
pub fn open_to_builds(folders: &[PathBuf]) -> Result<(), CoreError> {
    check_can_open(folders)?;
    #[cfg(windows)]
    platform::open_to_builds(folders)?;
    Ok(())
}

/// Let every build read and run what the app itself puts in this folder.
#[cfg(windows)]
pub(crate) fn open_to_every_build(dir: &Path) -> Result<(), CoreError> {
    Ok(platform::open_to_every_build(dir)?)
}

/// Every later build of any project can read these, so refuse what can't be a TeX installation.
fn check_can_open(folders: &[PathBuf]) -> Result<(), CoreError> {
    if folders.is_empty() {
        return Err(CoreError::path(format!("name the TeX installation's folder after {OPEN_TO_BUILDS}")));
    }
    check_access(&Access { programs: folders.to_vec(), ..Access::default() })?;
    let home = home();
    for dir in folders {
        // Next to the user's own home folder are other people's.
        let someones_home = home.as_ref().is_some_and(|home| home.parent() == dir.parent());
        if !dir.is_dir() || too_broad(dir) || someones_home {
            return Err(CoreError::path(format!("{} isn't the folder of a TeX installation", dir.display())));
        }
    }
    Ok(())
}

/// The environment the platform's own programs need to start.
pub fn base_env() -> Vec<(OsString, OsString)> {
    platform::base_env()
}

/// The folders holding the system's own programs, for `PATH`.
pub fn system_dirs() -> Vec<PathBuf> {
    platform::system_dirs()
}

/// A folder only this user can open, with an unguessable name, removed when dropped. The path has
/// no links in it.
pub struct TempDir(PathBuf);

impl TempDir {
    pub fn new(parent: &Path) -> std::io::Result<Self> {
        let parent = plain_path(&std::fs::canonicalize(parent)?);
        for _ in 0..16 {
            let dir = parent.join(format!("pendulum-{}", random_name()));
            #[allow(unused_mut)]
            let mut builder = std::fs::DirBuilder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::DirBuilderExt;
                builder.mode(0o700);
            }
            match builder.create(&dir) {
                Ok(()) => return Ok(Self(dir)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
        Err(std::io::ErrorKind::AlreadyExists.into())
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        // Doesn't follow links, so whatever a build left in here can't reach outside.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 128 random bits as hex, from the standard library's randomly seeded hasher.
pub(crate) fn random_name() -> String {
    use std::hash::{BuildHasher, RandomState};
    format!("{:016x}{:016x}", RandomState::new().hash_one(0), RandomState::new().hash_one(std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_folder_of_its_own_can_be_opened_to_every_build() {
        let temp = TempDir::new(&std::env::temp_dir()).unwrap();
        let file = temp.path().join("file");
        std::fs::write(&file, "").unwrap();
        assert!(check_can_open(&[temp.path().into()]).is_ok());
        let home = home().unwrap();
        for bad in [file, temp.path().join("missing"), home.parent().unwrap().into(), home] {
            assert!(check_can_open(&[temp.path().into(), bad.clone()]).is_err(), "{}", bad.display());
        }
        assert!(check_can_open(&[]).is_err());
    }
}
