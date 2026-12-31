//! Downloads with a known checksum: resumed where they stopped, from whichever mirror answers.
//!
//! A file being downloaded is called `<name>.part` and gets its name once its checksum is right, so a
//! file without that ending is complete. It is still checked again before it is used.

use super::folders::{self, remove_file};
use super::snapshot::RemoteFile;
use crate::error::{CoreError, ErrorCode};
use crate::process::CancelToken;
use sha2::{Digest, Sha512};
use std::fs::{self, File};
use std::io::{self, ErrorKind, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::time::Duration;

/// Files downloaded at the same time. Most are tiny, so one at a time is mostly waiting.
const AT_ONCE: usize = 6;
/// How long a connection that went silent is waited for, also when cancelling. The download then goes on
/// with another request.
const SILENCE: Duration = Duration::from_secs(20);
const CONNECT: Duration = Duration::from_secs(10);
/// How often each mirror may fail for one file before giving up.
const ROUNDS: usize = 3;
const CHUNK: usize = 64 * 1024;

/// Where downloads come from and are kept.
pub struct Downloads<'a> {
    pub mirrors: &'a [String],
    pub dir: &'a Path,
    pub cancel: &'a CancelToken,
    /// Told how many bytes more are there, of files that were there before too. Negative when some
    /// turned out to be wrong.
    pub progress: &'a (dyn Fn(i64) + Sync),
}

/// Why one attempt didn't work.
enum Failed {
    /// Another mirror, or a later moment, may do.
    Source(String),
    /// Nothing will.
    Here(CoreError),
}

impl From<io::Error> for Failed {
    fn from(e: io::Error) -> Self {
        Self::Here(disk(&e))
    }
}

/// A problem with the app's own files.
pub fn disk(e: &io::Error) -> CoreError {
    match e.kind() {
        ErrorKind::StorageFull | ErrorKind::QuotaExceeded => {
            CoreError::new(ErrorCode::Io, "The disk is full. Free some space, then try again.")
        }
        ErrorKind::PermissionDenied => {
            CoreError::new(ErrorCode::PermissionDenied, "Pendulum can't write to its own data folder.")
        }
        _ => CoreError::new(ErrorCode::Io, format!("Pendulum's TeX folder can't be used ({e}).")),
    }
}

pub fn cancelled() -> CoreError {
    CoreError::new(ErrorCode::ProcessFailed, "cancelled")
}

/// Where `file` is kept once it is there: its checksum names it, so another snapshot's isn't mistaken for it.
pub fn kept_at(dir: &Path, file: &RemoteFile) -> PathBuf {
    let name = file.path.rsplit('/').next().unwrap_or_default();
    dir.join(format!("{}-{name}", file.sha512.get(..24).unwrap_or(&file.sha512)))
}

fn part_of(kept: &Path) -> PathBuf {
    let mut name = kept.as_os_str().to_owned();
    name.push(".part");
    name.into()
}

/// How much of `file` is there already.
pub fn bytes_there(dir: &Path, file: &RemoteFile) -> u64 {
    let kept = kept_at(dir, file);
    let size = |path: &Path| fs::metadata(path).map(|file| file.len()).ok();
    size(&kept).or_else(|| size(&part_of(&kept))).unwrap_or(0).min(file.bytes)
}

/// The SHA-512 of a file, in hexadecimal.
pub fn sha512(path: &Path) -> io::Result<String> {
    let mut file = File::open(path)?;
    let mut hash = Sha512::new();
    let mut chunk = vec![0; CHUNK];
    loop {
        match file.read(&mut chunk)? {
            0 => break,
            n => hash.update(&chunk[..n]),
        }
    }
    Ok(hex(&hash.finalize()))
}

/// Whether what is at `path` is `file`, whole and unchanged.
pub fn is_right(path: &Path, file: &RemoteFile) -> Result<bool, CoreError> {
    let size = fs::metadata(path).map_err(|e| disk(&e))?.len();
    Ok(size == file.bytes && sha512(path).map_err(|e| disk(&e))? == file.sha512)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn agent() -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let system = if cfg!(any(target_os = "macos", windows)) { TlsProvider::NativeTls } else { TlsProvider::Rustls };
    let tls = TlsConfig::builder().provider(system).root_certs(RootCerts::PlatformVerifier).build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .user_agent(concat!("Pendulum/", env!("CARGO_PKG_VERSION")))
        .timeout_connect(Some(CONNECT))
        .timeout_recv_response(Some(SILENCE))
        .timeout_per_read(Some(SILENCE))
        .http_status_as_error(false)
        .build()
        .into()
}

impl Downloads<'_> {
    /// Have all of `files` here, complete and checked. What is there already isn't downloaded again.
    pub fn fetch(&self, files: &[RemoteFile]) -> Result<(), CoreError> {
        folders::have(self.dir)?;
        // The largest first, so that none of them is left for the end on its own.
        let mut files: Vec<&RemoteFile> = files.iter().collect();
        files.sort_by_key(|file| std::cmp::Reverse(file.bytes));
        let next = AtomicUsize::new(0);
        // The mirror that worked last. The others are asked once it doesn't.
        let mirror = AtomicUsize::new(0);
        let problem: Mutex<Option<CoreError>> = Mutex::new(None);
        let stopped = || problem.lock().unwrap_or_else(PoisonError::into_inner).is_some();
        std::thread::scope(|threads| {
            for _ in 0..AT_ONCE.min(files.len()) {
                threads.spawn(|| {
                    let agent = agent();
                    while let Some(file) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if stopped() {
                            return;
                        }
                        if let Err(e) = self.fetch_one(&agent, file, &mirror, &stopped) {
                            problem.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert(e);
                            return;
                        }
                    }
                });
            }
        });
        problem.into_inner().unwrap_or_else(PoisonError::into_inner).map_or(Ok(()), Err)
    }

    fn fetch_one(
        &self,
        agent: &ureq::Agent,
        file: &RemoteFile,
        mirror: &AtomicUsize,
        stopped: &dyn Fn() -> bool,
    ) -> Result<(), CoreError> {
        let kept = kept_at(self.dir, file);
        let counted = AtomicU64::new(0);
        if kept.is_file() {
            if is_right(&kept, file)? {
                self.count(&counted, file.bytes);
                return Ok(());
            }
            fs::remove_file(&kept).map_err(|e| disk(&e))?;
        }
        let mut last = String::new();
        let mut failures = 0;
        while failures < ROUNDS * self.mirrors.len() {
            if self.cancel.is_cancelled() || stopped() {
                return Err(cancelled());
            }
            let at = mirror.load(Ordering::Relaxed);
            let site = &self.mirrors[at % self.mirrors.len()];
            let before = counted.load(Ordering::Relaxed);
            match self.attempt(agent, &format!("{site}/{}", file.path), file, &kept, &counted) {
                Ok(true) => return Ok(()),
                // The connection was good as long as it lasted.
                Ok(false) if counted.load(Ordering::Relaxed) > before => continue,
                Ok(false) => last = "the connection was lost".into(),
                Err(Failed::Here(e)) => return Err(e),
                Err(Failed::Source(why)) => last = why,
            }
            failures += 1;
            // Unless another download moved on from it already.
            let _ = mirror.compare_exchange(at, at + 1, Ordering::Relaxed, Ordering::Relaxed);
            if failures % self.mirrors.len() == 0 && failures < ROUNDS * self.mirrors.len() {
                self.pause(Duration::from_millis(500 * (failures / self.mirrors.len()) as u64));
            }
        }
        Err(CoreError::new(
            ErrorCode::Io,
            format!(
                "The download stopped: {last}. Check the internet connection, then try again. What was downloaded is kept."
            ),
        ))
    }

    /// Download the rest of `file`. `false` if the connection ended before that.
    fn attempt(
        &self,
        agent: &ureq::Agent,
        url: &str,
        file: &RemoteFile,
        kept: &Path,
        counted: &AtomicU64,
    ) -> Result<bool, Failed> {
        let source = |e: &dyn std::fmt::Display| Failed::Source(e.to_string());
        let part = part_of(kept);
        // A link would lead to a file that isn't the app's.
        if fs::symlink_metadata(&part).is_ok_and(|entry| !entry.is_file()) {
            remove_file(&part)?;
        }
        // Not opened to append: Windows doesn't let such a file be emptied.
        let mut out = File::options().write(true).create(true).truncate(false).open(&part)?;
        let mut have = out.seek(SeekFrom::End(0))?;
        if have > file.bytes {
            empty(&mut out)?;
            have = 0;
        }
        self.count(counted, have);
        let mut whole = true;
        if have < file.bytes {
            let mut request = agent.get(url);
            if have > 0 {
                request = request.header("Range", format!("bytes={have}-"));
            }
            let response = request.call().map_err(|e| source(&e))?;
            match response.status().as_u16() {
                200 => {
                    // All of it, whatever was asked for.
                    empty(&mut out)?;
                    have = 0;
                    self.count(counted, 0);
                }
                206 if starts_at(&response, have) => {}
                status => return Err(Failed::Source(format!("the server answered {status}"))),
            }
            // One byte more shows that it is another file.
            let mut body = response.into_body().into_reader().take(file.bytes - have + 1);
            let mut chunk = vec![0; CHUNK];
            loop {
                if self.cancel.is_cancelled() {
                    return Err(Failed::Here(cancelled()));
                }
                match body.read(&mut chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        out.write_all(&chunk[..n])?;
                        have += n as u64;
                        self.count(counted, have.min(file.bytes));
                    }
                    // What came so far is good. Whether more comes is for the next request to find out.
                    Err(_) => {
                        whole = false;
                        break;
                    }
                }
            }
        }
        if have < file.bytes && !whole {
            return Ok(false);
        }
        out.sync_all()?;
        drop(out);
        if have != file.bytes || !is_right(&part, file).map_err(Failed::Here)? {
            fs::remove_file(&part)?;
            self.count(counted, 0);
            return Err(Failed::Source("a file wasn't the expected one".into()));
        }
        fs::rename(&part, kept)?;
        Ok(true)
    }

    /// Say that `now` bytes of a file are there, of which `counted` were known.
    fn count(&self, counted: &AtomicU64, now: u64) {
        let before = counted.swap(now, Ordering::Relaxed);
        if before != now {
            (self.progress)(now as i64 - before as i64);
        }
    }

    fn pause(&self, time: Duration) {
        let step = Duration::from_millis(50);
        let mut left = time;
        while !left.is_zero() && !self.cancel.is_cancelled() {
            std::thread::sleep(step.min(left));
            left = left.saturating_sub(step);
        }
    }
}

fn empty(file: &mut File) -> io::Result<()> {
    file.set_len(0)?;
    file.rewind()
}

/// Whether a partial answer goes on from byte `have`: `Content-Range: bytes 100-199/200`.
fn starts_at<T>(response: &ureq::http::Response<T>, have: u64) -> bool {
    let range = response.headers().get("content-range").and_then(|range| range.to_str().ok());
    range.and_then(|range| range.strip_prefix("bytes ")?.split('-').next()?.parse().ok()) == Some(have)
}
