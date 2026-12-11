//! Rules for the names of files and folders the UI creates, renames or moves.
//!
//! Projects travel between machines through Git and file sync, so a new name must work on macOS,
//! Windows and Linux alike: the strictest rules (Windows') apply everywhere.

use crate::error::{CoreError, ErrorCode};

/// Longest name most file systems accept, in bytes.
pub const MAX_NAME_BYTES: usize = 255;

/// Characters Windows doesn't allow in names, plus both path separators.
const FORBIDDEN: &[char] = &['/', '\\', ':', '*', '?', '"', '<', '>', '|'];

/// Device names Windows reserves, with or without an extension (`con.tex` is reserved too).
const RESERVED: &[&str] = &[
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8", "COM9", "LPT1", "LPT2",
    "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

/// Check a single new file or folder name (not a path).
pub fn check_new_name(name: &str) -> Result<(), CoreError> {
    let reject =
        |why: &str| Err(CoreError::new(ErrorCode::InvalidName, format!("\"{name}\" can't be used as a name: {why}")));
    if name.is_empty() {
        return Err(CoreError::new(ErrorCode::InvalidName, "the name is empty"));
    }
    if name.len() > MAX_NAME_BYTES {
        return reject(&format!("it is over {MAX_NAME_BYTES} bytes"));
    }
    if name == "." || name == ".." {
        return reject("it is reserved for folder navigation");
    }
    if name.chars().any(char::is_control) {
        return reject("it contains control characters");
    }
    if let Some(c) = name.chars().find(|c| FORBIDDEN.contains(c)) {
        return reject(&format!("it contains \"{c}\""));
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return reject("it ends with a dot or a space, which Windows drops");
    }
    if name.eq_ignore_ascii_case(".git") {
        return reject("it is Git's own folder");
    }
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    if RESERVED.iter().any(|r| stem.eq_ignore_ascii_case(r)) {
        return reject("Windows reserves it for a device");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_ordinary_spaced_and_unicode_names() {
        for name in [
            "main.tex",
            "chapter 1.tex",
            "Thèse finale",
            "第一章.tex",
            ".latexmkrc",
            "refs.bib",
            "a.b.c",
            "CONTRIBUTING.md",
            "console.tex",
        ] {
            assert!(check_new_name(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn rejects_names_some_platform_cannot_store() {
        let long = "a".repeat(MAX_NAME_BYTES + 1);
        for name in [
            "",
            ".",
            "..",
            "a/b",
            "a\\b",
            "a:b",
            "what?",
            "star*",
            "\"q\"",
            "<x>",
            "a|b",
            "tab\there",
            "dot.",
            "space ",
            ".git",
            ".GIT",
            "con",
            "CON.tex",
            "lpt1.txt",
            "aux .tex",
            long.as_str(),
        ] {
            let err = check_new_name(name).expect_err(name);
            assert_eq!(err.code, ErrorCode::InvalidName, "{name}");
        }
    }
}
