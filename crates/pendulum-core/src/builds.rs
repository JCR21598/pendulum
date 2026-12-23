//! Building the open project: one build at a time, and what comes of them.
//!
//! [`crate::build`] runs latexmk. This decides what it runs with, keeps its files in the app's data
//! folder, and publishes what it made. For each project, in a folder of its own:
//!
//! ```text
//! builds/<project>/
//!   project.json            which folder it is for, written at each build
//!   log.txt                 everything the last build had to say
//!   cache/                  what TeX's tools keep between builds
//!   work/<settings>/out/    where the engine works, kept so that the next build is quick
//!   results/<build>/        the PDF, its SyncTeX data and result.json
//! ```
//!
//! **A result is published whole.** The PDF and its SyncTeX data are copied next to each other, and the
//! folder with both gets its name in one step. So they always belong together, and a build that fails, is
//! stopped or crashes leaves the last good result as it was. Results are numbered and never change.
//!
//! **Builds take turns**, also with one of an earlier session that is still stopping: two of them never
//! write to the same folder. Each reads the settings and the build trust when its turn comes.
//!
//! Hostile projects can write anything to their output folder, links included, so nothing in there is
//! opened except through a [`Scope`] or a handle that doesn't lead out of it.

use crate::atomic;
use crate::build::{self, Build, TexInstallation};
use crate::contract::{BuildLog, BuildOutcome, BuildReport, BuildStart, BuildTrigger, BuiltPdf, ProjectEvent};
use crate::diagnostics::{self, Diagnostic};
use crate::error::{CoreError, ErrorCode};
use crate::files::{MAX_PDF_BYTES, read_pdf, version_of, version_read};
use crate::process::{CancelToken, ToolchainSearch};
use crate::sandbox::{End, Finished, Limits};
use crate::scope::Scope;
use crate::session::Task;
use crate::settings::{self, ProjectSettings};
use crate::toolchain::{Severity, Toolchain, detect};
use crate::trust::TrustStore;
use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

const BUILDS_FOLDER: &str = "builds";
const PROJECT_FILE: &str = "project.json";
const RESULT_FILE: &str = "result.json";
const LOG_FILE: &str = "log.txt";
/// In a work folder while a build is under way in it, so one that was cut short can be told.
const UNFINISHED: &str = "unfinished";
/// In a work folder whose last build failed.
const FAILED: &str = "failed";
const RESULT_VERSION: u64 = 1;

/// Results kept for one project, each for another main file.
const MAX_RESULTS: usize = 4;
/// How long the files of a project that isn't built any more are kept.
const KEEP: Duration = Duration::from_secs(90 * 24 * 60 * 60);
/// Folders of a project that are made in its output folder. Far more than real projects have.
const MAX_FOLDERS: usize = 5_000;
const MAX_DEPTH: usize = 32;
/// The most that is read of one of the engine's logs.
const MAX_LOG_BYTES: u64 = 32 * 1024 * 1024;
/// The most of the build log that one reply has, in bytes.
const LOG_PAGE: usize = 512 * 1024;
const POLL: Duration = Duration::from_millis(10);

/// The builds of every project, in the app's data folder.
pub struct BuildStore {
    dir: PathBuf,
    limits: Limits,
    /// Whether a build is under way.
    building: Mutex<bool>,
    /// Told when it no longer is.
    done: Condvar,
    /// The TeX installation as last found, which takes seconds to find.
    installation: Mutex<Option<Arc<Installation>>>,
}

/// A TeX installation that builds can use.
struct Installation {
    toolchain: Toolchain,
    tex: TexInstallation,
}

/// The one build under way. The next can start once this is dropped.
struct Turn<'a>(&'a BuildStore);

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        *self.0.building.lock().unwrap_or_else(PoisonError::into_inner) = false;
        self.0.done.notify_all();
    }
}

impl BuildStore {
    pub fn new(app_data_dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: app_data_dir.into().join(BUILDS_FOLDER),
            limits: Limits::default(),
            building: Mutex::new(false),
            done: Condvar::new(),
            installation: Mutex::new(None),
        }
    }

    /// Stop builds at other limits than usual.
    pub fn with_limits(mut self, limits: Limits) -> Self {
        self.limits = limits;
        self
    }

    /// The files of the project in `sources`.
    pub(crate) fn project(&self, sources: &Scope) -> ProjectBuilds {
        // Its path too, since a folder made later can have the identity of one that is gone.
        let name = format!("{:?} {}", sources.identity(), sources.root().display());
        ProjectBuilds { dir: self.dir.join(&version_of(name.as_bytes())[..16]) }
    }

    /// Wait for the build under way to end. `None` when cancelled first.
    fn turn(&self, cancel: &CancelToken) -> Option<Turn<'_>> {
        let mut building = self.building.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if cancel.is_cancelled() {
                return None;
            }
            if !*building {
                *building = true;
                return Some(Turn(self));
            }
            building = self.done.wait_timeout(building, POLL).unwrap_or_else(PoisonError::into_inner).0;
        }
    }

    /// Remember what a search for TeX found: a toolchain, with what builds need of it if they can use it.
    pub(crate) fn found(&self, toolchain: &Toolchain, tex: Option<&TexInstallation>) {
        let found = tex.map(|tex| Arc::new(Installation { toolchain: toolchain.clone(), tex: tex.clone() }));
        *self.installation.lock().unwrap_or_else(PoisonError::into_inner) = found;
    }

    fn installation(&self, search: &ToolchainSearch) -> Result<Arc<Installation>, CoreError> {
        let known = self.installation.lock().unwrap_or_else(PoisonError::into_inner).clone();
        // Forgotten when it has gone or moved since.
        if let Some(known) = known.filter(|known| known.tex.latexmk.is_file()) {
            return Ok(known);
        }
        let toolchain = detect(search);
        let tex = TexInstallation::locate(&toolchain, search)?;
        let found = Arc::new(Installation { toolchain, tex });
        *self.installation.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&found));
        Ok(found)
    }

    /// Delete the files of projects that haven't been built for a long time, except `current`.
    fn prune(&self, current: &Path) {
        let now = SystemTime::now();
        for folder in fs::read_dir(&self.dir).into_iter().flatten().flatten().map(|entry| entry.path()) {
            let built = fs::metadata(folder.join(PROJECT_FILE)).and_then(|file| file.modified());
            let old = built.is_ok_and(|built| now.duration_since(built).is_ok_and(|age| age > KEEP));
            if old && folder != current {
                let _ = fs::remove_dir_all(&folder);
            }
        }
    }
}

/// What is kept of one project's builds. Nothing is there before the first one.
pub(crate) struct ProjectBuilds {
    dir: PathBuf,
}

/// `project.json`: only to tell people which project a folder is for.
#[derive(Serialize)]
struct ProjectNote<'a> {
    project: &'a str,
}

/// `result.json`: written last, so a folder that has it is complete.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ResultNote {
    version: u64,
    main_file: String,
    /// Names of files next to this one.
    pdf: String,
    synctex: Option<String>,
    /// Hash of both files.
    contents: String,
}

impl ProjectBuilds {
    /// The last good PDF of `main_file`.
    pub fn latest(&self, main_file: &str) -> Option<BuiltPdf> {
        self.results().into_iter().find(|(_, note)| note.main_file == main_file).map(|(build, _)| BuiltPdf { build })
    }

    /// The PDF that build number `build` made.
    pub fn read_pdf(&self, build: u32) -> Result<Vec<u8>, CoreError> {
        let gone = || CoreError::new(ErrorCode::NotFound, "that build's PDF was replaced by a newer one");
        let note = self.note(build).ok_or_else(gone)?;
        let scope = Scope::new(self.result(build)).map_err(|_| gone())?;
        read_pdf(&scope, &note.pdf, MAX_PDF_BYTES)
    }

    /// Part of the last build's log, from byte `offset`.
    pub fn read_log(&self, offset: u32) -> Result<BuildLog, CoreError> {
        let io = |_| CoreError::new(ErrorCode::Io, "the build log could not be read");
        let mut file = File::open(self.dir.join(LOG_FILE)).map_err(|e| match e.kind() {
            io::ErrorKind::NotFound => CoreError::new(ErrorCode::NotFound, "the project has no build log yet"),
            _ => io(e),
        })?;
        file.seek(SeekFrom::Start(offset.into())).map_err(io)?;
        // Room for the rest of a character the page would end in.
        let mut bytes = Vec::new();
        file.take(LOG_PAGE as u64 + 4).read_to_end(&mut bytes).map_err(io)?;
        let more = bytes.len() > LOG_PAGE;
        if more {
            let starts = |b: u8| b & 0b1100_0000 != 0b1000_0000;
            let end = (LOG_PAGE..bytes.len()).find(|&i| starts(bytes[i])).unwrap_or(LOG_PAGE);
            bytes.truncate(end);
        }
        let next = more.then(|| offset.saturating_add(bytes.len() as u32));
        Ok(BuildLog { text: String::from_utf8_lossy(&bytes).into_owned(), next })
    }

    fn result(&self, build: u32) -> PathBuf {
        self.dir.join("results").join(build.to_string())
    }

    fn note(&self, build: u32) -> Option<ResultNote> {
        let note: ResultNote = serde_json::from_slice(&fs::read(self.result(build).join(RESULT_FILE)).ok()?).ok()?;
        (note.version == RESULT_VERSION).then_some(note)
    }

    /// The numbers of all results, whole or not, latest first.
    fn numbers(&self) -> Vec<u32> {
        let folders = fs::read_dir(self.dir.join("results")).into_iter().flatten().flatten();
        let mut numbers: Vec<u32> = folders.filter_map(|f| f.file_name().to_str()?.parse().ok()).collect();
        numbers.sort_unstable_by(|a, b| b.cmp(a));
        numbers
    }

    /// The published results, latest first.
    fn results(&self) -> Vec<(u32, ResultNote)> {
        self.numbers().into_iter().filter_map(|build| Some((build, self.note(build)?))).collect()
    }

    /// Publish the PDF called `pdf` in `output`, with its SyncTeX data. When both are what is published
    /// already, that result stays the latest.
    fn publish(&self, output: &Scope, main_file: &str, pdf: &str) -> Result<BuiltPdf, CoreError> {
        let failed = |_| CoreError::new(ErrorCode::Io, "the new PDF could not be kept: is the disk full?");
        let mut source = output.open(pdf)?;
        let synctex = format!("{}.synctex.gz", stem(main_file));
        let mut synctex_source = output.open(&synctex).ok();

        let mut contents = version_read(&source).map_err(failed)?;
        if let Some(file) = &synctex_source {
            contents.push_str(&version_read(file).map_err(failed)?);
        }
        let results = self.results();
        if let Some((build, note)) = results.iter().find(|(_, note)| note.main_file == main_file)
            && note.contents == contents
        {
            return Ok(BuiltPdf { build: *build });
        }

        let folder = self.dir.join("results");
        let new = folder.join("new");
        let _ = fs::remove_dir_all(&new); // of a build that didn't get to the end of this
        let build = self.numbers().first().map_or(1, |last| last + 1);
        let mut publish = || -> io::Result<()> {
            fs::create_dir_all(&new)?;
            let copy = |from: &mut File, name: &str| -> io::Result<()> {
                from.rewind()?;
                let mut to = File::create(new.join(name))?;
                io::copy(from, &mut to)?;
                to.sync_all()
            };
            copy(&mut source, pdf)?;
            if let Some(file) = &mut synctex_source {
                copy(file, &synctex)?;
            }
            let note = ResultNote {
                version: RESULT_VERSION,
                main_file: main_file.to_string(),
                pdf: pdf.to_string(),
                synctex: synctex_source.is_some().then_some(synctex.clone()),
                contents: contents.clone(),
            };
            atomic::write(&new.join(RESULT_FILE), &serde_json::to_vec_pretty(&note)?)?;
            fs::rename(&new, self.result(build))
        };
        publish().map_err(|e| {
            let _ = fs::remove_dir_all(&new);
            failed(e)
        })?;

        // The latest of each of the last few main files stays.
        let mut kept = vec![main_file.to_string()];
        for (old, note) in results {
            if kept.contains(&note.main_file) || kept.len() == MAX_RESULTS {
                let _ = fs::remove_dir_all(self.result(old));
            } else {
                kept.push(note.main_file);
            }
        }
        Ok(BuiltPdf { build })
    }
}

/// latexmk writes `<stem>.pdf` into the output folder itself, whatever folder the main file is in.
pub(crate) fn pdf_for(main_file: &str) -> String {
    format!("{}.pdf", stem(main_file))
}

fn stem(main_file: &str) -> &str {
    let name = main_file.rsplit('/').next().unwrap_or(main_file);
    name.len().checked_sub(4).filter(|&i| name.is_char_boundary(i)).map_or(name, |i| &name[..i])
}

/// One build the UI asked for.
pub(crate) struct BuildRequest {
    pub store: Arc<BuildStore>,
    pub project: PathBuf,
    /// As in [`crate::dispatch::CoreConfig`].
    pub main_file: Option<String>,
    pub trust: Option<TrustStore>,
    pub trigger: BuildTrigger,
    pub toolchain: ToolchainSearch,
}

/// Why an automatic build is refused.
pub(crate) fn needs_trust() -> CoreError {
    CoreError::new(ErrorCode::Forbidden, "only trusted projects are compiled automatically")
}

impl BuildRequest {
    /// Build once it is this one's turn. Returns the event that says how it went.
    pub fn run(self, task: &Task) -> Result<ProjectEvent, CoreError> {
        let cancel = task.cancel_token();
        // Nobody hears what a cancelled task returns.
        let cancelled = || CoreError::new(ErrorCode::ProcessFailed, "the build was cancelled");
        let _turn = self.store.turn(cancel).ok_or_else(cancelled)?;

        let sources = Scope::new(&self.project)?;
        let trusted = self.trust.as_ref().is_some_and(|trust| trust.is_trusted(&self.project));
        if self.trigger == BuildTrigger::Automatic && !trusted {
            return Err(needs_trust());
        }
        let settings = settings::load(&sources, self.main_file.as_deref());
        let main_file = settings.main_file.clone().ok_or_else(|| {
            CoreError::new(ErrorCode::NotFound, "The project has no main file. Choose the one to compile first.")
        })?;
        task.send(ProjectEvent::BuildStarted(BuildStart { main_file: main_file.clone() }));

        let search = ToolchainSearch { cancel: cancel.clone(), ..self.toolchain.clone() };
        let installation = self.store.installation(&search)?;
        check_tools(&installation.toolchain, &settings)?;

        let builds = self.store.project(&sources);
        let work = Work::prepare(&builds, &sources, &settings, trusted)?;
        self.store.prune(&builds.dir);
        let build = Build {
            project: sources.root().to_path_buf(),
            main_file: main_file.clone(),
            engine: settings.engine,
            bibliography: settings.bibliography,
            trust_settings: trusted,
            afresh: work.dir.join(FAILED).exists(),
            output: work.output.clone(),
            cache: builds.dir.join("cache"),
        };
        let mut done = work.run(&build, &installation.tex, &self.store.limits, cancel)?;
        if done.failed_on_leftovers {
            // Something an earlier build left half done is in the way, not the document.
            work.clear(&sources)?;
            done = work.run(&build, &installation.tex, &self.store.limits, cancel)?;
        }
        if done.finished.end == End::Cancelled || cancel.is_cancelled() {
            return Err(cancelled());
        }

        let pdf = pdf_for(&main_file);
        let Built { finished, mut diagnostics, empty, .. } = done;
        let (outcome, message) = match finished.end {
            End::Exited(Some(0)) if empty => {
                (BuildOutcome::Failed, Some("LaTeX made no PDF, because the document has no pages.".to_string()))
            }
            End::Exited(Some(0)) => (BuildOutcome::Succeeded, None),
            End::Exited(code) => (BuildOutcome::Failed, unexplained(&diagnostics, &finished, code)),
            End::TimedOut => {
                let minutes = self.store.limits.time.as_secs().div_ceil(60);
                let unit = if minutes == 1 { "minute" } else { "minutes" };
                let text = format!("The build was stopped because it took longer than {minutes} {unit}.");
                (BuildOutcome::TimedOut, Some(text))
            }
            End::OutOfMemory => {
                (BuildOutcome::Failed, Some("The build was stopped because it used too much memory.".into()))
            }
            End::TooManyProcesses => {
                (BuildOutcome::Failed, Some("The build was stopped because it started too many programs.".into()))
            }
            End::TooMuchOutput => {
                (BuildOutcome::Failed, Some("The build was stopped because it printed messages without end.".into()))
            }
            End::Cancelled => unreachable!("returned above"),
        };
        if outcome == BuildOutcome::Succeeded {
            // The engine went on in spite of what looked like an error.
            diagnostics.iter_mut().for_each(|d| d.severity = Severity::Warning);
        }
        let built = match outcome {
            BuildOutcome::Succeeded => Some(builds.publish(&work.scope()?, &main_file, &pdf)?),
            _ => None,
        };
        let elapsed_ms = u32::try_from(finished.elapsed.as_millis()).unwrap_or(u32::MAX);
        Ok(ProjectEvent::BuildFinished(BuildReport { outcome, main_file, message, diagnostics, built, elapsed_ms }))
    }
}

/// What to say about a failure that no diagnostic explains.
fn unexplained(diagnostics: &[Diagnostic], finished: &Finished, code: Option<i32>) -> Option<String> {
    if diagnostics.iter().any(|d| d.severity == Severity::Error) {
        return None;
    }
    let text = String::from_utf8_lossy(&finished.stderr);
    let last = text.lines().map(str::trim).rfind(|line| !line.is_empty()).unwrap_or_default();
    let code = code.map_or_else(|| "it ended unexpectedly".to_string(), |code| format!("exit code {code}"));
    Some(if last.is_empty() {
        format!("LaTeX could not build the document ({code}).")
    } else {
        format!("LaTeX could not build the document ({code}): {last}")
    })
}

/// Refuse a build whose programs are missing, saying which.
fn check_tools(toolchain: &Toolchain, settings: &ProjectSettings) -> Result<(), CoreError> {
    let status = toolchain.status(settings, &Ok(()));
    match status.issues.into_iter().find(|issue| issue.severity == Severity::Error) {
        Some(issue) => Err(CoreError::new(ErrorCode::ProcessFailed, issue.message)),
        None => Ok(()),
    }
}

/// Where the engine works, for one combination of settings: files made with others get in its way.
struct Work {
    /// Holds `output`. Builds can't write here.
    dir: PathBuf,
    output: PathBuf,
    log: PathBuf,
}

/// How running a build went.
struct Built {
    finished: Finished,
    diagnostics: Vec<Diagnostic>,
    /// It ended well, but without a page.
    empty: bool,
    /// It failed over files of an earlier build rather than the document's own.
    failed_on_leftovers: bool,
}

impl Work {
    fn prepare(
        builds: &ProjectBuilds,
        sources: &Scope,
        settings: &ProjectSettings,
        trusted: bool,
    ) -> Result<Self, CoreError> {
        let failed =
            |_| CoreError::new(ErrorCode::Io, "the folder for the build could not be created: is the disk full?");
        let main = settings.main_file.as_deref().unwrap_or_default();
        let name = format!("{main}\n{:?}\n{:?}\n{trusted}", settings.engine, settings.bibliography);
        let name = version_of(name.as_bytes())[..8].to_string();
        private_folder(&builds.dir).map_err(failed)?;
        fs::create_dir_all(builds.dir.join("cache")).map_err(failed)?;
        let project = sources.root().to_string_lossy();
        let note = serde_json::to_vec_pretty(&ProjectNote { project: &project }).unwrap_or_default();
        atomic::write(&builds.dir.join(PROJECT_FILE), &note).map_err(failed)?;

        let all = builds.dir.join("work");
        for other in fs::read_dir(&all).into_iter().flatten().flatten() {
            if *other.file_name() != *name {
                let _ = fs::remove_dir_all(other.path());
            }
        }
        let dir = all.join(name);
        let work = Self { output: dir.join("out"), dir, log: builds.dir.join(LOG_FILE) };
        fs::create_dir_all(&work.output).map_err(failed)?;
        work.mirror(sources)?;
        Ok(work)
    }

    fn scope(&self) -> Result<Scope, CoreError> {
        Scope::new(&self.output)
    }

    /// Start over with an empty output folder.
    fn clear(&self, sources: &Scope) -> Result<(), CoreError> {
        let failed = |_| CoreError::new(ErrorCode::Io, "files of an earlier build could not be removed");
        fs::remove_dir_all(&self.output).map_err(failed)?;
        fs::create_dir_all(&self.output).map_err(failed)?;
        self.mirror(sources)
    }

    /// Make the project's folders in the output folder. `\include{a/b/c}` writes `a/b/c.aux` there, and
    /// latexmk makes only one level of folders.
    fn mirror(&self, sources: &Scope) -> Result<(), CoreError> {
        // Through a handle: a build could have put a link in there that leads somewhere else.
        let output = Dir::open_ambient_dir(&self.output, ambient_authority())
            .map_err(|_| CoreError::new(ErrorCode::Io, "the folder for the build could not be opened"))?;
        let mut left = MAX_FOLDERS;
        mirror(sources.root(), sources.root(), Path::new(""), &output, 0, &mut left);
        Ok(())
    }

    /// Build into the output folder. Everything there is to read about it ends up in the log.
    fn run(
        &self,
        build: &Build,
        tex: &TexInstallation,
        limits: &Limits,
        cancel: &CancelToken,
    ) -> Result<Built, CoreError> {
        let no_log = |_| CoreError::new(ErrorCode::Io, "the build log could not be written: is the disk full?");
        let mut log = File::create(&self.log).map_err(no_log)?;
        let unfinished = self.dir.join(UNFINISHED);
        let cut_short = unfinished.exists();
        File::create(&unfinished).map_err(no_log)?;
        let stem = stem(&build.main_file);
        let logs = [format!("{stem}.log"), format!("{stem}.blg")];
        let before = self.scope().map(|output| logs.clone().map(|name| written(&output, &name)))?;
        let finished = build::run_logged(build, tex, limits, cancel.flag(), Some(log.try_clone().map_err(no_log)?))?;

        let output = self.scope()?;
        let succeeded = finished.end == End::Exited(Some(0));
        let [tex_log, blg] = [0, 1].map(|i| {
            let name = &logs[i];
            // A log from before this build says nothing about why it failed.
            let stale = !succeeded && written(&output, name) == before[i];
            let text = if stale { String::new() } else { read_log(&output, name).unwrap_or_default() };
            if !text.is_empty() {
                let _ = write!(log, "\n===== {name} =====\n{text}");
            }
            text
        });
        let printed = String::from_utf8_lossy(&finished.stdout);
        let failed = matches!(finished.end, End::Exited(code) if code != Some(0));
        let left_over = failed
            && (cut_short || [&*tex_log, &*printed].iter().any(|text| diagnostics::blames_output(text, &build.output)));
        if matches!(finished.end, End::Exited(_)) {
            let _ = fs::remove_file(&unfinished);
        }
        let _ =
            if failed { File::create(self.dir.join(FAILED)).map(drop) } else { fs::remove_file(self.dir.join(FAILED)) };
        Ok(Built {
            diagnostics: diagnostics::parse(&tex_log, &blg, &printed, &build.project),
            empty: succeeded && tex_log.contains("No pages of output."),
            failed_on_leftovers: left_over,
            finished,
        })
    }
}

/// When the file called `name` was last written, and its size.
fn written(output: &Scope, name: &str) -> Option<(SystemTime, u64)> {
    let file = output.open(name).ok()?.metadata().ok()?;
    Some((file.modified().ok()?, file.len()))
}

/// One of the engine's logs. They need not be UTF-8.
fn read_log(output: &Scope, name: &str) -> Option<String> {
    let mut bytes = Vec::new();
    output.open(name).ok()?.take(MAX_LOG_BYTES).read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// Make the folders in `folder` (`inner` in the project) below `output`. Best effort: LaTeX says which
/// file it can't write. Links to folders in the project count, as LaTeX follows them.
fn mirror(root: &Path, folder: &Path, inner: &Path, output: &Dir, depth: usize, left: &mut usize) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        if name.to_string_lossy().starts_with('.') || *left == 0 || depth == MAX_DEPTH {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        let linked = kind.is_symlink();
        if !kind.is_dir() && !(linked && path.is_dir()) {
            continue;
        }
        // A link to a folder it is in would never end.
        if linked && !path.canonicalize().is_ok_and(|real| real.starts_with(root) && !folder.starts_with(&real)) {
            continue;
        }
        *left -= 1;
        let inner = inner.join(name);
        let _ = output.create_dir(&inner);
        mirror(root, &path, &inner, output, depth + 1, left);
    }
}

/// Create `dir`, which only the user can open.
fn private_folder(dir: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(dir)
}
