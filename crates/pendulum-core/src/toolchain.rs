//! Finding a local TeX installation (TeX Live, MacTeX or MiKTeX) and checking it can build a
//! project with its shared settings.
//!
//! Detection runs each program's version probe (see [`crate::process::ALLOWLIST`]) and nothing
//! else: no document is read or built. Executables are kept as absolute [`PathBuf`]s found in
//! known folders, and the UI only ever sees them as text to show.

use crate::biber;
use crate::build::{BIBER_BLOCKED, TexInstallation};
use crate::error::CoreError;
use crate::managed;
use crate::process::{Program, ToolchainSearch, authorize, find_program, parse_version, run_at};
use crate::sandbox;
use crate::settings::{Bibliography, Engine, ProjectSettings};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use ts_rs::TS;

/// Oldest TeX Live release supported (the year in its banner, e.g. `TeX Live 2026`).
pub const MIN_TEX_LIVE: u32 = 2020;
/// Oldest MiKTeX release supported. MiKTeX moved from 2.9.x to year-based versions (20.x) in 2020.
pub const MIN_MIKTEX: u32 = 20;

/// What the UI is told about the TeX installation, checked against the open project.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolchainStatus {
    /// The installation the project's engine comes from (or, without it, the first tool whose
    /// banner names one).
    pub distribution: Option<Distribution>,
    /// Every program Pendulum uses, in a fixed order: latexmk, the engines, BibTeX, Biber, SyncTeX.
    pub tools: Vec<ToolStatus>,
    /// latexmk and at least one engine run, and that engine isn't from a release older than
    /// Pendulum supports, so some project can be built.
    pub compatible: bool,
    /// Builds can run in the sandbox on this computer. When not, every build is refused, and
    /// `issues` says which protection is missing.
    pub isolated: bool,
    /// It is the TeX Live that the app installed (see [`crate::managed`]).
    pub managed: bool,
    /// The app's own TeX Live would solve a problem here, so the UI offers to install it: there is no other
    /// that this project can be built with.
    pub managed_helps: bool,
    /// What stops or limits building this project, most serious first.
    pub issues: Vec<ToolchainIssue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolStatus {
    pub program: Program,
    pub state: ToolState,
    /// Where it was found, for display.
    pub path: Option<String>,
    /// The version it reported, if it ran and printed one.
    pub version: Option<String>,
    /// Why it couldn't be used, when `state` is `failed`.
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum ToolState {
    /// Found and answered its version probe.
    Ready,
    /// Found, but it didn't run, failed or timed out.
    Failed,
    /// Not in any of the folders searched.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Distribution {
    pub kind: DistributionKind,
    /// The release as its banner gives it: `2026` for TeX Live, `24.1` for MiKTeX.
    pub version: Option<String>,
    /// At least [`MIN_TEX_LIVE`] or [`MIN_MIKTEX`].
    pub supported: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum DistributionKind {
    TexLive,
    /// TeX Live as the MacTeX installer sets it up, under `/Library/TeX`.
    MacTex,
    Miktex,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ToolchainIssue {
    pub severity: Severity,
    /// The project setting it concerns (`engine`, `bibliography`), if changing it is one way out.
    pub setting: Option<String>,
    /// The program it concerns, if any.
    pub program: Option<Program>,
    /// What is wrong and what to do about it.
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub enum Severity {
    /// The project can't be built until it is fixed.
    Error,
    /// The project builds, but something won't work.
    Warning,
}

/// The result of detection, with executables kept as paths for the build to run.
#[derive(Debug, Clone)]
pub struct Toolchain {
    tools: Vec<DetectedTool>,
}

#[derive(Debug, Clone)]
struct DetectedTool {
    program: Program,
    path: Option<PathBuf>,
    /// The probe's output, or why it failed. Unused when `path` is `None`.
    probe: Result<String, String>,
}

impl DetectedTool {
    fn state(&self) -> ToolState {
        match (&self.path, &self.probe) {
            (None, _) => ToolState::Missing,
            (Some(_), Ok(_)) => ToolState::Ready,
            (Some(_), Err(_)) => ToolState::Failed,
        }
    }
}

/// Find and probe every [`Program`]. The probes run in parallel, so detection takes about as long
/// as the slowest program (at most the search's timeout).
///
/// Programs are looked for first in the folder of the install's latexmk (or, without one, its
/// first engine), so the tools come from one installation even when several are on `PATH`.
pub fn detect(search: &ToolchainSearch) -> Toolchain {
    detect_with(search, &|_, _| {})
}

/// [`detect`], calling `progress` with how many of the programs found have been probed, and how many
/// there are: first with none, then once for each, in order.
pub fn detect_with(search: &ToolchainSearch, progress: &(dyn Fn(u32, u32) + Sync)) -> Toolchain {
    let home = [Program::Latexmk, Program::Pdflatex, Program::Xelatex, Program::Lualatex]
        .into_iter()
        .find_map(|p| find_program(p, &search.dirs))
        .and_then(|exe| exe.parent().map(Path::to_path_buf));
    let mut dirs: Vec<PathBuf> = home.iter().cloned().collect();
    dirs.extend(search.dirs.iter().filter(|d| Some(*d) != home.as_ref()).cloned());

    let found = Program::ALL.map(|program| (program, find_program(program, &dirs)));
    let total = found.iter().filter(|(_, path)| path.is_some()).count() as u32;
    let checked = Mutex::new(0);
    progress(0, total);
    let one_more = || {
        let mut checked = checked.lock().unwrap_or_else(|e| e.into_inner());
        *checked += 1;
        progress(*checked, total);
    };
    let one_more = &one_more;

    let tools = std::thread::scope(|threads| {
        let probes: Vec<_> = found
            .into_iter()
            .map(|(program, path)| {
                let handle = path.clone().map(|exe| {
                    threads.spawn(move || {
                        let result = probe(program, &exe, search);
                        one_more();
                        result
                    })
                });
                (program, path, handle)
            })
            .collect();
        probes
            .into_iter()
            .map(|(program, path, handle)| {
                let probe = match handle {
                    Some(handle) => handle.join().unwrap_or_else(|_| Err("the check crashed".into())),
                    None => Err("not found".into()),
                };
                DetectedTool { program, path, probe }
            })
            .collect()
    });
    Toolchain { tools }
}

fn probe(program: Program, exe: &Path, search: &ToolchainSearch) -> Result<String, String> {
    #[cfg(windows)]
    if program == Program::Biber
        && let Some(version) = biber::prepared_version(exe)
    {
        return Ok(version);
    }
    let invocation = authorize(program.name(), program.version_args()).expect("version probes are on the allowlist");
    run_at(exe, &invocation, search).map_err(|e| e.message)
}

impl Toolchain {
    /// The executable to run for `program`, if it was found and answered its probe.
    pub fn path(&self, program: Program) -> Option<&Path> {
        self.tool(program).filter(|t| t.state() == ToolState::Ready).and_then(|t| t.path.as_deref())
    }

    /// What was found for one program.
    pub fn tool_status(&self, program: Program) -> ToolStatus {
        let Some(t) = self.tool(program) else {
            return ToolStatus { program, state: ToolState::Missing, path: None, version: None, problem: None };
        };
        ToolStatus {
            program,
            state: t.state(),
            path: t.path.as_ref().map(|p| p.to_string_lossy().into_owned()),
            version: t.probe.as_deref().ok().and_then(parse_version),
            problem: match t.state() {
                ToolState::Failed => t.probe.as_ref().err().cloned(),
                _ => None,
            },
        }
    }

    fn tool(&self, program: Program) -> Option<&DetectedTool> {
        self.tools.iter().find(|t| t.program == program)
    }

    fn ready(&self, program: Program) -> bool {
        self.path(program).is_some()
    }

    /// The installation `program` itself comes from, when its banner names one.
    fn release(&self, program: Program) -> Option<Distribution> {
        let tool = self.tool(program)?;
        classify(tool.probe.as_deref().ok()?, tool.path.as_deref()?)
    }

    /// The installation that builds with `engine` use, with the program it was told from: the
    /// engine itself, or the first other engine (or BibTeX) whose banner names one.
    fn installation(&self, engine: Program) -> Option<(Program, Distribution)> {
        [engine, Program::Pdflatex, Program::Xelatex, Program::Lualatex, Program::Bibtex]
            .into_iter()
            .find_map(|program| Some((program, self.release(program)?)))
    }

    /// `program` runs and isn't from a release known to be too old.
    fn usable(&self, program: Program) -> bool {
        self.ready(program) && self.release(program).is_none_or(|d| d.supported)
    }

    /// latexmk and at least one engine of a supported release run.
    pub fn compatible(&self) -> bool {
        self.ready(Program::Latexmk) && ENGINES.iter().any(|(_, p)| self.usable(*p))
    }

    /// Where `program` comes from, when that is another installation than `engine`'s: its banner
    /// names another release, or (Biber's names none) it sits beside the engines of another folder.
    fn other_installation(&self, program: Program, engine: Program) -> Option<String> {
        let (at, engine_at) = (self.path(program)?, self.path(engine)?);
        if let (Some(d), Some(e)) = (self.release(program), self.release(engine)) {
            return (d.release_name() != e.release_name()).then(|| d.release_name());
        }
        // Links in one folder may point into another, so compare where the files really are.
        let real = |p: &Path| p.canonicalize().ok().and_then(|p| p.parent().map(Path::to_path_buf));
        let folder = at.parent()?;
        let same = Some(folder) == engine_at.parent() || real(at) == real(engine_at);
        // A package manager's folder may hold links to the engine's own installation.
        let engines: Vec<_> = ENGINES.iter().filter_map(|(_, p)| find_program(*p, &[folder.to_path_buf()])).collect();
        let others = !engines.is_empty() && engines.iter().all(|e| real(e) != real(engine_at));
        (!same && others).then(|| format!("the TeX installation in {}", folder.display()))
    }

    /// Check that builds with this installation can be isolated, by trying the sandbox and finding
    /// the folders to open to it.
    pub fn check_isolation(&self, search: &ToolchainSearch) -> Result<(), CoreError> {
        self.isolate(search).map(drop)
    }

    /// [`Self::check_isolation`], returning what builds need of the installation, if it can build.
    pub(crate) fn isolate(&self, search: &ToolchainSearch) -> Result<Option<TexInstallation>, CoreError> {
        sandbox::check_until(search.cancel.flag())?;
        if !self.ready(Program::Latexmk) {
            return Ok(None);
        }
        let tex = TexInstallation::locate(self, search)?;
        sandbox::check_programs(&tex.folders)?;
        Ok(Some(tex))
    }

    /// Whether the engines come from MiKTeX, which the sandbox doesn't support yet: it installs
    /// packages and writes its own logs and databases during builds.
    pub(crate) fn is_miktex(&self) -> bool {
        self.installation(Program::Pdflatex).is_some_and(|(_, d)| d.kind == DistributionKind::Miktex)
    }

    /// The status to show, with what stands in the way of building a project with `settings`.
    /// `isolation` is what [`Self::check_isolation`] found.
    pub fn status(&self, settings: &ProjectSettings, isolation: &Result<(), CoreError>) -> ToolchainStatus {
        let engine = engine_program(settings.engine);
        let installation = self.installation(engine);
        let tools = Program::ALL.into_iter().map(|p| self.tool_status(p)).collect();
        let mut issues = self.issues(settings, engine, installation.as_ref(), isolation.is_ok());
        if let Err(problem) = isolation {
            let message = problem.message.clone();
            issues.push(ToolchainIssue { severity: Severity::Error, setting: None, program: None, message });
        }
        issues.sort_by_key(|i| i.severity != Severity::Error);
        let distribution = installation.map(|(_, d)| d);
        ToolchainStatus {
            distribution,
            tools,
            compatible: self.compatible(),
            isolated: isolation.is_ok(),
            managed: false,
            managed_helps: false,
            issues,
        }
    }

    fn issues(
        &self,
        settings: &ProjectSettings,
        engine: Program,
        installation: Option<&(Program, Distribution)>,
        isolated: bool,
    ) -> Vec<ToolchainIssue> {
        let kind = installation.map(|(_, d)| d.kind);
        let mut issues = Vec::new();
        let mut add = |severity, setting: Option<&str>, program: Option<Program>, message: String| {
            issues.push(ToolchainIssue { severity, setting: setting.map(str::to_string), program, message });
        };

        let any_found = self.tools.iter().any(|t| t.path.is_some());
        if !any_found {
            add(Severity::Error, None, None, format!("No TeX installation was found. {}", install_hint()));
            return issues;
        }

        let others: Vec<&str> =
            ENGINES.iter().filter(|(_, p)| *p != engine && self.usable(*p)).map(|(_, p)| p.name()).collect();
        let instead = match others.as_slice() {
            [] => String::new(),
            names => format!(" or switch the project to {}", names.join(" or ")),
        };

        if let Some((program, d)) = installation.filter(|(_, d)| !d.supported) {
            let min = match d.kind {
                DistributionKind::Miktex => format!("MiKTeX {MIN_MIKTEX}"),
                _ => format!("TeX Live {MIN_TEX_LIVE}"),
            };
            // Another engine is a way out only when it is the project's own that is too old.
            let own = *program == engine;
            add(
                Severity::Warning,
                (own && !others.is_empty()).then_some("engine"),
                Some(*program),
                format!(
                    "{} comes from {}, which is older than Pendulum supports ({min} or later). Builds may fail; update it{}, then choose Check again.",
                    program.name(),
                    d.release_name(),
                    if own { instead.as_str() } else { "" },
                ),
            );
        }

        match self.tool(Program::Latexmk).map(DetectedTool::state) {
            Some(ToolState::Ready) => {}
            Some(ToolState::Failed) => {
                let perl = if kind == Some(DistributionKind::Miktex) || cfg!(windows) {
                    " On Windows, latexmk needs Perl: install Strawberry Perl (MiKTeX) or repair TeX Live, then choose Check again."
                } else {
                    " Repair the TeX installation, then choose Check again."
                };
                add(Severity::Error, None, Some(Program::Latexmk), format!("{}{perl}", failed(self, Program::Latexmk)));
            }
            _ => add(
                Severity::Error,
                None,
                Some(Program::Latexmk),
                format!(
                    "latexmk, which Pendulum uses to run builds, isn't installed. {}",
                    package_hint(kind, Program::Latexmk)
                ),
            ),
        }

        match self.tool(engine).map(DetectedTool::state) {
            Some(ToolState::Ready) => {}
            Some(ToolState::Failed) => add(
                Severity::Error,
                Some("engine"),
                Some(engine),
                format!("{} Repair the TeX installation{instead}.", failed(self, engine)),
            ),
            _ => add(
                Severity::Error,
                Some("engine"),
                Some(engine),
                format!(
                    "This project uses {}, which isn't installed. {}{instead}.",
                    engine.name(),
                    package_hint(kind, engine).trim_end_matches('.')
                ),
            ),
        }

        let bibtex = self.ready(Program::Bibtex);
        let biber_ready = self.ready(Program::Biber);
        let chosen = match settings.bibliography {
            Bibliography::Bibtex => Some((Program::Bibtex, "BibTeX", "Biber", biber_ready)),
            Bibliography::Biber => Some((Program::Biber, "Biber", "BibTeX", bibtex)),
            Bibliography::Auto | Bibliography::None => None,
        };
        if let Some((program, name, other, other_ready)) = chosen
            && !self.ready(program)
        {
            let instead = if other_ready { format!(", or switch the bibliography to {other}") } else { String::new() };
            let problem = match self.tool(program).map(DetectedTool::state) {
                Some(ToolState::Failed) => failed(self, program),
                _ => format!("This project uses {name} for its bibliography, but it isn't installed."),
            };
            add(
                Severity::Error,
                Some("bibliography"),
                Some(program),
                format!("{problem} {}{instead}.", package_hint(kind, program).trim_end_matches('.')),
            );
        }
        // Checking the isolation prepares Biber for it, so only a check that passed says anything.
        let blocked = isolated
            && self.ready(Program::Latexmk)
            && self.path(Program::Biber).is_some_and(|path| !biber::can_build(path));
        if blocked {
            let way_out = "If the document uses biblatex, give it the option backend=bibtex";
            match settings.bibliography {
                Bibliography::Biber => add(
                    Severity::Error,
                    Some("bibliography"),
                    Some(Program::Biber),
                    format!("{BIBER_BLOCKED} {way_out} and switch the bibliography to BibTeX."),
                ),
                Bibliography::Auto => add(
                    Severity::Warning,
                    None,
                    Some(Program::Biber),
                    format!("{BIBER_BLOCKED} Documents that need it won't get a bibliography. {way_out}."),
                ),
                Bibliography::Bibtex | Bibliography::None => {}
            }
        }
        if settings.bibliography == Bibliography::Auto {
            match (bibtex, biber_ready) {
                (false, false) => add(
                    Severity::Warning,
                    Some("bibliography"),
                    None,
                    "Neither BibTeX nor Biber is installed, so citations won't be resolved. Install one, or set the bibliography to none if the project has no citations.".into(),
                ),
                (true, false) => add(
                    Severity::Warning,
                    None,
                    Some(Program::Biber),
                    format!(
                        "Biber isn't installed, so documents that use biblatex with Biber won't get a bibliography. {}",
                        package_hint(kind, Program::Biber)
                    ),
                ),
                (false, true) => add(
                    Severity::Warning,
                    None,
                    Some(Program::Bibtex),
                    format!(
                        "BibTeX isn't installed, so documents that use \\bibliography won't get one. {}",
                        package_hint(kind, Program::Bibtex)
                    ),
                ),
                (true, true) => {}
            }
        }

        let bibliography_tools: &[Program] = match settings.bibliography {
            Bibliography::Bibtex => &[Program::Bibtex],
            Bibliography::Biber => &[Program::Biber],
            Bibliography::Auto => &[Program::Bibtex, Program::Biber],
            Bibliography::None => &[],
        };
        for &program in bibliography_tools {
            let Some(other) = self.other_installation(program, engine) else { continue };
            let engine_from = match self.release(engine) {
                Some(d) => d.release_name(),
                None => "another installation".into(),
            };
            add(
                Severity::Warning,
                None,
                Some(program),
                format!(
                    "{} comes from {other}, but {} comes from {engine_from}. Mixing installations can break bibliographies. {}",
                    program.name(),
                    engine.name(),
                    package_hint(kind, program)
                ),
            );
        }

        if !self.ready(Program::Synctex) {
            add(
                Severity::Warning,
                None,
                Some(Program::Synctex),
                format!(
                    "SyncTeX isn't available, so jumping between the source and the PDF won't work. {}",
                    package_hint(kind, Program::Synctex)
                ),
            );
        }
        issues
    }
}

/// The engines in the order they are offered, with the program each one runs.
const ENGINES: [(Engine, Program); 3] =
    [(Engine::Pdflatex, Program::Pdflatex), (Engine::Xelatex, Program::Xelatex), (Engine::Lualatex, Program::Lualatex)];

fn engine_program(engine: Engine) -> Program {
    ENGINES.iter().find(|(e, _)| *e == engine).map(|(_, p)| *p).expect("every engine is listed")
}

impl Distribution {
    /// The release as people name it. MacTeX is TeX Live, so both read the same.
    fn release_name(&self) -> String {
        let name = if self.kind == DistributionKind::Miktex { "MiKTeX" } else { "TeX Live" };
        format!("{name} {}", self.version.as_deref().unwrap_or("of unknown version"))
    }
}

fn failed(toolchain: &Toolchain, program: Program) -> String {
    let tool = toolchain.tool(program);
    let at = tool.and_then(|t| t.path.as_ref()).map(|p| format!(" at {}", p.display())).unwrap_or_default();
    let why = tool.and_then(|t| t.probe.as_ref().err()).map(String::as_str).unwrap_or("unknown error");
    format!("{}{at} was found but didn't run ({why}).", program.name())
}

fn install_hint() -> String {
    let yours = if cfg!(target_os = "macos") {
        "nstall MacTeX (or TeX Live)"
    } else if cfg!(windows) {
        "nstall TeX Live"
    } else {
        "nstall TeX Live with latexmk from your package manager or tug.org"
    };
    if managed::snapshot::platform().is_some() {
        format!("Pendulum can install it for you in Compile Settings. Or i{yours}, then choose Check again.")
    } else {
        format!("I{yours}, then choose Check again.")
    }
}

/// How to add `program` to the installation it would belong to.
fn package_hint(kind: Option<DistributionKind>, program: Program) -> String {
    let package = match program {
        Program::Pdflatex => "pdftex",
        Program::Xelatex => "xetex",
        Program::Lualatex => "luahbtex",
        other => other.name(),
    };
    match kind {
        Some(DistributionKind::Miktex) => format!("Install the {package} package in MiKTeX Console."),
        Some(DistributionKind::TexLive | DistributionKind::MacTex) => {
            format!("Install it with `tlmgr install {package}` (or your system's TeX Live packages).")
        }
        None => format!("Install the {package} package for your TeX installation."),
    }
}

/// The installation a program belongs to, from its version banner (`(TeX Live 2026)`,
/// `(TeX Live 2026/Homebrew)`, `(MiKTeX 24.1)`) and where it was found.
pub fn classify(banner: &str, exe: &Path) -> Option<Distribution> {
    let release = |marker: &str| -> Option<String> {
        let rest = &banner[banner.find(marker)? + marker.len()..];
        let end = rest.find([')', '/', ' ', '\n']).unwrap_or(rest.len());
        Some(rest[..end].to_string()).filter(|v| !v.is_empty())
    };
    let leading_number = |v: &str| v.split('.').next().and_then(|n| n.parse::<u32>().ok());
    if let Some(version) = release("(MiKTeX ") {
        let supported = leading_number(&version).is_some_and(|n| n >= MIN_MIKTEX);
        return Some(Distribution { kind: DistributionKind::Miktex, version: Some(version), supported });
    }
    if banner.contains("(TeX Live") {
        let version = release("(TeX Live ");
        let supported = version.as_deref().and_then(leading_number).is_some_and(|y| y >= MIN_TEX_LIVE);
        let kind = if exe.starts_with("/Library/TeX") { DistributionKind::MacTex } else { DistributionKind::TexLive };
        return Some(Distribution { kind, version, supported });
    }
    None
}
