//! Pendulum's Tauri host. It owns the window and exposes exactly one IPC command, `core_call`,
//! which hands the raw payload to [`pendulum_core::dispatch::Core`]. All validation and policy
//! live in the core; this crate only adapts the transport (JSON replies as JSON, PDF bytes raw).

use pendulum_core::builds::BuildStore;
use pendulum_core::contract::{DiagnosticsReport, Reply, SessionId};
use pendulum_core::dispatch::{Core, CoreConfig, FolderPicker};
use pendulum_core::error::{CoreError, ErrorCode};
use pendulum_core::managed::ManagedTex;
use pendulum_core::ownership::Owners;
use pendulum_core::process::ToolchainSearch;
use pendulum_core::recent::RecentStore;
use pendulum_core::recovery::RecoveryStore;
use pendulum_core::sandbox;
use pendulum_core::trust::TrustStore;
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tauri::{Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

#[cfg(any(target_os = "macos", windows))]
mod background;
mod closing;
mod events;
#[cfg(feature = "qa")]
mod qa;

/// How long the app takes to stop programs it runs in the background before it ends.
const SHUTDOWN: Duration = Duration::from_secs(1);

/// The main window's size.
const WINDOW_SIZE: (f64, f64) = (1280.0, 800.0);

/// How the app was started. Measurement and smoke runs set `PENDULUM_DIAGNOSTICS`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagnosticsMode {
    Off,
    /// Report readiness, then exit.
    Smoke,
    /// Report readiness, run the measurement workload, report it, then exit.
    Measure,
}

impl DiagnosticsMode {
    pub fn from_env() -> Self {
        match std::env::var("PENDULUM_DIAGNOSTICS").as_deref() {
            Ok("smoke") => Self::Smoke,
            Ok("measure") => Self::Measure,
            _ => Self::Off,
        }
    }

    fn init_script(self) -> Option<&'static str> {
        match self {
            Self::Off => None,
            Self::Smoke => Some("window.__PENDULUM_DIAGNOSTICS__ = 'smoke';"),
            Self::Measure => Some("window.__PENDULUM_DIAGNOSTICS__ = 'measure';"),
        }
    }
}

/// The single IPC entry point. The payload is untyped on purpose: the core is the one place that
/// decides what a valid request is. Requests about the open project come with its `session`.
#[tauri::command]
async fn core_call(
    core: tauri::State<'_, Arc<Core>>,
    session: Option<SessionId>,
    request: serde_json::Value,
) -> Result<tauri::ipc::Response, CoreError> {
    let core = Arc::clone(&core);
    let reply = tauri::async_runtime::spawn_blocking(move || core.handle_value(session, request))
        .await
        .map_err(|_| CoreError::new(ErrorCode::Io, "command task failed"))??;
    Ok(match reply {
        Reply::Json(response) => tauri::ipc::Response::new(
            serde_json::to_string(&response).map_err(|_| CoreError::new(ErrorCode::Io, "reply did not serialize"))?,
        ),
        Reply::Bytes(bytes) => tauri::ipc::Response::new(bytes),
    })
}

/// Register the IPC commands on a builder. Shared by the app and the IPC tests; the caller
/// manages an `Arc<Core>`.
pub fn register_commands<R: Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    builder.invoke_handler(tauri::generate_handler![core_call])
}

/// The native folder picker, shown on the main thread (macOS requires it) over the main window.
/// The webview gets no dialog permission: it can only ask the core to show this picker, and the
/// core opens whatever folder the user chooses.
pub fn folder_picker<R: Runtime>(app: tauri::AppHandle<R>) -> FolderPicker {
    Box::new(move || {
        let (tx, rx) = std::sync::mpsc::channel();
        let handle = app.clone();
        app.run_on_main_thread(move || {
            let mut dialog = rfd::FileDialog::new().set_title("Open a LaTeX project folder");
            if let Some(window) = handle.get_webview_window("main") {
                dialog = dialog.set_parent(&window);
            }
            let _ = tx.send(dialog.pick_folder());
        })
        .ok()?;
        rx.recv().ok().flatten()
    })
}

/// Core configuration for the bundled sample project.
pub fn sample_config(resource_dir: &std::path::Path) -> CoreConfig {
    let sample = resource_dir.join("sample");
    CoreConfig {
        name: "Sample paper".into(),
        project_root: sample.join("project"),
        output_root: sample.join("output"),
        main_file: None,
        toolchain: ToolchainSearch::from_environment(),
        autosave: false, // it is part of the installed app
    }
}

/// One stdout line per diagnostics report, for `scripts/measure/run.mjs`.
fn print_report(report: &DiagnosticsReport, started: Instant) {
    let line = serde_json::json!({
        "event": report.event,
        "metrics": report.metrics,
        "sinceProcessStartMs": started.elapsed().as_secs_f64() * 1000.0,
    });
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "PENDULUM_DIAG {line}");
    let _ = out.flush();
}

/// Do what an administrator started the app for (see [`sandbox::OPEN_TO_BUILDS`]) and say how it went.
fn open_to_builds(folders: &[std::path::PathBuf]) -> bool {
    let result = sandbox::open_to_builds(folders);
    let done = result.is_ok();
    let (level, text) = match result {
        Ok(()) => (rfd::MessageLevel::Info, "Builds can use the TeX installation now.".to_string()),
        Err(e) => (rfd::MessageLevel::Error, e.message),
    };
    rfd::MessageDialog::new().set_level(level).set_title("Pendulum").set_description(text).show();
    done
}

pub fn run() {
    if let Some(folders) = sandbox::open_to_builds_request(std::env::args_os().skip(1)) {
        std::process::exit(if open_to_builds(&folders) { 0 } else { 1 });
    }
    let started = Instant::now();
    let mode = DiagnosticsMode::from_env();
    #[cfg(feature = "qa")]
    let qa = qa::QaSettings::from_env().unwrap_or_else(|e| panic!("QA mode: {e}"));
    #[cfg(all(feature = "qa", target_os = "macos"))]
    let qa_window = qa.as_ref().map(|qa| qa.window);
    // Smoke, measurement and QA runs. Those with an invisible window run in the background.
    #[cfg(target_os = "macos")]
    let automated = mode != DiagnosticsMode::Off;
    #[cfg(target_os = "macos")]
    let in_background = automated;
    #[cfg(all(feature = "qa", target_os = "macos"))]
    let (automated, in_background) = (
        automated || qa_window.is_some(),
        in_background || matches!(qa_window, Some(qa::WindowMode::Invisible | qa::WindowMode::Offscreen)),
    );
    let closing = Arc::new(closing::CloseGuard::default());
    let builder = closing.attach(register_commands(tauri::Builder::default()));
    let close_sink = Arc::clone(&closing);
    // Automated runs never take focus from the app the user is working in.
    #[cfg(target_os = "macos")]
    let builder = builder.activate_ignoring_other_apps(!automated);
    #[allow(unused_mut)]
    let mut app = builder
        .setup(move |app| {
            let config = sample_config(&app.path().resource_dir()?);
            #[allow(unused_mut)]
            let mut app_data = app.path().app_data_dir()?;
            // Hundreds of megabytes, which don't follow the user to other computers.
            #[allow(unused_mut)]
            let mut local_data = app.path().app_local_data_dir()?;
            // Projects the host was told to open (QA's `--project`) win over the recent list.
            #[allow(unused_mut)]
            let mut chosen_project = false;
            #[cfg(feature = "qa")]
            let config = match qa.as_ref().and_then(|qa| qa.project.as_deref()) {
                Some(dir) => {
                    chosen_project = true;
                    qa::project_config(dir, None).map_err(|e| e.message)?
                }
                None => config,
            };
            #[cfg(feature = "qa")]
            if let Some(qa) = &qa {
                app_data = qa.app_data_dir(); // never the user's own recent projects
                local_data = app_data.clone();
            }
            #[allow(unused_mut)]
            let mut builds = BuildStore::new(&app_data);
            #[cfg(feature = "qa")]
            if let Some(qa) = &qa {
                builds = builds.with_limits(qa.build_limits());
            }
            let tex = ManagedTex::new(local_data);
            let mut core = Core::new(config)
                .map_err(|e| format!("the project could not be opened: {e}"))?
                .with_trust(TrustStore::new(&app_data))
                .with_recovery(RecoveryStore::new(&app_data))
                .with_recent(RecentStore::new(&app_data))
                .with_builds(builds)
                .with_managed_tex(Arc::clone(&tex))
                .with_folder_picker(folder_picker(app.handle().clone()))
                .with_events(events::sink(app.handle().clone()))
                .with_close(close_sink.sink(app.handle().clone()));
            if mode == DiagnosticsMode::Off {
                core = core.with_owners(Owners::new(app_data)); // before any project of the user's is opened
            }
            // Measurement runs always measure the sample; everyone else picks up where they left off.
            if mode == DiagnosticsMode::Off && !chosen_project {
                core.reopen_recent();
            }
            if mode != DiagnosticsMode::Off {
                let handle = app.handle().clone();
                core = core.with_diagnostics(Box::new(move |report| {
                    print_report(report, started);
                    match report.event.as_str() {
                        "done" => handle.exit(0),
                        "error" => handle.exit(1),
                        _ => {}
                    }
                }));
            }
            #[cfg(feature = "qa")]
            let bridge = Arc::new(qa::Bridge::default());
            #[cfg(feature = "qa")]
            if qa.is_some() {
                core = core.with_qa(bridge.sink());
            }
            app.manage(Arc::new(core));
            // It can take a while to delete what an interrupted installation left.
            std::thread::spawn(move || tex.tidy());

            let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title("Pendulum")
                .inner_size(WINDOW_SIZE.0, WINDOW_SIZE.1)
                .min_inner_size(720.0, 480.0);
            if let Some(script) = mode.init_script() {
                // Web views pause rendering in windows that are hidden or fully covered, so runs would
                // measure the window stacking, not the app. macOS and Windows can keep a window nobody
                // sees drawing. On Linux the scripts give the app a display of its own; without one, its
                // window stays on top of the others.
                window = window.initialization_script(script);
                #[cfg(any(target_os = "macos", windows))]
                {
                    window = background::place(window);
                }
                #[cfg(not(any(target_os = "macos", windows)))]
                {
                    window = window.always_on_top(true).visible_on_all_workspaces(true);
                }
            }
            #[cfg(feature = "qa")]
            if let Some(qa) = &qa {
                window = qa.configure_window(window);
            }
            #[allow(unused_variables)]
            let window = window.build()?;
            #[cfg(any(target_os = "macos", windows))]
            if mode != DiagnosticsMode::Off {
                background::hide(&window)?;
            }
            #[cfg(feature = "qa")]
            if let Some(qa) = qa.clone() {
                qa::start(app.handle(), qa, bridge)?;
            }
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("Pendulum failed to start");
    #[cfg(target_os = "macos")]
    if in_background {
        background::launch_in_background(&mut app);
    }
    app.run(move |app, event| match event {
        #[cfg(target_os = "macos")]
        tauri::RunEvent::Ready => closing::quit::attach(&closing, app),
        // However the app ends, no program it started for a project outlives it.
        tauri::RunEvent::Exit => {
            if let Some(core) = app.try_state::<Arc<Core>>() {
                core.shut_down(SHUTDOWN);
            }
        }
        _ => {}
    });
}
