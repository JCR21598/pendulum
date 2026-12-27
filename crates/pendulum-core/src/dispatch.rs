//! The single entry point for every transport: validate a request, run it, return a typed reply.

use crate::builds::{BuildRequest, BuildStore, needs_trust, pdf_for};
use crate::contract::{
    BuildTrigger, CloseStep, DiagnosticsReport, FolderEntry, FolderListing, ProjectChanges, ProjectEvent, Recovery,
    Reply, Request, Response, SessionId, TextFile, ToolchainProgress, WorkspaceInfo, WrittenFile, parse_request,
};
use crate::error::{CoreError, ErrorCode};
use crate::files::{MAX_PDF_BYTES, MAX_TEXT_BYTES, read_pdf, read_text, version_of, write_text};
use crate::managed::ManagedTex;
use crate::ownership::{Owners, Ownership};
use crate::process::{Program, ToolchainSearch};
use crate::qa::QaReply;
use crate::recent::RecentStore;
use crate::recovery::RecoveryStore;
use crate::sandbox;
use crate::scope::Scope;
use crate::session::{Background, EventSink, Session, Task, TaskKind};
use crate::settings::{self, ProjectSettings, SETTINGS_FILE, SettingsUpdate};
use crate::toolchain::{self, Severity};
use crate::trust::TrustStore;
use crate::watch::{Folders, watch};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, RwLock, RwLockReadGuard};
use std::time::{Duration, Instant};

/// What the host tells the core about the project to open.
#[derive(Debug, Clone)]
pub struct CoreConfig {
    pub name: String,
    /// Source files: file and folder commands reach only entries in here.
    pub project_root: PathBuf,
    /// Build output: `file.readPdf` reads only from here. The project folder itself for projects
    /// the user opens; a separate folder for the bundled sample.
    pub output_root: PathBuf,
    /// Takes the place of `pendulum.json`'s `mainFile` (QA's `--main`). `None`: the settings decide.
    pub main_file: Option<String>,
    pub toolchain: ToolchainSearch,
    /// Whether edits are saved by themselves.
    pub autosave: bool,
}

impl CoreConfig {
    /// A project folder the user picked: sources and build output both live in it.
    pub fn for_folder(dir: &Path, toolchain: ToolchainSearch) -> Self {
        let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Project".into());
        let (project_root, output_root) = (dir.to_path_buf(), dir.to_path_buf());
        Self { name, project_root, output_root, main_file: None, toolchain, autosave: true }
    }
}

pub type DiagnosticsSink = Box<dyn Fn(&DiagnosticsReport) + Send + Sync>;
/// Takes the UI's answers about closing the app.
pub type CloseSink = Box<dyn Fn(CloseStep) + Send + Sync>;
pub type QaSink = Box<dyn Fn(QaReply) + Send + Sync>;
/// Shows the native folder picker and returns the chosen folder, or `None` if the user cancels.
pub type FolderPicker = Box<dyn Fn() -> Option<PathBuf> + Send + Sync>;
/// Moves a file or folder, given by absolute path, to the Trash.
pub type TrashFn = Box<dyn Fn(&Path) -> io::Result<()> + Send + Sync>;

struct Project {
    session: Session,
    config: CoreConfig,
    sources: Scope,
    output: Scope,
    /// Empty while another app owns the project. Never filled where nobody keeps track.
    ownership: OnceLock<Ownership>,
}

impl Project {
    fn open(session: Session, config: CoreConfig, owners: Option<&Owners>) -> Result<Self, CoreError> {
        let sources = Scope::new(&config.project_root)?;
        let output = Scope::new(&config.output_root)?;
        let project = Self { session, config, sources, output, ownership: OnceLock::new() };
        project.claim(owners);
        Ok(project)
    }

    /// Own the project, unless another app does. Returns whether this app may change it.
    fn claim(&self, owners: Option<&Owners>) -> bool {
        let Some(owners) = owners else { return true };
        if self.ownership.get().is_none()
            && let Some(ownership) = owners.claim(&self.sources)
        {
            let _ = self.ownership.set(ownership); // fails if it was claimed meanwhile, which is as good
        }
        self.ownership.get().is_some()
    }

    /// The workspace as it is on disk now. Settings are read each time, so a rename or an edit to
    /// `pendulum.json` shows up in the next reply.
    fn info(&self, trust: Option<&TrustStore>, builds: Option<&BuildStore>, read_only: bool) -> WorkspaceInfo {
        let settings = settings::load(&self.sources, self.config.main_file.as_deref());
        let pdf_file = settings.main_file.as_deref().map(pdf_for);
        let built_pdf = builds.zip(settings.main_file.as_deref());
        let built_pdf = built_pdf.and_then(|(builds, main)| builds.project(&self.sources).latest(main));
        WorkspaceInfo {
            session: self.session.id(),
            name: self.config.name.clone(),
            location: self.config.project_root.to_string_lossy().into_owned(),
            main_file: settings.main_file.clone(),
            pdf_file,
            built_pdf,
            settings,
            build_trusted: trust.is_some_and(|store| store.is_trusted(&self.config.project_root)),
            read_only,
            autosave: self.config.autosave,
        }
    }
}

pub struct Core {
    project: RwLock<Project>,
    /// The session the next project opened gets.
    next_session: AtomicU32,
    background: Arc<Background>,
    diagnostics: Option<DiagnosticsSink>,
    qa: Option<QaSink>,
    close: Option<CloseSink>,
    picker: Option<FolderPicker>,
    recent: Option<RecentStore>,
    trust: Option<TrustStore>,
    recovery: Option<RecoveryStore>,
    owners: Option<Owners>,
    builds: Option<Arc<BuildStore>>,
    managed: Option<Arc<ManagedTex>>,
    /// Serializes changes to the project's files. `pendulum.json` is read, changed and written
    /// whole, and a save must not land halfway through a move or trash of the same file: its last
    /// step would bring the file back under its old name.
    changes: Mutex<()>,
    trash: TrashFn,
}

impl Core {
    pub fn new(config: CoreConfig) -> Result<Self, CoreError> {
        let background = Arc::<Background>::default();
        Ok(Self {
            project: RwLock::new(Project::open(Session::new(1, Arc::clone(&background)), config, None)?),
            next_session: AtomicU32::new(2),
            background,
            diagnostics: None,
            qa: None,
            close: None,
            picker: None,
            recent: None,
            trust: None,
            recovery: None,
            owners: None,
            builds: None,
            managed: None,
            changes: Mutex::new(()),
            trash: Box::new(os_trash),
        })
    }

    /// Enable `diagnostics.report`. Only measurement runs install a sink.
    pub fn with_diagnostics(mut self, sink: DiagnosticsSink) -> Self {
        self.diagnostics = Some(sink);
        self
    }

    /// Enable `qa.reply`. Only QA builds, started in QA mode, install a sink.
    pub fn with_qa(mut self, sink: QaSink) -> Self {
        self.qa = Some(sink);
        self
    }

    /// Tell the UI how background work goes. Without a sink, nobody hears.
    pub fn with_events(mut self, sink: EventSink) -> Self {
        self.background = Arc::new(Background::new(sink));
        let project = self.project.get_mut().unwrap_or_else(|e| e.into_inner());
        project.session = Session::new(project.session.id(), Arc::clone(&self.background));
        self
    }

    /// Enable `app.close`. The desktop host closes the app through it.
    pub fn with_close(mut self, sink: CloseSink) -> Self {
        self.close = Some(sink);
        self
    }

    /// Enable `project.choose`. The desktop host installs the native folder picker.
    pub fn with_folder_picker(mut self, picker: FolderPicker) -> Self {
        self.picker = Some(picker);
        self
    }

    /// Remember opened projects in an app data folder, and enable reopening them.
    pub fn with_recent(mut self, store: RecentStore) -> Self {
        self.recent = Some(store);
        self
    }

    /// Remember which projects' build settings the user trusts, and enable changing it.
    pub fn with_trust(mut self, store: TrustStore) -> Self {
        self.trust = Some(store);
        self
    }

    /// Keep unsaved text in an app data folder, and enable recovering it.
    pub fn with_recovery(mut self, store: RecoveryStore) -> Self {
        self.recovery = Some(store);
        self
    }

    /// Keep builds in an app data folder, and enable building.
    pub fn with_builds(mut self, store: BuildStore) -> Self {
        self.builds = Some(Arc::new(store));
        self
    }

    /// Use the TeX Live that the app installs, if the user has it do that, and enable the `tex.*` commands.
    pub fn with_managed_tex(mut self, tex: Arc<ManagedTex>) -> Self {
        self.managed = Some(tex);
        self
    }

    /// Leave a project that another running app has open to that one: it is read-only here. Without
    /// this, every project can be changed.
    pub fn with_owners(mut self, owners: Owners) -> Self {
        let project = self.project.get_mut().unwrap_or_else(|e| e.into_inner());
        project.claim(Some(&owners));
        self.owners = Some(owners);
        self
    }

    /// Replace the operating system's Trash, e.g. in tests.
    pub fn with_trash(mut self, trash: TrashFn) -> Self {
        self.trash = trash;
        self
    }

    /// Switch to another project, or open the same one again, in a new session. Requests already
    /// running finish against the old one first, and later ones from its session are refused. Its
    /// background tasks are cancelled, and send no more events. The UI must reload to pick the new
    /// one up.
    pub fn open_project(&self, config: CoreConfig) -> Result<(), CoreError> {
        let id = self.next_session.fetch_add(1, Ordering::Relaxed);
        let project = Project::open(Session::new(id, Arc::clone(&self.background)), config, self.owners.as_ref())?;
        // The old project's session ends as it is dropped here.
        *self.project.write().unwrap_or_else(|e| e.into_inner()) = project;
        Ok(())
    }

    /// Open the most recent project whose folder still exists. Returns whether one was opened.
    pub fn reopen_recent(&self) -> bool {
        let Some(store) = &self.recent else { return false };
        store.list().into_iter().filter(|p| p.available).any(|p| self.open_folder(Path::new(&p.path)).is_ok())
    }

    /// Open a folder the user chose and put it at the top of the recent list.
    fn open_folder(&self, dir: &Path) -> Result<WorkspaceInfo, CoreError> {
        let toolchain = self.project().config.toolchain.clone();
        let config = CoreConfig::for_folder(dir, toolchain);
        let name = config.name.clone();
        self.open_project(config)?;
        // The project is open now. The recent list is only a shortcut: failing to save it must not
        // report the open as failed.
        if let Some(store) = &self.recent {
            let _ = store.record(dir, &name);
        }
        Ok(self.info(&self.project()))
    }

    fn info(&self, project: &Project) -> WorkspaceInfo {
        project.info(self.trust.as_ref(), self.builds.as_deref(), self.is_read_only(project))
    }

    fn is_read_only(&self, project: &Project) -> bool {
        self.owners.is_some() && project.ownership.get().is_none()
    }

    fn project(&self) -> RwLockReadGuard<'_, Project> {
        // A panic while switching projects can't leave a half-built `Project`: it is swapped whole.
        self.project.read().unwrap_or_else(|e| e.into_inner())
    }

    /// The open project, for a request from `session`. It can't be switched until this is dropped.
    fn project_in(&self, session: Option<SessionId>) -> Result<RwLockReadGuard<'_, Project>, CoreError> {
        let session = session.ok_or_else(|| CoreError::invalid("the request doesn't say which session it is from"))?;
        let project = self.project();
        if project.session.id() != session {
            return Err(CoreError::new(ErrorCode::SessionEnded, "the project was closed, or opened again, since"));
        }
        Ok(project)
    }

    /// The open project's session.
    pub fn session(&self) -> SessionId {
        self.project().session.id()
    }

    /// Background tasks that have not finished, including cancelled ones that are still stopping.
    pub fn running_tasks(&self) -> usize {
        self.background.running()
    }

    /// The app is about to end: cancel the background work, and give it up to `limit` to stop the
    /// programs it runs. Returns whether all of it did.
    pub fn shut_down(&self, limit: Duration) -> bool {
        let end = Instant::now() + limit;
        if let Some(tex) = &self.managed {
            tex.cancel();
        }
        self.project().session.end();
        let idle = self.background.wait_until_idle(limit);
        let left = end.saturating_duration_since(Instant::now());
        self.managed.as_ref().is_none_or(|tex| tex.shut_down(left)) && idle
    }

    /// Validate a JSON request and run it. Requests about the open project need the `session` they
    /// are from; others may leave it out.
    pub fn handle_value(&self, session: Option<SessionId>, value: serde_json::Value) -> Result<Reply, CoreError> {
        self.handle(session, parse_request(value)?)
    }

    pub fn handle(&self, session: Option<SessionId>, request: Request) -> Result<Reply, CoreError> {
        let json = |response| Ok(Reply::Json(response));
        // Owning a project lasts as long as its session, so this still holds when the command runs.
        if request.needs_ownership() && self.is_read_only(&*self.project_in(session)?) {
            return Err(read_only());
        }
        match request {
            Request::WorkspaceOpen => {
                let project = if session.is_some() { self.project_in(session)? } else { self.project() };
                json(Response::Workspace(self.info(&project)))
            }
            Request::FileReadText(args) => {
                let project = self.project_in(session)?;
                // Read through the canonical path, so the text belongs to the file the reply names
                // even if a link is pointed elsewhere meanwhile.
                let path = project.sources.canonical_path(&args.path)?;
                let text = read_text(&project.sources, &path, MAX_TEXT_BYTES)?;
                let version = version_of(text.as_bytes());
                json(Response::Text(TextFile { path, text, version }))
            }
            Request::FileWriteText(file) => {
                let project = self.project_in(session)?;
                let _changing = self.changing();
                let version = write_text(&project.sources, &file.path, &file.text, &file.version, MAX_TEXT_BYTES)?;
                json(Response::Written(WrittenFile { path: file.path, version: Some(version) }))
            }
            Request::FileWriteCopy(copy) => {
                let project = self.project_in(session)?;
                let _changing = self.changing();
                let path = project.sources.create_copy(&copy.path, copy.text.as_bytes())?;
                json(Response::Written(WrittenFile { path, version: Some(version_of(copy.text.as_bytes())) }))
            }
            Request::FileReadPdf(args) => {
                Ok(Reply::Bytes(read_pdf(&self.project_in(session)?.output, &args.path, MAX_PDF_BYTES)?))
            }
            Request::FolderList(args) => {
                let listing = self.project_in(session)?.sources.list(&args.path)?;
                let child =
                    |name: &str| if args.path.is_empty() { name.to_string() } else { format!("{}/{name}", args.path) };
                let entries = listing
                    .entries
                    .into_iter()
                    .map(|(name, kind)| FolderEntry { path: child(&name), name, kind })
                    .collect();
                json(Response::Folder(FolderListing { path: args.path, entries, truncated: listing.truncated }))
            }
            Request::FileCreate(args) => {
                let project = self.project_in(session)?;
                project.sources.create_file(&args.path)?;
                json(Response::Workspace(self.info(&project)))
            }
            Request::FolderCreate(args) => {
                let project = self.project_in(session)?;
                project.sources.create_folder(&args.path)?;
                json(Response::Workspace(self.info(&project)))
            }
            Request::EntryMove(args) => {
                let project = self.project_in(session)?;
                let _changing = self.changing();
                let main = named_main_file(&project.sources);
                project.sources.move_entry(&args.from, &args.to)?;
                follow_main_file(&project.sources, main.as_deref(), &args.from, &args.to);
                json(Response::Workspace(self.info(&project)))
            }
            Request::EntryTrash(args) => {
                let project = self.project_in(session)?;
                let _changing = self.changing();
                project.sources.trash_entry(&args.path, |path| (self.trash)(path))?;
                json(Response::Workspace(self.info(&project)))
            }
            Request::EntryPutBack(args) => {
                let project = self.project_in(session)?;
                let _changing = self.changing();
                let path = project.sources.put_back(&args.id)?;
                json(Response::Written(WrittenFile { path, version: None }))
            }
            Request::RecoveryList => {
                let project = self.project_in(session)?;
                let _changing = self.changing();
                let edits = self.recovery.as_ref().map(|store| store.list(&project.sources)).unwrap_or_default();
                json(Response::Recovery(Recovery { edits, stranded: project.sources.stranded_entries() }))
            }
            Request::RecoveryRead(args) => {
                json(Response::Text(self.recovery_store()?.read(&self.project_in(session)?.sources, &args.id)?))
            }
            Request::RecoveryWrite(write) => {
                self.recovery_store()?.write(&self.project_in(session)?.sources, &write)?;
                json(Response::Ack)
            }
            Request::RecoveryDiscard(args) => {
                self.recovery_store()?.discard(&args.id)?;
                json(Response::Ack)
            }
            Request::ProjectChoose => {
                let picker = self
                    .picker
                    .as_ref()
                    .ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "the folder picker is not available"))?;
                match picker() {
                    Some(dir) => json(Response::Workspace(self.open_folder(&dir)?)),
                    None => json(Response::Cancelled),
                }
            }
            Request::ProjectRecent => {
                json(Response::RecentProjects(self.recent.as_ref().map(|s| s.list()).unwrap_or_default()))
            }
            Request::ProjectOpenRecent(args) => {
                let store = self.recent_store()?;
                if !store.contains(&args.path) {
                    return Err(CoreError::path("that folder is not in the recent projects list"));
                }
                if !Path::new(&args.path).is_dir() {
                    return Err(CoreError::new(ErrorCode::NotFound, "the project folder no longer exists"));
                }
                json(Response::Workspace(self.open_folder(Path::new(&args.path))?))
            }
            Request::ProjectClaim => {
                let project = self.project_in(session)?;
                if !project.claim(self.owners.as_ref()) {
                    return Err(read_only());
                }
                json(Response::Workspace(self.info(&project)))
            }
            Request::ProjectForgetRecent(args) => {
                let store = self.recent_store()?;
                store.forget(&args.path)?;
                json(Response::RecentProjects(store.list()))
            }
            Request::ProjectUpdateSettings(update) => {
                let project = self.project_in(session)?;
                let _changing = self.changing();
                settings::update(&project.sources, &update)?;
                json(Response::Workspace(self.info(&project)))
            }
            Request::ProjectSetBuildTrust(args) => {
                let store = self
                    .trust
                    .as_ref()
                    .ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "build trust can't be changed here"))?;
                let project = self.project_in(session)?;
                store.set(&project.config.project_root, args.trusted)?;
                if !args.trusted {
                    project.session.cancel(TaskKind::Build); // it may be running the project's own programs
                }
                json(Response::Workspace(self.info(&project)))
            }
            Request::ProjectWatch(args) => {
                let project = self.project_in(session)?;
                let app_data = self.recent.as_ref().map(RecentStore::dir).or(self.trust.as_ref().map(TrustStore::dir));
                let folders = Folders::new(project.sources.root(), app_data);
                let work = move |task: &Task| {
                    watch(&folders, task.cancel_token(), |changes| task.send(ProjectEvent::FilesChanged(changes)));
                    Ok(ProjectEvent::FilesChanged(ProjectChanges::default())) // cancelled, so nobody hears this
                };
                project.session.start(TaskKind::Watch, args.task, work)?;
                json(Response::Ack)
            }
            Request::ToolchainDetect(args) => {
                let project = self.project_in(session)?;
                let settings = settings::load(&project.sources, project.config.main_file.as_deref());
                let search = project.config.toolchain.clone();
                let (builds, managed) = (self.builds.clone(), self.managed.clone());
                let work = move |task: &Task| {
                    Ok(detect_toolchain(task, search, &settings, builds.as_deref(), managed.as_deref()))
                };
                project.session.start(TaskKind::Toolchain, args.task, work)?;
                json(Response::Ack)
            }
            Request::BuildStart(args) => {
                let project = self.project_in(session)?;
                let request = BuildRequest {
                    store: Arc::clone(self.build_store()?),
                    ownership: project.ownership.get().cloned(),
                    project: project.sources.root().to_path_buf(),
                    main_file: project.config.main_file.clone(),
                    trust: self.trust.clone(),
                    trigger: args.trigger,
                    toolchain: project.config.toolchain.clone(),
                    managed: self.managed.clone(),
                };
                // Again when it is its turn; this one leaves a build that is running alone.
                if args.trigger == BuildTrigger::Automatic
                    && !self.trust.as_ref().is_some_and(|trust| trust.is_trusted(&project.config.project_root))
                {
                    return Err(needs_trust());
                }
                project.session.start(TaskKind::Build, args.task, move |task: &Task| request.run(task))?;
                json(Response::Ack)
            }
            Request::BuildCancel(args) => {
                self.project_in(session)?.session.cancel_task(TaskKind::Build, args.task);
                json(Response::Ack)
            }
            Request::BuildReadPdf(pdf) => {
                let project = self.project_in(session)?;
                Ok(Reply::Bytes(self.build_store()?.project(&project.sources).read_pdf(pdf.build)?))
            }
            Request::BuildReadLog(args) => {
                let project = self.project_in(session)?;
                json(Response::BuildLog(self.build_store()?.project(&project.sources).read_log(args.log, args.offset)?))
            }
            Request::TexStatus => json(Response::ManagedTex(Box::new(self.managed_tex()?.status()))),
            Request::TexInstall => self.change_tex(ManagedTex::install),
            Request::TexFindPackages(args) => {
                json(Response::TexPackages(self.managed_tex()?.find_packages(&args.files)?))
            }
            Request::TexAddPackages(args) => self.change_tex(|tex| tex.add_packages(args.packages)),
            Request::TexCancel => self.change_tex(|tex| {
                tex.cancel();
                Ok(())
            }),
            Request::TexRemove => self.change_tex(ManagedTex::remove),
            Request::AppClose(args) => {
                let sink = self
                    .close
                    .as_ref()
                    .ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "closing is not available"))?;
                sink(args.step);
                json(Response::Ack)
            }
            Request::DiagnosticsReport(report) => {
                let sink = self
                    .diagnostics
                    .as_ref()
                    .ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "diagnostics are disabled"))?;
                sink(&report);
                json(Response::Ack)
            }
            Request::QaReply(reply) => {
                let sink = self.qa.as_ref().ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "QA mode is off"))?;
                sink(*reply);
                json(Response::Ack)
            }
        }
    }

    fn changing(&self) -> MutexGuard<'_, ()> {
        self.changes.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn build_store(&self) -> Result<&Arc<BuildStore>, CoreError> {
        self.builds.as_ref().ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "builds are not available"))
    }

    fn managed_tex(&self) -> Result<&Arc<ManagedTex>, CoreError> {
        self.managed.as_ref().ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "installing LaTeX is not available"))
    }

    /// Do something with the app's own TeX Live, and say how it is then.
    fn change_tex(&self, change: impl FnOnce(&Arc<ManagedTex>) -> Result<(), CoreError>) -> Result<Reply, CoreError> {
        let tex = self.managed_tex()?;
        change(tex)?;
        Ok(Reply::Json(Response::ManagedTex(Box::new(tex.status()))))
    }

    fn recovery_store(&self) -> Result<&RecoveryStore, CoreError> {
        self.recovery.as_ref().ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "recovery is not available"))
    }

    fn recent_store(&self) -> Result<&RecentStore, CoreError> {
        self.recent.as_ref().ok_or_else(|| CoreError::new(ErrorCode::Forbidden, "recent projects are not available"))
    }
}

fn read_only() -> CoreError {
    CoreError::new(ErrorCode::ReadOnly, "the project is open in another Pendulum window, which can change it")
}

/// What `toolchain.detect` does in the background.
fn detect_toolchain(
    task: &Task,
    mut search: ToolchainSearch,
    settings: &ProjectSettings,
    builds: Option<&BuildStore>,
    managed: Option<&ManagedTex>,
) -> ProjectEvent {
    search.cancel = task.cancel_token().clone();
    // One that can't be used now is reported as it is found.
    let used = managed.map(|managed| (managed.use_in(&search), managed));
    let _tex_stays = used.map(|(used, managed)| match used {
        Ok((found, stays)) => {
            search = found;
            Some(stays)
        }
        Err(_) => {
            search = managed.search(&search);
            None
        }
    });
    let found = toolchain::detect_with(&search, &|checked, total| {
        task.send(ProjectEvent::ToolchainProgress(ToolchainProgress { checked, total }));
    });
    let isolation = found.isolate(&search);
    // What a cancelled search found out is only half of it.
    if let Some(builds) = builds.filter(|_| !search.cancel.is_cancelled()) {
        builds.found(&found, &search, isolation.as_ref().ok().and_then(Option::as_ref));
    }
    let mut status = found.status(settings, &isolation.map(drop));
    if let Some(managed) = managed {
        status.managed = found.path(Program::Latexmk).is_some_and(|latexmk| managed.has(latexmk));
        let blocked = status.issues.iter().any(|issue| issue.severity == Severity::Error);
        // Not where no build could run, whatever TeX there is.
        status.managed_helps = blocked
            && !status.managed
            && managed.is_available()
            && (status.isolated || sandbox::check_until(search.cancel.flag()).is_ok());
    }
    ProjectEvent::ToolchainDetected(status)
}

/// The main file, at its real location, if `pendulum.json` names it (rather than it being the
/// default `main.tex` or the only top-level `.tex` file).
fn named_main_file(sources: &Scope) -> Option<String> {
    let main = settings::load(sources, None).main_file?;
    let named = read_text(sources, SETTINGS_FILE, 64 * 1024)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())?
        .get("mainFile")?
        .as_str()
        .and_then(|named| sources.physical_path(named))?;
    (named == main).then_some(main)
}

/// When the main file named in `pendulum.json` moves (itself or a folder above it), point the
/// setting at its new path. `main` is where it really was before the move (see
/// [`named_main_file`]), so a setting that named it through a linked folder follows it too. Best
/// effort: if the file can't be updated, the next reply reports the stale setting as an issue.
fn follow_main_file(sources: &Scope, main: Option<&str>, from: &str, to: &str) {
    let Some(main) = main else { return };
    let moved = if main == from {
        to.to_string()
    } else if let Some(rest) = main.strip_prefix(from).and_then(|r| r.strip_prefix('/')) {
        format!("{to}/{rest}")
    } else {
        return;
    };
    let _ = settings::update(sources, &SettingsUpdate { main_file: Some(moved), ..Default::default() });
}

/// The operating system's Trash. On macOS this asks NSFileManager directly rather than Finder,
/// which would need permission to automate Finder.
fn os_trash(path: &Path) -> io::Result<()> {
    #[allow(unused_mut)]
    let mut context = trash::TrashContext::default();
    #[cfg(target_os = "macos")]
    {
        use trash::macos::{DeleteMethod, TrashContextExtMacos};
        context.set_delete_method(DeleteMethod::NsFileManager);
    }
    context.delete(path).map_err(|e| io::Error::other(e.to_string()))
}
