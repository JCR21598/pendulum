//! Process-group runner with timeout and cancellation support for both real and fake `latexmk`.

use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    Exited { code: Option<i32>, stdout: String, stderr: String, elapsed: Duration },
    TimedOut { pgid: u32, stdout: String, stderr: String, elapsed: Duration },
    Cancelled { pgid: u32, stdout: String, stderr: String, elapsed: Duration },
}

/// Spawn `exe` with `args` in `cwd` inside its own process group (`shell_escape=f`) and wait
/// until it exits, `timeout` elapses, or `cancel` becomes `true`.
pub fn run_compiler(
    exe: &Path,
    args: &[String],
    cwd: &Path,
    timeout: Duration,
    cancel: Option<Arc<AtomicBool>>,
) -> std::io::Result<RunOutcome> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .current_dir(cwd)
        .env("shell_escape", "f")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }

    let started = Instant::now();
    let mut child = cmd.spawn()?;
    let pgid = child.id();
    let stdout = child.stdout.take().expect("stdout is piped");
    let stderr = child.stderr.take().expect("stderr is piped");

    let (out_tx, out_rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stdout.take(4 * 1024 * 1024).read_to_end(&mut buf);
        let _ = out_tx.send(buf);
    });

    let (err_tx, err_rx) = mpsc::channel();
    thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = stderr.take(4 * 1024 * 1024).read_to_end(&mut buf);
        let _ = err_tx.send(buf);
    });

    let deadline = started + timeout;
    enum StopReason {
        Exited(Option<i32>),
        TimedOut,
        Cancelled,
    }

    let reason = loop {
        if let Some(flag) = &cancel
            && flag.load(Ordering::SeqCst)
        {
            kill_tree(&mut child);
            break StopReason::Cancelled;
        }
        match child.try_wait()? {
            Some(status) => break StopReason::Exited(status.code()),
            None if Instant::now() >= deadline => {
                kill_tree(&mut child);
                break StopReason::TimedOut;
            }
            None => thread::sleep(Duration::from_millis(10)),
        }
    };

    let drain_wait = Duration::from_millis(200);
    let stdout_str = String::from_utf8_lossy(&out_rx.recv_timeout(drain_wait).unwrap_or_default()).into_owned();
    let stderr_str = String::from_utf8_lossy(&err_rx.recv_timeout(drain_wait).unwrap_or_default()).into_owned();
    let elapsed = started.elapsed();

    Ok(match reason {
        StopReason::Exited(code) => RunOutcome::Exited { code, stdout: stdout_str, stderr: stderr_str, elapsed },
        StopReason::TimedOut => RunOutcome::TimedOut { pgid, stdout: stdout_str, stderr: stderr_str, elapsed },
        StopReason::Cancelled => RunOutcome::Cancelled { pgid, stdout: stdout_str, stderr: stderr_str, elapsed },
    })
}

/// Return `true` if any process in process group `pgid` still exists.
#[cfg(unix)]
pub fn is_process_group_alive(pgid: u32) -> bool {
    let Ok(pgid) = i32::try_from(pgid) else { return false };
    // SAFETY: kill(-pgid, 0) checks whether any process remains in the process group.
    let rc = unsafe { libc::kill(-pgid, 0) };
    if rc == 0 {
        return true;
    }
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
pub fn is_process_group_alive(_pgid: u32) -> bool {
    false
}

/// Kill the child and its entire process group on Unix (and the child on Windows).
pub fn kill_tree(child: &mut Child) {
    #[cfg(unix)]
    {
        if let Ok(pid) = i32::try_from(child.id()) {
            // SAFETY: killpg sends SIGKILL to the process group we created with `process_group(0)`.
            unsafe { libc::killpg(pid, libc::SIGKILL) };
        }
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Return `true` if a process with `pid` still exists.
#[cfg(unix)]
pub fn is_pid_alive(pid: u32) -> bool {
    let Ok(pid) = i32::try_from(pid) else { return false };
    // SAFETY: kill(pid, 0) checks process existence without delivering a signal.
    let rc = unsafe { libc::kill(pid, 0) };
    if rc == 0 {
        return true;
    }
    // EPERM means the process exists even though we cannot signal it; ESRCH means it is gone.
    std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

#[cfg(not(unix))]
pub fn is_pid_alive(_pid: u32) -> bool {
    false
}
