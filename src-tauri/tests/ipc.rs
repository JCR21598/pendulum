//! The real IPC path: a webview invokes `core_call` through Tauri's mock runtime, so these tests
//! cover argument decoding, the core's validation and the reply encoding together.

use pendulum_core::dispatch::{Core, CoreConfig};
use pendulum_core::process::ToolchainSearch;
use serde_json::{Value, json};
use std::sync::Arc;
use tauri::ipc::{CallbackFn, InvokeBody, InvokeResponseBody};
use tauri::test::{INVOKE_KEY, MockRuntime, get_ipc_response, mock_builder, mock_context, noop_assets};
use tauri::webview::InvokeRequest;
use tauri::{Manager, WebviewWindow, WebviewWindowBuilder};

struct Harness {
    _project: tempfile::TempDir,
    _output: tempfile::TempDir,
    _app: tauri::App<MockRuntime>,
    window: WebviewWindow<MockRuntime>,
}

fn harness() -> Harness {
    let project = tempfile::tempdir().unwrap();
    let output = tempfile::tempdir().unwrap();
    std::fs::write(project.path().join("main.tex"), "\\documentclass{article}").unwrap();
    std::fs::write(output.path().join("main.pdf"), b"%PDF-1.7\n%%EOF").unwrap();
    let core = Core::new(CoreConfig {
        name: "Test".into(),
        project_root: project.path().into(),
        output_root: output.path().into(),
        main_file: None,
        toolchain: ToolchainSearch::new(vec![]),
        autosave: true,
    })
    .unwrap();
    let app = pendulum_desktop::register_commands(mock_builder()).build(mock_context(noop_assets())).unwrap();
    app.manage(Arc::new(core));
    let window = WebviewWindowBuilder::new(&app, "main", Default::default()).build().unwrap();
    Harness { _project: project, _output: output, _app: app, window }
}

fn invoke(h: &Harness, cmd: &str, body: Value) -> Result<InvokeResponseBody, Value> {
    get_ipc_response(
        &h.window,
        InvokeRequest {
            cmd: cmd.into(),
            callback: CallbackFn(0),
            error: CallbackFn(1),
            url: if cfg!(windows) { "http://tauri.localhost" } else { "tauri://localhost" }.parse().unwrap(),
            body: InvokeBody::Json(body),
            headers: Default::default(),
            invoke_key: INVOKE_KEY.to_string(),
        },
    )
}

/// Send a request about the open project, from its session.
fn invoke_in_session(h: &Harness, request: Value) -> Result<InvokeResponseBody, Value> {
    let session = h._app.state::<Arc<Core>>().session();
    invoke(h, "core_call", json!({ "session": session, "request": request }))
}

fn error_code(result: Result<InvokeResponseBody, Value>) -> String {
    let err = result.expect_err("call should fail");
    err["code"].as_str().unwrap_or_else(|| panic!("not a CoreError: {err}")).to_string()
}

#[test]
fn json_commands_reply_with_typed_json() {
    let h = harness();
    let InvokeResponseBody::Json(text) =
        invoke(&h, "core_call", json!({ "request": { "command": "workspace.open" } })).unwrap()
    else {
        panic!("expected JSON")
    };
    let reply: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(reply["kind"], "workspace");
    assert_eq!(reply["data"]["mainFile"], "main.tex");
}

#[test]
fn pdf_reads_reply_with_raw_bytes() {
    let h = harness();
    let reply = invoke_in_session(&h, json!({ "command": "file.readPdf", "args": { "path": "main.pdf" } }));
    let InvokeResponseBody::Raw(bytes) = reply.unwrap() else { panic!("expected raw bytes") };
    assert!(bytes.starts_with(b"%PDF-"));
}

#[test]
fn invalid_payloads_are_rejected_with_a_core_error() {
    let h = harness();
    for request in [
        json!({ "command": "process.spawn", "args": { "program": "sh" } }),
        json!({ "command": "file.readText", "args": { "path": ["main.tex"] } }),
        json!({ "command": "workspace.open", "extra": 1 }),
        json!("workspace.open"),
    ] {
        assert_eq!(error_code(invoke(&h, "core_call", json!({ "request": request }))), "invalidRequest");
    }
}

#[test]
fn unauthorized_file_requests_are_rejected() {
    let h = harness();
    for path in ["../main.tex", "/etc/passwd", ".git/config"] {
        let reply = invoke_in_session(&h, json!({ "command": "file.readText", "args": { "path": path } }));
        assert_eq!(error_code(reply), "pathRejected", "{path}");
    }
}

#[test]
fn diagnostics_are_forbidden_in_a_normal_session() {
    let h = harness();
    let reply = invoke(
        &h,
        "core_call",
        json!({ "request": { "command": "diagnostics.report", "args": { "event": "done", "metrics": {} } } }),
    );
    assert_eq!(error_code(reply), "forbidden");
}

#[test]
fn other_commands_do_not_exist() {
    let h = harness();
    for cmd in ["plugin:fs|read_file", "plugin:shell|execute", "report", "core_call2"] {
        assert!(invoke(&h, cmd, json!({})).is_err(), "{cmd}");
    }
}

#[test]
fn qa_replies_are_forbidden_in_a_normal_session() {
    let h = harness();
    let error = json!({ "code": "io", "message": "x" });
    let reply = invoke(
        &h,
        "core_call",
        json!({ "request": { "command": "qa.reply", "args": { "id": 1, "state": null, "error": error } } }),
    );
    assert_eq!(error_code(reply), "forbidden");
}

#[test]
fn saves_reach_the_project_through_the_core() {
    let h = harness();
    let version = pendulum_core::files::version_of(b"\\documentclass{article}");
    let args = json!({ "path": "main.tex", "text": "\\section{Saved}", "version": version });
    let reply = invoke_in_session(&h, json!({ "command": "file.writeText", "args": args }));
    let InvokeResponseBody::Json(text) = reply.unwrap() else { panic!("expected JSON") };
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap()["kind"], "written");
    assert_eq!(std::fs::read_to_string(h._project.path().join("main.tex")).unwrap(), "\\section{Saved}");
}

#[test]
fn requests_from_an_ended_session_are_refused() {
    let h = harness();
    let core = Arc::clone(&h._app.state::<Arc<Core>>());
    let old = core.session();
    core.open_project(CoreConfig::for_folder(h._project.path(), ToolchainSearch::new(vec![]))).unwrap();
    let read = json!({ "command": "file.readText", "args": { "path": "main.tex" } });
    assert_eq!(error_code(invoke(&h, "core_call", json!({ "session": old, "request": read }))), "sessionEnded");
    assert_eq!(error_code(invoke(&h, "core_call", json!({ "request": read }))), "invalidRequest");
    assert!(invoke_in_session(&h, read).is_ok());
}
