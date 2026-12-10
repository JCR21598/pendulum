//! Pendulum's Tauri host. It owns the window and exposes exactly one IPC command, `core_call`,
//! which hands the raw payload to [`pendulum_core::dispatch::Core`]. All validation and policy
//! live in the core; this crate only adapts the transport (JSON replies as JSON, PDF bytes raw).

use pendulum_core::contract::{DiagnosticsReport, Reply};
use pendulum_core::dispatch::{Core, CoreConfig};
use pendulum_core::error::{CoreError, ErrorCode};
use pendulum_core::process::ToolchainSearch;
use std::io::Write;
use std::sync::Arc;
use std::time::Instant;
use tauri::{Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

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
/// decides what a valid request is.
#[tauri::command]
async fn core_call(
    core: tauri::State<'_, Arc<Core>>,
    request: serde_json::Value,
) -> Result<tauri::ipc::Response, CoreError> {
    let core = Arc::clone(&core);
    let reply = tauri::async_runtime::spawn_blocking(move || core.handle_value(request))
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

/// Core configuration for the bundled sample project.
pub fn sample_config(resource_dir: &std::path::Path) -> CoreConfig {
    let sample = resource_dir.join("sample");
    CoreConfig {
        name: "Sample paper".into(),
        project_root: sample.join("project"),
        output_root: sample.join("output"),
        main_file: "main.tex".into(),
        pdf_file: "main.pdf".into(),
        toolchain: ToolchainSearch::from_environment(),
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

pub fn run() {
    let started = Instant::now();
    let mode = DiagnosticsMode::from_env();
    register_commands(tauri::Builder::default())
        .setup(move |app| {
            let mut core = Core::new(sample_config(&app.path().resource_dir()?))
                .map_err(|e| format!("the bundled sample project is missing: {e}"))?;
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
            app.manage(Arc::new(core));

            let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
                .title("Pendulum")
                .inner_size(1280.0, 800.0)
                .min_inner_size(720.0, 480.0);
            if let Some(script) = mode.init_script() {
                // Web views pause rendering in windows that are hidden or fully covered, and macOS may
                // open a newly launched app behind the active one. Keep diagnostics windows on top and
                // on every Space so runs measure the app, not the window stacking.
                window = window.initialization_script(script).always_on_top(true).visible_on_all_workspaces(true);
            }
            window.build()?;
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Pendulum failed to start");
}
