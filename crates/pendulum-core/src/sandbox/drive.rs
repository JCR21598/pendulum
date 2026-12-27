//! Windows: a drive letter for the app's own TeX folder.
//!
//! TeX's programs look up every folder above their own when they start, and exit when they can't. In an
//! AppContainer they can't see the drive's root or `C:\Users`, and only an administrator can change that.
//! So builds start them through a drive letter whose root is the app's folder: nothing is above it. The
//! letter belongs to the user's session, like one made with `subst`, and needs no special rights. The path
//! is also short, and in plain letters whatever the user is called.
//!
//! The letter gives no access. What builds can open is still up to the access lists of the real folders.
//!
//! Running apps share a letter for the same folder. Only one of them at a time looks for one, makes one or gives
//! one back ([`Turn`]). The last one that uses it gives it back, if one of them made it ([`mark`]). After a crash,
//! nobody knows that any more. The letter then stays until the user logs out, and is used until then.

use super::plain_path;
use crate::locks::{self, Held, Kind, NoLock};
use sha2::{Digest, Sha256};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
use windows_sys::Win32::Storage::FileSystem::{
    DDD_EXACT_MATCH_ON_REMOVE, DDD_NO_BROADCAST_SYSTEM, DDD_RAW_TARGET_PATH, DDD_REMOVE_DEFINITION, DefineDosDeviceW,
    GetLogicalDrives, QueryDosDeviceW,
};
use windows_sys::Win32::System::Threading::{
    CreateMutexW, OpenMutexW, ReleaseMutex, SYNCHRONIZATION_SYNCHRONIZE, WaitForSingleObject,
};

/// Held by every running app that uses the letter of the folder it is in.
const LOCK: &str = "drive.lock";
/// How long to wait for another app that is making or giving back a letter, which takes it a moment.
const TURN_MS: u32 = 10_000;

struct Drive {
    /// The folder, without links.
    root: PathBuf,
    letter: char,
    /// Keeps the others from giving it back.
    shared: Held,
    /// Its [`mark`], unless it is someone else's.
    made: Option<OwnedHandle>,
}

/// The right to change drive letters, which one running app of this session has at a time.
struct Turn(OwnedHandle);

impl Turn {
    fn wait() -> io::Result<Self> {
        let mutex = named(r"Local\PendulumDriveLetters")?;
        // SAFETY: the handle is open. An app that died with it in hand left no more than a letter behind.
        match unsafe { WaitForSingleObject(mutex.as_raw_handle(), TURN_MS) } {
            WAIT_OBJECT_0 | WAIT_ABANDONED => Ok(Self(mutex)),
            _ => Err(io::Error::other("another Pendulum window is changing drive letters")),
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: this thread took it, and a guard like this doesn't leave its thread.
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

/// Make the named object, or open the one there is. It is gone once no program has it open any more.
fn named(name: &str) -> io::Result<OwnedHandle> {
    // SAFETY: default security, and the name is NUL-terminated. The returned handle is new and ours.
    unsafe {
        let raw = CreateMutexW(std::ptr::null(), 0, wide(name).as_ptr());
        if raw.is_null() { Err(io::Error::last_os_error()) } else { Ok(OwnedHandle::from_raw_handle(raw)) }
    }
}

/// The name of the object that says that an app made `letter` for `root`. Every running app that uses the letter
/// has it open, so it can't outlast them and be taken for someone else's letter later, as a file could.
fn mark(letter: char, root: &Path) -> String {
    let sum = Sha256::digest(root.as_os_str().as_encoded_bytes());
    let sum: String = sum[..16].iter().map(|byte| format!("{byte:02x}")).collect();
    format!(r"Local\PendulumDrive-{letter}-{sum}")
}

/// Open the mark, if there is one.
fn marked(letter: char, root: &Path) -> Option<OwnedHandle> {
    // SAFETY: the name is NUL-terminated. The returned handle is new and ours.
    unsafe {
        let raw = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide(&mark(letter, root)).as_ptr());
        (!raw.is_null()).then(|| OwnedHandle::from_raw_handle(raw))
    }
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
    let is_ours = |letter: char| target(letter).as_deref() == Some(&*wanted);
    drives.retain(|drive| drive.root != root || is_ours(drive.letter));
    if let Some(drive) = drives.iter().find(|drive| drive.root == root) {
        return Ok(format!(r"{}:\", drive.letter).into());
    }
    let _turn = Turn::wait()?;
    // Before looking, so a letter that is found stays.
    let shared = locks::strictly(&root.join(LOCK), Kind::Shared, &|_| false).map_err(|e| match e {
        NoLock::Taken => io::Error::other("another program has the lock of its drive letter"),
        NoLock::Unusable(e) => e,
    })?;
    // From the end of the alphabet, where nobody's disks and sticks go.
    let letters = || ('D'..='Z').rev();
    let (letter, made) = match letters().find(|&letter| is_ours(letter)) {
        Some(letter) => (letter, marked(letter, &root)),
        None => {
            // SAFETY: takes no arguments.
            let taken = unsafe { GetLogicalDrives() };
            let is_free = |letter: char| taken & (1 << (letter as u32 - 'A' as u32)) == 0 && target(letter).is_none();
            let letter = letters().find(|&letter| is_free(letter));
            let letter = letter.ok_or_else(|| io::Error::other("every drive letter is taken"))?;
            let made = named(&mark(letter, &root))?;
            define(letter, &wanted, 0)?;
            // Another program may have taken it in the same moment.
            if !is_ours(letter) {
                let _ = define(letter, &wanted, DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE);
                return Err(io::Error::other(format!("another program took the drive letter {letter}")));
            }
            (letter, Some(made))
        }
    };
    drives.push(Drive { root, letter, shared, made });
    Ok(format!(r"{letter}:\").into())
}

fn define(letter: char, target: &str, how: u32) -> io::Result<()> {
    // SAFETY: both strings are NUL-terminated.
    let done = unsafe {
        DefineDosDeviceW(
            how | DDD_RAW_TARGET_PATH | DDD_NO_BROADCAST_SYSTEM,
            wide(&format!("{letter}:")).as_ptr(),
            wide(target).as_ptr(),
        )
    };
    if done == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
}

/// The folder with a drive letter that `dir` is in.
pub fn root_above(dir: &Path) -> Option<PathBuf> {
    drives().iter().map(|drive| &drive.root).find(|root| dir.starts_with(root)).cloned()
}

/// Give the letters back, except those that another running app uses or that the app didn't make.
pub fn release() {
    let mut drives = drives();
    if drives.is_empty() {
        return;
    }
    // Without a turn they stay until the user logs out, and the next app that runs uses them.
    let turn = Turn::wait();
    for Drive { root, letter, shared, made } in drives.drain(..) {
        drop(shared);
        if turn.is_err() || made.is_none() {
            continue;
        }
        let Ok(_alone) = locks::strictly(&root.join(LOCK), Kind::Alone, &|_| false) else { continue };
        let _ = define(letter, &record(&root), DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_letter_is_given_back_only_by_the_app_that_made_it() {
        let dirs = [tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap()];
        let [ours, theirs] = dirs.each_ref().map(|dir| plain_path(&dir.path().canonicalize().unwrap()));
        fs::write(ours.join("a.txt"), "a").unwrap();
        let root = root_for(&ours).unwrap();
        assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "a");
        assert_eq!(root_for(&ours).unwrap(), root);
        assert_eq!(root_above(&ours.join("b")), Some(ours.clone()));

        // Someone else's for a folder is used, but stays.
        let taken = |letter: char| target(letter).is_some();
        let letter = ('D'..='Z').find(|&letter| !taken(letter)).unwrap();
        define(letter, &record(&theirs), 0).unwrap();
        assert_eq!(root_for(&theirs).unwrap(), PathBuf::from(format!(r"{letter}:\")));

        // As another app that still uses it.
        let ours_letter = root.to_str().unwrap().chars().next().unwrap();
        let other = locks::strictly(&ours.join(LOCK), Kind::Shared, &|_| false).unwrap();
        let mark = marked(ours_letter, &ours).unwrap();
        release();
        assert!(root.join("a.txt").is_file() && taken(letter));
        assert_eq!(root_for(&ours).unwrap(), root);
        drop((other, mark));
        release();
        assert!(!root.exists() && taken(letter));

        // The same letter for the same folder, but made by the user since.
        define(ours_letter, &record(&ours), 0).unwrap();
        assert_eq!(root_for(&ours).unwrap(), root);
        release();
        assert!(root.join("a.txt").is_file());
        define(ours_letter, &record(&ours), DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE).unwrap();
        define(letter, &record(&theirs), DDD_REMOVE_DEFINITION | DDD_EXACT_MATCH_ON_REMOVE).unwrap();
    }
}
