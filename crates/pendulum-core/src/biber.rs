//! Running TeX Live's Biber in Windows' sandbox.
//!
//! `biber.exe` is a packed Perl program. Its outer program unpacks a Perl library and thousands of
//! modules, and starts a second small program that runs Biber's script with them. Windows refuses to
//! start either program in an AppContainer, because both can only run at a fixed address. The library
//! and the modules have no such limit, so only the two starters need replacing:
//!
//! 1. Biber unpacks itself, as it does wherever it runs, into a new folder of the app's own. It only
//!    prints its version for that and sees no project, like the version checks in [`crate::process`].
//! 2. The starter comes from the Perl that TeX Live brings for latexmk: a tiny program that calls
//!    `RunPerl` in the Perl library it names. The copy names Biber's library instead.
//! 3. The result has to print Biber's version inside the sandbox before it gets its final name.
//!
//! Every build can read and run the folder and none can change it, so one project's build can't leave
//! anything in it for another's. The TeX installation isn't touched. A new version of Biber gets a new
//! folder.

use std::path::{Component, Path, PathBuf};

/// How builds start Biber.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Biber {
    /// As it is installed, or it isn't.
    Installed,
    /// From this folder, prepared for the sandbox.
    Prepared(PathBuf),
    /// Not at all, with what went wrong. For logs: what to tell users is in [`crate::build`].
    Blocked(String),
}

const STARTER: &str = "biber.exe";
const SCRIPT: &str = "biber.pl";
/// What it printed inside the sandbox.
#[cfg(windows)]
const VERSION: &str = "version.txt";
/// Loaded before Biber's script. Its modules use libraries that the packed program loads itself.
/// Loading them by their full path keeps Windows from looking for them in the project's folder. The
/// module folders of latexmk's own Perl, which is another version, are dropped.
const SETUP: &str = "PendulumBiber";
const SETUP_CODE: &str = r#"package PendulumBiber;
use strict;
use warnings;
use DynaLoader ();

my $lib;
BEGIN {
    ($lib = __FILE__) =~ s{[\\/][^\\/]+\z}{};
    @INC = ($lib);
}
opendir(my $dir, "$lib/..") or die "Biber's folder can't be read: $!\n";
for my $name (sort grep { /\.dll\z/i && !/\Aperl/i } readdir $dir) {
    DynaLoader::dl_load_file("$lib/../$name", 0) or die "$name can't be loaded: ", DynaLoader::dl_error(), "\n";
}
closedir $dir;
1;
"#;

/// The variable that tells latexmk which folder the prepared Biber is in.
pub const FOLDER_VARIABLE: &str = "PENDULUM_BIBER";
/// The variable with [`LATEXMK_CODE`].
pub const CODE_VARIABLE: &str = "PENDULUM_LATEXMK";
/// Runs that code. No spaces or quotes, as TeX Live's launcher passes this on.
pub const LATEXMK_OPTION: &str = "eval($ENV{PENDULUM_LATEXMK})or(die($@))";
/// Has latexmk start the prepared Biber through a function of its own, not a command line: the folder
/// can have spaces or a `%` in its name, which latexmk and `cmd` would take apart. Options that a
/// trusted project's rc file adds stay, and so does another program it names.
pub const LATEXMK_CODE: &str = r#"
sub pendulum_biber {
    my $dir = $ENV{PENDULUM_BIBER};
    return system("$dir/biber.exe", "-I$dir/lib", "-MPendulumBiber", "$dir/biber.pl", @_);
}
$main::biber =~ s/\Abiber\b/internal pendulum_biber/;
1;
"#;

/// The modules that the packed program keeps in front of its archive, for its own use. It doesn't
/// unpack these, and Biber needs a few of them.
fn bundled_modules(exe: &[u8]) -> Option<Vec<(PathBuf, &[u8])>> {
    const END: &[u8] = b"\nPAR.pm\n";
    let number = |at: usize| Some(u32::from_be_bytes(exe.get(at..at.checked_add(4)?)?.try_into().ok()?) as usize);
    let block = |at: usize| {
        let start = at.checked_add(4)?;
        let end = start.checked_add(number(at)?)?;
        Some((exe.get(start..end)?, end))
    };
    let end = exe.len().checked_sub(END.len() + 4)?;
    if &exe[end + 4..] != END {
        return None;
    }
    let mut at = end.checked_sub(number(end)?)?;
    let mut modules = Vec::new();
    while exe.get(at..)?.starts_with(b"FILE") {
        let (name, after_name) = block(at + 4)?;
        let (content, after) = block(after_name)?;
        // A checksum comes before the name.
        let (_, name) = std::str::from_utf8(name).ok()?.split_once('/')?;
        let name = PathBuf::from(name);
        let plain = |c: Component| matches!(c, Component::Normal(part) if !part.to_string_lossy().contains(':'));
        if !name.components().all(plain) {
            return None;
        }
        modules.push((name, content));
        at = after;
    }
    (!modules.is_empty()).then_some(modules)
}

/// A copy of TeX Live's `perl.exe` that uses the Perl library called `library`.
fn starter(perl: &[u8], library: &str) -> Option<Vec<u8>> {
    // `perl542.dll`: both names have the same length until Perl 5.100.
    let is_name = |name: &[u8]| {
        name.len() == library.len()
            && name.starts_with(b"perl5")
            && name.ends_with(b".dll")
            && name[5..name.len() - 4].iter().all(u8::is_ascii_digit)
    };
    if !is_name(library.as_bytes()) {
        return None;
    }
    let mut found = perl
        .windows(library.len() + 1)
        .enumerate()
        .filter(|(_, text)| text[library.len()] == 0 && is_name(&text[..library.len()]))
        .map(|(at, _)| at);
    let (at, None) = (found.next()?, found.next()) else { return None };
    let mut copy = perl.to_vec();
    copy[at..at + library.len()].copy_from_slice(library.as_bytes());
    Some(copy)
}

#[cfg(windows)]
pub use windows::{can_build, prepare, prepared_version};

/// Whether builds can use this Biber. Other sandboxes run it as it is.
#[cfg(not(windows))]
pub fn can_build(_biber: &Path) -> bool {
    true
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::process::print_version_unpacking_to;
    use crate::sandbox::{self, Access, End, Job, Limits, TempDir};
    use std::collections::BTreeMap;
    use std::fs;
    use std::hash::{DefaultHasher, Hash, Hasher};
    use std::io;
    use std::sync::Mutex;
    use std::sync::atomic::AtomicBool;
    use std::time::{Duration, Instant};

    /// Changes whenever [`prepare`] makes something different.
    const LAYOUT: u32 = 1;
    /// How long a failure counts. Looking for TeX asks more than once, and again after every changed
    /// setting, but the user may also have fixed the cause.
    const RETRY: Duration = Duration::from_secs(60);

    /// Whether builds can use this Biber: as it is, or since [`prepare`] made a copy that works.
    pub fn can_build(biber: &Path) -> bool {
        sandbox::can_run(biber) || folder_for(biber).is_some_and(|dir| is_complete(&dir))
    }

    /// What this Biber says its version is, when it has to be prepared. Asking the installed program would
    /// make it unpack itself once more, which can take longer than such a question may.
    pub fn prepared_version(biber: &Path) -> Option<String> {
        if sandbox::can_run(biber) {
            return None;
        }
        fs::read_to_string(prepare(biber).ok()?.join(VERSION)).ok()
    }

    /// Not when a virus scanner or a cleaner took parts of it away: then it is made again.
    fn is_complete(dir: &Path) -> bool {
        let setup = format!("lib/{SETUP}.pm");
        [STARTER, SCRIPT, VERSION, &setup].iter().all(|name| dir.join(name).is_file()) && perl_library(dir).is_some()
    }

    fn perl_library(dir: &Path) -> Option<String> {
        files(dir).map(|p| name(&p)).find(|n| n.starts_with("perl5") && n.ends_with(".dll"))
    }

    /// All copies of all Bibers.
    fn root() -> Option<PathBuf> {
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).filter(|p| p.is_absolute())?;
        Some(local.join("app.pendulum.desktop").join("biber"))
    }

    /// Where the prepared copy of this Biber belongs: a folder for where it is installed, and one in
    /// that for the exact file.
    fn folder_for(biber: &Path) -> Option<PathBuf> {
        let real = biber.canonicalize().ok()?;
        let info = real.metadata().ok()?;
        let hash = |value: &dyn Fn(&mut DefaultHasher)| {
            let mut hasher = DefaultHasher::new();
            value(&mut hasher);
            format!("{:016x}", hasher.finish())
        };
        let place = hash(&|h| real.hash(h));
        let version = hash(&|h| (LAYOUT, info.len(), info.modified().ok()).hash(h));
        Some(root()?.join(place).join(version))
    }

    /// Make a copy of `biber` that runs in the sandbox, unless there is one, and return its folder.
    pub fn prepare(biber: &Path) -> Result<PathBuf, String> {
        static FAILED: Mutex<BTreeMap<PathBuf, (Instant, String)>> = Mutex::new(BTreeMap::new());
        let (Some(root), Some(dir)) = (root(), folder_for(biber)) else {
            return Err("there is no folder to unpack it to".into());
        };
        fs::create_dir_all(&root).map_err(|e| format!("{} can't be created: {e}", root.display()))?;
        // One at a time, in every copy of the app: they'd remove each other's work. The lock ends with
        // the file, also when the app crashes.
        let lock = fs::File::create(root.join("lock")).map_err(|e| format!("its lock can't be created: {e}"))?;
        lock.lock().map_err(|e| format!("its lock can't be taken: {e}"))?;
        // On the folder that keeps them, so that Windows doesn't drop it when it renews what they
        // inherit. Changes nothing when it is there.
        sandbox::open_to_every_build(&root).map_err(|e| e.message)?;
        if is_complete(&dir) {
            sandbox::open_to_every_build(&dir).map_err(|e| e.message)?;
            return Ok(dir);
        }
        let mut failed = FAILED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((when, why)) = failed.get(&dir)
            && when.elapsed() < RETRY
        {
            return Err(why.clone());
        }
        match make(biber, &dir) {
            Ok(()) => Ok(dir),
            Err(why) => {
                failed.insert(dir, (Instant::now(), why.clone()));
                Err(why)
            }
        }
    }

    fn make(biber: &Path, dir: &Path) -> Result<(), String> {
        // `<TeX Live>/bin/windows/biber.exe`. Other installations have no such Perl.
        let real = biber.canonicalize().map_err(|e| format!("it can't be found: {e}"))?;
        let perl = real.ancestors().nth(3).map(|root| root.join("tlpkg/tlperl/bin"));
        let perl = perl.filter(|perl| perl.join("perl.exe").is_file()).ok_or("it isn't part of TeX Live")?;
        let place = dir.parent().ok_or("there is no folder to unpack it to")?;
        fs::create_dir_all(place).map_err(|e| format!("{} can't be created: {e}", place.display()))?;
        let work = TempDir::new(place).map_err(|e| format!("a folder in {} can't be created: {e}", place.display()))?;
        let ready = work.path().join("ready");
        fs::create_dir(&ready).map_err(|e| e.to_string())?;

        fill(biber, &perl, work.path(), &ready)?;
        let version = try_out(&ready)?;
        fs::write(ready.join(VERSION), version).map_err(|e| e.to_string())?;

        // What is left of a damaged one. Everything in `work` goes away at the end.
        let _ = fs::rename(dir, work.path().join("damaged"));
        // A virus scanner may still be reading the new files.
        let mut tries = 0..50;
        while let Err(e) = fs::rename(&ready, dir) {
            tries.next().ok_or_else(|| format!("{} can't be created: {e}", dir.display()))?;
            std::thread::sleep(Duration::from_millis(100));
        }
        // Copies of earlier versions, and what a crash left.
        for old in fs::read_dir(place).into_iter().flatten().flatten().map(|old| old.path()) {
            if ![work.path(), dir].iter().any(|kept| kept.file_name() == old.file_name()) {
                let _ = fs::rename(&old, work.path().join(name(&old)));
            }
        }
        Ok(())
    }

    fn fill(biber: &Path, perl: &Path, work: &Path, ready: &Path) -> Result<(), String> {
        let error = |what: &str, e: io::Error| format!("{what}: {e}");
        let unpacked = work.join("unpacked");
        fs::create_dir(&unpacked).map_err(|e| error("unpacking", e))?;
        print_version_unpacking_to(biber, &unpacked).map_err(|e| e.message)?;
        // `par-<user>/cache-<checksum>`
        let packed = only_folder(&unpacked).and_then(|user| only_folder(&user)).ok_or("it didn't unpack itself")?;

        let lib = ready.join("lib");
        fs::rename(packed.join("inc/lib"), &lib).map_err(|e| error("its modules", e))?;
        let mut scripts = files(&packed.join("inc/script")).filter(|p| name(p).starts_with("biber"));
        let (Some(script), None) = (scripts.next(), scripts.next()) else {
            return Err("its script wasn't found".into());
        };
        fs::rename(script, ready.join(SCRIPT)).map_err(|e| error("its script", e))?;
        for library in files(&packed) {
            if library.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll")) {
                let name = name(&library);
                fs::rename(&library, ready.join(&name)).map_err(|e| error(&name, e))?;
            }
        }
        let exe = fs::read(biber).map_err(|e| error("reading it", e))?;
        for (path, content) in bundled_modules(&exe).ok_or("its packed modules can't be read")? {
            let path = lib.join(path);
            if !path.exists() {
                fs::create_dir_all(path.parent().expect("it is in `lib`"))
                    .and_then(|()| fs::write(&path, content))
                    .map_err(|e| error("its packed modules", e))?;
            }
        }
        fs::write(lib.join(format!("{SETUP}.pm")), SETUP_CODE).map_err(|e| error("its setup", e))?;

        let perl_exe = fs::read(perl.join("perl.exe")).map_err(|e| error("TeX Live's Perl", e))?;
        let library = perl_library(ready).ok_or("it has no Perl")?;
        let starter = starter(&perl_exe, &library).ok_or("TeX Live's Perl can't start it")?;
        fs::write(ready.join(STARTER), starter).map_err(|e| error("its starter", e))?;
        for runtime in files(perl).filter(|p| name(p).starts_with("vcruntime") && name(p).ends_with(".dll")) {
            fs::copy(&runtime, ready.join(name(&runtime))).map_err(|e| error("its starter", e))?;
        }
        Ok(())
    }

    /// Have it print its version in the sandbox, without a project.
    fn try_out(dir: &Path) -> Result<String, String> {
        let temp = TempDir::new(&std::env::temp_dir()).map_err(|e| e.to_string())?;
        let mut env = sandbox::base_env();
        env.push(("PATH".into(), std::env::join_paths(sandbox::system_dirs()).unwrap_or_default()));
        env.extend(["TEMP", "TMP", "HOME", "USERPROFILE"].map(|key| (key.into(), temp.path().into())));
        let mut include = std::ffi::OsString::from("-I");
        include.push(dir.join("lib"));
        let job = Job {
            program: dir.join(STARTER),
            args: vec![include, format!("-M{SETUP}").into(), dir.join(SCRIPT).into(), "--version".into()],
            cwd: temp.path().to_path_buf(),
            env,
        };
        let access = Access { writable: vec![temp.path().to_path_buf()], ..Access::default() };
        let limits = Limits { time: Duration::from_secs(30), ..Limits::default() };
        let done = sandbox::run(&job, &access, &limits, &AtomicBool::new(false)).map_err(|e| e.message)?;
        let version = String::from_utf8_lossy(&done.stdout);
        if done.end == End::Exited(Some(0)) && version.contains("biber version") {
            return Ok(version.into_owned());
        }
        Err(format!("it didn't start ({:?}): {}", done.end, String::from_utf8_lossy(&done.stderr).trim()))
    }

    fn name(path: &Path) -> String {
        path.file_name().unwrap_or_default().to_string_lossy().into_owned()
    }

    fn files(dir: &Path) -> impl Iterator<Item = PathBuf> + use<> {
        fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_file())
    }

    fn only_folder(dir: &Path) -> Option<PathBuf> {
        let mut folders = fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).filter(|p| p.is_dir());
        folders.next().filter(|_| folders.next().is_none())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packed(modules: &[(&str, &[u8])]) -> Vec<u8> {
        let mut exe = b"MZ the program".to_vec();
        let start = exe.len();
        for (name, content) in modules {
            exe.extend(b"FILE");
            for block in [name.as_bytes(), content] {
                exe.extend((block.len() as u32).to_be_bytes());
                exe.extend(block);
            }
        }
        exe.extend(b"PK\x03\x04 the archive");
        exe.extend(((exe.len() - start) as u32).to_be_bytes());
        exe.extend(b"\nPAR.pm\n");
        exe
    }

    #[test]
    fn the_modules_in_front_of_the_archive_are_found() {
        let exe = packed(&[("c5a299c5/lib.pm", b"package lib;"), ("c66f631e/auto/Digest/SHA/SHA.xs.dll", b"MZ")]);
        let modules = bundled_modules(&exe).unwrap();
        assert_eq!(
            modules,
            [(PathBuf::from("lib.pm"), &b"package lib;"[..]), ("auto/Digest/SHA/SHA.xs.dll".into(), b"MZ")]
        );
    }

    #[test]
    fn a_damaged_program_has_no_modules() {
        let exe = packed(&[("c5a299c5/lib.pm", b"package lib;")]);
        assert_eq!(bundled_modules(b""), None);
        assert_eq!(bundled_modules(&exe[..exe.len() - 1]), None);
        assert_eq!(bundled_modules(&exe[20..]), None, "the start is missing");
        assert_eq!(bundled_modules(&packed(&[])), None);
        for name in ["c5a299c5/../lib.pm", "c5a299c5//lib.pm", "c5a299c5/C:x.pm", "lib.pm"] {
            assert_eq!(bundled_modules(&packed(&[(name, b"")])), None, "{name}");
        }
    }

    #[test]
    fn the_starter_uses_bibers_perl() {
        let perl = b"MZ..RunPerl\0perl542.dll\0VCRUNTIME140.dll\0";
        assert_eq!(starter(perl, "perl532.dll").unwrap(), b"MZ..RunPerl\0perl532.dll\0VCRUNTIME140.dll\0");
        for other in ["perl5100.dll", "perl5.dll", "other32.dll"] {
            assert_eq!(starter(perl, other), None, "{other}");
        }
        assert_eq!(starter(b"perl542.dll\0perl542.dll\0", "perl532.dll"), None, "which one?");
        assert_eq!(starter(b"MZ", "perl532.dll"), None);
    }
}
