//! macOS: a Seatbelt profile applied by `sandbox-exec`.
//!
//! `sandbox-exec` is marked deprecated but is what Apple ships for this. Browsers and other
//! developer tools rely on the same profile language.

use super::{Access, IsolationCapability, Job, Limits, Unavailable, Usage, unix};
use crate::error::{CoreError, ErrorCode};
use std::ffi::{CString, OsString};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout};
use std::time::{Duration, Instant};

const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

/// Runtime libraries, programs and fonts every build may read. `/System`, `/usr/lib` and
/// `/usr/share` come with the imported base profile.
const SYSTEM_PROGRAMS: &[&str] = &["/bin", "/sbin", "/usr/bin", "/usr/sbin", "/usr/libexec", "/Library/Perl"];
const SYSTEM_DATA: &[&str] = &[
    "/Library/Fonts",
    // Whether Xcode's license was accepted. Its tools check.
    "/Library/Preferences/com.apple.dt.Xcode.plist",
    "/private/etc/localtime",
    "/private/etc/ssl/openssl.cnf",
    "/private/var/select",
];

/// Apple's command line tools, if they are installed: the folder itself and the one to give access to.
/// TeX Live's Biber takes itself apart with `lipo`, which `/usr/bin` only forwards to these.
fn developer_tools() -> Option<(PathBuf, PathBuf)> {
    let small = PathBuf::from("/Library/Developer/CommandLineTools");
    if small.join("usr/bin/lipo").is_file() {
        return Some((small.clone(), small));
    }
    let chosen = std::fs::read_link("/var/db/xcode_select_link").ok();
    let dir =
        chosen.into_iter().chain([PathBuf::from("/Applications/Xcode.app/Contents/Developer")]).find_map(|dir| {
            let dir = std::fs::canonicalize(dir).ok()?;
            dir.ends_with("Contents/Developer").then_some(dir)
        })?;
    // Xcode's tools use libraries from the rest of the app.
    let app = dir.parent()?.to_path_buf();
    Some((dir, app))
}

/// The profile up to the per-build folders. Later rules win.
///
/// Apple's base profile lets programs start, but it also allows looking up many system services.
/// Only what libc, logging and font lookup need is allowed back.
const BASE: &str = r#"(version 1)
(deny default)
(import "system.sb")
(deny mach-lookup)
(deny mach-register)
(allow mach-lookup
  (global-name "com.apple.system.opendirectoryd.libinfo")
  (global-name "com.apple.system.notification_center")
  (global-name "com.apple.system.logger")
  (global-name "com.apple.logd")
  (global-name "com.apple.bsd.dirhelper")
  (global-name "com.apple.fonts")
  (global-name "com.apple.FontObjectsServer"))
(deny network*)
(deny file-write* (prefix "/cores/"))
(allow process-fork)
(allow process-info* (target same-sandbox))
(allow signal (target same-sandbox))
"#;

pub struct Tree {
    child: Child,
    watchdog: unix::Watchdog,
    marker: Marker,
}

/// A service name only this build's profile allows looking up. The kernel keeps the profile on every
/// process the build starts, whatever it does to its session, group or parent, so asking which
/// processes may look the name up finds them all.
struct Marker {
    ours: CString,
    /// A name no profile allows, to tell this build's processes from ones allowed everything.
    nobody: CString,
}

const SANDBOX_FILTER_GLOBAL_NAME: libc::c_int = 2;
const PROC_UID_ONLY: u32 = 4;

unsafe extern "C" {
    static SANDBOX_CHECK_NO_REPORT: libc::c_int;
    fn sandbox_check(pid: libc::pid_t, operation: *const libc::c_char, filter: libc::c_int, ...) -> libc::c_int;
}

impl Marker {
    fn new() -> Self {
        let name = |s: String| CString::new(s).expect("generated names have no NUL");
        let id = super::random_name();
        Self { ours: name(format!("pendulum.build.{id}")), nobody: name(format!("pendulum.nobody.{id}")) }
    }

    fn may_look_up(pid: libc::pid_t, name: &CString) -> bool {
        // SAFETY: both strings are NUL-terminated and outlive the call, and this filter takes one.
        unsafe {
            sandbox_check(
                pid,
                c"mach-lookup".as_ptr(),
                SANDBOX_FILTER_GLOBAL_NAME | SANDBOX_CHECK_NO_REPORT,
                name.as_ptr(),
            ) == 0
        }
    }

    /// Every live process of this build.
    fn processes(&self) -> Vec<libc::pid_t> {
        // SAFETY: getuid has no preconditions. A null buffer asks for the size needed, in bytes.
        let (uid, size) = unsafe {
            let uid = libc::getuid();
            (uid, libc::proc_listpids(PROC_UID_ONLY, uid, std::ptr::null_mut(), 0))
        };
        const ITEM: usize = size_of::<libc::pid_t>();
        // Room for processes started since.
        let mut pids: Vec<libc::pid_t> = vec![0; usize::try_from(size).unwrap_or(0) / ITEM + 256];
        // SAFETY: the buffer is as long as stated.
        let size = unsafe {
            libc::proc_listpids(PROC_UID_ONLY, uid, pids.as_mut_ptr().cast(), (pids.len() * ITEM) as libc::c_int)
        };
        pids.truncate(usize::try_from(size).unwrap_or(0) / ITEM);
        pids.retain(|&pid| pid > 0 && Self::may_look_up(pid, &self.ours) && !Self::may_look_up(pid, &self.nobody));
        pids
    }
}

impl Tree {
    pub fn spawn(job: &Job, access: &Access, limits: &Limits) -> Result<Self, CoreError> {
        check_support()?;
        let marker = Marker::new();
        let (profile, params) = profile(access, &marker);
        let mut cmd = unix::command(Path::new(SANDBOX_EXEC), job);
        for (key, value) in params {
            let mut param = OsString::from(format!("{key}="));
            param.push(value);
            cmd.arg("-D").arg(param);
        }
        cmd.arg("-p").arg(profile).arg(&job.program).args(&job.args);
        let limits = *limits;
        // SAFETY: the closure runs between fork and exec, and only makes system calls.
        unsafe {
            cmd.pre_exec(move || {
                unix::set_limits(&limits)?;
                close_inherited_on_exec();
                Ok(())
            });
        }
        let mut child = cmd
            .spawn()
            .map_err(|_| CoreError::new(ErrorCode::ProcessFailed, "the sandboxed build could not be started"))?;
        let pid = child.id();
        let watchdog = unix::Watchdog::over(pid).map_err(|e| {
            unix::kill_group(pid as i32);
            let _ = child.wait();
            Unavailable::new(
                IsolationCapability::Processes,
                format!("The program that ends a build when Pendulum crashes could not be started ({e})."),
            )
        })?;
        Ok(Self { child, watchdog, marker })
    }

    pub fn take_stdout(&mut self) -> ChildStdout {
        self.child.stdout.take().expect("stdout is piped")
    }

    pub fn take_stderr(&mut self) -> ChildStderr {
        self.child.stderr.take().expect("stderr is piped")
    }

    pub fn has_exited(&mut self) -> std::io::Result<bool> {
        unix::has_exited(&self.child)
    }

    pub fn usage(&self) -> Usage {
        let pids = self.marker.processes();
        Usage { memory: pids.iter().map(|&pid| footprint(pid)).sum(), processes: pids.len() }
    }

    /// Kill every process of the build, reap the first one and return its exit code.
    pub fn kill(&mut self) -> Option<i32> {
        unix::kill_group(self.child.id() as i32);
        // Processes that left the group, repeated in case one was forking meanwhile.
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = self.marker.processes();
            for &pid in &left {
                // SAFETY: only sends a signal, to a process the kernel says is in this sandbox.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
            if left.is_empty() || Instant::now() >= deadline {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        self.watchdog.stop();
        self.child.wait().ok().and_then(|status| status.code())
    }
}

/// Files the app has open must not reach the build: the sandbox doesn't check files already open.
fn close_inherited_on_exec() {
    // SAFETY: only makes system calls. Unused descriptor numbers just fail.
    unsafe {
        let open_max = libc::getdtablesize().clamp(256, 65_536);
        for fd in 3..open_max {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 {
                libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }
}

/// What Activity Monitor shows as a process's memory.
fn footprint(pid: libc::pid_t) -> u64 {
    // SAFETY: rusage_info_v2 is plain data, valid as zeros.
    let mut info: libc::rusage_info_v2 = unsafe { std::mem::zeroed() };
    // SAFETY: the buffer is the struct the flavor asks for.
    let rc = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, (&raw mut info).cast()) };
    if rc == 0 { info.ri_phys_footprint } else { 0 }
}

/// The profile text and its parameters. Paths are only ever parameters, so no name can add rules.
fn profile(access: &Access, marker: &Marker) -> (String, Vec<(String, OsString)>) {
    let mut text = BASE.to_string();
    let mut params: Vec<(String, OsString)> = Vec::new();
    let mut allow = |rules: &str, path: &Path| {
        let key = format!("P{}", params.len());
        for rule in rules.split('|') {
            text.push_str(&format!("({})\n", rule.replace('$', &format!("(param \"{key}\")"))));
        }
        params.push((key, path.into()));
    };
    // The folders above are only looked up by name (`path-ancestors`), never listed.
    const READ: &str = "allow file-read* (subpath $)|allow file-read-metadata (path-ancestors $)";
    const RUN: &str = "allow process-exec file-map-executable (subpath $)";
    for dir in SYSTEM_PROGRAMS {
        allow(&format!("{READ}|{RUN}"), Path::new(dir));
    }
    if let Some((_, dir)) = developer_tools() {
        allow(&format!("{READ}|{RUN}"), &dir);
    }
    for path in SYSTEM_DATA {
        allow(READ, Path::new(path));
    }
    for dir in &access.programs {
        allow(&format!("{READ}|{RUN}"), dir);
    }
    for dir in &access.shared {
        allow(READ, dir);
    }
    for dir in &access.inputs {
        allow(READ, dir);
        if access.run_inputs {
            allow(RUN, dir);
        }
    }
    for dir in &access.writable {
        // Not the folder itself: a build that could replace it with a link would choose what the
        // next build may write.
        allow(
            &format!("{READ}|{RUN}|allow file-write* (subpath $)|deny file-write-unlink file-write-create (literal $)"),
            dir,
        );
    }
    text.push_str(&format!("(allow mach-lookup (global-name {:?}))\n", marker.ours.to_string_lossy()));
    (text, params)
}

pub fn check_support() -> Result<(), Unavailable> {
    if Path::new(SANDBOX_EXEC).is_file() {
        return Ok(());
    }
    Err(Unavailable::new(
        IsolationCapability::Files,
        format!("{SANDBOX_EXEC}, the macOS tool that applies a sandbox, wasn't found."),
    ))
}

pub fn print_files(given: &Path, secret: &Path) -> (PathBuf, Vec<OsString>) {
    ("/bin/cat".into(), vec![given.into(), secret.into()])
}

pub fn base_env() -> Vec<(OsString, OsString)> {
    developer_tools().map(|(dir, _)| ("DEVELOPER_DIR".into(), dir.into())).into_iter().collect()
}

pub fn system_dirs() -> Vec<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].map(PathBuf::from).to_vec()
}
