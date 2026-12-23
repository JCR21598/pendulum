//! What macOS and Linux share: starting the process group, waiting without reaping, and limits.

use super::{IsolationCapability, Job, Limits, Unavailable};
use std::io;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

/// A command for `job` in the process group of `watchdog`, with nothing inherited but its pipes.
pub fn command(program: &std::path::Path, job: &Job, watchdog: &Watchdog) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .envs(job.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&job.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(watchdog.group() as i32);
    cmd
}

/// Lower the limits of the calling process, which its children inherit. Only makes system calls,
/// so it is safe between fork and exec.
pub fn set_limits(limits: &Limits) -> io::Result<()> {
    let cpu = limits.time.as_secs().saturating_add(1);
    lower(libc::RLIMIT_CPU as _, cpu)?;
    lower(libc::RLIMIT_FSIZE as _, limits.file_size)?;
    lower(libc::RLIMIT_CORE as _, 0)
}

pub fn lower(resource: libc::c_int, value: u64) -> io::Result<()> {
    let mut limit = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `limit` is a valid rlimit for the kernel to fill in.
    if unsafe { libc::getrlimit(resource as _, &mut limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let value = (value as libc::rlim_t).min(limit.rlim_max);
    let limit = libc::rlimit { rlim_cur: value, rlim_max: value };
    // SAFETY: `limit` is a valid rlimit.
    if unsafe { libc::setrlimit(resource as _, &limit) } != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether the child has exited, leaving it unreaped so its process id can't be reused.
pub fn has_exited(child: &Child) -> io::Result<bool> {
    // SAFETY: siginfo_t is plain data, and all zeros is a valid value for it.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: the pid is a child of ours that nothing has reaped, and `info` is valid to write to.
    let rc =
        unsafe { libc::waitid(libc::P_PID, child.id() as _, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) };
    if rc != 0 {
        let error = io::Error::last_os_error();
        return if error.kind() == io::ErrorKind::Interrupted { Ok(false) } else { Err(error) };
    }
    // SAFETY: waitid filled `info` in, or left it zeroed when the child is still running.
    Ok(unsafe { info.si_pid() } != 0)
}

/// Leads the process group that a build runs in, and kills all of it when the app is gone, if it crashes
/// in the middle of a build, say. It is there before the build, so nothing ever runs without it.
pub struct Watchdog(Child);

impl Watchdog {
    pub fn start() -> Result<Self, Unavailable> {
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
    pub fn group(&self) -> u32 {
        self.0.id()
    }
}

impl Drop for Watchdog {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub fn kill_group(pgid: i32) {
    // SAFETY: killpg only sends a signal. The group's leader, the watchdog, hasn't been reaped, so the id is ours.
    unsafe { libc::killpg(pgid, libc::SIGKILL) };
}
