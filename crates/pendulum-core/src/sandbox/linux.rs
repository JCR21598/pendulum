//! Linux: Landlock limits files, seccomp limits system calls. Both are part of the kernel and need
//! no privileges, no extra packages and no user namespaces (which several distributions turn off).
//!
//! The rules are prepared before forking. The child only applies them, right before it starts the
//! program, and everything it starts inherits them for good.

use super::{Access, IsolationCapability, Job, Limits, Unavailable, Usage, unix};
use crate::error::{CoreError, ErrorCode};
use std::ffi::{CString, OsString};
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

/// Runtime libraries and programs every build may read and run. Missing ones are skipped.
const SYSTEM_PROGRAMS: &[&str] = &["/usr", "/bin", "/sbin", "/lib", "/lib32", "/lib64", "/nix/store"];
/// Fonts, TeX's system-wide configuration, and what libc reads to start a program. Not all of
/// `/etc`: it can hold credentials that this user may read.
const SYSTEM_DATA: &[&str] = &[
    "/etc/LatexMk",
    "/etc/alternatives",
    "/etc/fonts",
    "/etc/group",
    "/etc/ld.so.cache",
    "/etc/ld.so.conf",
    "/etc/ld.so.conf.d",
    "/etc/locale.alias",
    "/etc/localtime",
    "/etc/nsswitch.conf",
    "/etc/paper.d",
    "/etc/papersize",
    "/etc/paperspecs",
    "/etc/passwd",
    "/etc/perl",
    "/etc/texmf",
    "/var/cache/fontconfig",
    "/var/cache/fonts",
    "/var/lib/ghostscript",
    "/var/lib/texmf",
    "/dev/random",
    "/dev/urandom",
];
const DEVICES: &[&str] = &["/dev/null", "/dev/zero", "/dev/full"];

/// The first Landlock version that can stop files being emptied without opening them (Linux 6.2).
const MIN_LANDLOCK: i64 = 3;

mod landlock {
    pub const CREATE_RULESET_VERSION: u32 = 1;
    pub const RULE_PATH_BENEATH: libc::c_int = 1;

    pub const EXECUTE: u64 = 1 << 0;
    pub const WRITE_FILE: u64 = 1 << 1;
    pub const READ_FILE: u64 = 1 << 2;
    pub const READ_DIR: u64 = 1 << 3;
    pub const REMOVE_DIR: u64 = 1 << 4;
    pub const REMOVE_FILE: u64 = 1 << 5;
    pub const MAKE_DIR: u64 = 1 << 7;
    pub const MAKE_REG: u64 = 1 << 8;
    pub const MAKE_FIFO: u64 = 1 << 10;
    pub const MAKE_SYM: u64 = 1 << 12;
    pub const REFER: u64 = 1 << 13;
    pub const TRUNCATE: u64 = 1 << 14;
    /// Every file right of version 3, including making devices and sockets, which nothing gets.
    pub const ALL_FILES: u64 = (1 << 15) - 1;
    /// Rights that apply to a file. The others are only valid on a folder.
    pub const ON_FILES: u64 = EXECUTE | WRITE_FILE | READ_FILE | TRUNCATE;

    /// Binding and connecting TCP sockets (version 4). seccomp already refuses all sockets.
    pub const ALL_TCP: u64 = 0b11;
    /// Abstract sockets and signals to processes outside the sandbox (version 6).
    pub const ALL_SCOPES: u64 = 0b11;

    #[repr(C)]
    pub struct RulesetAttr {
        pub access_fs: u64,
        pub access_net: u64,
        pub scoped: u64,
    }

    #[repr(C, packed)]
    pub struct PathBeneathAttr {
        pub allowed_access: u64,
        pub parent_fd: i32,
    }
}

const READ: u64 = landlock::READ_FILE | landlock::READ_DIR;
const RUN: u64 = landlock::EXECUTE;
const WRITE: u64 = landlock::WRITE_FILE
    | landlock::TRUNCATE
    | landlock::REMOVE_DIR
    | landlock::REMOVE_FILE
    | landlock::MAKE_DIR
    | landlock::MAKE_REG
    | landlock::MAKE_FIFO
    | landlock::MAKE_SYM
    | landlock::REFER;

fn landlock_version() -> i64 {
    // SAFETY: with this flag the call only returns a number.
    unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0usize,
            landlock::CREATE_RULESET_VERSION,
        )
    }
}

fn owned(fd: i64) -> io::Result<OwnedFd> {
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the kernel just returned this new descriptor to us.
    Ok(unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// The kernel object holding the file rules for one build.
fn ruleset(access: &Access) -> io::Result<OwnedFd> {
    let version = landlock_version();
    let attr = landlock::RulesetAttr {
        access_fs: landlock::ALL_FILES,
        access_net: landlock::ALL_TCP,
        scoped: landlock::ALL_SCOPES,
    };
    // Older kernels only know the first fields.
    let size: usize = match version {
        ..4 => 8,
        4..6 => 16,
        _ => 24,
    };
    // SAFETY: `attr` is valid for at least `size` bytes.
    let rules = owned(unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, &raw const attr, size, 0u32) })?;

    for path in SYSTEM_PROGRAMS {
        allow_if_present(&rules, path, READ | RUN)?;
    }
    for path in SYSTEM_DATA {
        allow_if_present(&rules, path, READ)?;
    }
    for path in DEVICES {
        allow_if_present(&rules, path, READ | landlock::WRITE_FILE | landlock::TRUNCATE)?;
    }
    for dir in &access.programs {
        allow(&rules, dir, READ | RUN)?;
    }
    for dir in &access.shared {
        allow(&rules, dir, READ)?;
    }
    for dir in &access.inputs {
        allow(&rules, dir, if access.run_inputs { READ | RUN } else { READ })?;
    }
    for dir in &access.writable {
        // Doesn't include removing or replacing the folder itself: that takes rights on its parent.
        allow(&rules, dir, READ | RUN | WRITE)?;
    }
    Ok(rules)
}

fn allow_if_present(rules: &OwnedFd, path: &str, access: u64) -> io::Result<()> {
    match allow(rules, Path::new(path), access) {
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied) => Ok(()),
        result => result,
    }
}

fn allow(rules: &OwnedFd, path: &Path, access: u64) -> io::Result<()> {
    let name = CString::new(path.as_os_str().as_bytes())?;
    // SAFETY: `name` is NUL-terminated. O_PATH opens nothing for reading or writing.
    let file = owned(unsafe { libc::open(name.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) } as i64)?;
    let is_dir = std::fs::metadata(path)?.is_dir();
    let attr = landlock::PathBeneathAttr {
        allowed_access: if is_dir { access } else { access & landlock::ON_FILES },
        parent_fd: file.as_raw_fd(),
    };
    // SAFETY: `attr` is what this rule type takes, and both descriptors are open.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            rules.as_raw_fd(),
            landlock::RULE_PATH_BENEATH,
            &raw const attr,
            0u32,
        )
    };
    if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

#[cfg(target_arch = "x86_64")]
const ARCH: Option<u32> = Some(0xC000_003E);
#[cfg(target_arch = "aarch64")]
const ARCH: Option<u32> = Some(0xC000_00B7);
#[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
const ARCH: Option<u32> = None;

/// System calls no build needs, refused with EPERM.
const REFUSED: &[libc::c_long] = &[
    // The network, and local services such as the session bus or an SSH agent. io_uring can open
    // sockets without the socket call.
    libc::SYS_socket,
    libc::SYS_io_uring_setup,
    // Leaving the process group, which is how the whole build is stopped.
    libc::SYS_setsid,
    libc::SYS_setpgid,
    // File details Landlock doesn't cover, by path or through a file open for reading.
    libc::SYS_fchown,
    libc::SYS_fchownat,
    libc::SYS_setxattr,
    libc::SYS_lsetxattr,
    libc::SYS_fsetxattr,
    SYS_SETXATTRAT,
    libc::SYS_removexattr,
    libc::SYS_lremovexattr,
    libc::SYS_fremovexattr,
    SYS_REMOVEXATTRAT,
    SYS_FILE_SETATTR,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_chown,
    #[cfg(target_arch = "x86_64")]
    libc::SYS_lchown,
    // Signals: older kernels (before 6.12) can't limit them to the build's own processes, and killing
    // the app would leave the build without its limits.
    libc::SYS_kill,
    libc::SYS_tkill,
    libc::SYS_tgkill,
    libc::SYS_rt_sigqueueinfo,
    libc::SYS_rt_tgsigqueueinfo,
    libc::SYS_pidfd_send_signal,
    // Other processes' memory, open files and share of the processor. See also `prlimit64` in `filter`.
    libc::SYS_ptrace,
    libc::SYS_process_vm_readv,
    libc::SYS_process_vm_writev,
    libc::SYS_process_madvise,
    libc::SYS_process_mrelease,
    libc::SYS_pidfd_open,
    libc::SYS_pidfd_getfd,
    libc::SYS_kcmp,
    libc::SYS_setpriority,
    libc::SYS_ioprio_set,
    libc::SYS_sched_setaffinity,
    libc::SYS_sched_setattr,
    libc::SYS_sched_setparam,
    libc::SYS_sched_setscheduler,
    // Memory and messages shared by number or name instead of through a file.
    libc::SYS_shmget,
    libc::SYS_shmat,
    libc::SYS_shmctl,
    libc::SYS_msgget,
    libc::SYS_msgsnd,
    libc::SYS_msgrcv,
    libc::SYS_msgctl,
    libc::SYS_semget,
    libc::SYS_semop,
    libc::SYS_semtimedop,
    libc::SYS_semctl,
    libc::SYS_mq_open,
    libc::SYS_mq_unlink,
    // The kernel itself.
    libc::SYS_bpf,
    libc::SYS_perf_event_open,
    libc::SYS_userfaultfd,
    libc::SYS_add_key,
    libc::SYS_request_key,
    libc::SYS_keyctl,
    libc::SYS_mount,
    libc::SYS_umount2,
    libc::SYS_open_tree,
    libc::SYS_move_mount,
    libc::SYS_fsopen,
    libc::SYS_fsconfig,
    libc::SYS_fsmount,
    libc::SYS_fspick,
    libc::SYS_mount_setattr,
    libc::SYS_unshare,
    libc::SYS_setns,
];
/// Changing a file's permissions, which Landlock doesn't cover either. These do nothing but report
/// success: Biber gives up when it can't set permissions on the files it unpacks, though it creates
/// them with the ones it needs.
const IGNORED: &[libc::c_long] = &[
    #[cfg(target_arch = "x86_64")]
    libc::SYS_chmod,
    libc::SYS_fchmod,
    libc::SYS_fchmodat,
    SYS_FCHMODAT2,
];
/// The same numbers on every architecture. Not in every version of the libc crate.
const SYS_FCHMODAT2: libc::c_long = 452;
const SYS_SETXATTRAT: libc::c_long = 463;
const SYS_REMOVEXATTRAT: libc::c_long = 466;
const SYS_FILE_SETATTR: libc::c_long = 469;

/// The seccomp program: end the process if it uses another architecture's calls, refuse
/// [`REFUSED`] and changing another process's limits, skip [`IGNORED`], allow the rest.
fn filter(arch: u32) -> Vec<libc::sock_filter> {
    const LOAD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
    const IF_EQUAL: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
    const IF_AT_LEAST: u16 = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;
    const RETURN: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
    /// Offsets in `struct seccomp_data`.
    const NUMBER: u32 = 0;
    const ARCHITECTURE: u32 = 4;
    const FIRST_ARGUMENT: u32 = 16; // its low half, on the little-endian processors in `ARCH`
    /// x86-64's second set of call numbers (x32), which would slip past the list.
    const X32: u32 = 0x4000_0000;

    let step = |code, k, jt, jf| libc::sock_filter { code, jt, jf, k };
    let refuse = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;
    // "Error" 0: the call is skipped and returns success.
    let ignore = libc::SECCOMP_RET_ERRNO;
    let mut program = vec![
        step(LOAD, ARCHITECTURE, 0, 0),
        step(IF_EQUAL, arch, 1, 0),
        step(RETURN, libc::SECCOMP_RET_KILL_PROCESS, 0, 0),
        step(LOAD, NUMBER, 0, 0),
        step(IF_AT_LEAST, X32, 0, 1),
        step(RETURN, refuse, 0, 0),
    ];
    for (calls, answer) in [(REFUSED, refuse), (IGNORED, ignore)] {
        for &call in calls {
            program.push(step(IF_EQUAL, call as u32, 0, 1));
            program.push(step(RETURN, answer, 0, 0));
        }
    }
    program.extend([
        // libc sets a process's own limits with this, as process 0. Another's could be set to end it.
        step(IF_EQUAL, libc::SYS_prlimit64 as u32, 0, 3),
        step(LOAD, FIRST_ARGUMENT, 0, 0),
        step(IF_EQUAL, 0, 1, 0),
        step(RETURN, refuse, 0, 0),
        step(RETURN, libc::SECCOMP_RET_ALLOW, 0, 0),
    ]);
    program
}

pub struct Tree {
    child: Child,
    watchdog: Watchdog,
}

impl Tree {
    pub fn spawn(job: &Job, access: &Access, limits: &Limits) -> Result<Self, CoreError> {
        check_support()?;
        let rules = ruleset(access).map_err(|e| {
            Unavailable::new(IsolationCapability::Files, format!("Landlock's rules could not be set up ({e})."))
        })?;
        let mut program = filter(ARCH.expect("check_support requires a known architecture"));
        let limits = *limits;
        let watchdog = Watchdog::start()?;
        let mut cmd = unix::command(&job.program, job, watchdog.group());
        cmd.args(&job.args);
        // SAFETY: the closure runs between fork and exec, and only makes system calls on memory
        // prepared before the fork.
        unsafe {
            cmd.pre_exec(move || {
                unix::set_limits(&limits)?;
                // Per process, so one of them can't use it all up between two measurements.
                unix::lower(libc::RLIMIT_AS as _, limits.memory)?;
                confine(&rules, &mut program)
            });
        }
        let child = cmd.spawn().map_err(|e| {
            CoreError::new(ErrorCode::ProcessFailed, format!("the sandboxed build could not be started ({e})"))
        })?;
        Ok(Self { child, watchdog })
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
        // SAFETY: sysconf has no preconditions.
        let page = u64::try_from(unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).unwrap_or(4096);
        let watchdog = self.watchdog.group();
        let pages = group_members(watchdog, Some(watchdog));
        Usage { memory: pages.iter().sum::<u64>() * page, processes: pages.len() }
    }

    /// Kill every process of the build, reap the first one and return its exit code. The filter
    /// keeps them all in one process group, so a signal to it reaches every one.
    pub fn kill(&mut self) -> Option<i32> {
        let pgid = self.watchdog.group();
        kill_group(pgid);
        let deadline = Instant::now() + Duration::from_secs(5);
        while !group_members(pgid, None).is_empty() && Instant::now() < deadline {
            kill_group(pgid);
            std::thread::sleep(Duration::from_millis(2));
        }
        self.child.wait().ok().and_then(|status| status.code())
    }
}

impl Drop for Tree {
    /// Also when the thread that runs the build panics. Ending it twice does no harm.
    fn drop(&mut self) {
        self.kill();
    }
}

/// Leads the process group that a build runs in, and kills all of it when the app is gone, if it crashes
/// in the middle of a build, say. It is there before the build, so nothing ever runs without it.
struct Watchdog(Child);

impl Watchdog {
    fn start() -> Result<Self, Unavailable> {
        // `read` returns once nobody can write to the pipe any more, which only the app can. A build that is
        // just being started still has the app's end, until it is in the group and its program runs.
        let started = Command::new("/bin/sh")
            .args(["-c", "read -r _; kill -s KILL -- \"-$$\""])
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn();
        started.map(Self).map_err(|e| {
            let why = format!("The program that ends a build when Pendulum crashes could not be started ({e}).");
            Unavailable::new(IsolationCapability::Processes, why)
        })
    }

    /// The group's number. No other group gets it while this is here.
    fn group(&self) -> libc::pid_t {
        self.0.id() as libc::pid_t
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn kill_group(pgid: libc::pid_t) {
    // SAFETY: killpg only sends a signal. The group's leader, the watchdog, hasn't been reaped, so the id is ours.
    unsafe { libc::killpg(pgid, libc::SIGKILL) };
}

/// Apply the sandbox to the calling process. Only makes system calls.
fn confine(rules: &OwnedFd, program: &mut [libc::sock_filter]) -> io::Result<()> {
    let done = |rc: i64| if rc == 0 { Ok(()) } else { Err(io::Error::last_os_error()) };
    // SAFETY: plain system calls. `filter` points at `program`, which outlives the call.
    unsafe {
        // Files the app has open must not reach the build: Landlock doesn't check open files.
        done(libc::syscall(libc::SYS_close_range, 3u32, u32::MAX, libc::CLOSE_RANGE_CLOEXEC))?;
        done(libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) as i64)?;
        // latexmk doesn't outlive the app if that crashes, so it starts nothing more. The watchdog ends
        // what it had started.
        done(libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL, 0, 0, 0) as i64)?;
        done(libc::syscall(libc::SYS_landlock_restrict_self, rules.as_raw_fd(), 0u32))?;
        let filter = libc::sock_fprog { len: program.len() as u16, filter: program.as_mut_ptr() };
        done(libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &raw const filter, 0, 0) as i64)
    }
}

/// The resident memory, in pages, of each live process in a group, but for `except`.
fn group_members(pgid: libc::pid_t, except: Option<libc::pid_t>) -> Vec<u64> {
    let Ok(entries) = std::fs::read_dir("/proc") else { return vec![] };
    entries
        .flatten()
        .filter(|entry| entry.file_name().as_bytes().iter().all(u8::is_ascii_digit))
        .filter(|entry| except.is_none_or(|pid| *entry.file_name() != *pid.to_string()))
        .filter_map(|entry| std::fs::read_to_string(entry.path().join("stat")).ok())
        .filter_map(|stat| {
            // `pid (name) state ppid pgrp ...`, where the name may hold spaces and parentheses.
            let fields: Vec<&str> = stat[stat.rfind(')')? + 1..].split_whitespace().collect();
            let gone = matches!(*fields.first()?, "Z" | "X");
            (!gone && fields.get(2)?.parse() == Ok(pgid)).then(|| fields.get(21)?.parse().ok())?
        })
        .collect()
}

pub fn check_support() -> Result<(), Unavailable> {
    if ARCH.is_none() {
        return Err(Unavailable::new(
            IsolationCapability::Network,
            "Pendulum has no system call filter for this processor.",
        ));
    }
    let version = landlock_version();
    if version < MIN_LANDLOCK {
        let why = if version < 0 {
            "It needs Landlock, which this Linux kernel doesn't have or has turned off. Use Linux 6.2 or later with Landlock enabled."
        } else {
            "It needs a newer version of Landlock than this Linux kernel has. Update to Linux 6.2 or later."
        };
        return Err(Unavailable::new(IsolationCapability::Files, why));
    }
    // SAFETY: asks whether the action is supported, and changes nothing.
    let seccomp = unsafe {
        let action = libc::SECCOMP_RET_ERRNO;
        libc::syscall(libc::SYS_seccomp, libc::SECCOMP_GET_ACTION_AVAIL, 0u32, &raw const action)
    };
    if seccomp != 0 {
        return Err(Unavailable::new(
            IsolationCapability::Network,
            "It needs seccomp filters, which this Linux kernel doesn't have or has turned off.",
        ));
    }
    Ok(())
}

pub fn print_files(given: &Path, secret: &Path) -> (PathBuf, Vec<OsString>) {
    ("/bin/cat".into(), vec![given.into(), secret.into()])
}

pub fn base_env() -> Vec<(OsString, OsString)> {
    vec![]
}

pub fn system_dirs() -> Vec<PathBuf> {
    ["/usr/local/bin", "/usr/bin", "/bin"].map(PathBuf::from).to_vec()
}
