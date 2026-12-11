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

/// Spawn `exe` with `args` in `cwd` inside its own process group (Unix) or Job Object (Windows)
/// with `shell_escape=f` and wait until it exits, `timeout` elapses, or `cancel` becomes `true`.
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

    #[cfg(windows)]
    let job = win_job::JobObject::for_child(&child);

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
            #[cfg(windows)]
            kill_tree_windows(&mut child, job.as_ref());
            #[cfg(not(windows))]
            kill_tree(&mut child);
            break StopReason::Cancelled;
        }
        match child.try_wait()? {
            Some(status) => break StopReason::Exited(status.code()),
            None if Instant::now() >= deadline => {
                #[cfg(windows)]
                kill_tree_windows(&mut child, job.as_ref());
                #[cfg(not(windows))]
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

/// Kill the child and its entire process group on Unix.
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

#[cfg(windows)]
fn kill_tree_windows(child: &mut Child, job: Option<&win_job::JobObject>) {
    if let Some(job) = job {
        job.terminate();
    } else {
        // Fallback if Job Object assignment was unavailable.
        let _ = Command::new("taskkill")
            .args(["/F", "/T", "/PID", &child.id().to_string()])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// Return `true` if any process in process group `pgid` still exists (Unix) or if `pgid` is
/// still running (Windows).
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

#[cfg(windows)]
pub fn is_process_group_alive(pgid: u32) -> bool {
    is_pid_alive(pgid)
}

#[cfg(not(any(unix, windows)))]
pub fn is_process_group_alive(_pgid: u32) -> bool {
    false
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

#[cfg(windows)]
pub fn is_pid_alive(pid: u32) -> bool {
    win_job::is_pid_alive(pid)
}

#[cfg(not(any(unix, windows)))]
pub fn is_pid_alive(_pid: u32) -> bool {
    false
}

#[cfg(windows)]
mod win_job {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle;
    use std::process::Child;

    type Handle = *mut c_void;
    type Bool = i32;

    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const STILL_ACTIVE: u32 = 259;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateJobObjectW(security_attributes: *mut c_void, name: *const u16) -> Handle;
        fn AssignProcessToJobObject(job: Handle, process: Handle) -> Bool;
        fn TerminateJobObject(job: Handle, exit_code: u32) -> Bool;
        fn OpenProcess(desired_access: u32, inherit_handles: Bool, process_id: u32) -> Handle;
        fn GetExitCodeProcess(process: Handle, exit_code: *mut u32) -> Bool;
        fn CloseHandle(object: Handle) -> Bool;
    }

    pub struct JobObject(Handle);

    impl JobObject {
        pub fn for_child(child: &Child) -> Option<Self> {
            // SAFETY: Creating an anonymous Job Object with null security attributes and name.
            let handle = unsafe { CreateJobObjectW(std::ptr::null_mut(), std::ptr::null()) };
            if handle.is_null() {
                return None;
            }
            let job = Self(handle);
            // SAFETY: `child.as_raw_handle()` is a valid process handle owned by `child`.
            let assigned = unsafe { AssignProcessToJobObject(job.0, child.as_raw_handle()) };
            if assigned == 0 {
                return None;
            }
            Some(job)
        }

        pub fn terminate(&self) {
            // SAFETY: `self.0` is a valid Job Object handle owned by `self`.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for JobObject {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a valid handle owned exclusively by `self`.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    pub fn is_pid_alive(pid: u32) -> bool {
        // SAFETY: Opening a process with query-only rights and immediately closing the handle.
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if handle.is_null() {
                return false;
            }
            let mut exit_code: u32 = 0;
            let ok = GetExitCodeProcess(handle, &mut exit_code);
            CloseHandle(handle);
            ok != 0 && exit_code == STILL_ACTIVE
        }
    }
}
