//! The command contract: what the UI may send, and what is rejected before any handler runs.

use pendulum_core::contract::{
    FileArgs, MAX_CONTENT_REQUEST_BYTES, MAX_PATH_BYTES, MAX_REQUEST_BYTES, Request, TaskArgs, TextFile, parse_request,
};
use pendulum_core::error::ErrorCode;
use pendulum_core::files::MAX_TEXT_BYTES;
use serde_json::json;

fn code_of(value: serde_json::Value) -> ErrorCode {
    parse_request(value).expect_err("request should be rejected").code
}

#[test]
fn accepts_every_documented_command() {
    assert_eq!(parse_request(json!({ "command": "workspace.open" })).unwrap(), Request::WorkspaceOpen);
    assert_eq!(
        parse_request(json!({ "command": "file.readText", "args": { "path": "main.tex" } })).unwrap(),
        Request::FileReadText(FileArgs { path: "main.tex".into() })
    );
    assert_eq!(
        parse_request(json!({ "command": "file.readPdf", "args": { "path": "main.pdf" } })).unwrap(),
        Request::FileReadPdf(FileArgs { path: "main.pdf".into() })
    );
    assert_eq!(
        parse_request(json!({ "command": "toolchain.detect", "args": { "task": 3 } })).unwrap(),
        Request::ToolchainDetect(TaskArgs { task: 3 })
    );
    let report = parse_request(json!({
        "command": "diagnostics.report",
        "args": { "event": "ready", "metrics": { "startup.readyMs": 412.5 } }
    }))
    .unwrap();
    assert!(matches!(report, Request::DiagnosticsReport(_)));
    let version = "0".repeat(64);
    assert_eq!(
        parse_request(
            json!({ "command": "file.writeText", "args": { "path": "main.tex", "text": "x", "version": version } })
        )
        .unwrap(),
        Request::FileWriteText(TextFile { path: "main.tex".into(), text: "x".into(), version: version.clone() })
    );
    let reply = parse_request(json!({ "command": "qa.reply", "args": { "id": 1, "state": null, "error": {
        "code": "notFound", "message": "x.tex does not exist" } } }))
    .unwrap();
    assert!(matches!(reply, Request::QaReply(_)));
}

#[test]
fn rejects_malformed_writes() {
    let version = "0".repeat(64);
    for bad in [json!({ "path": "main.tex", "text": "x" }), json!({ "path": "main.tex", "text": "x", "version": "1" })]
    {
        assert_eq!(code_of(json!({ "command": "file.writeText", "args": bad })), ErrorCode::InvalidRequest);
    }
    for id in ["", "../../x", "0123", &"G".repeat(32)] {
        let entry = json!({ "id": id, "path": "main.tex", "text": "x", "version": version });
        assert_eq!(code_of(json!({ "command": "recovery.write", "args": entry })), ErrorCode::InvalidRequest);
        assert_eq!(code_of(json!({ "command": "recovery.discard", "args": { "id": id } })), ErrorCode::InvalidRequest);
    }
    assert_eq!(
        code_of(json!({ "command": "file.writeText", "args": { "path": "main.tex" } })),
        ErrorCode::InvalidRequest
    );
    assert_eq!(
        code_of(json!({ "command": "file.writeText", "args": { "path": "", "text": "x", "version": version } })),
        ErrorCode::InvalidRequest
    );
    assert_eq!(
        code_of(
            json!({ "command": "file.writeText", "args": { "path": "main.tex", "text": "x", "version": version, "mode": 0o777 } })
        ),
        ErrorCode::InvalidRequest
    );
    let huge = "a".repeat(MAX_CONTENT_REQUEST_BYTES);
    assert_eq!(
        code_of(
            json!({ "command": "file.writeText", "args": { "path": "main.tex", "text": huge, "version": version } })
        ),
        ErrorCode::PayloadTooLarge
    );
    let over_file_limit = "a".repeat(MAX_TEXT_BYTES as usize + 1);
    assert_eq!(
        code_of(
            json!({ "command": "file.writeText", "args": { "path": "main.tex", "text": over_file_limit, "version": version } })
        ),
        ErrorCode::FileTooLarge
    );
}

#[test]
fn rejects_qa_replies_with_both_or_neither_outcome() {
    let neither = json!({ "command": "qa.reply", "args": { "id": 1, "state": null, "error": null } });
    assert_eq!(code_of(neither), ErrorCode::InvalidRequest);
    let missing_id = json!({ "command": "qa.reply", "args": { "state": null, "error": null } });
    assert_eq!(code_of(missing_id), ErrorCode::InvalidRequest);
}

#[test]
fn rejects_unknown_commands() {
    assert_eq!(
        code_of(json!({ "command": "process.spawn", "args": { "task": 1, "program": "sh" } })),
        ErrorCode::InvalidRequest
    );
    assert_eq!(code_of(json!({ "command": "file.write", "args": { "path": "x" } })), ErrorCode::InvalidRequest);
    assert_eq!(code_of(json!({ "command": "qa.state", "args": { "text": true } })), ErrorCode::InvalidRequest);
    assert_eq!(code_of(json!({ "command": "" })), ErrorCode::InvalidRequest);
}

#[test]
fn rejects_payloads_that_are_not_command_objects() {
    for value in [json!(null), json!("workspace.open"), json!(42), json!([]), json!({})] {
        assert_eq!(code_of(value.clone()), ErrorCode::InvalidRequest, "{value}");
    }
}

#[test]
fn rejects_unknown_fields_at_every_level() {
    assert_eq!(code_of(json!({ "command": "workspace.open", "extra": true })), ErrorCode::InvalidRequest);
    assert_eq!(
        code_of(json!({ "command": "file.readText", "args": { "path": "main.tex", "mode": "w" } })),
        ErrorCode::InvalidRequest
    );
    // A command must not smuggle arguments, e.g. a program for toolchain.detect.
    assert_eq!(
        code_of(json!({ "command": "toolchain.detect", "args": { "task": 1, "program": "sh" } })),
        ErrorCode::InvalidRequest
    );
}

#[test]
fn rejects_wrong_types_and_missing_arguments() {
    assert_eq!(code_of(json!({ "command": "file.readText" })), ErrorCode::InvalidRequest);
    assert_eq!(code_of(json!({ "command": "file.readText", "args": {} })), ErrorCode::InvalidRequest);
    assert_eq!(code_of(json!({ "command": "file.readText", "args": { "path": 7 } })), ErrorCode::InvalidRequest);
    assert_eq!(code_of(json!({ "command": "file.readText", "args": { "path": ["a"] } })), ErrorCode::InvalidRequest);
    assert_eq!(
        code_of(json!({ "command": "diagnostics.report", "args": { "event": "x", "metrics": { "a": "fast" } } })),
        ErrorCode::InvalidRequest
    );
}

#[test]
fn rejects_empty_and_oversized_paths() {
    assert_eq!(code_of(json!({ "command": "file.readText", "args": { "path": "" } })), ErrorCode::InvalidRequest);
    let long = "a".repeat(MAX_PATH_BYTES + 1);
    assert_eq!(code_of(json!({ "command": "file.readText", "args": { "path": long } })), ErrorCode::InvalidRequest);
}

#[test]
fn rejects_oversized_requests_before_parsing() {
    let huge = "a".repeat(MAX_REQUEST_BYTES);
    assert_eq!(code_of(json!({ "command": "file.readText", "args": { "path": huge } })), ErrorCode::PayloadTooLarge);
}

#[test]
fn rejects_malformed_diagnostics() {
    let bad_event = json!({ "command": "diagnostics.report", "args": { "event": "Ready Now!", "metrics": {} } });
    assert_eq!(code_of(bad_event), ErrorCode::InvalidRequest);
    let metrics: serde_json::Map<String, serde_json::Value> = (0..200).map(|i| (format!("m{i}"), json!(1.0))).collect();
    let too_many = json!({ "command": "diagnostics.report", "args": { "event": "ready", "metrics": metrics } });
    assert_eq!(code_of(too_many), ErrorCode::InvalidRequest);
}

#[test]
fn parses_from_json_text_too() {
    assert_eq!(
        pendulum_core::contract::parse_request_str(r#"{"command":"workspace.open"}"#).unwrap(),
        Request::WorkspaceOpen
    );
    assert_eq!(pendulum_core::contract::parse_request_str("{not json").unwrap_err().code, ErrorCode::InvalidRequest);
}

#[test]
fn accepts_the_project_and_structure_commands() {
    let ok = |value: serde_json::Value| parse_request(value.clone()).unwrap_or_else(|e| panic!("{value}: {e}"));
    assert_eq!(
        ok(json!({ "command": "folder.list", "args": { "path": "" } })),
        Request::FolderList(FileArgs { path: "".into() })
    );
    ok(json!({ "command": "folder.list", "args": { "path": "chapters/deep" } }));
    ok(json!({ "command": "file.create", "args": { "path": "chapters/new.tex" } }));
    ok(json!({ "command": "folder.create", "args": { "path": "chapters/new" } }));
    ok(json!({ "command": "entry.move", "args": { "from": "a.tex", "to": "b/a.tex" } }));
    ok(json!({ "command": "entry.trash", "args": { "path": "a.tex" } }));
    ok(json!({ "command": "project.choose" }));
    ok(json!({ "command": "project.recent" }));
    ok(json!({ "command": "project.openRecent", "args": { "path": "/Users/me/Paper" } }));
    ok(json!({ "command": "project.forgetRecent", "args": { "path": "/Users/me/Paper" } }));
    ok(
        json!({ "command": "project.updateSettings", "args": { "mainFile": "thesis.tex", "engine": "xelatex", "bibliography": null } }),
    );
    ok(json!({ "command": "project.updateSettings", "args": {} }));
    ok(json!({ "command": "project.setBuildTrust", "args": { "trusted": true } }));
}

#[test]
fn checks_places_in_sources_and_pdfs() {
    let forward = |path: &str, line: i64| json!({ "command": "synctex.forward", "args": { "build": 1, "path": path, "line": line } });
    let reverse =
        |page: i64| json!({ "command": "synctex.reverse", "args": { "build": 1, "page": page, "x": 1.5, "y": -2 } });
    parse_request(forward("chapters/capítulo 1.tex", 1)).unwrap();
    parse_request(reverse(1)).unwrap();
    for bad in [forward("", 1), forward("main.tex", 0), forward("main.tex", -1), reverse(0), reverse(-1)] {
        assert_eq!(code_of(bad.clone()), ErrorCode::InvalidRequest, "{bad}");
    }
}

#[test]
fn rejects_malformed_project_and_structure_commands() {
    for value in [
        json!({ "command": "file.create", "args": { "path": "" } }),
        json!({ "command": "entry.trash", "args": { "path": "" } }),
        json!({ "command": "entry.move", "args": { "from": "a.tex" } }),
        json!({ "command": "entry.move", "args": { "from": "a.tex", "to": "" } }),
        json!({ "command": "entry.move", "args": { "from": "a.tex", "to": "b.tex", "overwrite": true } }),
        json!({ "command": "project.choose", "args": { "path": "/etc" } }),
        json!({ "command": "project.openRecent", "args": { "path": "" } }),
        json!({ "command": "project.updateSettings", "args": { "engine": "tectonic" } }),
        json!({ "command": "project.setBuildTrust" }),
        json!({ "command": "project.setBuildTrust", "args": { "trusted": "yes" } }),
        json!({ "command": "project.setBuildTrust", "args": { "trusted": true, "path": "/elsewhere" } }),
        json!({ "command": "project.updateSettings", "args": { "mainFile": "" } }),
        json!({ "command": "project.updateSettings", "args": { "shell": "rm -rf" } }),
    ] {
        assert_eq!(code_of(value.clone()), ErrorCode::InvalidRequest, "{value}");
    }
    let long = "a".repeat(pendulum_core::contract::MAX_LOCATION_BYTES + 1);
    assert_eq!(
        code_of(json!({ "command": "project.openRecent", "args": { "path": long } })),
        ErrorCode::InvalidRequest
    );
}
