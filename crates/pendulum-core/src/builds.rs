//! Building the open project: one build at a time, and what comes of them.
//!
//! [`crate::build`] runs latexmk. This decides what it runs with, keeps its files in the app's data
//! folder, and publishes what it made. For each project, in a folder of its own:
//!
//! ```text
//! builds/<project>/
//!   project.json            which folder it is for, written at each build
//!   log-<n>.txt             everything a build had to say: the last one that finished, and one started since
//!   cache/                  what TeX's tools keep between builds
//!   work/<settings>-<n>/out/ where the engine works, kept so that the next build is quick
//!   results/<build>/        the PDF, its SyncTeX data and result.json
//! ```
//!
//! **A result is published whole.** The PDF and its SyncTeX data are copied next to each other, and the
//! folder with both gets its name in one step. So they always belong together, and a build that fails, is
//! stopped or crashes leaves the last good result as it was. Results are numbered and never change. A
//! build that was cancelled in time publishes nothing, however far it was.
//!
//! **Builds take turns**, also with one of an earlier session that is still stopping: two of them never
//! write to the same folder. Each reads the settings and the build trust when its turn comes. The app
//! owns the project until its last build has stopped (see [`crate::ownership`]), so another app's builds
//! don't get in between either. If the app crashes, what its build leaves isn't used again.
//!
//! Hostile projects can write anything to their output folder, links included, so nothing in there is
//! opened except through a [`Scope`] or a handle that doesn't lead out of it.

use crate::atomic;
use crate::build::{self, Build, TexInstallation};
use crate::contract::{BuildLog, BuildOutcome, BuildReport, BuildStart, BuildTrigger, BuiltPdf, ProjectEvent};
use crate::diagnostics::{self, Diagnostic};
use crate::error::{CoreError, ErrorCode};
use crate::files::{MAX_PDF_BYTES, read_bytes, read_pdf, version_of};
use crate::ownership::Ownership;
use crate::process::{CancelToken, ToolchainSearch};
use crate::sandbox::{End, Finished, Limits, plain_path, random_name};
use crate::scope::Scope;
use crate::session::Task;
use crate::settings::{self, Bibliography, ProjectSettings};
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
/// In a work folder: how the last build in it ended ([`Last`]).
const STATE_FILE: &str = "state";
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
/// How BibTeX's logs begin.
const BIBTEX: &[u8] = b"This is BibTeX";
/// The most bibliographies of one document that are looked at to see what made them.
const MAX_BIBLIOGRAPHIES: usize = 200;
/// The most of the build log that one reply has, in bytes.
const LOG_PAGE: usize = 512 * 1024;
/// How much of a result is written before looking whether the build was cancelled.
const CHUNK: usize = 4 * 1024 * 1024;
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

    fn log(&self, number: u32) -> PathBuf {
        self.dir.join(format!("log-{number}.txt"))
    }

    /// The numbers of the logs there are. The lowest is of the last build that finished, if any did.
    fn logs(&self) -> Vec<u32> {
        let files = fs::read_dir(&self.dir).into_iter().flatten().flatten();
        let number = |name: &str| name.strip_prefix("log-")?.strip_suffix(".txt")?.parse().ok();
        files.filter_map(|file| number(file.file_name().to_str()?)).collect()
    }

    /// Start the log of a new build. The last finished build's stays, as what it reported is still shown,
    /// but not those of builds since then that were stopped.
    fn new_log(&self) -> io::Result<(u32, File)> {
        let old = self.logs();
        let number = old.iter().max().map_or(1, |last| last + 1);
        let log = File::create(self.log(number))?;
        let finished = old.iter().min().copied();
        for stopped in old.into_iter().filter(|&old| Some(old) != finished) {
            let _ = fs::remove_file(self.log(stopped));
        }
        Ok((number, log))
    }

    /// The build with log `number` has finished, so its log takes the place of all others.
    fn keep_log(&self, number: u32) {
        for old in self.logs().into_iter().filter(|&old| old != number) {
            let _ = fs::remove_file(self.log(old));
        }
    }

    /// Part of log number `log`, from byte `offset`. Without a number, or when a newer build has replaced
    /// that log, this is the start of the latest one.
    pub fn read_log(&self, log: Option<u32>, offset: u32) -> Result<BuildLog, CoreError> {
        let io = |_| CoreError::new(ErrorCode::Io, "the build log could not be read");
        let none = || CoreError::new(ErrorCode::NotFound, "the project has no build log yet");
        let (number, mut file) = loop {
            let logs = self.logs();
            let asked = log.filter(|asked| logs.contains(asked));
            let number = asked.or_else(|| logs.into_iter().max()).ok_or_else(none)?;
            match File::open(self.log(number)) {
                Ok(file) => break (number, file),
                // Replaced at this very moment.
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(io(e)),
            }
        };
        let offset = if log == Some(number) { offset } else { 0 };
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
        Ok(BuildLog { log: number, text: String::from_utf8_lossy(&bytes).into_owned(), next })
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

    /// Publish the PDF called `pdf` in `output`, with its SyncTeX data if there is any: a document can turn
    /// that off. When both are what is published already, that result stays the latest. `None` when `task`
    /// was cancelled before the result was out.
    fn publish(&self, output: &Scope, main_file: &str, pdf: &str, task: &Task) -> Result<Option<BuiltPdf>, CoreError> {
        let failed = |_| CoreError::new(ErrorCode::Io, "the new PDF could not be kept: is the disk full?");
        // Read as a whole, so that what is checked is what is kept.
        let pdf_bytes = read_pdf(output, pdf, MAX_PDF_BYTES)
            .and_then(|bytes| {
                let cut_off = || CoreError::new(ErrorCode::NotPdf, format!("{pdf} is incomplete"));
                ends_like_a_pdf(&bytes).then_some(bytes).ok_or_else(cut_off)
            })
            .map_err(|e| CoreError::new(e.code, format!("LaTeX made no PDF that can be shown: {}", e.message)))?;
        let synctex = format!("{}.synctex.gz", stem(main_file));
        let synctex_bytes = match read_bytes(output, &synctex, MAX_PDF_BYTES) {
            Ok(bytes) => Some(bytes),
            Err(e) if matches!(e.code, ErrorCode::NotFound | ErrorCode::FileTooLarge) => None,
            Err(e) => return Err(e),
        };
        let contents = version_of(&pdf_bytes) + &synctex_bytes.as_deref().map(version_of).unwrap_or_default();
        let results = self.results();
        if let Some((build, note)) = results.iter().find(|(_, note)| note.main_file == main_file)
            && note.contents == contents
        {
            return Ok(Some(BuiltPdf { build: *build }));
        }

        let folder = self.dir.join("results");
        let new = folder.join("new");
        let _ = fs::remove_dir_all(&new); // of a build that didn't get to the end of this
        let build = self.numbers().first().map_or(1, |last| last + 1);
        let publish = || -> io::Result<bool> {
            fs::create_dir_all(&new)?;
            let files = [(pdf, Some(&pdf_bytes)), (&synctex, synctex_bytes.as_ref())];
            for (name, bytes) in files.into_iter().filter_map(|(name, bytes)| Some((name, bytes?))) {
                let mut file = File::create(new.join(name))?;
                for chunk in bytes.chunks(CHUNK) {
                    if task.cancel_token().is_cancelled() {
                        return Ok(false);
                    }
                    file.write_all(chunk)?;
                }
                file.sync_all()?;
            }
            let note = ResultNote {
                version: RESULT_VERSION,
                main_file: main_file.to_string(),
                pdf: pdf.to_string(),
                synctex: synctex_bytes.is_some().then_some(synctex.clone()),
                contents,
            };
            atomic::write(&new.join(RESULT_FILE), &serde_json::to_vec_pretty(&note)?)?;
            task.commit(|| fs::rename(&new, self.result(build))).transpose().map(|done| done.is_some())
        };
        let published = publish();
        if !matches!(published, Ok(true)) {
            let _ = fs::remove_dir_all(&new);
        }
        if !published.map_err(failed)? {
            return Ok(None);
        }

        // The latest of each of the last few main files stays.
        let mut kept = vec![main_file.to_string()];
        for (old, note) in results {
            if kept.contains(&note.main_file) || kept.len() == MAX_RESULTS {
                let _ = fs::remove_dir_all(self.result(old));
            } else {
                kept.push(note.main_file);
            }
        }
        Ok(Some(BuiltPdf { build }))
    }
}

/// Whether a PDF has its end: where the table of its objects begins, and that table being there. The end is
/// written last, so a file without it was cut off, or is something else. The end can also be that of a PDF
/// attached to this one, but then there is no table where it says.
fn ends_like_a_pdf(pdf: &[u8]) -> bool {
    const START: &[u8] = b"startxref";
    let tail = pdf.len().saturating_sub(2048);
    let Some(at) = pdf[tail..].windows(START.len()).rposition(|w| w == START) else { return false };
    let (before, end) = pdf.split_at(tail + at);
    let Some((table, end)) = leading_number(&end[START.len()..]) else { return false };
    // What comes before the header, if anything, may not have been counted.
    let header = pdf.windows(5).position(|w| w == b"%PDF-").unwrap_or(0);
    end.starts_with(b"%%EOF")
        && [table, table.saturating_add(header)].iter().any(|&at| before.get(at..).is_some_and(is_last_pdf_table))
}

/// Whether the text before a PDF's end begins with its last table of objects. It is plain text, `xref 0 12 ...`,
/// or an object of that type, `12 0 obj <</Type /XRef ... >> stream`.
fn is_last_pdf_table(text: &[u8]) -> bool {
    let after_two_numbers =
        |text| leading_number(text).and_then(|(_, rest)| leading_number(rest)).map(|(_, rest)| rest);
    let find = |text: &[u8], word: &[u8]| text.windows(word.len()).position(|w| w == word);
    // Each time a PDF is changed, a table and an end can be added to it.
    if find(text, b"%%EOF").is_some() {
        return false;
    }
    let text = text.trim_ascii_start();
    if let Some(rows) = text.strip_prefix(b"xref") {
        return after_two_numbers(rows).is_some();
    }
    let Some(object) = after_two_numbers(text).and_then(|rest| rest.strip_prefix(b"obj")) else { return false };
    // Of this very object, not of one that comes after it.
    find(object, b"stream").is_some_and(|data| {
        let about = &object[..data];
        find(about, b"/XRef").is_some() && find(about, b"endobj").is_none()
    })
}

/// The number that `text` begins with, and what comes after it, both without the space before them.
fn leading_number(text: &[u8]) -> Option<(usize, &[u8])> {
    let text = text.trim_ascii_start();
    let (digits, rest) = text.split_at(text.iter().take_while(|b| b.is_ascii_digit()).count());
    Some((std::str::from_utf8(digits).ok()?.parse().ok()?, rest.trim_ascii_start()))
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
    /// Held until the build has stopped, also when the project is closed before that.
    pub ownership: Option<Ownership>,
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
        let _until_this_returns = &self.ownership;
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
            afresh: work.last != Last::Fine,
            output: work.output.clone(),
            cache: builds.dir.join("cache"),
        };
        let (log_number, mut log) = builds.new_log().map_err(no_log)?;
        let limits = self.store.limits;
        let mut done = work.run(&build, &installation.tex, &sources, &limits, cancel, &log)?;
        if done.failed_on_leftovers {
            // Something an earlier build left half done is in the way, not the document.
            work.clear(&sources)?;
            let _ = writeln!(log, "\n===== Files of an earlier build were in the way. Starting over =====");
            let before = done.finished.elapsed;
            let limits = Limits { time: limits.time.saturating_sub(before), ..limits };
            done = work.run(&build, &installation.tex, &sources, &limits, cancel, &log)?;
            done.finished.elapsed += before;
        }
        if done.finished.end == End::Cancelled || cancel.is_cancelled() {
            return Err(cancelled());
        }

        let pdf = pdf_for(&main_file);
        let Built { finished, mut diagnostics, empty, bibliography, .. } = done;
        let has_error = diagnostics.iter().any(|d| d.severity == Severity::Error);
        let mismatch = bibliography.and_then(|used| other_bibliography(settings.bibliography, used));
        let (outcome, message) = match finished.end {
            End::Exited(code) if mismatch.is_some() && (code == Some(0) || !has_error) => {
                (BuildOutcome::Failed, mismatch)
            }
            End::Exited(Some(0)) if empty => {
                (BuildOutcome::Failed, Some("LaTeX made no PDF, because the document has no pages.".to_string()))
            }
            End::Exited(Some(0)) => (BuildOutcome::Succeeded, None),
            End::Exited(code) => (BuildOutcome::Failed, unexplained(&diagnostics, &finished, code)),
            End::TimedOut => {
                let text = format!("The build was stopped because it took longer than {}.", duration(limits.time));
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
            BuildOutcome::Succeeded => {
                Some(builds.publish(&work.scope()?, &main_file, &pdf, task)?.ok_or_else(cancelled)?)
            }
            _ => None,
        };
        let elapsed_ms = u32::try_from(finished.elapsed.as_millis()).unwrap_or(u32::MAX);
        if cancel.is_cancelled() && built.is_none() {
            return Err(cancelled());
        }
        builds.keep_log(log_number);
        let log = log_number;
        Ok(ProjectEvent::BuildFinished(BuildReport {
            outcome,
            main_file,
            message,
            diagnostics,
            built,
            log,
            elapsed_ms,
        }))
    }
}

fn no_log(_: io::Error) -> CoreError {
    CoreError::new(ErrorCode::Io, "the build log could not be written: is the disk full?")
}

/// "5 minutes", or "20 seconds" where it isn't whole minutes.
fn duration(time: Duration) -> String {
    let (number, unit) = match time.as_secs() {
        seconds if seconds > 0 && seconds % 60 == 0 => (seconds / 60, "minute"),
        seconds => (seconds, "second"),
    };
    format!("{number} {unit}{}", if number == 1 { "" } else { "s" })
}

/// What to say when the project's settings ask for another bibliography program than the document, which
/// alone decides which one runs. `auto` goes along with the document, and with `none` neither runs.
fn other_bibliography(chosen: Bibliography, used: Bibliography) -> Option<String> {
    let name = |program| if program == Bibliography::Biber { "Biber" } else { "BibTeX" };
    let fits = chosen == used || !matches!(chosen, Bibliography::Bibtex | Bibliography::Biber);
    (!fits).then(|| {
        let (used, chosen) = (name(used), name(chosen));
        format!(
            "This document needs {used} for its bibliography, but Compile Settings say {chosen}. Choose {used} or Automatic there."
        )
    })
}

/// The bibliography program the document in `output` works with, going by the files that the engine used in
/// its last run. `None` for one without a bibliography, or whose bibliography is among its sources.
fn bibliography_of(output: &Scope, stem: &str) -> Option<Bibliography> {
    let files = read_log(output, &format!("{stem}.fls"))?.replace('\\', "/");
    let used = |action: &'static str, extension: &'static str| {
        files.lines().filter_map(move |line| line.strip_prefix(action)?.trim_end().strip_suffix(extension))
    };
    if used("OUTPUT ", ".bcf").any(|path| path.rsplit('/').next() == Some(stem)) {
        return Some(Bibliography::Biber);
    }
    // Chapters can each have one of their own, which BibTeX makes next to the chapter's other files.
    let root = plain_path(output.root()).to_string_lossy().replace('\\', "/");
    let mut lists: Vec<&str> = used("INPUT ", ".bbl")
        .map(|path| path.strip_prefix(&*root).map_or(path, |inner| inner.trim_start_matches('/')))
        .map(|path| path.strip_prefix("./").unwrap_or(path))
        .collect();
    lists.sort_unstable();
    lists.dedup();
    let by_bibtex = |list: &&str| {
        let mut start = Vec::new();
        let log = output.open(&format!("{list}.blg")).ok()?;
        log.take(BIBTEX.len() as u64).read_to_end(&mut start).ok()?;
        (start == BIBTEX).then_some(Bibliography::Bibtex)
    };
    lists.iter().take(MAX_BIBLIOGRAPHIES).find_map(by_bibtex)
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
    last: Last,
}

/// How the last build in a work folder ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Last {
    /// It worked, or there was none.
    Fine,
    Failed,
    /// It was ended before it was done, so files can be half written.
    Stopped,
    /// It didn't end while the app was there. Something it started could still be writing.
    Running,
}

impl Last {
    fn of(work: &Path) -> Self {
        match fs::read_to_string(work.join(STATE_FILE)).as_deref() {
            Ok("failed") => Self::Failed,
            Ok("stopped") => Self::Stopped,
            Ok(_) => Self::Running,
            Err(_) => Self::Fine,
        }
    }

    fn keep(self, work: &Path) -> io::Result<()> {
        let text = match self {
            Self::Fine => return fs::remove_file(work.join(STATE_FILE)),
            Self::Failed => "failed",
            Self::Stopped => "stopped",
            Self::Running => "running",
        };
        fs::write(work.join(STATE_FILE), text)
    }
}

/// How running a build went.
struct Built {
    finished: Finished,
    diagnostics: Vec<Diagnostic>,
    /// It ended well, but without a page.
    empty: bool,
    /// It failed over files of an earlier build rather than the document's own.
    failed_on_leftovers: bool,
    /// The bibliography program the document works with, if any.
    bibliography: Option<Bibliography>,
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
        let mut same = None;
        for other in fs::read_dir(&all).into_iter().flatten().flatten() {
            let ours = other.file_name().to_str().is_some_and(|other| other.split('-').next() == Some(&name));
            if ours && same.is_none() && Last::of(&other.path()) != Last::Running {
                same = Some(other.path());
                continue;
            }
            // The output first: while any is left, the folder stays marked.
            if removed(&other.path().join("out")) {
                let _ = fs::remove_dir_all(other.path());
            }
        }
        // Never a name that was used before: after a crash, something could still be writing there.
        let dir = same.unwrap_or_else(|| all.join(format!("{name}-{}", &random_name()[..8])));
        let work = Self { output: dir.join("out"), last: Last::of(&dir), dir };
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
        sources: &Scope,
        limits: &Limits,
        cancel: &CancelToken,
        mut log: &File,
    ) -> Result<Built, CoreError> {
        Last::Running.keep(&self.dir).map_err(no_log)?;
        let stem = stem(&build.main_file);
        let logs = [format!("{stem}.log"), format!("{stem}.blg")];
        let pair = [format!("{stem}.pdf"), format!("{stem}.synctex.gz")];
        let look = |output: &Scope, names: &[String; 2]| names.clone().map(|name| written(output, &name));
        let (before, pair_before) = self.scope().map(|output| (look(&output, &logs), look(&output, &pair)))?;
        let finished = build::run_logged(build, tex, limits, cancel.flag(), Some(log.try_clone().map_err(no_log)?));
        let last = match finished.as_ref().map(|finished| finished.end) {
            Ok(End::Exited(Some(0))) => Last::Fine,
            Ok(End::Exited(_)) => Last::Failed,
            _ => Last::Stopped,
        };
        let _ = last.keep(&self.dir);
        let finished = finished?;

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
        if succeeded {
            let [pdf, synctex] = look(&output, &pair);
            if pdf != pair_before[0] && synctex.is_some() && synctex == pair_before[1] {
                // It belongs to the PDF before this one.
                let gone = Dir::open_ambient_dir(&self.output, ambient_authority())
                    .and_then(|output| output.remove_file(&pair[1]));
                gone.map_err(|_| CoreError::new(ErrorCode::Io, "files of an earlier build could not be removed"))?;
            }
        }
        let printed = String::from_utf8_lossy(&finished.stdout);
        let left_over = last == Last::Failed
            && (self.last == Last::Stopped
                || [&*tex_log, &*printed].iter().any(|text| diagnostics::blames_output(text, &build.output)));
        Ok(Built {
            diagnostics: diagnostics::parse(&tex_log, &blg, &printed, &build.project, Some(sources)),
            bibliography: bibliography_of(&output, stem),
            empty: succeeded && tex_log.contains("No pages of output."),
            failed_on_leftovers: left_over,
            finished,
        })
    }
}

/// Remove a folder. Returns whether it is gone.
fn removed(dir: &Path) -> bool {
    fs::remove_dir_all(dir).map_or_else(|e| e.kind() == io::ErrorKind::NotFound, |()| true)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::{Background, Session, TaskKind};
    use std::sync::mpsc::channel;

    /// Do `work` as a build task, which `cancelled` ends before it starts.
    fn as_task<T: Send + 'static>(cancelled: bool, work: impl FnOnce(&Task) -> T + Send + 'static) -> T {
        let session = Session::new(1, Arc::<Background>::default());
        let ((go, wait), (tell, result)) = (channel::<()>(), channel());
        let task = move |task: &Task| {
            let _ = wait.recv();
            let _ = tell.send(work(task));
            Err(CoreError::new(ErrorCode::Io, "done"))
        };
        session.start(TaskKind::Build, 1, task).unwrap();
        if cancelled {
            session.cancel(TaskKind::Build);
        }
        drop(go);
        result.recv().unwrap()
    }

    /// The least that counts as a whole PDF.
    fn pdf(text: &str) -> String {
        let body = format!("%PDF-1.4\n%{text}\n");
        format!("{body}xref\n0 0\ntrailer<<>>\nstartxref\n{}\n%%EOF\n", body.len())
    }

    fn publish(dir: &Path, pdf: &str, cancelled: bool) -> Result<Option<BuiltPdf>, CoreError> {
        let output = dir.join("out");
        fs::create_dir_all(&output).unwrap();
        fs::write(output.join("main.pdf"), pdf).unwrap();
        let builds = ProjectBuilds { dir: dir.to_path_buf() };
        as_task(cancelled, move |task| builds.publish(&Scope::new(output)?, "main.tex", "main.pdf", task))
    }

    #[test]
    fn a_cancelled_build_or_a_broken_pdf_leaves_the_last_result() {
        let dir = tempfile::tempdir().unwrap();
        let first = publish(dir.path(), &pdf("one"), false).unwrap();
        assert!(first.is_some());
        assert_eq!(publish(dir.path(), &pdf("two"), true).unwrap(), None);
        let whole = pdf("two");
        // Cut off right after another PDF that is attached to it.
        let attached = format!("%PDF-1.4\n%{}\n{}", "0 ".repeat(200), pdf("attached"));
        assert_eq!(publish(dir.path(), &attached, false).unwrap_err().code, ErrorCode::NotPdf);
        for broken in ["", "%PDF-1.4 two", &whole[..whole.len() - 9], &whole.replace("xref\n0", "x")] {
            assert_eq!(publish(dir.path(), broken, false).unwrap_err().code, ErrorCode::NotPdf, "{broken}");
        }
        let builds = ProjectBuilds { dir: dir.path().to_path_buf() };
        assert_eq!(builds.latest("main.tex"), first);
        assert_eq!(builds.read_pdf(first.unwrap().build).unwrap(), pdf("one").as_bytes());
        assert!(!dir.path().join("results/new").exists());
    }

    #[test]
    fn a_pdf_ends_with_where_its_own_table_of_objects_is() {
        let ends = |at_offset: &str| {
            let text = format!("%PDF-1.5\n{at_offset}\nstartxref\n9\n%%EOF\n");
            ends_like_a_pdf(text.as_bytes())
        };
        assert!(ends("xref\n0 1\n0000000000 65535 f \ntrailer <</Size 1>>"));
        assert!(ends("12 0 obj\n<< /Type /XRef /Size 13 >>\nstream\n..endstream endobj"));
        // All of these are of a PDF attached to one that was cut off, so 9 is a place in the wrong file.
        let table = "12 0 obj <</Type /XRef>> stream ..endstream endobj";
        assert!(!ends(&format!("3111 %%EOF 3 0 obj <</Type /Page>> endobj {table}")), "an older end");
        assert!(!ends(&format!("3 0 obj <</Type /Page>> endobj {table}")), "another object");
        assert!(!ends(&format!("3 0 obj <</Length 2>> stream ..endstream endobj {table}")), "another stream");
        assert!(!ends("xref\n3111\n"), "the end of `startxref`");
        let older = "xref\n0 1\n0000000000 65535 f \ntrailer <</Size 1>>\nstartxref\n5\n%%EOF\n";
        assert!(!ends(&format!("{older}{older}")), "an older table");
        assert!(!ends(&format!("{table}\nstartxref\n5\n%%EOF\n{table}")), "an older table in an object");
    }

    #[test]
    fn a_pdf_cut_off_after_an_attached_one_is_refused_wherever_that_is() {
        let mut attached = String::from("%PDF-1.5\n");
        for table in ["xref\n0 1\ntrailer <<>>", "12 0 obj <</Type /XRef>> stream .. endstream endobj"].repeat(2) {
            attached.push_str("3 0 obj <</Type /Page>> endobj\n");
            attached.push_str(&format!("{table}\nstartxref\n{}\n%%EOF\n", attached.len()));
            assert!(ends_like_a_pdf(attached.as_bytes()));
        }
        for before in 0..attached.len() {
            let cut_off = format!("%PDF-1.5\n{}\n{attached}", " ".repeat(before));
            assert!(!ends_like_a_pdf(cut_off.as_bytes()), "after {before}");
        }
    }

    #[test]
    fn the_rest_of_a_replaced_log_is_the_new_one_from_its_start() {
        let dir = tempfile::tempdir().unwrap();
        let builds = ProjectBuilds { dir: dir.path().to_path_buf() };
        assert_eq!(builds.read_log(None, 0).unwrap_err().code, ErrorCode::NotFound);
        let new = |text: &[u8]| {
            let (number, mut log) = builds.new_log().unwrap();
            log.write_all(text).unwrap();
            number
        };
        new(&vec![b'a'; LOG_PAGE + 5]);
        let first = builds.read_log(None, 0).unwrap();
        let rest = builds.read_log(Some(first.log), first.next.unwrap()).unwrap();
        assert_eq!((rest.log, &*rest.text, rest.next), (first.log, "aaaaa", None));
        // Builds that are stopped leave it alone, and only the last of them has one too.
        new(b"stopped");
        let last = new(b"new");
        assert_eq!(builds.read_log(Some(first.log), first.next.unwrap()).unwrap(), rest);
        assert_eq!(&*builds.read_log(None, 0).unwrap().text, "new");
        assert_eq!(builds.logs().len(), 2);
        builds.keep_log(last);
        let rest = builds.read_log(Some(first.log), first.next.unwrap()).unwrap();
        assert_eq!((rest.log != first.log, &*rest.text), (true, "new"));
        assert_eq!(builds.logs().len(), 1);
    }

    #[test]
    fn the_document_decides_which_bibliography_program_it_needs() {
        let dir = tempfile::tempdir().unwrap();
        let output = Scope::new(dir.path()).unwrap();
        let write = |name: &str, text: &str| fs::write(dir.path().join(name), text).unwrap();
        let used = |fls: &str| {
            write("my main.fls", fls);
            bibliography_of(&output, "my main")
        };
        assert_eq!(used("PWD /p\nOUTPUT /b/out/my main.bcf\n"), Some(Bibliography::Biber));
        assert_eq!(used("OUTPUT C:\\b\\my main.bcf\r\n"), Some(Bibliography::Biber));
        assert_eq!(used("INPUT ./my main.bbl\n"), None, "it came with the project");
        write("my main.blg", "This is BibTeX, Version 0.99d");
        assert_eq!(used("INPUT ./my main.bbl\n"), Some(Bibliography::Bibtex));
        assert_eq!(used("OUTPUT /b/out/other.bcf\n"), None);
        // One for each chapter.
        fs::create_dir(dir.path().join("parts")).unwrap();
        let chapter = format!("INPUT {}\n", plain_path(output.root()).join("parts/one.bbl").display());
        assert_eq!(used(&chapter), None);
        write("parts/one.blg", "This is BibTeX, Version 0.99d");
        assert_eq!(used(&chapter), Some(Bibliography::Bibtex));
        for chosen in [Bibliography::Auto, Bibliography::None, Bibliography::Biber] {
            assert_eq!(other_bibliography(chosen, Bibliography::Biber), None);
        }
        assert!(other_bibliography(Bibliography::Bibtex, Bibliography::Biber).unwrap().contains("needs Biber"));
    }
}
