//! QA mode's automation server must never reach builds given to users. It is compiled only with
//! the `qa` Cargo feature; these checks keep release builds from enabling it.

use serde_json::Value;
use std::path::PathBuf;

fn read(rel: &str) -> String {
    std::fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(rel)).unwrap()
}

#[test]
fn release_builds_do_not_enable_the_qa_feature() {
    let manifest: toml_like::Manifest = toml_like::parse(&read("Cargo.toml"));
    assert!(manifest.default_features.iter().all(|f| f != "qa"), "qa must not be a default feature");

    let config: Value = serde_json::from_str(&read("tauri.conf.json")).unwrap();
    let config_text = config.to_string();
    assert!(!config_text.contains("\"qa\""), "tauri.conf.json must not enable QA mode: {config_text}");

    let package: Value = serde_json::from_str(&read("../package.json")).unwrap();
    for (name, script) in package["scripts"].as_object().unwrap() {
        let script = script.as_str().unwrap();
        if script.contains("tauri build") || name.starts_with("build") {
            assert!(!script.contains("qa"), "the {name} script must not build QA mode: {script}");
        }
    }
}

#[test]
fn release_builds_do_not_include_fake_latexmk() {
    for rel in ["Cargo.toml", "../crates/pendulum-core/Cargo.toml"] {
        let deps = toml_like::dependencies_section(&read(rel));
        assert!(
            !deps.contains("fake-latexmk") && !deps.contains("fake_latexmk"),
            "{rel} [dependencies] must not include fake-latexmk"
        );
    }

    let config: Value = serde_json::from_str(&read("tauri.conf.json")).unwrap();
    let config_text = config.to_string();
    assert!(!config_text.contains("fake-latexmk"), "tauri.conf.json must not bundle fake-latexmk");
    assert!(!config_text.contains("test-projects"), "tauri.conf.json must not bundle test-projects");

    let package: Value = serde_json::from_str(&read("../package.json")).unwrap();
    for (name, script) in package["scripts"].as_object().unwrap() {
        let script = script.as_str().unwrap();
        if script.contains("tauri build") || name.starts_with("build") {
            assert!(!script.contains("fake-latexmk"), "the {name} script must not build fake-latexmk: {script}");
        }
    }
}

/// Just enough TOML reading for `[features]` and `[dependencies]` checks.
mod toml_like {
    pub struct Manifest {
        pub default_features: Vec<String>,
    }

    pub fn parse(text: &str) -> Manifest {
        let mut in_features = false;
        let mut default_features = Vec::new();
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_features = line == "[features]";
            } else if in_features && let Some(list) = line.strip_prefix("default") {
                let list = list.trim_start().trim_start_matches('=').trim();
                default_features =
                    list.trim_matches(['[', ']']).split(',').map(|f| f.trim().trim_matches('"').to_string()).collect();
            }
        }
        Manifest { default_features }
    }

    pub fn dependencies_section(text: &str) -> String {
        let mut in_deps = false;
        let mut out = String::new();
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_deps =
                    line == "[dependencies]" || (line.starts_with("[target.") && line.ends_with(".dependencies]"));
            } else if in_deps && !line.starts_with('#') {
                out.push_str(line);
                out.push('\n');
            }
        }
        out
    }
}
