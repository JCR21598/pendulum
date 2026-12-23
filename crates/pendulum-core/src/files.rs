//! Reading and writing files through a [`Scope`], with per-kind size limits and content checks.

use crate::error::{CoreError, ErrorCode};
use crate::scope::Scope;
use sha2::{Digest, Sha256};
use std::io::{self, Read};
use std::path::Path;

/// Largest source file the editor will open.
pub const MAX_TEXT_BYTES: u64 = 8 * 1024 * 1024;
/// Largest PDF the preview will load.
pub const MAX_PDF_BYTES: u64 = 256 * 1024 * 1024;

pub fn read_text(scope: &Scope, rel: &str, max_bytes: u64) -> Result<String, CoreError> {
    let bytes = read_bytes(scope, rel, max_bytes)?;
    String::from_utf8(bytes).map_err(|_| CoreError::new(ErrorCode::NotText, format!("{rel} is not UTF-8 text")))
}

/// Replace an existing source file's contents, provided they are still `version` (see
/// [`version_of`]), and return the new version. Saving never creates files.
pub fn write_text(scope: &Scope, rel: &str, text: &str, version: &str, max_bytes: u64) -> Result<String, CoreError> {
    if text.len() as u64 > max_bytes {
        return Err(too_large(rel, max_bytes));
    }
    scope.replace_version(rel, text.as_bytes(), version)?;
    Ok(version_of(text.as_bytes()))
}

/// Names a file's exact contents: their SHA-256, in hex. A save says which version it replaces, so
/// it can't overwrite one the editor hasn't seen.
pub fn version_of(bytes: &[u8]) -> String {
    hex(Sha256::digest(bytes).as_slice())
}

/// [`version_of`] everything left to read in `source`.
pub(crate) fn version_read(mut source: impl Read) -> io::Result<String> {
    let mut hasher = Sha256::new();
    let mut chunk = vec![0; 64 * 1024];
    loop {
        match source.read(&mut chunk) {
            Ok(0) => return Ok(hex(hasher.finalize().as_slice())),
            Ok(n) => hasher.update(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn read_pdf(scope: &Scope, rel: &str, max_bytes: u64) -> Result<Vec<u8>, CoreError> {
    if !Path::new(rel).extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf")) {
        // Resolve first so traversal attempts are still reported as such.
        scope.resolve(rel)?;
        return Err(CoreError::new(ErrorCode::NotPdf, format!("{rel} is not a .pdf file")));
    }
    let bytes = read_bytes(scope, rel, max_bytes)?;
    // The PDF spec allows the header anywhere in the first 1024 bytes.
    let head = &bytes[..bytes.len().min(1024)];
    if !head.windows(5).any(|w| w == b"%PDF-") {
        return Err(CoreError::new(ErrorCode::NotPdf, format!("{rel} has no PDF header")));
    }
    Ok(bytes)
}

/// A file's contents, if they are at most `max_bytes`.
pub(crate) fn read_bytes(scope: &Scope, rel: &str, max_bytes: u64) -> Result<Vec<u8>, CoreError> {
    let file = scope.open(rel)?;
    let io = |_| CoreError::new(ErrorCode::Io, format!("{rel} could not be read"));
    let len = file.metadata().map_err(io)?.len();
    if len > max_bytes {
        return Err(too_large(rel, max_bytes));
    }
    // Read one byte past the limit so a file that grew since `metadata` is still caught.
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(max_bytes + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 > max_bytes {
        return Err(too_large(rel, max_bytes));
    }
    Ok(bytes)
}

fn too_large(rel: &str, max_bytes: u64) -> CoreError {
    CoreError::new(ErrorCode::FileTooLarge, format!("{rel} is over the {max_bytes}-byte limit"))
}
