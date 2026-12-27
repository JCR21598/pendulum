//! The webview's only privilege is `core_call`. These checks keep anyone from quietly widening it
//! with a filesystem, shell or process plugin, or a capability that grants more.

use serde_json::Value;
use std::path::PathBuf;

fn read(rel: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap()
}

#[test]
fn capabilities_grant_only_the_core_command() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("capabilities");
    let files: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(files.len(), 1, "add new capabilities deliberately and update this test: {files:?}");
    let capability: Value = serde_json::from_str(&read("capabilities/default.json")).unwrap();
    assert_eq!(capability["permissions"], serde_json::json!(["allow-core-call"]));
    assert_eq!(capability["windows"], serde_json::json!(["main"]));
    assert!(capability.get("remote").is_none(), "remote origins must not get IPC access");
}

#[test]
fn no_plugins_are_installed() {
    let manifest = read("Cargo.toml");
    assert!(!manifest.contains("tauri-plugin-"), "plugins widen what the webview can reach");
    let config: Value = serde_json::from_str(&read("tauri.conf.json")).unwrap();
    assert!(config.get("plugins").is_none_or(|p| p.as_object().is_some_and(|o| o.is_empty())));
}

#[test]
fn the_content_security_policy_is_strict() {
    let config: Value = serde_json::from_str(&read("tauri.conf.json")).unwrap();
    let csp = &config["app"]["security"]["csp"];
    assert_eq!(csp["default-src"], "'self'");
    // WebAssembly only from the app's own files, for the image decoders of PDF.js. JavaScript's `eval` stays off.
    assert_eq!(csp["script-src"], "'self' 'wasm-unsafe-eval'");
    assert_eq!(csp["object-src"], "'none'");
    // Only the app's own files and Tauri's IPC endpoints: no network access from the webview.
    let connect: Vec<&str> = csp["connect-src"].as_str().unwrap().split_whitespace().collect();
    assert!(connect.iter().all(|src| ["'self'", "ipc:", "http://ipc.localhost"].contains(src)), "{connect:?}");
    assert_eq!(config["app"]["withGlobalTauri"], Value::Null, "the API must not be exposed on window");
}
