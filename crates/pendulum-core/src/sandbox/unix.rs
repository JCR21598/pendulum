//! What macOS and Linux share: starting the process group, waiting without reaping, and limits.

use super::{Job, Limits};
use std::io::{self, PipeWriter};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitStatus, Stdio};

/// A command for `job` in the process group `group`, with nothing inherited but its pipes.
pub fn command(program: &std::path::Path, job: &Job, group: libc::pid_t) -> Command {
    let mut cmd = Command::new(program);
    cmd.env_clear()
        .envs(job.env.iter().map(|(k, v)| (k, v)))
        .current_dir(&job.cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(group);
    cmd
}

/// Leads the process group that programs of the app's run in, and kills all of it when the app is gone, if it
/// crashes, say. It is there before them, so nothing in the group ever runs without it.
pub struct Watchdog(Child);

impl Watchdog {
    pub fn start() -> io::Result<Self> {
        // `read` returns once nobody can write to the pipe any more, which only the app can. A program that is
        // just being started still has the app's end, until it is in the group and runs.
        Command::new("/bin/sh")
            .args(["-c", "read -r _; kill -s KILL -- \"-$$\""])
            .env_clear()
            .current_dir("/")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .map(Self)
    }

    /// The group's number. No other group gets it while this is here.
    pub fn group(&self) -> libc::pid_t {
        self.0.id() as libc::pid_t
    }

    /// Kill every process in the group, this one too.
    pub fn kill_group(&self) {
        // SAFETY: killpg only sends a signal. The group's leader, this one, hasn't been reaped, so the id is ours.
        unsafe { libc::killpg(self.group(), libc::SIGKILL) };
    }

    /// What the end of the app does.
    #[cfg(test)]
    pub fn lose_the_app(&mut self) {
        drop(self.0.stdin.take());
    }
}

impl Drop for Watchdog {
    /// Leaves nothing in the group without it.
    fn drop(&mut self) {
        self.kill_group();
        let _ = self.0.wait();
    }
}

/// A program of the app's that runs outside the sandbox, with everything it starts. None of it outlives the
/// app, not even when that crashes.
pub struct Guarded {
    child: Child,
    watchdog: Option<Watchdog>,
}

impl Guarded {
    /// Start it, printing to `output`.
    pub fn spawn(program: &Job, output: PipeWriter) -> io::Result<Self> {
        let watchdog = Watchdog::start()?;
        let mut cmd = command(&program.program, program, watchdog.group());
        cmd.args(&program.args).stderr(output.try_clone()?).stdout(output);
        Ok(Self { child: cmd.spawn()?, watchdog: Some(watchdog) })
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        self.child.try_wait()
    }

    /// End all of it, also what is left once the program itself has ended.
    pub fn kill(&mut self) {
        drop(self.watchdog.take());
        let _ = self.child.wait();
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::process::ExitStatusExt;

    #[test]
    fn what_a_watchdog_guards_ends_with_the_app() {
        let mut watchdog = Watchdog::start().unwrap();
        let mut guarded = Command::new("/bin/sh")
            .args(["-c", "sleep 60 & wait"]) // one that starts another
            .process_group(watchdog.group())
            .spawn()
            .unwrap();
        assert!(!has_exited(&guarded).unwrap());
        watchdog.lose_the_app();
        assert_eq!(guarded.wait().unwrap().signal(), Some(libc::SIGKILL));
    }
}
