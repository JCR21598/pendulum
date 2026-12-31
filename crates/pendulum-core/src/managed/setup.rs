//! Runs TeX Live's own setup programs on files that were downloaded and checked before.
//!
//! They get a small package repository on this computer, with only what they are to install, so they
//! never use the network. They run outside the build sandbox and see no project. Their home and
//! temporary folders are the app's, so nothing of the user's is read or changed: no `PATH`, no registry,
//! no other TeX installation.

use super::database::{Database, SCHEME};
use super::download::{cancelled, disk, hex, kept_at, sha512};
use super::folders::remove_file;
use super::snapshot::{RemoteFile, Snapshot};
use crate::error::{CoreError, ErrorCode};
use crate::process::{CancelToken, run_setup};
use crate::sandbox;
use sha2::{Digest, Sha512};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How far a setup program is: packages done, and how many there are.
pub type Installed<'a> = &'a mut dyn FnMut(u32, u32);

/// Far longer than it takes on a slow computer, for when the programs hang.
const INSTALL_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
const ADD_LIMIT: Duration = Duration::from_secs(10 * 60);

/// What every setup run needs.
pub struct Setup<'a> {
    pub snapshot: &'a Snapshot,
    pub platform: &'a str,
    pub database: &'a Database,
    /// Where the archives are.
    pub downloads: &'a Path,
    /// An empty folder for the run's own files.
    pub work: &'a Path,
    /// Gets everything the programs print.
    pub log: &'a Path,
    pub cancel: &'a CancelToken,
}

/// The folder with the programs of the installation in `tree`.
pub fn programs(tree: &Path, platform: &str) -> PathBuf {
    tree.join("bin").join(platform)
}

/// The Perl that runs the setup programs: the system's, or on Windows the one that comes with them.
fn perl(master: &Path) -> Result<PathBuf, CoreError> {
    if cfg!(windows) {
        return Ok(master.join("tlpkg").join("tlperl").join("bin").join("perl.exe"));
    }
    system_perl().ok_or_else(|| {
        CoreError::new(
            ErrorCode::NotFound,
            "LaTeX needs Perl, which isn't installed. Install the perl package with your system's package manager, then try again.",
        )
    })
}

/// The system's own Perl, which TeX Live's scripts (latexmk is one) also run with.
pub fn system_perl() -> Option<PathBuf> {
    sandbox::system_dirs().into_iter().map(|dir| dir.join("perl")).find(|perl| perl.is_file())
}

/// A download that was right before and isn't any more.
fn changed(what: &str) -> CoreError {
    CoreError::new(ErrorCode::Io, format!("The download of {what} changed on the disk. Try again."))
}

fn text(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

/// How to name the only repository to `tlmgr`. It takes a path with a space in it for two of them, and
/// decodes a space only when there are several. So it gets this one twice, which it then sees is the same.
fn main_repository(path: &Path) -> String {
    let path = text(path).replace('%', "%25").replace(' ', "%20");
    format!("{path}#main {path}#main")
}

impl Setup<'_> {
    /// Install TeX Live in `tree`, which must not exist yet: `wanted`, which with all that it needs is
    /// `packages`.
    pub fn install(
        &self,
        tree: &Path,
        wanted: &[String],
        packages: &BTreeSet<String>,
        installed: Installed,
    ) -> Result<(), CoreError> {
        let repository = self.repository(packages, wanted)?;
        let unpacked = self.work.join("installer");
        // What is unpacked is what is checked, whatever happens to the file meanwhile.
        let installer = fs::read(kept_at(self.downloads, &self.snapshot.installer)).map_err(|e| disk(&e))?;
        if hex(&Sha512::digest(&installer)) != self.snapshot.installer.sha512 {
            return Err(changed("TeX Live's installer"));
        }
        unpack(installer, &unpacked).map_err(|e| disk(&e))?;
        // It is in a folder named after its date.
        let master = fs::read_dir(&unpacked)
            .map_err(|e| disk(&e))?
            .flatten()
            .map(|entry| entry.path())
            .find(|dir| dir.join("install-tl").is_file())
            .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "TeX Live's installer isn't in its archive"))?;
        let profile = self.work.join("profile.txt");
        fs::write(&profile, self.profile(tree)).map_err(|e| disk(&e))?;
        let args = [
            master.join("install-tl").into(),
            "-no-gui".into(),
            "-profile".into(),
            text(&profile).into(),
            "-repository".into(),
            text(&repository).into(),
        ];
        self.run(&master, None, &args, INSTALL_LIMIT, installed)?;
        self.finish(tree)
    }

    /// Add `packages` to the installation in `tree`. Those that are there already are put in again, in
    /// case an earlier attempt was cut short.
    pub fn add(&self, tree: &Path, packages: &BTreeSet<String>, installed: Installed) -> Result<(), CoreError> {
        // `tlmgr` compares itself with the repository first.
        let own = self.database.with_dependencies(["texlive.infra", "texlive-scripts"], self.platform);
        let all: BTreeSet<String> = packages.union(&own).cloned().collect();
        let repository = self.repository(&all, &[])?;
        // It finds the installation by the path it is started with, and that differs.
        let tlmgr = if cfg!(windows) {
            tree.join("texmf-dist").join("scripts").join("texlive").join("tlmgr.pl")
        } else {
            programs(tree, self.platform).join("tlmgr")
        };
        let mut args: Vec<OsString> = vec![
            tlmgr.into(),
            "--repository".into(),
            main_repository(&repository).into(),
            "--verify-repo=none".into(), // no signature: its checksum is one the app knows
            "install".into(),
            "--reinstall".into(),
            "--no-depends".into(), // they are among `packages`
        ];
        // The programs of a package (`biber.windows`) come with it.
        let programs_of = format!(".{}", self.platform);
        args.extend(packages.iter().filter(|name| !name.ends_with(&programs_of)).map(OsString::from));
        self.run(tree, Some(&programs(tree, self.platform)), &args, ADD_LIMIT, installed)?;
        self.finish(tree)
    }

    /// Lay the archives of `packages` out as a repository. It gets copies, which are checked in their place.
    fn repository(&self, packages: &BTreeSet<String>, wanted: &[String]) -> Result<PathBuf, CoreError> {
        let repository = self.work.join("repository");
        let (archive, tlpkg) = (repository.join("archive"), repository.join("tlpkg"));
        for dir in [&archive, &tlpkg] {
            fs::create_dir_all(dir).map_err(|e| disk(&e))?;
        }
        for package in packages.iter().filter_map(|name| self.database.get(name)).filter(|package| package.bytes() > 0)
        {
            if self.cancel.is_cancelled() {
                return Err(cancelled());
            }
            let kept = kept_at(self.downloads, &archive_of(package));
            // Not there at all for what `tlmgr` only compares.
            if !kept.is_file() {
                continue;
            }
            let copy = archive.join(package.archive());
            fs::copy(&kept, &copy).map_err(|e| disk(&e))?;
            if sha512(&copy).map_err(|e| disk(&e))? != package.sha512() {
                return Err(changed(package.name));
            }
        }
        let names = packages.iter().map(String::as_str);
        let database = tlpkg.join("texlive.tlpdb");
        fs::write(&database, self.database.excerpt(names, wanted)).map_err(|e| disk(&e))?;
        let sum = sha512(&database).map_err(|e| disk(&e))?;
        fs::write(tlpkg.join("texlive.tlpdb.sha512"), format!("{sum}  texlive.tlpdb\n")).map_err(|e| disk(&e))?;
        Ok(repository)
    }

    /// The answers to the installer's questions.
    fn profile(&self, tree: &Path) -> String {
        let tree = text(tree);
        let mut profile = format!(
            "selected_scheme {SCHEME}\n\
             TEXDIR {tree}\n\
             TEXMFLOCAL {tree}/texmf-local\n\
             TEXMFSYSVAR {tree}/texmf-var\n\
             TEXMFSYSCONFIG {tree}/texmf-config\n\
             TEXMFVAR ~/.texlive{release}/texmf-var\n\
             TEXMFCONFIG ~/.texlive{release}/texmf-config\n\
             TEXMFHOME ~/texmf\n\
             binary_{platform} 1\n",
            release = self.snapshot.release,
            platform = self.platform,
        );
        for (option, value) in [
            ("instopt_adjustpath", "0"),
            ("instopt_adjustrepo", "0"),
            ("instopt_letter", "0"),
            // On Windows, the installer would otherwise add an uninstaller to the registry, in the
            // place of one that a TeX Live of the user's has there.
            ("instopt_portable", if cfg!(windows) { "1" } else { "0" }),
            ("instopt_write18_restricted", "1"),
            ("tlpdbopt_autobackup", "0"),
            ("tlpdbopt_create_formats", "1"),
            ("tlpdbopt_desktop_integration", "0"),
            ("tlpdbopt_file_assocs", "0"),
            ("tlpdbopt_install_docfiles", "0"),
            ("tlpdbopt_install_srcfiles", "0"),
            ("tlpdbopt_post_code", "1"),
            ("tlpdbopt_w32_multi_user", "0"),
        ] {
            profile.push_str(&format!("{option} {value}\n"));
        }
        profile
    }

    fn run(
        &self,
        master: &Path,
        programs: Option<&Path>,
        args: &[OsString],
        limit: Duration,
        installed: Installed,
    ) -> Result<(), CoreError> {
        let (home, temp) = (self.work.join("home"), self.work.join("tmp"));
        for dir in [&home, &temp] {
            fs::create_dir_all(dir).map_err(|e| disk(&e))?;
        }
        let perl = perl(master)?;
        let mut env = sandbox::base_env();
        let mut set = |key: &str, value: OsString| env.push((key.into(), value));
        let own = programs.map(Path::to_path_buf).into_iter();
        let path = own.chain(cfg!(windows).then(|| perl.parent().map(Path::to_path_buf)).flatten());
        let path = std::env::join_paths(path.chain(sandbox::system_dirs())).unwrap_or_default();
        set("PATH", path);
        for key in ["HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA"] {
            set(key, home.clone().into());
        }
        for key in ["TMPDIR", "TEMP", "TMP"] {
            set(key, temp.clone().into());
        }
        if cfg!(windows) {
            set("PERL5LIB", master.join("tlpkg").join("tlperl").join("lib").into());
        }
        set("LC_ALL", "C".into());
        set("TEXLIVE_PREFER_OWN", "1".into()); // its own xz and tar, rather than whatever is here
        set("TEXLIVE_INSTALL_ENV_NOCHECK", "1".into());
        set("TEXLIVE_INSTALL_NO_CONTEXT_CACHE", "1".into());
        set("TEXLIVE_INSTALL_NO_RESUME", "1".into());
        set("TEXLIVE_INSTALL_NO_WELCOME", "1".into());

        // Not through a link, if someone put one there.
        let fresh = remove_file(self.log).and_then(|()| File::create_new(self.log));
        let mut log = fresh.map_err(|e| disk(&e))?;
        let mut heard = |line: &str| {
            let _ = writeln!(log, "{line}");
            if let Some((done, total)) = progress(line) {
                installed(done, total);
            }
        };
        let program = sandbox::Job { program: perl, args: args.to_vec(), cwd: self.work.to_path_buf(), env };
        run_setup(&program, limit, self.cancel, &mut heard)
            .map_err(|e| if self.cancel.is_cancelled() { cancelled() } else { e })
    }

    /// What TeX Live leaves to be done for the app.
    fn finish(&self, tree: &Path) -> Result<(), CoreError> {
        if self.platform == "universal-darwin" {
            thin(&programs(tree, self.platform).join("biber")).map_err(|e| disk(&e))?;
        }
        if cfg!(windows) {
            // "Portable" also turns off the user's own packages in `~/texmf`. Without these lines, TeX
            // Live's defaults apply.
            for (file, start) in [("texmf.cnf", ""), ("texmfcnf.lua", " ")] {
                let path = tree.join(file);
                let settings = fs::read_to_string(&path).map_err(|e| disk(&e))?;
                let portable = |line: &str| {
                    let name = line.trim_start_matches(start).split([' ', '=']).next();
                    matches!(name, Some("TEXMFHOME" | "TEXMFVAR" | "TEXMFCONFIG"))
                };
                let kept: String = settings.split_inclusive('\n').filter(|line| !portable(line)).collect();
                fs::write(&path, kept).map_err(|e| disk(&e))?;
            }
        }
        Ok(())
    }
}

/// A package's archive as a file to download.
pub fn archive_of(package: super::database::Package) -> RemoteFile {
    RemoteFile {
        path: format!("archive/{}", package.archive()),
        bytes: package.bytes(),
        sha512: package.sha512().into(),
    }
}

/// How far it is, from `Installing [12/453, time/total: ...` or `[1/2, ??:??/??:??] install: ...`.
fn progress(line: &str) -> Option<(u32, u32)> {
    let counts = line.strip_prefix("Installing [").or_else(|| line.strip_prefix('['))?;
    let (done, total) = counts.split(',').next()?.split_once('/')?;
    Some((done.parse().ok()?, total.parse().ok()?))
}

#[cfg(unix)]
fn unpack(archive: Vec<u8>, to: &Path) -> io::Result<()> {
    tar::Archive::new(flate2::read::GzDecoder::new(archive.as_slice())).unpack(to)
}

#[cfg(windows)]
fn unpack(archive: Vec<u8>, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    zip::ZipArchive::new(io::Cursor::new(archive)).and_then(|mut zip| zip.extract(to)).map_err(io::Error::other)
}

/// Keep only this processor's half of a program for both kinds of Mac.
///
/// TeX Live's Biber takes its own half out with `lipo` each time it unpacks itself. Macs without Apple's
/// developer tools don't have that, and Biber doesn't quote its path, which has a space in it here
/// (`Application Support`).
fn thin(program: &Path) -> io::Result<()> {
    let both = match fs::read(program) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        both => both?,
    };
    let Some(half) = half_for(&both, if cfg!(target_arch = "aarch64") { 0x0100_000c } else { 0x0100_0007 }) else {
        return Ok(()); // it is for one kind already
    };
    let new = program.with_extension("new");
    fs::write(&new, half)?;
    fs::set_permissions(&new, fs::metadata(program)?.permissions())?;
    fs::rename(&new, program)
}

/// The part of a universal binary for the processor type `cpu`.
fn half_for(both: &[u8], cpu: u32) -> Option<&[u8]> {
    let number = |at: usize| Some(u32::from_be_bytes(both.get(at..at + 4)?.try_into().ok()?));
    if number(0)? != 0xcafe_babe {
        return None;
    }
    let entry = (0..number(4)?.min(16) as usize).map(|i| 8 + 20 * i).find(|at| number(*at) == Some(cpu))?;
    let (start, size) = (number(entry + 8)? as usize, number(entry + 12)? as usize);
    both.get(start..start.checked_add(size)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_is_read_from_what_the_programs_print() {
        assert_eq!(progress("Installing [012/453, time/total: 00:01/00:18]: babel [79k]"), Some((12, 453)));
        assert_eq!(progress("[1/2, ??:??/??:??] install: units [6k]"), Some((1, 2)));
        assert_eq!(progress("[00:18:54] running mktexlsr"), None);
        assert_eq!(progress("Time used for installing the packages: 00:18"), None);
    }

    #[test]
    fn a_repository_keeps_its_spaces() {
        let twice = "/Application%20Support/100%25/r#main /Application%20Support/100%25/r#main";
        assert_eq!(main_repository(Path::new("/Application Support/100%/r")), twice);
    }

    #[test]
    fn one_half_of_a_universal_program_is_taken_out() {
        let mut both = Vec::new();
        for number in [0xcafe_babe_u32, 2, 0x0100_0007, 3, 48, 4, 0, 0x0100_000c, 0, 52, 3, 0] {
            both.extend(number.to_be_bytes());
        }
        both.extend(b"x86_arm");
        assert_eq!(half_for(&both, 0x0100_0007), Some(&b"x86_"[..]));
        assert_eq!(half_for(&both, 0x0100_000c), Some(&b"arm"[..]));
        assert_eq!(half_for(&both, 7), None);
        assert_eq!(half_for(b"\xcf\xfa\xed\xfe rest", 0x0100_000c), None);
        both.truncate(50);
        assert_eq!(half_for(&both, 0x0100_000c), None);
    }
}
