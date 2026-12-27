//! Windows: a drive letter for the app's own TeX folder.
//!
//! TeX's programs look up every folder above their own when they start, and exit when they can't. In an
//! AppContainer they can't see the drive's root or `C:\Users`, and only an administrator can change that.
//! So builds start them through a drive letter whose root is the app's folder: nothing is above it. The
//! letter belongs to the user's session, like one made with `subst`, and needs no special rights. The path
//! is also short, and in plain letters whatever the user is called.
//!
//! The letter gives no access. What builds can open is still up to the access lists of the real folders.

use super::plain_path;
use crate::locks::{self, Held};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows_sys::Win32::Storage::FileSystem::{
    DDD_EXACT_MATCH_ON_REMOVE, DDD_NO_BROADCAST_SYSTEM, DDD_RAW_TARGET_PATH, DDD_REMOVE_DEFINITION, DefineDosDeviceW,
    GetLogicalDrives, QueryDosDeviceW,
};

/// Held by every running app that uses the letter of the folder it is in.
const LOCK: &str = "drive.lock";

struct Drive {
    /// The folder, without links.
    root: PathBuf,
    letter: char,
    _shared: Option<Held>,
}

static DRIVES: Mutex<Vec<Drive>> = Mutex::new(Vec::new());

fn drives() -> MutexGuard<'static, Vec<Drive>> {
    DRIVES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

/// How Windows records a letter for `root`.
fn record(root: &Path) -> String {
    format!(r"\??\{}", root.display())
}

/// What `letter` stands for now.
fn target(letter: char) -> Option<String> {
    let mut target = vec![0u16; 1024];
    // SAFETY: the name is NUL-terminated and the buffer as long as stated.
    let length = unsafe { QueryDosDeviceW(wide(&format!("{letter}:")).as_ptr(), target.as_mut_ptr(), 1024) };
    (length > 0).then(|| String::from_utf16_lossy(&target[..target.iter().position(|&c| c == 0).unwrap_or(0)]))
}

/// The root of a drive that is `dir`. Another running app's letter for it is used too.
pub fn root_for(dir: &Path) -> io::Result<PathBuf> {
    let root = plain_path(&dir.canonicalize()?);
    let wanted = record(&root);
    let mut drives = drives();
    drives.retain(|drive| drive.root != root || target(drive.letter).as_deref() == Some(&*wanted));
    if let Some(drive) = drives.iter().find(|drive| drive.root == root) {
        return Ok(format!(r"{}:\", drive.letter).into());
    }
    // From the end of the alphabet, where nobody's disks and sticks go.
    let letters = || ('D'..='Z').rev();
    let known = letters().find(|letter| target(*letter).as_deref() == Some(&*wanted));
    // SAFETY: takes no arguments.
    let taken = unsafe { GetLogicalDrives() };
    let free =
        || letters().find(|&letter| taken & (1 << (letter as u32 - 'A' as u32)) == 0 && target(letter).is_none());
    let letter = match known {
        Some(letter) => letter,
        None => {
            let letter = free().ok_or_else(|| io::Error::other("every drive letter is taken"))?;
            // SAFETY: both strings are NUL-terminated.
            let made = unsafe {
                DefineDosDeviceW(
                    DDD_RAW_TARGET_PATH | DDD_NO_BROADCAST_SYSTEM,
                    wide(&format!("{letter}:")).as_ptr(),
                    wide(&wanted).as_ptr(),
                )
            };
            if made == 0 {
                return Err(io::Error::last_os_error());
            }
            letter
        }
    };
    let _shared = locks::try_share(&root.join(LOCK));
    drives.push(Drive { root, letter, _shared });
    Ok(format!(r"{letter}:\").into())
}

/// The folder with a drive letter that `dir` is in.
pub fn root_above(dir: &Path) -> Option<PathBuf> {
    drives().iter().map(|drive| &drive.root).find(|root| dir.starts_with(root)).cloned()
}

/// Give the letters back, except those that another running app uses.
pub fn release() {
    for Drive { root, letter, _shared } in drives().drain(..) {
        drop(_shared);
        let Some(_alone) = locks::try_hold(&root.join(LOCK)) else { continue };
        // SAFETY: both strings are NUL-terminated.
        unsafe {
            DefineDosDeviceW(
                DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE | DDD_RAW_TARGET_PATH | DDD_NO_BROADCAST_SYSTEM,
                wide(&format!("{letter}:")).as_ptr(),
                wide(&record(&root)).as_ptr(),
            )
        };
    }
}
