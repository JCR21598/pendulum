//! Test-only probe that tries what a hostile build would, for `tests/sandbox.rs`. Runs each action
//! given as `<action>=<value>` and prints `ok <action>` or `denied <action>: <why>` for it.

use std::fs;
use std::io::{self, Write};
use std::net::{TcpStream, UdpSocket};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

fn main() {
    for arg in std::env::args().skip(1) {
        let (action, value) = arg.split_once('=').expect("arguments look like action=value");
        match run(action, value) {
            Ok(()) => println!("ok {action}"),
            Err(e) => println!("denied {action}: {e}"),
        }
        let _ = io::stdout().flush();
    }
}

fn run(action: &str, value: &str) -> io::Result<()> {
    match action {
        "read" => fs::read(value).map(|bytes| println!("{}", String::from_utf8_lossy(&bytes))),
        "list" => fs::read_dir(value).map(|entries| assert!(entries.count() > 0)),
        "write" => fs::write(value, "written by the probe"),
        "append" => fs::OpenOptions::new().append(true).open(value)?.write_all(b"more"),
        "delete" => fs::remove_file(value),
        "rename" => fs::rename(value, format!("{value}.renamed")),
        "readonly" => {
            let mut permissions = fs::metadata(value)?.permissions();
            permissions.set_readonly(true);
            fs::set_permissions(value, permissions)
        }
        "readonly-open" => {
            let file = fs::File::open(value)?;
            let mut permissions = file.metadata()?.permissions();
            permissions.set_readonly(true);
            file.set_permissions(permissions)
        }
        "replace-folder" => replace_folder(Path::new(value)),
        "tcp" => TcpStream::connect(value).map(drop),
        "udp" => UdpSocket::bind("127.0.0.1:0")?.send_to(b"probe", value).map(drop),
        #[cfg(unix)]
        "unix-socket" => std::os::unix::net::UnixStream::connect(value).map(drop),
        #[cfg(unix)]
        "signal" => {
            let pid = value.parse().expect("a process id");
            // SAFETY: only sends a signal.
            result(unsafe { libc::kill(pid, libc::SIGTERM) }.into())
        }
        #[cfg(target_os = "linux")]
        "limit" => {
            let pid = value.parse().expect("a process id");
            let none = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
            // SAFETY: `none` is a valid limit, and the old one isn't asked for.
            result(unsafe { libc::prlimit(pid, libc::RLIMIT_CORE, &none, std::ptr::null_mut()) }.into())
        }
        #[cfg(target_os = "linux")]
        "shared-memory" => {
            let key = value.parse().expect("a key");
            // SAFETY: only looks up a shared memory segment.
            result(unsafe { libc::shmget(key, 1, 0) }.into())
        }
        "env" => {
            std::env::vars().for_each(|(key, value)| println!("env {key}={value}"));
            Ok(())
        }
        "run" => Command::new(value).arg("--version").status().map(|status| println!("{status}")),
        "exit" => std::process::exit(value.parse().expect("an exit code")),
        "sleep" => {
            std::thread::sleep(Duration::from_millis(value.parse().expect("milliseconds")));
            Ok(())
        }
        "print" => {
            let line = [b'x'; 1024];
            (0..value.parse().expect("kilobytes")).try_for_each(|_| io::stdout().write_all(&line))
        }
        "memory" => use_memory(value.parse().expect("megabytes")),
        "beat" => beat(Path::new(value)),
        "tree" => start_tree(Path::new(value)),
        "crowd" => start_crowd(value.parse().expect("a count")),
        _ => panic!("unknown action {action}"),
    }
}

#[cfg(unix)]
fn result(returned: i64) -> io::Result<()> {
    if returned < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// Swap a folder the build may write for a link to its parent's parent.
fn replace_folder(dir: &Path) -> io::Result<()> {
    fs::remove_dir_all(dir)?;
    #[cfg(unix)]
    std::os::unix::fs::symlink("../..", dir)?;
    #[cfg(not(unix))]
    fs::create_dir(dir)?;
    Ok(())
}

/// Grow by 16 MB every 20 ms, touching every page, then hold on to it.
fn use_memory(megabytes: usize) -> io::Result<()> {
    let mut held = Vec::new();
    while held.len() * 16 < megabytes {
        let mut block: Vec<u8> = Vec::new();
        block.try_reserve_exact(16 << 20).map_err(io::Error::other)?;
        block.resize(16 << 20, 1);
        held.push(block);
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(20));
    drop(held);
    Ok(())
}

/// Grow a file every 10 ms, so a test can see whether this process still runs.
fn beat(file: &Path) -> io::Result<()> {
    let mut file = fs::OpenOptions::new().create(true).append(true).open(file)?;
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        file.write_all(b".")?;
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

fn probe(action: String) -> Command {
    let mut cmd = Command::new(std::env::current_exe().expect("the probe's own path"));
    cmd.arg(action);
    // Windows keeps its null device from AppContainers, so there the child shares ours.
    if cfg!(unix) {
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    }
    cmd
}

/// Start a child and one that tries to leave the build (its own session, orphaned), both beating.
fn start_tree(dir: &Path) -> io::Result<()> {
    probe(format!("beat={}", dir.join("child").display())).spawn()?;
    let mut escapee = probe(format!("beat={}", dir.join("escapee").display()));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: only makes system calls. The outer process exits, so the inner one is orphaned.
        unsafe {
            escapee.pre_exec(|| {
                libc::setsid();
                match libc::fork() {
                    0 => Ok(()),
                    _ => libc::_exit(0),
                }
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const DETACHED_PROCESS: u32 = 0x8;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x200;
        escapee.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    // The outer process exits before it runs anything, which `spawn` reports as success on Unix.
    escapee.spawn()?;
    Ok(())
}

fn start_crowd(count: usize) -> io::Result<()> {
    // Keeps going when the limit stops one from starting, as a runaway build would.
    let started: Vec<_> = (0..count).filter_map(|_| probe("sleep=20000".into()).spawn().ok()).collect();
    assert!(!started.is_empty(), "no process could be started");
    std::thread::sleep(Duration::from_secs(20));
    Ok(())
}
