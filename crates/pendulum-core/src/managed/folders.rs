//! Which files in the app's TeX folder are the app's to delete.
//!
//! A name proves nothing: people can put folders of their own there, or links to elsewhere. So the app
//! writes the name of each folder down before it makes it (in `folders.json`), and deletes no other.
//! Links are never followed. When the list can't be read, nothing on it is deleted.

use super::download::disk;
use crate::appdata;
use crate::error::{CoreError, ErrorCode};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

const LIST_FILE: &str = "folders.json";
const LIST_VERSION: u64 = 1;

#[derive(Default, Serialize, Deserialize)]
struct List {
    version: u64,
    folders: BTreeSet<String>,
}

/// Whether the folder is there. Something else in its place, such as a link, is an error.
pub fn is_there(dir: &Path) -> Result<bool, CoreError> {
    match fs::symlink_metadata(dir) {
        // On Windows, a junction isn't one either.
        Ok(entry) if entry.is_dir() => Ok(true),
        Ok(_) => Err(CoreError::new(
            ErrorCode::PermissionDenied,
            format!(
                "{} is a link or a file. Pendulum only uses a folder there. Move it away, then try again.",
                dir.display()
            ),
        )),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(false),
        Err(e) => Err(disk(&e)),
    }
}

/// Make the folder if it isn't there.
pub fn have(dir: &Path) -> Result<(), CoreError> {
    if !is_there(dir)? {
        fs::create_dir_all(dir).map_err(|e| disk(&e))?;
    }
    Ok(())
}

/// The folders in `dir` that the app made, by name.
pub fn owned(dir: &Path) -> BTreeSet<String> {
    let list = appdata::read::<List>(dir, LIST_FILE).filter(|list| list.version == LIST_VERSION);
    let names = list.map(|list| list.folders).unwrap_or_default();
    // The list is only a file. Nothing in it leads out of the folder.
    names.into_iter().filter(|name| is_ours(name)).collect()
}

/// The name for a new folder in `dir`: `<kind>-<number>`, which is the app's from now on.
pub fn claim(dir: &Path, kind: &str) -> Result<String, CoreError> {
    // Not one that is still there because it couldn't be deleted, or that is someone else's.
    let name = (1..)
        .map(|n| format!("{kind}-{n}"))
        .find(|name| fs::symlink_metadata(dir.join(name)).is_err_and(|e| e.kind() == ErrorKind::NotFound))
        .expect("numbers don't run out");
    change(dir, |folders| folders.insert(name.clone()))?;
    Ok(name)
}

/// Delete a folder that is the app's. Does nothing with any other.
pub fn delete(dir: &Path, name: &str) -> Result<(), CoreError> {
    if owned(dir).contains(name) {
        let folder = dir.join(name);
        let there = fs::symlink_metadata(&folder).is_ok_and(|entry| entry.is_dir());
        // Links in it are deleted, not followed.
        if there { fs::remove_dir_all(&folder) } else { remove_file(&folder) }.map_err(|e| disk(&e))?;
        change(dir, |folders| folders.remove(name))?;
    }
    Ok(())
}

/// Delete the list, once nothing is on it.
pub fn forget(dir: &Path) -> Result<(), CoreError> {
    if owned(dir).is_empty() { remove_file(&dir.join(LIST_FILE)).map_err(|e| disk(&e)) } else { Ok(()) }
}

fn change(dir: &Path, change: impl FnOnce(&mut BTreeSet<String>) -> bool) -> Result<(), CoreError> {
    let mut folders = owned(dir);
    change(&mut folders);
    let list = |_: Option<List>| List { version: LIST_VERSION, folders };
    appdata::update(dir, LIST_FILE, "the list of Pendulum's TeX folders", list)
}

/// Whether a folder is called as the app calls its own: an installation (`2025-1`) or one for work (`work-1`).
fn is_ours(name: &str) -> bool {
    is_tree(name) || name.strip_prefix("work-").is_some_and(is_number)
}

/// Whether a folder is called like the app's installations: `2025-1`.
pub fn is_tree(name: &str) -> bool {
    name.split_once('-').is_some_and(|(release, n)| is_number(release) && is_number(n))
}

fn is_number(part: &str) -> bool {
    !part.is_empty() && part.len() < 10 && part.bytes().all(|b| b.is_ascii_digit())
}

/// The downloads in `dir`, whole or not. Other files there aren't the app's.
pub fn downloads(dir: &Path) -> Vec<PathBuf> {
    if !is_there(dir).unwrap_or(false) {
        return Vec::new();
    }
    let files = fs::read_dir(dir).into_iter().flatten().flatten();
    // They are named after their checksum (see `download::kept_at`).
    let is_download = |name: &str| {
        name.split_once('-').is_some_and(|(sum, _)| {
            sum.len() == 24 && sum.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
        })
    };
    files
        .filter(|file| file.file_type().is_ok_and(|kind| kind.is_file()))
        .filter(|file| file.file_name().to_str().is_some_and(is_download))
        .map(|file| file.path())
        .collect()
}

/// Delete a file of the app's, or a link in its place, if there is one. A folder there is someone else's: it
/// stays, and is an error ([`ErrorKind::IsADirectory`]).
pub fn remove_file(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(entry) if entry.is_dir() => {
            let name = path.file_name().unwrap_or_default().display();
            Err(io::Error::new(ErrorKind::IsADirectory, format!("a folder is in the place of its file {name}")))
        }
        Ok(_) => fs::remove_file(path),
    }
}
