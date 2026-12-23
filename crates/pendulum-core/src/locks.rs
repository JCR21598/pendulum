//! File locks that tell work under way from work whose app is gone: the system lets go of them when
//! the app dies, however it does.

use std::fs::{File, TryLockError};
use std::time::Duration;

/// Hold `file` until it is closed. Best effort: a disk without locks only means that another running
/// app might take the work for abandoned.
pub fn claim(file: &File) {
    // Someone looking at a new file has it for a moment at most.
    for _ in 0..50 {
        match file.try_lock() {
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
            _ => return,
        }
    }
}

/// Whether someone claimed `file`. Shares the lock to find out, so those who look at the same time
/// don't take each other for its owner.
pub fn is_claimed(file: &File) -> bool {
    matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock))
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
}
