//! File locks between running apps. The system lets go of them when an app dies, however it does, so
//! a lock always belongs to an app that is still there: none is ever stale.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

/// How long a lock may seem taken although it is free: while someone looks whether it is, or while
/// a program that is being started still has a copy of the file.
const GLANCE: Duration = Duration::from_millis(50);

/// Hold `file` until it is closed. Best effort: a disk without locks only means that another running
/// app might take the work for abandoned.
pub fn claim(file: &File) {
    let _ = lock_within(file, GLANCE);
}

/// Whether someone claimed `file`. Shares the lock to find out, so those who look at the same time
/// don't take each other for its owner.
pub fn is_claimed(file: &File) -> bool {
    matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock))
}

/// Hold the lock file at `path` if nobody else does.
pub fn try_hold(path: &Path) -> Option<Held> {
    hold_within(path, GLANCE).ok()
}

/// Hold the lock file at `path`, creating it if needed, waiting up to `limit` for whoever has it. The
/// file says nothing and stays behind: removing it would let two apps hold two files of that name.
pub fn hold_within(path: &Path, limit: Duration) -> Result<Held, Taken> {
    // Without a lock file, or on a disk without locks, nobody can be told apart: go on, as `claim`.
    let Ok(file) = open(path) else { return Ok(Held { _file: None }) };
    if lock_within(&file, limit) { Ok(Held { _file: Some(file) }) } else { Err(Taken) }
}

/// Share the lock file at `path` with others who do, creating it if needed. `None` while someone holds it
/// alone, which [`hold_within`] does only once nobody shares it.
pub fn try_share(path: &Path) -> Option<Held> {
    let Ok(file) = open(path) else { return Some(Held { _file: None }) };
    let started = Instant::now();
    while let Err(TryLockError::WouldBlock) = file.try_lock_shared() {
        if started.elapsed() >= GLANCE {
            return None;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Some(Held { _file: Some(file) })
}

/// A lock that is held until this is dropped.
#[derive(Debug)]
pub struct Held {
    _file: Option<File>,
}

impl Held {
    /// For when there is nothing to lock.
    pub fn nothing() -> Self {
        Self { _file: None }
    }
}

/// Someone else has the lock.
#[derive(Debug)]
pub struct Taken;

fn open(path: &Path) -> io::Result<File> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    File::options().write(true).create(true).truncate(false).open(path)
}

/// Whether the lock was free in time, or can't be told to be taken.
fn lock_within(file: &File, limit: Duration) -> bool {
    let started = Instant::now();
    loop {
        match file.try_lock() {
            Err(TryLockError::WouldBlock) if started.elapsed() < limit => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(TryLockError::WouldBlock) => return false,
            _ => return true,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_owner_claims_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.lock");
        let owner = File::create(&path).unwrap();
        let (one, two) = (File::open(&path).unwrap(), File::open(&path).unwrap());
        assert!(!is_claimed(&one));
        assert!(!is_claimed(&two), "someone else looking doesn't claim it");
        drop((one, two));
        claim(&owner);
        assert!(is_claimed(&File::open(&path).unwrap()));
        drop(owner);
        assert!(!is_claimed(&File::open(&path).unwrap()));
    }

    #[test]
    fn a_shared_lock_keeps_out_only_who_wants_it_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.lock");
        let (one, two) = (try_share(&path).unwrap(), try_share(&path).unwrap());
        assert!(try_hold(&path).is_none());
        drop((one, two));
        let alone = try_hold(&path).unwrap();
        assert!(try_share(&path).is_none());
        drop(alone);
        assert!(try_share(&path).is_some());
    }

    #[test]
    fn a_lock_is_held_by_one_at_a_time_until_it_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("not there yet/a.lock");
        let held = try_hold(&path).unwrap();
        assert!(try_hold(&path).is_none());
        assert!(hold_within(&path, Duration::from_millis(5)).is_err());
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| hold_within(&path, Duration::from_secs(20)));
            drop(held);
            assert!(waiting.join().unwrap().is_ok());
        });
        assert!(try_hold(&path).is_some());
    }
}
