//! Running one build: latexmk with fixed arguments and a clean environment, inside the sandbox.
//!
//! Two separate protections apply:
//!
//! - **Build settings.** By default the project's `.latexmkrc` isn't read (`-norc`) and TeX can't
//!   start other programs (`shell_escape=f`). Trusting the project turns both on (see
//!   [`crate::trust`]).
//! - **The sandbox** (see [`crate::sandbox`]). It always applies, trusted or not: a build reads only
//!   the project, the TeX installation, system libraries and fonts. It writes only its output, cache
//!   and temporary folders, and has no network. The project folder is read-only.
//!
//! This is the compile core only. [`crate::builds`] queues builds and publishes what they make.

use crate::biber::{self, Biber};
use crate::error::{CoreError, ErrorCode};
use crate::process::{Program, ToolchainSearch, texmf_trees};
use crate::sandbox::{
    self, Access, Finished, IsolationCapability, Job, Limits, TempDir, Unavailable, real_folder, too_broad,
};
use crate::settings::{Bibliography, Engine};
use crate::toolchain::Toolchain;
use std::ffi::OsString;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

/// One build of a project.
#[derive(Debug, Clone)]
pub struct Build {
    pub project: PathBuf,
    /// Relative to `project`, with `/` between folders.
    pub main_file: String,
    pub engine: Engine,
    pub bibliography: Bibliography,
    /// The user trusts this project's build settings: read its `.latexmkrc` and allow shell escape.
    pub trust_settings: bool,
    /// Run the engine even if latexmk thinks there is nothing to do. After a failure it would only say that
    /// it failed before, also once a missing package was installed, say.
    pub afresh: bool,
    /// Where latexmk writes the PDF, logs and auxiliary files. Must exist.
    pub output: PathBuf,
    /// Font caches and unpacked tools, kept between builds. Must exist. Each project needs its own:
    /// a build can change what is in it, and later builds run some of it. Trusted and untrusted
    /// builds use separate folders in it, so nothing a trusted build left runs once trust is revoked.
    pub cache: PathBuf,
}

/// The folders in a build's cache. Biber only unpacks into one that exists.
const CACHES: [&str; 4] = ["texmf-var", "texmf-config", "xdg", "par"];

/// The parts of a TeX installation a build uses.
#[derive(Debug, Clone)]
pub struct TexInstallation {
    pub latexmk: PathBuf,
    /// Folders holding the TeX programs, for `PATH`.
    pub bins: Vec<PathBuf>,
    /// Every folder a build may read and run programs from.
    pub folders: Vec<PathBuf>,
    /// The user's own packages (`TEXMFHOME`), if there are any.
    pub home_tree: Option<PathBuf>,
    pub biber: Biber,
}

/// Why a project that uses Biber can't be built when the sandbox refuses it.
pub(crate) const BIBER_BLOCKED: &str = "Windows doesn't let this version of Biber start in Pendulum's sandbox.";

/// Package managers' own prefixes, whose programs use libraries from sibling folders. Other
/// folders named `bin` say nothing about what is next to them.
const PACKAGE_PREFIXES: &[&str] = &["/opt/homebrew", "/usr/local", "/opt/local", "/home/linuxbrew/.linuxbrew"];
const PREFIX_FOLDERS: &[&str] = &["bin", "lib", "libexec", "opt", "Cellar", "share"];

impl TexInstallation {
    /// Find what a build needs of a detected toolchain, asking its `kpsewhich` where packages are.
    pub fn locate(toolchain: &Toolchain, search: &ToolchainSearch) -> Result<Self, CoreError> {
        let latexmk = toolchain
            .path(Program::Latexmk)
            .ok_or_else(|| {
                // Found but not working says why.
                let problem = toolchain.tool_status(Program::Latexmk).problem;
                CoreError::new(ErrorCode::ProcessFailed, problem.unwrap_or_else(|| "latexmk was not found".into()))
            })?
            .to_path_buf();
        if toolchain.is_miktex() {
            let why = "Pendulum's sandbox doesn't support MiKTeX yet, because MiKTeX changes its own files during builds. Install TeX Live, then choose Check again.";
            return Err(Unavailable { capability: IsolationCapability::Files, why: why.into() }.into());
        }
        let mut bins: Vec<PathBuf> = Vec::new();
        for program in Program::ALL {
            if let Some(dir) = toolchain.path(program).and_then(Path::parent)
                && !bins.iter().any(|b| b == dir)
            {
                bins.push(dir.to_path_buf());
            }
        }
        let trees = texmf_trees(&bins, search)?;

        let mut wanted: Vec<PathBuf> = trees.shared;
        for bin in &bins {
            wanted.push(bin.clone());
            for prefix in PACKAGE_PREFIXES.iter().map(Path::new).filter(|p| bin.starts_with(p)) {
                wanted.extend(PREFIX_FOLDERS.iter().map(|f| prefix.join(f)));
            }
        }
        // Where the programs really are, when `bin` holds links to them.
        wanted.extend(
            Program::ALL
                .into_iter()
                .filter_map(|p| toolchain.path(p)?.canonicalize().ok()?.parent().map(Path::to_path_buf)),
        );
        // MacTeX's /Library/TeX/texbin goes through more links in here.
        if bins.iter().any(|b| b.starts_with("/Library/TeX")) {
            wanted.push("/Library/TeX".into());
        }
        let mut folders = Vec::new();
        for dir in wanted {
            let Some(dir) = real_folder(&dir) else { continue };
            if too_broad(&dir) {
                let why = "The TeX installation says its files are in your home folder itself, so a build could read everything in it.";
                return Err(Unavailable { capability: IsolationCapability::Files, why: why.into() }.into());
            }
            if !folders.contains(&dir) {
                folders.push(dir);
            }
        }
        let home_tree = trees.home.as_deref().and_then(real_folder).filter(|dir| !too_broad(dir));
        #[cfg(windows)]
        let biber = match toolchain.path(Program::Biber) {
            Some(path) if !sandbox::can_run(path) => biber::prepare(path).map_or_else(Biber::Blocked, Biber::Prepared),
            _ => Biber::Installed,
        };
        #[cfg(not(windows))]
        let biber = Biber::Installed;
        Ok(Self { latexmk, bins, folders, home_tree, biber })
    }
}

/// Check a main file name before it goes on a command line. It can come from the project's own
/// `pendulum.json`, latexmk treats names starting with `-` as options (some of which run code), and
/// it passes names on through a shell inside double quotes.
fn check_main_file(name: &str) -> Result<(), CoreError> {
    let parts_ok = !name.is_empty() && name.split('/').all(|p| !matches!(p, "" | "." | "..") && !p.starts_with('-'));
    if !parts_ok {
        return Err(CoreError::path("the main file must be a plain path inside the project"));
    }
    if let Some(c) = name.chars().find(|c| c.is_control() || "\"$%\\`~|".contains(*c)) {
        return Err(CoreError::new(
            ErrorCode::InvalidName,
            format!("LaTeX can't build a file with {c:?} in its name. Rename it, then build again."),
        ));
    }
    Ok(())
}

impl Build {
    fn args(&self, tex: &TexInstallation) -> Vec<OsString> {
        let mut args: Vec<OsString> = Vec::new();
        if !self.trust_settings {
            // First: latexmk reads rc files before it looks at later options.
            args.push("-norc".into());
        }
        if self.afresh {
            args.push("-g".into());
        }
        args.push(
            match self.engine {
                Engine::Pdflatex => "-pdf",
                Engine::Xelatex => "-pdfxe",
                Engine::Lualatex => "-pdflua",
            }
            .into(),
        );
        if self.bibliography == Bibliography::None {
            args.push("-bibtex-".into());
        }
        args.extend(
            ["-synctex=1", "-interaction=nonstopmode", "-halt-on-error", "-file-line-error"].map(OsString::from),
        );
        if let Biber::Prepared(_) = tex.biber {
            args.extend(["-e", biber::LATEXMK_OPTION].map(OsString::from));
        }
        let mut outdir = OsString::from("-outdir=");
        outdir.push(&self.output);
        args.push(outdir);
        args.push((&self.main_file).into());
        args
    }

    /// The whole environment of the build. Nothing else is passed on, so credentials and tokens in
    /// Pendulum's own environment never reach it.
    fn env(&self, tex: &TexInstallation, temp: &Path) -> Vec<(OsString, OsString)> {
        let mut env = sandbox::base_env();
        let mut set = |key: &str, value: OsString| env.push((key.into(), value));
        let path = tex.bins.iter().cloned().chain(sandbox::system_dirs());
        set("PATH", std::env::join_paths(path).unwrap_or_default());
        for key in ["LANG", "LC_ALL", "LC_CTYPE"] {
            if let Some(value) = std::env::var_os(key) {
                set(key, value);
            }
        }
        let home = temp.join("home");
        set("HOME", home.clone().into());
        set("USERPROFILE", home.into());
        for key in ["TMPDIR", "TEMP", "TMP"] {
            set(key, temp.into());
        }
        // Everything that tools keep between runs goes to this project's cache.
        set("TEXMFVAR", self.cache.join("texmf-var").into());
        set("TEXMFCONFIG", self.cache.join("texmf-config").into());
        set("TEXMFCACHE", self.cache.join("texmf-var").into());
        set("XDG_CACHE_HOME", self.cache.join("xdg").into());
        set("PAR_GLOBAL_TMPDIR", self.cache.join("par").into());
        if let Some(tree) = &tex.home_tree {
            set("TEXMFHOME", tree.into());
        }
        if let Biber::Prepared(dir) = &tex.biber {
            set(biber::FOLDER_VARIABLE, dir.into());
            set(biber::CODE_VARIABLE, biber::LATEXMK_CODE.into());
        }
        // Long lines in the logs stay whole, so that file names and messages can be read back from them.
        for (key, value) in [("max_print_line", "10000"), ("error_line", "254"), ("half_error_line", "238")] {
            set(key, value.into());
        }
        set("shell_escape", if self.trust_settings { "t" } else { "f" }.into());
        // TeX's own check, as a second layer under the sandbox. Not `openin_any`, its twin for reading:
        // with it, TeX Live 2025's LuaLaTeX can't open its own packages, and later releases ignore it.
        set("openout_any", "p".into());
        env
    }
}

/// Folders of fonts the user installed, relative to their home folder. LaTeX finds them there.
#[cfg(unix)]
const USER_FONTS: &[&str] = &["Library/Fonts", ".fonts", ".local/share/fonts"];

/// Make the build's own home folder: empty, apart from links to the user's fonts. Returns the
/// folders those links lead to.
fn make_home(temp: &Path) -> std::io::Result<Vec<PathBuf>> {
    let home = temp.join("home");
    std::fs::create_dir(&home)?;
    #[allow(unused_mut)]
    let mut fonts = Vec::new();
    #[cfg(unix)]
    for rel in USER_FONTS {
        let Some(real) = std::env::home_dir().and_then(|h| real_folder(&h.join(rel))).filter(|d| !too_broad(d)) else {
            continue;
        };
        let link = home.join(rel);
        std::fs::create_dir_all(link.parent().expect("font folders are inside the home folder"))?;
        std::os::unix::fs::symlink(&real, link)?;
        fonts.push(real);
    }
    Ok(fonts)
}

/// Build the project and wait for it. Fails without starting anything when the sandbox can't be set
/// up. A failed compile is not an error here: see [`Finished::end`] for its exit code.
pub fn run(build: &Build, tex: &TexInstallation, limits: &Limits, cancel: &AtomicBool) -> Result<Finished, CoreError> {
    run_logged(build, tex, limits, cancel, None)
}

/// [`run`], writing everything the build prints to `log` (see [`sandbox::run_logged`]).
pub fn run_logged(
    build: &Build,
    tex: &TexInstallation,
    limits: &Limits,
    cancel: &AtomicBool,
    log: Option<File>,
) -> Result<Finished, CoreError> {
    check_main_file(&build.main_file)?;
    let project = real_folder(&build.project)
        .ok_or_else(|| CoreError::new(ErrorCode::NotFound, "the project folder no longer exists"))?;
    if too_broad(&project) {
        return Err(CoreError::path(
            "This project folder contains your whole home folder, so a build could read everything in it. Open the folder the document is in instead.",
        ));
    }
    // A build could have replaced these with links after an earlier run, so the sandbox checks
    // the exact paths given. Only links above them are resolved here.
    let folder = |dir: &Path| -> Option<PathBuf> { Some(real_folder(dir.parent()?)?.join(dir.file_name()?)) };
    let missing = || CoreError::new(ErrorCode::NotFound, "the build folders don't exist");
    let cache = folder(&build.cache).ok_or_else(missing)?;
    let build = Build {
        project: project.clone(),
        output: folder(&build.output).ok_or_else(missing)?,
        cache: cache.join(if build.trust_settings { "trusted" } else { "default" }),
        ..build.clone()
    };
    if [&build.output, &cache].iter().any(|dir| project.starts_with(dir)) {
        return Err(CoreError::path("the build folders can't contain the project"));
    }
    sandbox::check()?;
    if build.bibliography == Bibliography::Biber && matches!(tex.biber, Biber::Blocked(_)) {
        return Err(CoreError::new(ErrorCode::IsolationUnavailable, BIBER_BLOCKED));
    }

    for dir in std::iter::once(build.cache.clone()).chain(CACHES.map(|name| build.cache.join(name))) {
        match std::fs::create_dir(&dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => {
                return Err(CoreError::new(ErrorCode::Io, "the build's cache folder could not be created"));
            }
            _ => {}
        }
    }
    let no_temp = |_| CoreError::new(ErrorCode::Io, "a temporary folder for the build could not be created");
    let temp = TempDir::new(&std::env::temp_dir()).map_err(no_temp)?;
    let fonts = make_home(temp.path()).map_err(no_temp)?;
    let access = Access {
        programs: tex.folders.clone(),
        shared: tex.home_tree.iter().cloned().chain(fonts).collect(),
        inputs: vec![project],
        run_inputs: build.trust_settings,
        writable: vec![build.output.clone(), build.cache.clone(), temp.path().to_path_buf()],
    };
    let job = Job {
        program: tex.latexmk.clone(),
        args: build.args(tex),
        cwd: build.project.clone(),
        env: build.env(tex, temp.path()),
    };
    sandbox::run_logged(&job, &access, limits, cancel, log)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn main_files_that_could_be_options_or_shell_code_are_refused() {
        for ok in ["main.tex", "chapters/capítulo 1.tex", "a'b (1), c&d.tex", "x-y.tex"] {
            assert!(check_main_file(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "-e.tex",
            "-usepretex=\\input{x}.tex",
            "sub/-r.tex",
            "../main.tex",
            "/etc/main.tex",
            "a//b.tex",
            "`touch x`.tex",
            "$(touch x).tex",
            "a\"b.tex",
            "a\\b.tex",
            "|touch x.tex",
            "%PATH%.tex",
            "a\nb.tex",
        ] {
            assert!(check_main_file(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn only_trusted_builds_read_rc_files_and_allow_shell_escape() {
        let build = |trust_settings| Build {
            project: "/p".into(),
            main_file: "main.tex".into(),
            engine: Engine::Pdflatex,
            bibliography: Bibliography::Auto,
            trust_settings,
            afresh: false,
            output: "/w/out".into(),
            cache: "/w/cache".into(),
        };
        let tex = TexInstallation {
            latexmk: "/t/latexmk".into(),
            bins: vec![],
            folders: vec![],
            home_tree: None,
            biber: Biber::Installed,
        };
        let shell_escape = |b: &Build| {
            let env = b.env(&tex, Path::new("/tmp/x"));
            env.into_iter().find(|(k, _)| k == "shell_escape").unwrap().1
        };
        assert_eq!(build(false).args(&tex)[0], "-norc");
        assert_eq!(shell_escape(&build(false)), "f");
        assert!(!build(true).args(&tex).contains(&"-norc".into()));
        assert_eq!(shell_escape(&build(true)), "t");
    }

    #[test]
    fn latexmk_starts_the_prepared_biber() {
        let build = Build {
            project: "/p".into(),
            main_file: "main.tex".into(),
            engine: Engine::Pdflatex,
            bibliography: Bibliography::Auto,
            trust_settings: true,
            afresh: false,
            output: "/w/out".into(),
            cache: "/w/cache".into(),
        };
        let tex = |biber| TexInstallation {
            latexmk: "/t/latexmk".into(),
            bins: vec![],
            folders: vec![],
            home_tree: None,
            biber,
        };
        let value = |tex: &TexInstallation, name: &str| {
            build.env(tex, Path::new("/tmp/x")).into_iter().find(|(key, _)| key == name).map(|(_, value)| value)
        };
        let prepared = tex(Biber::Prepared("/a 100%B".into()));
        assert!(build.args(&prepared).contains(&biber::LATEXMK_OPTION.into()));
        assert_eq!(value(&prepared, biber::FOLDER_VARIABLE), Some("/a 100%B".into()));
        assert!(value(&prepared, biber::CODE_VARIABLE).is_some());
        let installed = tex(Biber::Installed);
        assert!(!build.args(&installed).contains(&"-e".into()));
        assert_eq!(value(&installed, biber::FOLDER_VARIABLE), None);
    }
}
