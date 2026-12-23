//! Whole-file writes for Pendulum's own files in the app's data folder. Project files are written
//! through [`crate::scope::Scope`] instead.

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

const TEMP_SUFFIX: &str = ".tmp";

fn temp_prefix(name: &OsStr) -> String {
    format!(".{}.", name.to_string_lossy())
}

/// Remove the temporary files that writes to `path` left behind when their app died. Only for a file
/// nobody else can be writing now.
pub fn remove_leftovers(path: &Path) {
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else { return };
    let prefix = temp_prefix(name);
    for file in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = file.file_name();
        let name = name.to_string_lossy();
        if name.strip_prefix(&prefix).is_some_and(|rest| rest.ends_with(TEMP_SUFFIX)) {
            let _ = fs::remove_file(file.path());
        }
    }
}

/// Write `bytes` to `path` through a temporary file next to it, creating the folder if needed. A
/// failure or a crash leaves the previous file as it was. Only the user can read the file.
pub fn write(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    fs::create_dir_all(dir)?;
    let unique = format!("{}-{}", std::process::id(), COUNTER.fetch_add(1, Ordering::Relaxed));
    let temp = dir.join(format!("{}{unique}{TEMP_SUFFIX}", temp_prefix(name)));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let written = options
        .open(&temp)
        .and_then(|mut f| f.write_all(bytes).and_then(|()| f.sync_all()))
        .and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}
