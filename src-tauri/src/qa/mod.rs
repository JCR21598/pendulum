//! QA mode: lets automated checks drive the real app (`npm run qa`, see `scripts/qa/qa.mjs`).
//!
//! Compiled only with the `qa` Cargo feature, which release builds never enable. Even in a QA
//! build, QA mode starts only when the launcher sets `PENDULUM_QA_RUN_DIR`; otherwise the app runs
//! as usual.
//!
//! The launcher talks to the app over a localhost TCP connection, one JSON line per request and one
//! per reply, authenticated with a per-run token. Commands that read or change what the UI shows
//! are forwarded to the web view ([`Bridge`]), which answers with a `qa.reply` core request.

#[cfg(target_os = "macos")]
mod macos;

use pendulum_core::dispatch::{Core, CoreConfig, QaSink};
use pendulum_core::error::CoreError;
use pendulum_core::process::ToolchainSearch;
use pendulum_core::qa::{
    QaCompileArgs, QaEditArgs, QaLineArgs, QaPointArgs, QaPreviewArgs, QaRecoverArgs, QaReply, QaSaveArgs, QaState,
    QaStateArgs, QaUiCommand,
};
use pendulum_core::sandbox::Limits;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{RecvTimeoutError, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder, Wry};

/// How long a UI command may take before it is reported as stuck.
const UI_TIMEOUT: Duration = Duration::from_secs(20);
/// Opening a project reloads the workspace, including the PDF's first page.
const OPEN_TIMEOUT: Duration = Duration::from_secs(90);
/// How much longer than a build may take the app gets to save files before it, and show the PDF after it.
const COMPILE_MARGIN: Duration = Duration::from_secs(60);
/// The main window's width, as `lib.rs` builds it.
const WIDTH: f64 = 1280.0;
/// Largest request line accepted from a client: an edit can carry a long line of text.
const MAX_REQUEST_BYTES: u64 = 1024 * 1024;

/// How the QA window shows. See `docs/qa/` for the macOS evidence behind the default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowMode {
    /// macOS: a borderless, fully transparent window that ignores clicks, floats on every Space and
    /// overlaps the main display by one point (a window on no display stops drawing), out of the
    /// Dock and the app switcher, never focused. Elsewhere this falls back to `Visible`.
    Invisible,
    /// On screen, on top and labelled with the title. Never focused; closes itself when idle like
    /// every QA window.
    Visible,
    /// Entirely off-screen. On macOS a window on no display never draws, so this exists to check
    /// that paused rendering is reported (`npm run test:qa`), not for real runs.
    Offscreen,
}

/// QA mode's settings, from the environment the launcher sets.
#[derive(Debug, Clone)]
pub struct QaSettings {
    /// This run's throwaway folder: app data, the control file and any project copies.
    pub run_dir: PathBuf,
    token: String,
    pub branch: String,
    pub window: WindowMode,
    /// The app exits after this long without a QA command.
    pub idle: Duration,
    /// How long a build may take, if not as long as usual.
    pub build_limit: Option<Duration>,
    /// The project to open first, if not the bundled sample.
    pub project: Option<PathBuf>,
}

impl QaSettings {
    /// `None` unless the launcher asked for QA mode.
    pub fn from_env() -> Result<Option<Self>, String> {
        Self::from_vars(|name| std::env::var(name).ok())
    }

    fn from_vars(var: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, String> {
        let Some(run_dir) = var("PENDULUM_QA_RUN_DIR").filter(|v| !v.is_empty()) else { return Ok(None) };
        let run_dir = PathBuf::from(run_dir);
        if !run_dir.is_absolute() || !run_dir.is_dir() {
            return Err("PENDULUM_QA_RUN_DIR must be an existing absolute folder".into());
        }
        let token = var("PENDULUM_QA_TOKEN").unwrap_or_default();
        if token.len() < 32 {
            return Err("PENDULUM_QA_TOKEN must be at least 32 characters".into());
        }
        let window = match var("PENDULUM_QA_WINDOW").as_deref() {
            None | Some("" | "invisible") if cfg!(target_os = "macos") => WindowMode::Invisible,
            None | Some("" | "invisible" | "visible") => WindowMode::Visible,
            Some("offscreen") => WindowMode::Offscreen,
            Some(other) => {
                return Err(format!("unknown PENDULUM_QA_WINDOW {other:?}: use invisible, visible or offscreen"));
            }
        };
        let idle = match var("PENDULUM_QA_IDLE_SECS") {
            None => Duration::from_secs(30 * 60),
            Some(secs) => Duration::from_secs(secs.parse().map_err(|_| "PENDULUM_QA_IDLE_SECS must be a number")?),
        };
        let build_limit = match var("PENDULUM_QA_BUILD_LIMIT_SECS").filter(|secs| !secs.is_empty()) {
            None => None,
            Some(secs) => {
                let secs = secs.parse().map_err(|_| "PENDULUM_QA_BUILD_LIMIT_SECS must be a number")?;
                Some(Duration::from_secs(secs))
            }
        };
        let branch = var("PENDULUM_QA_BRANCH").filter(|b| !b.is_empty()).unwrap_or_else(|| "unknown branch".into());
        let project = var("PENDULUM_QA_PROJECT").filter(|p| !p.is_empty()).map(PathBuf::from);
        Ok(Some(Self { run_dir, token, branch, window, idle, build_limit, project }))
    }

    pub fn build_limits(&self) -> Limits {
        let usual = Limits::default();
        Limits { time: self.build_limit.unwrap_or(usual.time), ..usual }
    }

    /// The window title: "QA" and the branch, so parallel runs from different checkouts can be told apart.
    pub fn title(&self) -> String {
        format!("Pendulum QA · {}", self.branch)
    }

    /// Throwaway app data for this run, never the user's.
    pub fn app_data_dir(&self) -> PathBuf {
        self.run_dir.join("app-data")
    }

    /// Apply QA mode to the main window: title, throwaway web data, placement and no focus.
    pub fn configure_window<'a>(
        &self,
        window: WebviewWindowBuilder<'a, Wry, tauri::App>,
    ) -> WebviewWindowBuilder<'a, Wry, tauri::App> {
        let mut window = window
            .title(self.title())
            .initialization_script("window.__PENDULUM_QA__ = true;")
            // A non-persistent web data store: storage and caches never reach the user's profile.
            .incognito(true)
            .focused(false)
            .background_throttling(tauri::utils::config::BackgroundThrottlingPolicy::Disabled);
        #[cfg(not(target_os = "macos"))]
        {
            // WebView2 and WebKitGTK keep some data even for private sessions; keep it in the run folder.
            // Apps sharing app data must name that folder by the same path, as installed ones do:
            // WebView2 refuses a second app that reaches it through a link.
            let app_data = self.app_data_dir();
            window = window.data_directory(std::fs::read_link(&app_data).unwrap_or(app_data).join("webview"));
        }
        window = match self.window {
            // Borderless, because macOS keeps a titled window's title bar on screen. One point of
            // the window overlaps the main display: windows on no display stop drawing.
            WindowMode::Invisible => window
                .position(1.0 - WIDTH, 100.0)
                .decorations(false)
                .skip_taskbar(true)
                .always_on_top(true)
                .visible_on_all_workspaces(true),
            WindowMode::Visible => window.position(24.0, 48.0).always_on_top(true).visible_on_all_workspaces(true),
            WindowMode::Offscreen => window.position(-20_000.0, -20_000.0).decorations(false).skip_taskbar(true),
        };
        window
    }
}

/// A project folder to open: either the sample's layout (`project/` and `output/` folders), or a
/// plain folder whose PDF is built next to its sources, as `latexmk` does by default.
pub fn project_config(dir: &Path, main_file: Option<&str>) -> Result<CoreConfig, QaError> {
    if !dir.is_absolute() || !dir.is_dir() {
        return Err(QaError::new("notFound", "the project folder must be an existing absolute path"));
    }
    let (project_root, output_root) = if dir.join("project").is_dir() && dir.join("output").is_dir() {
        (dir.join("project"), dir.join("output"))
    } else {
        (dir.to_path_buf(), dir.to_path_buf())
    };
    if main_file.is_some_and(|main| !main.ends_with(".tex")) {
        return Err(QaError::new("invalidRequest", "the main file must be a .tex file"));
    }
    let name = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Project".into());
    Ok(CoreConfig {
        name,
        project_root,
        output_root,
        main_file: main_file.map(str::to_string),
        toolchain: ToolchainSearch::from_environment(),
        autosave: true,
    })
}

/// An error reply to a QA client: a core error code, or one of QA mode's own (`timeout`,
/// `notRendering`, `unauthorized`, `unsupported`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct QaError {
    pub code: String,
    pub message: String,
}

impl QaError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self { code: code.into(), message: message.into() }
    }
}

impl From<CoreError> for QaError {
    fn from(error: CoreError) -> Self {
        let code = serde_json::to_value(error.code).ok().and_then(|v| v.as_str().map(String::from));
        Self { code: code.unwrap_or_else(|| "io".into()), message: error.message }
    }
}

fn paused(waited: Duration) -> QaError {
    QaError::new(
        "timeout",
        format!(
            "the app did not answer within {} s. Its web view is probably paused: web views stop running \
             in windows that are hidden or fully covered, and while the screen is locked or asleep",
            waited.as_secs()
        ),
    )
}

/// Matches UI commands to the `qa.reply` answers that come back through the core.
#[derive(Default)]
pub struct Bridge {
    next_id: AtomicU32,
    pending: Mutex<HashMap<u32, Pending>>,
}

struct Pending {
    reply: SyncSender<QaReply>,
    /// Whether the command changes the workspace (edit, save, reload), so it must finish before the
    /// project is switched.
    changes: bool,
}

impl Bridge {
    /// The core's sink for `qa.reply` requests.
    pub fn sink(self: &Arc<Self>) -> QaSink {
        let bridge = Arc::clone(self);
        Box::new(move |reply| bridge.deliver(reply))
    }

    fn deliver(&self, reply: QaReply) {
        let waiting = self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&reply.id);
        if let Some(pending) = waiting {
            let _ = pending.reply.send(reply); // nobody listens any more if the command timed out
        }
    }

    /// Whether an edit, save or reload is still running in the window. One that timed out stays
    /// here until the UI answers it, since the UI may still be writing files.
    pub fn busy(&self) -> bool {
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).values().any(|pending| pending.changes)
    }

    /// Send a command with `send` (which hands the script to the web view) and wait for its reply.
    pub fn ask(
        &self,
        command: &QaUiCommand,
        timeout: Duration,
        send: impl FnOnce(String) -> Result<(), String>,
    ) -> Result<QaState, QaError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        let (sender, receiver) = sync_channel(1);
        // What a build saves first carries its session, so the core refuses it once that is over.
        let changes = matches!(
            command,
            QaUiCommand::Edit(_) | QaUiCommand::Save(_) | QaUiCommand::Recover(_) | QaUiCommand::Reload
        );
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).insert(id, Pending { reply: sender, changes });
        let forget = || self.pending.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
        let json = serde_json::to_string(command).map_err(|e| QaError::new("io", e.to_string()))?;
        // Queue the command for the bridge in `src/qa/bridge.ts`; it may not have loaded yet.
        let script = format!(
            "(window.__PENDULUM_QA_QUEUE__ = window.__PENDULUM_QA_QUEUE__ || []).push([{id}, {json}]);\
             window.__PENDULUM_QA_DRAIN__ && window.__PENDULUM_QA_DRAIN__();"
        );
        if let Err(message) = send(script) {
            forget();
            return Err(QaError::new("io", message));
        }
        match receiver.recv_timeout(timeout) {
            Ok(QaReply { state: Some(state), .. }) => Ok(state),
            Ok(QaReply { error: Some(error), .. }) => Err(error.into()),
            Ok(_) => Err(QaError::new("io", "the UI sent an empty reply")),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => {
                if !changes {
                    forget();
                }
                Err(paused(timeout))
            }
        }
    }
}

/// Wait for the commands before this one to finish, so a project switch never lands in the middle of
/// an edit or save. `ping` and `stop` don't wait, so a stuck app can still be inspected and stopped.
/// Nor do the commands about compiling: one can wait for minutes, and others are what cancels it or takes
/// its place.
fn take_turn<'a>(turns: &'a Mutex<()>, command: &QaCommand) -> Option<MutexGuard<'a, ()>> {
    match command {
        QaCommand::Ping | QaCommand::Stop | QaCommand::Compile(_) | QaCommand::CancelCompile => None,
        _ => Some(turns.lock().unwrap_or_else(|e| e.into_inner())),
    }
}

/// Refuse to switch projects while an edit, save or reload may still be writing to the current one.
fn ensure_settled(bridge: &Bridge) -> Result<(), QaError> {
    if bridge.busy() {
        return Err(QaError::new(
            "busy",
            "an earlier edit, save or reload has not finished in the window, so the project can't be switched yet. \
             Try again, or restart with `npm run qa:stop` and `npm run qa`",
        ));
    }
    Ok(())
}

/// Split a request line into the per-run token and the command it carries.
fn parse_request(line: &str) -> Result<(String, QaCommand), QaError> {
    let invalid = |e: String| QaError::new("invalidRequest", format!("not a QA command: {e}"));
    let mut value: serde_json::Value = serde_json::from_str(line).map_err(|e| invalid(e.to_string()))?;
    let token = value
        .as_object_mut()
        .and_then(|request| request.remove("token"))
        .and_then(|token| token.as_str().map(String::from))
        .ok_or_else(|| invalid("no token".into()))?;
    let command = serde_json::from_value(value).map_err(|e| invalid(e.to_string()))?;
    Ok((token, command))
}

/// What a QA client can ask for. Serialized as `{ "command": "<name>", "args": { ... } }`.
#[derive(Debug, Deserialize)]
#[serde(tag = "command", content = "args", rename_all = "camelCase", deny_unknown_fields)]
enum QaCommand {
    /// Who is running: pid, branch, window mode and folders.
    Ping,
    State(QaStateArgs),
    Edit(QaEditArgs),
    Save(QaSaveArgs),
    /// Settle something the recovery dialog offers.
    Recover(QaRecoverArgs),
    Compile(QaCompileArgs),
    CancelCompile,
    ShowInPdf(QaLineArgs),
    ShowInSource(QaPointArgs),
    Preview(QaPreviewArgs),
    /// Switch to another project folder and wait until it is on screen.
    Open(OpenArgs),
    /// Save a PNG of the web view.
    Screenshot(ScreenshotArgs),
    /// Close the app the way the user would, so it asks about unsaved changes first. Replies
    /// before anything comes of it.
    Close(CloseArgs),
    /// Quit the app, dropping unsaved changes.
    Stop,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct CloseArgs {
    via: CloseVia,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
enum CloseVia {
    /// The window's close button.
    Window,
    /// The application's Quit command (macOS).
    Quit,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenArgs {
    /// Absolute path of the project folder.
    dir: String,
    /// The main source file, relative to the project folder. If omitted, the project's settings
    /// decide (`pendulum.json`, else `main.tex` or the only top-level `.tex` file).
    main: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ScreenshotArgs {
    /// Absolute path of the PNG to write.
    path: String,
}

struct Server {
    app: AppHandle<Wry>,
    settings: QaSettings,
    bridge: Arc<Bridge>,
    started: Instant,
    /// Seconds since `started` at the last command, for the idle timeout.
    last_command: AtomicU64,
    /// Runs one command at a time, so a project switch never lands in the middle of an edit or save.
    one_at_a_time: Mutex<()>,
}

/// Start QA mode once the main window exists: the control server, the control file the launcher
/// waits for, and the idle timeout.
pub fn start(app: &AppHandle<Wry>, settings: QaSettings, bridge: Arc<Bridge>) -> Result<(), String> {
    std::fs::create_dir_all(settings.app_data_dir()).map_err(|e| format!("app data folder: {e}"))?;
    #[cfg(target_os = "macos")]
    if settings.window == WindowMode::Invisible
        && let Some(window) = app.get_webview_window("main")
    {
        macos::make_invisible(&window).map_err(|e| e.message)?;
    }

    let listener = TcpListener::bind(("127.0.0.1", 0)).map_err(|e| format!("control port: {e}"))?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    write_control_file(&settings.run_dir, port)?;

    let server = Arc::new(Server {
        app: app.clone(),
        settings,
        bridge,
        started: Instant::now(),
        last_command: AtomicU64::new(0),
        one_at_a_time: Mutex::new(()),
    });
    let idle = Arc::clone(&server);
    std::thread::spawn(move || idle.exit_when_idle());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let server = Arc::clone(&server);
            std::thread::spawn(move || server.serve(stream));
        }
    });
    Ok(())
}

/// `control.json` tells the launcher the pid and port. Written whole, then renamed into place, so
/// a reader never sees half of it.
fn write_control_file(run_dir: &Path, port: u16) -> Result<(), String> {
    let control = serde_json::json!({ "pid": std::process::id(), "port": port });
    let temp = run_dir.join("control.json.tmp");
    std::fs::write(&temp, control.to_string()).map_err(|e| format!("control file: {e}"))?;
    std::fs::rename(&temp, run_dir.join("control.json")).map_err(|e| format!("control file: {e}"))
}

impl Server {
    fn exit_when_idle(&self) {
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let idle =
                self.started.elapsed().saturating_sub(Duration::from_secs(self.last_command.load(Ordering::Relaxed)));
            if idle >= self.settings.idle {
                eprintln!("pendulum QA: no commands for {} s, exiting", self.settings.idle.as_secs());
                self.app.exit(0);
                return;
            }
        }
    }

    fn serve(&self, stream: TcpStream) {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        let Ok(mut writer) = stream.try_clone() else { return };
        let mut line = String::new();
        let read = BufReader::new(stream.take(MAX_REQUEST_BYTES)).read_line(&mut line);
        let mut stop = false;
        let reply = match read {
            Err(e) => Err(QaError::new("invalidRequest", format!("request could not be read: {e}"))),
            Ok(_) => self.handle(&line, &mut stop),
        };
        let body = match reply {
            Ok(result) => serde_json::json!({ "ok": true, "result": result }),
            Err(error) => serde_json::json!({ "ok": false, "error": error }),
        };
        let _ = writeln!(writer, "{body}");
        let _ = writer.flush();
        if stop {
            self.app.exit(0);
        }
    }

    fn handle(&self, line: &str, stop: &mut bool) -> Result<serde_json::Value, QaError> {
        let (token, command) = parse_request(line)?;
        if !constant_time_eq(token.as_bytes(), self.settings.token.as_bytes()) {
            return Err(QaError::new("unauthorized", "wrong token: this is not your QA run"));
        }
        self.last_command.store(self.started.elapsed().as_secs(), Ordering::Relaxed);
        let _turn = take_turn(&self.one_at_a_time, &command);
        let json = |value: QaState| serde_json::to_value(value).map_err(|e| QaError::new("io", e.to_string()));
        match command {
            QaCommand::Ping => Ok(serde_json::json!({
                "pid": std::process::id(),
                "branch": self.settings.branch,
                "title": self.settings.title(),
                "window": self.settings.window,
                "runDir": self.settings.run_dir,
                "appDataDir": self.settings.app_data_dir(),
            })),
            QaCommand::State(args) => json(self.ask(&QaUiCommand::State(args), UI_TIMEOUT)?),
            QaCommand::Edit(args) => json(self.ask(&QaUiCommand::Edit(args), UI_TIMEOUT)?),
            QaCommand::Save(args) => json(self.ask(&QaUiCommand::Save(args), UI_TIMEOUT)?),
            QaCommand::Recover(args) => json(self.ask(&QaUiCommand::Recover(args), UI_TIMEOUT)?),
            QaCommand::Compile(args) => {
                let timeout = if args.wait { self.settings.build_limits().time + COMPILE_MARGIN } else { UI_TIMEOUT };
                json(self.ask(&QaUiCommand::Compile(args), timeout)?)
            }
            QaCommand::CancelCompile => json(self.ask(&QaUiCommand::CancelCompile, UI_TIMEOUT)?),
            QaCommand::ShowInPdf(args) => json(self.ask(&QaUiCommand::ShowInPdf(args), UI_TIMEOUT)?),
            QaCommand::ShowInSource(args) => json(self.ask(&QaUiCommand::ShowInSource(args), UI_TIMEOUT)?),
            QaCommand::Preview(args) => json(self.ask(&QaUiCommand::Preview(args), UI_TIMEOUT)?),
            QaCommand::Open(args) => {
                let config = project_config(Path::new(&args.dir), args.main.as_deref())?;
                ensure_settled(&self.bridge)?;
                self.app.state::<Arc<Core>>().open_project(config)?;
                json(self.ask(&QaUiCommand::Reload, OPEN_TIMEOUT)?)
            }
            QaCommand::Screenshot(args) => self.screenshot(Path::new(&args.path)),
            QaCommand::Close(args) => {
                match args.via {
                    CloseVia::Window => self.window()?.close().map_err(|e| QaError::new("io", e.to_string()))?,
                    #[cfg(target_os = "macos")]
                    CloseVia::Quit => {
                        self.app.run_on_main_thread(macos::quit).map_err(|e| QaError::new("io", e.to_string()))?
                    }
                    #[cfg(not(target_os = "macos"))]
                    CloseVia::Quit => return Err(QaError::new("unsupported", "only macOS has a Quit command")),
                }
                Ok(serde_json::json!({ "asked": true }))
            }
            QaCommand::Stop => {
                *stop = true;
                Ok(serde_json::json!({ "stopping": std::process::id() }))
            }
        }
    }

    fn window(&self) -> Result<WebviewWindow<Wry>, QaError> {
        self.app.get_webview_window("main").ok_or_else(|| QaError::new("io", "the main window is gone"))
    }

    fn ask(&self, command: &QaUiCommand, timeout: Duration) -> Result<QaState, QaError> {
        let window = self.window()?;
        self.bridge.ask(command, timeout, |script| window.eval(script).map_err(|e| e.to_string()))
    }

    fn screenshot(&self, path: &Path) -> Result<serde_json::Value, QaError> {
        if !path.is_absolute() || path.extension().is_none_or(|e| e != "png") {
            return Err(QaError::new("invalidRequest", "the screenshot path must be an absolute .png path"));
        }
        // A paused web view would give a stale picture or none: say so instead.
        let state = self.ask(&QaUiCommand::State(QaStateArgs { text: false }), UI_TIMEOUT)?;
        if !state.window.rendering {
            return Err(QaError::new(
                "notRendering",
                "the web view is not drawing (hidden or covered window, or a locked screen), so a screenshot would be stale",
            ));
        }
        let png = self.capture()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| QaError::new("io", format!("screenshot folder: {e}")))?;
        }
        std::fs::write(path, &png.bytes).map_err(|e| QaError::new("io", format!("screenshot: {e}")))?;
        Ok(serde_json::json!({ "path": path, "width": png.width, "height": png.height }))
    }

    #[cfg(target_os = "macos")]
    fn capture(&self) -> Result<Png, QaError> {
        macos::snapshot(&self.window()?, UI_TIMEOUT)
    }

    #[cfg(not(target_os = "macos"))]
    fn capture(&self) -> Result<Png, QaError> {
        Err(QaError::new("unsupported", "screenshots are only implemented on macOS so far"))
    }
}

/// A PNG image and its size in pixels.
pub struct Png {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use pendulum_core::contract::Recovery;
    use pendulum_core::qa::{QaCompile, QaCompileStatus, QaPdf, QaPdfStatus, QaToolchain, QaToolchainStatus, QaWindow};

    fn state() -> QaState {
        QaState {
            ready: true,
            workspace: None,
            error: None,
            active_file: None,
            active_line: None,
            open_files: vec![],
            unsaved_changes: false,
            recovery: Recovery { edits: vec![], stranded: vec![] },
            toolchain: QaToolchain { status: QaToolchainStatus::Checking },
            compile: QaCompile { status: QaCompileStatus::NotCompiled, message: None },
            diagnostics: vec![],
            pdf: QaPdf {
                status: QaPdfStatus::Loading,
                build: None,
                file: None,
                pages: 0,
                current_page: 0,
                zoom: 0.0,
                mark: None,
                shown: None,
                message: None,
            },
            window: QaWindow { visible: true, rendering: true },
        }
    }

    fn id_in(script: &str) -> u32 {
        let start = script.find(".push([").unwrap() + ".push([".len();
        script[start..].split(',').next().unwrap().parse().unwrap()
    }

    #[test]
    fn a_reply_with_the_command_id_answers_it() {
        let bridge = Arc::new(Bridge::default());
        let sink = bridge.sink();
        let command = QaUiCommand::State(QaStateArgs { text: false });
        let answer = bridge.ask(&command, Duration::from_secs(5), |script| {
            assert!(script.contains(r#"{"command":"state","args":{"text":false}}"#), "{script}");
            let id = id_in(&script);
            std::thread::spawn(move || {
                sink(QaReply { id: id + 1, state: Some(state()), error: None }); // someone else's reply
                sink(QaReply { id, state: Some(state()), error: None });
            });
            Ok(())
        });
        assert!(answer.unwrap().ready);
    }

    #[test]
    fn errors_from_the_ui_keep_their_code() {
        let bridge = Arc::new(Bridge::default());
        let sink = bridge.sink();
        let command = QaUiCommand::Save(QaSaveArgs { path: Some("x.tex".into()) });
        let error = bridge
            .ask(&command, Duration::from_secs(5), |script| {
                let id = id_in(&script);
                let error = CoreError::new(pendulum_core::error::ErrorCode::PathRejected, "x.tex is outside");
                sink(QaReply { id, state: None, error: Some(error) });
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error, QaError::new("pathRejected", "x.tex is outside"));
    }

    #[test]
    fn a_paused_web_view_is_reported_as_a_timeout_not_a_hang() {
        let bridge = Arc::new(Bridge::default());
        let command = QaUiCommand::State(QaStateArgs { text: false });
        let started = Instant::now();
        let error = bridge.ask(&command, Duration::from_millis(100), |_| Ok(())).unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(error.code, "timeout");
        assert!(error.message.contains("hidden or fully covered"), "{}", error.message);
        assert!(bridge.pending.lock().unwrap().is_empty(), "the late reply has nowhere to go");
        assert!(ensure_settled(&bridge).is_ok(), "a slow state read doesn't block switching projects");
    }

    #[test]
    fn the_project_is_not_switched_while_a_save_may_still_be_writing() {
        let bridge = Arc::new(Bridge::default());
        let sink = bridge.sink();
        let mut sent = None;
        let save = QaUiCommand::Save(QaSaveArgs { path: None });
        let error = bridge
            .ask(&save, Duration::from_millis(100), |script| {
                sent = Some(id_in(&script));
                Ok(())
            })
            .unwrap_err();
        assert_eq!(error.code, "timeout");
        assert_eq!(ensure_settled(&bridge).unwrap_err().code, "busy");

        sink(QaReply { id: sent.unwrap(), state: Some(state()), error: None }); // the save finishes late
        assert!(ensure_settled(&bridge).is_ok());
    }

    #[test]
    fn an_open_waits_for_the_save_before_it() {
        let turns = Mutex::new(());
        let command = |line: &str| parse_request(line).unwrap().1;
        let save = take_turn(&turns, &command(r#"{"token":"t","command":"save","args":{"path":null}}"#));
        assert!(save.is_some());
        assert!(turns.try_lock().is_err(), "an open would wait here");
        for free in [
            r#"{"token":"t","command":"ping"}"#,
            r#"{"token":"t","command":"stop"}"#,
            r#"{"token":"t","command":"compile","args":{"wait":true}}"#,
            r#"{"token":"t","command":"cancelCompile"}"#,
        ] {
            assert!(take_turn(&turns, &command(free)).is_none(), "{free} must not wait");
        }
        drop(save);
        let open = command(r#"{"token":"t","command":"open","args":{"dir":"/x","main":null}}"#);
        assert!(take_turn(&turns, &open).is_some());
    }

    #[test]
    fn settings_come_from_the_launcher_environment() {
        let run = tempfile::tempdir().unwrap();
        let run_dir = run.path().to_string_lossy().into_owned();
        let token = "t".repeat(32);
        let vars = |extra: &'static [(&'static str, &'static str)]| {
            let run_dir = run_dir.clone();
            let token = token.clone();
            move |name: &str| match name {
                "PENDULUM_QA_RUN_DIR" => Some(run_dir.clone()),
                "PENDULUM_QA_TOKEN" => Some(token.clone()),
                _ => extra.iter().find(|(k, _)| *k == name).map(|(_, v)| v.to_string()),
            }
        };
        assert!(QaSettings::from_vars(|_| None).unwrap().is_none(), "no run folder, no QA mode");

        let settings = QaSettings::from_vars(vars(&[("PENDULUM_QA_BRANCH", "feat/qa")])).unwrap().unwrap();
        assert_eq!(settings.title(), "Pendulum QA · feat/qa");
        let default = if cfg!(target_os = "macos") { WindowMode::Invisible } else { WindowMode::Visible };
        assert_eq!(settings.window, default);
        assert_eq!(settings.app_data_dir(), run.path().join("app-data"));
        assert_eq!(settings.idle, Duration::from_secs(1800));
        assert_eq!(settings.build_limits(), Limits::default());
        let brief = QaSettings::from_vars(vars(&[("PENDULUM_QA_BUILD_LIMIT_SECS", "3")])).unwrap().unwrap();
        assert_eq!(brief.build_limits().time, Duration::from_secs(3));

        let visible = QaSettings::from_vars(vars(&[("PENDULUM_QA_WINDOW", "visible")])).unwrap().unwrap();
        assert_eq!(visible.window, WindowMode::Visible);
        let offscreen = QaSettings::from_vars(vars(&[("PENDULUM_QA_WINDOW", "offscreen")])).unwrap().unwrap();
        assert_eq!(offscreen.window, WindowMode::Offscreen);
        assert!(QaSettings::from_vars(vars(&[("PENDULUM_QA_WINDOW", "hidden")])).is_err());
        assert!(QaSettings::from_vars(|n| (n == "PENDULUM_QA_RUN_DIR").then(|| run_dir.clone())).is_err(), "no token");
        assert!(QaSettings::from_vars(|n| (n == "PENDULUM_QA_RUN_DIR").then(|| "relative".into())).is_err());
    }

    #[test]
    fn project_folders_use_the_sample_layout_or_build_in_place() {
        let sample = tempfile::tempdir().unwrap();
        std::fs::create_dir(sample.path().join("project")).unwrap();
        std::fs::create_dir(sample.path().join("output")).unwrap();
        let config = project_config(sample.path(), None).unwrap();
        assert_eq!(config.project_root, sample.path().join("project"));
        assert_eq!(config.output_root, sample.path().join("output"));
        assert_eq!(config.main_file, None, "the project's settings decide");

        let plain = tempfile::tempdir().unwrap();
        let config = project_config(plain.path(), Some("thesis/thesis.tex")).unwrap();
        assert_eq!(config.project_root, plain.path());
        assert_eq!(config.output_root, plain.path());
        assert_eq!(config.main_file.as_deref(), Some("thesis/thesis.tex"));

        assert_eq!(project_config(Path::new("relative"), None).unwrap_err().code, "notFound");
        assert_eq!(project_config(plain.path(), Some("main.md")).unwrap_err().code, "invalidRequest");
    }

    #[test]
    fn requests_need_the_run_token() {
        let parse = |line: &str| parse_request(line).map(|(token, _)| token);
        assert_eq!(parse(r#"{"token":"abc","command":"ping"}"#).unwrap(), "abc");
        assert!(parse(r#"{"command":"ping"}"#).is_err());
        assert!(parse(r#"{"token":"abc","command":"shell","args":{"cmd":"sh"}}"#).is_err());
        assert!(parse(r#"{"token":"abc","command":"ping","extra":1}"#).is_err());
        assert!(parse(r#"{"token":"abc","command":"close","args":{"via":"quit"}}"#).is_ok());
        let edit = r#"{"token":"abc","command":"edit","args":{"path":"main.tex","line":3,"text":"x"}}"#;
        assert!(matches!(parse_request(edit).unwrap().1, QaCommand::Edit(QaEditArgs { line: 3, .. })));
        assert!(constant_time_eq(b"same", b"same"));
        assert!(!constant_time_eq(b"same", b"diff"));
        assert!(!constant_time_eq(b"same", b"same-but-longer"));
    }
}
