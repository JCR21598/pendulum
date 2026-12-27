//! macOS: a Seatbelt profile applied by `sandbox-exec`.
//!
//! `sandbox-exec` is marked deprecated but is what Apple ships for this. Browsers and other
//! developer tools rely on the same profile language.

use super::{Access, IsolationCapability, Job, Limits, Unavailable, Usage, unix};
use crate::error::{CoreError, ErrorCode};
use std::ffi::{CString, OsString};
use std::io::{self, PipeWriter};
use std::os::fd::{AsRawFd, RawFd};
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
    watchdog: Watchdog,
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
const PROC_PGRP_ONLY: u32 = 2;
const PROC_UID_ONLY: u32 = 4;
/// More than macOS lets one user have.
const MAX_PROCESSES: usize = 32_768;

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
        self.among(&mut vec![0; MAX_PROCESSES]).collect()
    }

    /// The same, with room for them that the caller made. Only makes system calls.
    fn among(&self, room: &mut [libc::pid_t]) -> impl Iterator<Item = libc::pid_t> {
        // SAFETY: getuid has no preconditions.
        let ours = list(PROC_UID_ONLY, unsafe { libc::getuid() }, room);
        ours.filter(|&pid| Self::may_look_up(pid, &self.ours) && !Self::may_look_up(pid, &self.nobody))
    }
}

/// The ids of the processes of a user or group, by way of `room`. Only makes system calls.
fn list(kind: u32, of: u32, room: &mut [libc::pid_t]) -> impl Iterator<Item = libc::pid_t> {
    // SAFETY: the buffer is as long as stated, in bytes.
    let size = unsafe { libc::proc_listpids(kind, of, room.as_mut_ptr().cast(), size_of_val(room) as libc::c_int) };
    let count = usize::try_from(size).unwrap_or(0) / size_of::<libc::pid_t>();
    room.iter().take(count).copied().filter(|&pid| pid > 0)
}

fn kill(pid: libc::pid_t) {
    // SAFETY: only sends a signal, to a process that was just found to be of this build.
    unsafe { libc::kill(pid, libc::SIGKILL) };
}

/// Leads the process group that a build runs in, and ends the build when the app is gone, if it crashes in
/// the middle of one, say. It is there before the build, so nothing ever runs without it.
///
/// A copy of the app that runs no other program, since only the app can ask which processes have a marker.
struct Watchdog(libc::pid_t, #[expect(dead_code, reason = "closed when the app is gone")] PipeWriter);

impl Watchdog {
    fn start(marker: &Marker) -> Result<Self, Unavailable> {
        let failed = |e: io::Error| {
            let why = format!("The process that ends a build when Pendulum crashes could not be started ({e}).");
            Unavailable::new(IsolationCapability::Processes, why)
        };
        let (gone, app) = io::pipe().map_err(failed)?;
        let mut room = vec![0; MAX_PROCESSES];
        // It has the app's name, so `killall` finds it too, but it must outlive the app to end the build. A new
        // process has the mask of the thread that made it, so there is no moment when a signal could end it.
        // SAFETY: a signal set is plain data, and both are valid to read and write.
        let before = unsafe {
            let (mut all, mut before): (libc::sigset_t, libc::sigset_t) = std::mem::zeroed();
            libc::sigfillset(&mut all);
            libc::pthread_sigmask(libc::SIG_SETMASK, &all, &mut before);
            before
        };
        // SAFETY: the new process only makes system calls, on memory prepared before, and never returns.
        let forked = match unsafe { libc::fork() } {
            -1 => Err(io::Error::last_os_error()),
            0 => watch(gone.as_raw_fd(), marker, &mut room),
            pid => Ok(pid),
        };
        // SAFETY: puts back what this thread had.
        unsafe { libc::pthread_sigmask(libc::SIG_SETMASK, &before, std::ptr::null_mut()) };
        match forked {
            Err(e) => Err(failed(e)),
            Ok(pid) => {
                // It does this too. Whoever is first, the group is there before the build is.
                // SAFETY: only makes a system call.
                unsafe { libc::setpgid(pid, pid) };
                Ok(Self(pid, app))
            }
        }
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        kill(self.0);
        let reaped = || {
            // SAFETY: a child of ours that nothing else reaps. No status is asked for.
            let rc = unsafe { libc::waitpid(self.0, std::ptr::null_mut(), 0) };
            rc != -1 || io::Error::last_os_error().kind() != io::ErrorKind::Interrupted
        };
        while !reaped() {}
    }
}

/// What the watchdog does. Other threads of the app may have held any lock when this copy of it was made,
/// so nothing here takes one: no allocating, no panicking, only system calls.
fn watch(gone: RawFd, marker: &Marker, room: &mut [libc::pid_t]) -> ! {
    // SAFETY: only makes system calls. Unused descriptor numbers just fail.
    let group = unsafe {
        libc::setpgid(0, 0);
        // The app's files, with the locks on them, must not stay open when the app is gone. Nor can this
        // wait for itself.
        for fd in (0..max_open_files()).filter(|&fd| fd != gone) {
            libc::close(fd);
        }
        libc::getpid()
    };
    let mut byte = 0u8;
    // Nothing is ever written: this returns 0 once only the app's end is closed.
    // SAFETY: the buffer has room for the one byte asked for.
    while unsafe { libc::read(gone, (&raw mut byte).cast(), 1) } == -1
        && io::Error::last_os_error().kind() == io::ErrorKind::Interrupted
    {}
    end_all(group, marker, room, || ());
    // SAFETY: ends this process, without running anything of the app's.
    unsafe { libc::_exit(0) }
}

/// Kill every process of a build but the watchdog, which leads its group, until none is left. Only makes system
/// calls. `reap` is for the caller's own children, which are in the group until then.
fn end_all(group: libc::pid_t, marker: &Marker, room: &mut [libc::pid_t], mut reap: impl FnMut()) {
    // Again and again, in case one was forking meanwhile.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut left = false;
        let mut end = |pid| {
            left = true;
            kill(pid);
        };
        // One that isn't in the sandbox yet is in the group. One that left the group is in the sandbox.
        list(PROC_PGRP_ONLY, group as u32, room).filter(|&pid| pid != group).for_each(&mut end);
        marker.among(room).for_each(&mut end);
        if !left || Instant::now() >= deadline {
            return;
        }
        std::thread::sleep(Duration::from_millis(2));
        reap();
    }
}

impl Tree {
    pub fn spawn(job: &Job, access: &Access, limits: &Limits) -> Result<Self, CoreError> {
        check_support()?;
        let marker = Marker::new();
        let (profile, params) = profile(access, &marker);
        let watchdog = Watchdog::start(&marker)?;
        let mut cmd = unix::command(Path::new(SANDBOX_EXEC), job, watchdog.0);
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
        let child = cmd
            .spawn()
            .map_err(|_| CoreError::new(ErrorCode::ProcessFailed, "the sandboxed build could not be started"))?;
        Ok(Self { child, watchdog, marker })
    }

    pub fn take_stdout(&mut self) -> ChildStdout {
        self.child.stdout.take().expect("stdout is piped")
    }

    pub fn take_stderr(&mut self) -> ChildStderr {
        self.child.stderr.take().expect("stderr is piped")
    }

    pub fn has_exited(&mut self) -> io::Result<bool> {
        unix::has_exited(&self.child)
    }

    pub fn usage(&self) -> Usage {
        let pids = self.marker.processes();
        Usage { memory: pids.iter().map(|&pid| footprint(pid)).sum(), processes: pids.len() }
    }

    /// Kill every process of the build, reap the first one and return its exit code. The watchdog stays until
    /// they are gone, in case the app crashes in the middle of this.
    pub fn kill(&mut self) -> Option<i32> {
        let Self { child, watchdog, marker } = self;
        end_all(watchdog.0, marker, &mut vec![0; MAX_PROCESSES], || {
            let _ = child.try_wait();
        });
        child.wait().ok().and_then(|status| status.code())
    }
}

impl Drop for Tree {
    /// Also when the thread that runs the build panics. Ending it twice does no harm.
    fn drop(&mut self) {
        self.kill();
    }
}

fn max_open_files() -> RawFd {
    // SAFETY: has no preconditions.
    unsafe { libc::getdtablesize() }.clamp(256, 65_536)
}

/// Files the app has open must not reach the build: the sandbox doesn't check files already open.
fn close_inherited_on_exec() {
    // SAFETY: only makes system calls. Unused descriptor numbers just fail.
    unsafe {
        for fd in 3..max_open_files() {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_signal_ends_the_watchdog_however_early() {
        let marker = Marker::new();
        let watchdogs: Vec<_> = (0..20)
            .map(|_| {
                let watchdog = Watchdog::start(&marker).unwrap_or_else(|_| panic!("it starts"));
                // SAFETY: only sends a signal, to a child of this process.
                unsafe { libc::kill(watchdog.0, libc::SIGTERM) };
                watchdog
            })
            .collect();
        std::thread::sleep(Duration::from_millis(200));
        for watchdog in &watchdogs {
            // SAFETY: a child of this process. No status is asked for.
            assert_eq!(unsafe { libc::waitpid(watchdog.0, std::ptr::null_mut(), libc::WNOHANG) }, 0, "it still runs");
        }
        // SAFETY: a signal set is plain data, and only read here.
        let blocked = unsafe {
            let mut now: libc::sigset_t = std::mem::zeroed();
            libc::pthread_sigmask(libc::SIG_BLOCK, std::ptr::null(), &mut now);
            libc::sigismember(&now, libc::SIGTERM)
        };
        assert_eq!(blocked, 0, "the app still gets its signals");
    }
}
