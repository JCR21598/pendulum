//! The dispatcher end to end: raw JSON in, typed reply or typed error out. This is the single
//! entry point every transport (Tauri IPC today) calls.

use pendulum_core::contract::{
    CloseStep, DiagnosticsReport, ProjectEvent, Reply, Response, SessionEvent, ToolchainProgress, WrittenFile,
};
use pendulum_core::dispatch::{Core, CoreConfig};
use pendulum_core::error::ErrorCode;
use pendulum_core::files::version_of;
use pendulum_core::managed::ManagedTex;
use pendulum_core::process::ToolchainSearch;
use pendulum_core::toolchain::ToolState;
use serde_json::json;
use std::fs;
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Fixture {
    _project: tempfile::TempDir,
    _output: tempfile::TempDir,
    config: CoreConfig,
}

fn fixture() -> Fixture {
    let project = tempfile::tempdir().unwrap();
    let output = tempfile::tempdir().unwrap();
    fs::write(project.path().join("main.tex"), "\\documentclass{article}").unwrap();
    fs::write(output.path().join("main.pdf"), b"%PDF-1.7\n%%EOF").unwrap();
    // A PDF in the project folder must not be reachable through the output scope, and vice versa.
    fs::write(project.path().join("stray.pdf"), b"%PDF-1.7\n").unwrap();
    let config = CoreConfig {
        name: "Sample".into(),
        project_root: project.path().to_path_buf(),
        output_root: output.path().to_path_buf(),
        main_file: None,
        toolchain: ToolchainSearch::new(vec![]),
        autosave: true,
    };
    Fixture { _project: project, _output: output, config }
}

/// Send a request the way the UI does once it has loaded the open project.
fn send(core: &Core, request: serde_json::Value) -> Result<Reply, pendulum_core::error::CoreError> {
    core.handle_value(Some(core.session()), request)
}

fn json_reply(reply: Reply) -> Response {
    match reply {
        Reply::Json(r) => r,
        Reply::Bytes(_) => panic!("expected a JSON reply"),
    }
}

#[test]
fn opens_the_workspace() {
    let f = fixture();
    let core = Core::new(f.config.clone()).unwrap();
    let Response::Workspace(info) = json_reply(send(&core, json!({ "command": "workspace.open" })).unwrap()) else {
        panic!("wrong response kind")
    };
    assert_eq!(info.name, "Sample");
    assert_eq!(info.main_file.as_deref(), Some("main.tex"));
    assert_eq!(info.pdf_file.as_deref(), Some("main.pdf"));
    assert_eq!(info.location, f.config.project_root.to_str().unwrap());
    assert!(info.settings.issues.is_empty());
}

#[test]
fn reads_source_text_from_the_project_scope() {
    let f = fixture();
    let core = Core::new(f.config.clone()).unwrap();
    let reply = send(&core, json!({ "command": "file.readText", "args": { "path": "main.tex" } }));
    let Response::Text(file) = json_reply(reply.unwrap()) else { panic!("wrong response kind") };
    assert_eq!(file.path, "main.tex");
    assert_eq!(file.text, "\\documentclass{article}");
}

#[test]
fn reads_pdf_bytes_from_the_output_scope_only() {
    let f = fixture();
    let core = Core::new(f.config).unwrap();
    let Reply::Bytes(bytes) =
        send(&core, json!({ "command": "file.readPdf", "args": { "path": "main.pdf" } })).unwrap()
    else {
        panic!("expected bytes")
    };
    assert!(bytes.starts_with(b"%PDF-"));
    let err = send(&core, json!({ "command": "file.readPdf", "args": { "path": "stray.pdf" } })).unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
    let err = send(&core, json!({ "command": "file.readText", "args": { "path": "main.pdf" } })).unwrap_err();
    assert_eq!(err.code, ErrorCode::NotFound);
}

#[test]
fn rejects_invalid_payloads_without_touching_disk() {
    let f = fixture();
    let core = Core::new(f.config.clone()).unwrap();
    for payload in [
        json!({ "command": "process.spawn", "args": { "program": "sh", "args": ["-c", "id"] } }),
        json!({ "command": "file.readText", "args": { "path": "main.tex", "write": true } }),
        json!({ "command": "file.readText", "args": { "path": 1 } }),
        json!("file.readText"),
    ] {
        assert_eq!(send(&core, payload.clone()).unwrap_err().code, ErrorCode::InvalidRequest, "{payload}");
    }
}

#[test]
fn rejects_unauthorized_file_requests() {
    let f = fixture();
    let core = Core::new(f.config.clone()).unwrap();
    for path in ["../main.tex", "/etc/passwd", "C:/Windows/win.ini", ".git/config"] {
        let err = send(&core, json!({ "command": "file.readText", "args": { "path": path } })).unwrap_err();
        assert_eq!(err.code, ErrorCode::PathRejected, "{path}");
    }
}

#[test]
fn toolchain_detection_reports_missing_tools_without_failing() {
    let f = fixture();
    let (tx, events) = std::sync::mpsc::channel();
    let tx = Mutex::new(tx);
    let core = Core::new(f.config.clone())
        .unwrap()
        .with_events(Box::new(move |event| tx.lock().unwrap().send(event.clone()).unwrap()));
    let reply = send(&core, json!({ "command": "toolchain.detect", "args": { "task": 5 } }));
    assert_eq!(json_reply(reply.unwrap()), Response::Ack);

    let next = || events.recv_timeout(Duration::from_secs(60)).unwrap();
    let none = ProjectEvent::ToolchainProgress(ToolchainProgress { checked: 0, total: 0 });
    assert_eq!(next(), SessionEvent { session: core.session(), task: 5, event: none });
    let ProjectEvent::ToolchainDetected(status) = next().event else { panic!("wrong event") };
    assert!(!status.compatible);
    assert!(status.tools.iter().all(|t| t.state == ToolState::Missing));
    assert_eq!(status.issues.len(), 1);
    assert!(status.issues[0].message.starts_with("No TeX installation was found."), "{:?}", status.issues);
}

#[test]
fn the_apps_own_tex_is_managed_without_a_project() {
    let f = fixture();
    let core = Core::new(f.config.clone()).unwrap();
    let ask = |core: &Core, request| core.handle_value(None, request);
    let status = json!({ "command": "tex.status" });
    assert_eq!(ask(&core, status.clone()).unwrap_err().code, ErrorCode::Forbidden);

    let data = tempfile::tempdir().unwrap();
    let core = core.with_managed_tex(ManagedTex::new(data.path()));
    let Response::ManagedTex(tex) = json_reply(ask(&core, status).unwrap()) else { panic!("wrong reply") };
    assert_eq!((tex.installed, tex.work, tex.problem), (None, None, None));
    assert!(tex.offer.download_bytes > 0 && tex.offer.disk_bytes > tex.offer.download_bytes);

    // Nothing to add to, or that is being done.
    let find = json!({ "command": "tex.findPackages", "args": { "files": ["units.sty"] } });
    let add = json!({ "command": "tex.addPackages", "args": { "packages": ["units"] } });
    for request in [find, add] {
        assert_eq!(ask(&core, request).unwrap_err().code, ErrorCode::NotFound);
    }
    assert!(ask(&core, json!({ "command": "tex.cancel" })).is_ok());
    for names in [json!([]), json!([""]), json!(["a".repeat(256)]), json!(vec!["a"; 65])] {
        let add = json!({ "command": "tex.addPackages", "args": { "packages": names } });
        assert_eq!(ask(&core, add).unwrap_err().code, ErrorCode::InvalidRequest);
    }
    assert_eq!(std::fs::read_dir(data.path()).unwrap().count(), 0);
}

#[test]
fn the_apps_own_tex_is_suggested_where_there_is_no_other() {
    let f = fixture();
    let data = tempfile::tempdir().unwrap();
    let (tx, events) = std::sync::mpsc::channel();
    let tx = Mutex::new(tx);
    let core = Core::new(f.config.clone())
        .unwrap()
        .with_managed_tex(ManagedTex::new(data.path()))
        .with_events(Box::new(move |event| tx.lock().unwrap().send(event.clone()).unwrap()));
    send(&core, json!({ "command": "toolchain.detect", "args": { "task": 1 } })).unwrap();
    let status = loop {
        if let ProjectEvent::ToolchainDetected(status) = events.recv_timeout(Duration::from_secs(60)).unwrap().event {
            break status;
        }
    };
    // Only where builds can run at all.
    let expected = pendulum_core::managed::snapshot::platform().is_some() && status.isolated;
    assert_eq!((status.managed, status.managed_helps), (false, expected));
}

/// Its programs may be half replaced then, so they aren't even asked for their version.
#[test]
fn the_apps_own_tex_is_not_checked_while_it_cannot_be_relied_on() {
    let Some(platform) = pendulum_core::managed::snapshot::platform() else { return };
    for (adding, unusable_lock) in [(json!([]), true), (json!(["units"]), false)] {
        let (f, data) = (fixture(), tempfile::tempdir().unwrap());
        let tex = data.path().join("tex");
        let programs = tex.join("2025-1/bin").join(platform);
        fs::create_dir_all(&programs).unwrap();
        let ran = data.path().join("ran");
        for name in ["pdflatex", "pdflatex.exe"] {
            let program = programs.join(name);
            fs::write(&program, format!("#!/bin/sh\ntouch '{}'\n", ran.display())).unwrap();
            #[cfg(unix)]
            fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        }
        let record = json!({
            "version": 1, "snapshot": "one", "release": "2025", "platform": platform, "databaseSha512": "",
            "folder": "2025-1", "added": [], "adding": adding, "packages": [], "diskBytes": 1,
        });
        fs::write(tex.join("managed.json"), record.to_string()).unwrap();
        fs::write(tex.join("folders.json"), json!({ "version": 1, "folders": ["2025-1"] }).to_string()).unwrap();
        if unusable_lock {
            fs::create_dir(tex.join("in-use.lock")).unwrap(); // which can't be opened as a file
        }
        let managed = ManagedTex::new(data.path());
        assert!(managed.status().installed.is_some());

        let (tx, events) = std::sync::mpsc::channel();
        let tx = Mutex::new(tx);
        let core = Core::new(f.config.clone())
            .unwrap()
            .with_managed_tex(managed)
            .with_events(Box::new(move |event| tx.lock().unwrap().send(event.clone()).unwrap()));
        send(&core, json!({ "command": "toolchain.detect", "args": { "task": 1 } })).unwrap();
        let event = events.recv_timeout(Duration::from_secs(60)).unwrap().event;
        assert!(matches!(event, ProjectEvent::ToolchainFailed(_)), "{event:?}");
        assert!(!ran.exists());
    }
}

#[test]
fn diagnostics_are_forbidden_unless_a_sink_is_installed() {
    let report = json!({ "command": "diagnostics.report", "args": { "event": "ready", "metrics": { "x": 1.0 } } });
    let f = fixture();
    let core = Core::new(f.config.clone()).unwrap();
    assert_eq!(send(&core, report.clone()).unwrap_err().code, ErrorCode::Forbidden);

    let seen: Arc<Mutex<Vec<DiagnosticsReport>>> = Arc::default();
    let sink = seen.clone();
    let core = Core::new(f.config)
        .unwrap()
        .with_diagnostics(Box::new(move |r: &DiagnosticsReport| sink.lock().unwrap().push(r.clone())));
    assert_eq!(json_reply(send(&core, report).unwrap()), Response::Ack);
    assert_eq!(seen.lock().unwrap()[0].event, "ready");
}

#[test]
fn refuses_to_start_with_missing_roots() {
    let mut f = fixture();
    f.config.output_root = f.config.project_root.join("does-not-exist");
    assert!(Core::new(f.config).is_err());
}

#[test]
fn writes_source_text_into_the_project_scope_only() {
    let f = fixture();
    let core = Core::new(f.config.clone()).unwrap();
    let write = |path: &str| {
        let version = version_of(b"\\documentclass{article}");
        let args = json!({ "path": path, "text": "\\section{New}", "version": version });
        send(&core, json!({ "command": "file.writeText", "args": args }))
    };
    let version = Some(version_of(b"\\section{New}"));
    let written = Response::Written(WrittenFile { path: "main.tex".into(), version });
    assert_eq!(json_reply(write("main.tex").unwrap()), written);
    assert_eq!(fs::read_to_string(f.config.project_root.join("main.tex")).unwrap(), "\\section{New}");
    // The output scope's files are not writable through the project scope.
    assert_eq!(write("main.pdf").unwrap_err().code, ErrorCode::NotFound);
    for path in ["../main.tex", "/etc/passwd", ".git/config"] {
        assert_eq!(write(path).unwrap_err().code, ErrorCode::PathRejected, "{path}");
    }
}

#[test]
fn accepts_large_writes_but_not_other_large_requests() {
    let f = fixture();
    let core = Core::new(f.config.clone()).unwrap();
    let text = "% a long line\n".repeat(20_000); // ~280 KB, over the default request limit
    let args = json!({ "path": "main.tex", "text": text, "version": version_of(b"\\documentclass{article}") });
    let reply = send(&core, json!({ "command": "file.writeText", "args": args }));
    assert!(matches!(json_reply(reply.unwrap()), Response::Written(_)));
    let path = "a/".repeat(40_000);
    let reply = send(&core, json!({ "command": "file.readText", "args": { "path": path } }));
    assert_eq!(reply.unwrap_err().code, ErrorCode::PayloadTooLarge);
}

#[test]
fn opening_another_project_switches_every_scope() {
    let f = fixture();
    let core = Core::new(f.config.clone()).unwrap();
    let other = fixture();
    fs::write(other.config.project_root.join("main.tex"), "other").unwrap();
    core.open_project(CoreConfig { name: "Other".into(), ..other.config.clone() }).unwrap();

    let Response::Workspace(info) = json_reply(send(&core, json!({ "command": "workspace.open" })).unwrap()) else {
        panic!("wrong response kind")
    };
    assert_eq!(info.name, "Other");
    let reply = send(&core, json!({ "command": "file.readText", "args": { "path": "main.tex" } }));
    let Response::Text(file) = json_reply(reply.unwrap()) else { panic!("wrong response kind") };
    assert_eq!(file.text, "other");

    // A project whose folders don't exist is refused, and the current one stays open.
    let mut missing = other.config.clone();
    missing.project_root = missing.project_root.join("nope");
    assert!(core.open_project(missing).is_err());
    let Response::Workspace(info) = json_reply(send(&core, json!({ "command": "workspace.open" })).unwrap()) else {
        panic!("wrong response kind")
    };
    assert_eq!(info.name, "Other");
}

#[test]
fn qa_replies_are_forbidden_unless_a_sink_is_installed() {
    let error = json!({ "code": "notFound", "message": "x.tex does not exist" });
    let reply = json!({ "command": "qa.reply", "args": { "id": 7, "state": null, "error": error } });
    let f = fixture();
    let core = Core::new(f.config.clone()).unwrap();
    assert_eq!(send(&core, reply.clone()).unwrap_err().code, ErrorCode::Forbidden);

    let seen: Arc<Mutex<Vec<u32>>> = Arc::default();
    let sink = seen.clone();
    let core = Core::new(f.config).unwrap().with_qa(Box::new(move |r| sink.lock().unwrap().push(r.id)));
    assert_eq!(json_reply(send(&core, reply).unwrap()), Response::Ack);
    assert_eq!(*seen.lock().unwrap(), [7]);
}

#[test]
fn a_main_file_choice_survives_reopening_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("Mi tesis ü");
    fs::create_dir_all(project.join("talks")).unwrap();
    fs::write(project.join("thesis.tex"), "\\documentclass{book}").unwrap();
    fs::write(project.join("talks/defense.tex"), "\\documentclass{beamer}").unwrap();
    let open = || {
        let core = Core::new(CoreConfig::for_folder(&project, ToolchainSearch::new(vec![]))).unwrap();
        let Response::Workspace(info) = json_reply(send(&core, json!({ "command": "workspace.open" })).unwrap()) else {
            panic!("wrong response kind")
        };
        (core, info)
    };

    let (core, info) = open();
    assert_eq!(info.main_file, None);
    assert_eq!(info.settings.main_candidates, ["thesis.tex", "talks/defense.tex"]);
    let update = json!({ "command": "project.updateSettings",
        "args": { "mainFile": "talks/defense.tex", "engine": "lualatex", "bibliography": null } });
    send(&core, update).unwrap();
    drop(core);

    let (_core, info) = open();
    assert_eq!(info.main_file.as_deref(), Some("talks/defense.tex"));
    assert_eq!(info.pdf_file.as_deref(), Some("defense.pdf"));
    assert_eq!(info.settings.engine, pendulum_core::settings::Engine::Lualatex);
    assert!(info.settings.main_candidates.is_empty());
    assert!(info.settings.issues.is_empty(), "{:?}", info.settings.issues);
}

#[cfg(unix)]
#[test]
fn reading_an_alias_names_the_file_it_leads_to() {
    use std::os::unix::fs::symlink;
    let f = fixture();
    let root = &f.config.project_root;
    fs::create_dir(root.join("config")).unwrap();
    fs::write(root.join("config/settings.json"), "{}").unwrap();
    symlink("main.tex", root.join("alias.tex")).unwrap();
    symlink("config/settings.json", root.join("pendulum.json")).unwrap();
    symlink("/etc/hosts", root.join("out.tex")).unwrap();
    let core = Core::new(f.config.clone()).unwrap();
    let read = |path: &str| send(&core, json!({ "command": "file.readText", "args": { "path": path } }));

    let Response::Text(file) = json_reply(read("alias.tex").unwrap()) else { panic!("wrong response kind") };
    assert_eq!((file.path.as_str(), file.text.as_str()), ("main.tex", "\\documentclass{article}"));
    assert_eq!(read("out.tex").unwrap_err().code, ErrorCode::PathRejected);

    let Response::Workspace(info) = json_reply(send(&core, json!({ "command": "workspace.open" })).unwrap()) else {
        panic!("wrong response kind")
    };
    assert_eq!(info.settings.file, "config/settings.json");
}

#[test]
fn close_answers_reach_the_host_and_are_forbidden_without_one() {
    let f = fixture();
    let request = |step: &str| json!({ "command": "app.close", "args": { "step": step } });
    let core = Core::new(f.config.clone()).unwrap();
    assert_eq!(send(&core, request("confirm")).unwrap_err().code, ErrorCode::Forbidden);

    let steps = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&steps);
    let core = Core::new(f.config).unwrap().with_close(Box::new(move |step| seen.lock().unwrap().push(step)));
    for step in ["ready", "received", "confirm"] {
        assert_eq!(json_reply(send(&core, request(step)).unwrap()), Response::Ack);
    }
    assert_eq!(*steps.lock().unwrap(), [CloseStep::Ready, CloseStep::Received, CloseStep::Confirm]);
    assert_eq!(send(&core, request("force")).unwrap_err().code, ErrorCode::InvalidRequest);
}
