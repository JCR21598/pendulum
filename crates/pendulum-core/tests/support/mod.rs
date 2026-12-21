//! Fake programs for tests that run them, written so that parallel tests can't make them unrunnable.
//!
//! A program started on another test thread while a script is still open for writing inherits that
//! open file until it has started, and Linux refuses to run a file that is open for writing ("Text file
//! busy"). So no program starts while a script is being written.

#![cfg(unix)]

use std::path::Path;
use std::sync::RwLock;

static STARTING: RwLock<()> = RwLock::new(());

/// Write an executable shell script to `path`.
pub fn write_script(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    let _writing = STARTING.write().unwrap_or_else(|e| e.into_inner());
    std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Run `f`, which may start programs, while no script is being written.
pub fn starting<T>(f: impl FnOnce() -> T) -> T {
    let _starting = STARTING.read().unwrap_or_else(|e| e.into_inner());
    f()
}
