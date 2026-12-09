//! The committed TypeScript bindings and JSON Schema must match the Rust contract.
//! Set `PENDULUM_UPDATE_CONTRACT=1` (or run `npm run contract`) to regenerate them.

use pendulum_core::artifacts::{SCHEMA_PATH, TYPESCRIPT_PATH, json_schema, typescript_bindings};
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn check(rel: &str, expected: String) {
    let path = repo_root().join(rel);
    if std::env::var_os("PENDULUM_UPDATE_CONTRACT").is_some() {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, &expected).unwrap();
        return;
    }
    let actual = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
    assert!(actual == expected, "{rel} is stale: run `npm run contract` and commit the result");
}

#[test]
fn typescript_bindings_are_current() {
    check(TYPESCRIPT_PATH, typescript_bindings());
}

#[test]
fn json_schema_is_current() {
    check(SCHEMA_PATH, json_schema());
}
