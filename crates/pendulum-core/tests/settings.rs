//! `pendulum.json`: a small versioned file with the main file, engine and bibliography backend.
//! Missing values fall back to defaults; bad ones are reported and never silently rewritten.

use pendulum_core::error::ErrorCode;
use pendulum_core::scope::Scope;
use pendulum_core::settings::{Bibliography, Engine, SettingsUpdate, load, update};
use serde_json::{Value, json};
use std::fs;
use tempfile::TempDir;

fn project(files: &[(&str, &str)]) -> (TempDir, Scope) {
    let dir = tempfile::tempdir().unwrap();
    for (path, text) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let scope = Scope::new(dir.path()).unwrap();
    (dir, scope)
}

fn settings_json(dir: &TempDir) -> Value {
    serde_json::from_str(&fs::read_to_string(dir.path().join("pendulum.json")).unwrap()).unwrap()
}

fn issue_fields(scope: &Scope) -> Vec<Option<String>> {
    load(scope, None).issues.into_iter().map(|i| i.field).collect()
}

#[test]
fn without_a_file_the_defaults_apply() {
    let (_dir, scope) = project(&[("main.tex", ""), ("other.tex", "")]);
    let settings = load(&scope, None);
    assert_eq!(settings.main_file.as_deref(), Some("main.tex"));
    assert_eq!(settings.engine, Engine::Pdflatex);
    assert_eq!(settings.bibliography, Bibliography::Auto);
    assert!(!settings.has_file);
    assert!(settings.writable);
    assert!(settings.issues.is_empty());
}

#[test]
fn the_only_top_level_tex_file_is_the_default_main() {
    let (_dir, scope) = project(&[("thesis.tex", ""), ("chapters/one.tex", ""), ("refs.bib", "")]);
    assert_eq!(load(&scope, None).main_file.as_deref(), Some("thesis.tex"));
}

#[test]
fn no_obvious_main_file_is_reported() {
    let (_dir, scope) = project(&[("a.tex", ""), ("b.tex", "")]);
    let settings = load(&scope, None);
    assert_eq!(settings.main_file, None);
    assert_eq!(settings.issues[0].field.as_deref(), Some("mainFile"));
}

#[test]
fn reads_every_setting() {
    let file =
        json!({ "version": 1, "mainFile": "src/Thèse finale.tex", "engine": "xelatex", "bibliography": "biber" });
    let (_dir, scope) =
        project(&[("pendulum.json", &file.to_string()), ("src/Thèse finale.tex", ""), ("main.tex", "")]);
    let settings = load(&scope, None);
    assert_eq!(settings.main_file.as_deref(), Some("src/Thèse finale.tex"));
    assert_eq!(settings.engine, Engine::Xelatex);
    assert_eq!(settings.bibliography, Bibliography::Biber);
    assert!(settings.has_file && settings.writable && settings.issues.is_empty());
}

#[test]
fn bad_values_are_reported_and_replaced_by_defaults() {
    let file =
        json!({ "version": 1, "mainFile": "missing.tex", "engine": "tectonic", "bibliography": 3, "colour": "blue" });
    let (_dir, scope) = project(&[("pendulum.json", &file.to_string()), ("main.tex", "")]);
    let settings = load(&scope, None);
    assert_eq!(settings.main_file.as_deref(), Some("main.tex"));
    assert_eq!(settings.engine, Engine::Pdflatex);
    assert_eq!(settings.bibliography, Bibliography::Auto);
    assert!(settings.writable, "a file with bad values can still be corrected through updates");
    let mut fields: Vec<_> = settings.issues.iter().map(|i| i.field.clone().unwrap()).collect();
    fields.sort();
    assert_eq!(fields, ["bibliography", "colour", "engine", "mainFile"]);
    let main = settings.issues.iter().find(|i| i.field.as_deref() == Some("mainFile")).unwrap();
    assert!(main.message.contains("Using main.tex"), "{}", main.message);
}

#[test]
fn main_files_must_be_tex_files_inside_the_project() {
    for main in ["../outside.tex", "refs.bib", "/etc/passwd", "chapters", ".git/x.tex"] {
        let file = json!({ "version": 1, "mainFile": main });
        let (_dir, scope) = project(&[("pendulum.json", &file.to_string()), ("refs.bib", ""), ("chapters/a.tex", "")]);
        let settings = load(&scope, None);
        assert_eq!(settings.main_file, None, "{main}");
        assert_eq!(issue_fields(&scope).len(), 1, "{main}");
    }
}

#[test]
fn unreadable_files_are_reported_and_never_rewritten() {
    for text in ["{ not json", "[1, 2]", r#"{ "version": 2, "engine": "lualatex" }"#, r#"{ "version": "one" }"#] {
        let (dir, scope) = project(&[("pendulum.json", text), ("main.tex", "")]);
        let settings = load(&scope, None);
        assert_eq!(settings.engine, Engine::Pdflatex, "{text}");
        assert!(!settings.writable, "{text}");
        assert_eq!(settings.issues[0].field, None, "{text}");
        let err = update(&scope, &SettingsUpdate { engine: Some(Engine::Xelatex), ..Default::default() }).unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest, "{text}");
        assert_eq!(fs::read_to_string(dir.path().join("pendulum.json")).unwrap(), text);
    }
}

#[test]
fn a_newer_version_says_so() {
    let (_dir, scope) = project(&[("pendulum.json", r#"{ "version": 7 }"#)]);
    assert!(load(&scope, None).issues[0].message.contains("newer Pendulum"));
}

#[test]
fn a_missing_version_is_read_as_the_current_one() {
    let (dir, scope) = project(&[("pendulum.json", r#"{ "engine": "lualatex" }"#), ("main.tex", "")]);
    assert_eq!(load(&scope, None).engine, Engine::Lualatex);
    update(&scope, &SettingsUpdate::default()).unwrap();
    assert_eq!(settings_json(&dir), json!({ "version": 1, "engine": "lualatex" }));
}

#[test]
fn updates_create_the_file_with_a_version() {
    let (dir, scope) = project(&[("main.tex", ""), ("thesis.tex", "")]);
    update(&scope, &SettingsUpdate { main_file: Some("thesis.tex".into()), ..Default::default() }).unwrap();
    assert_eq!(settings_json(&dir), json!({ "version": 1, "mainFile": "thesis.tex" }));
    assert_eq!(load(&scope, None).main_file.as_deref(), Some("thesis.tex"));
}

#[test]
fn updates_change_only_the_given_settings_and_keep_unknown_keys() {
    let file = json!({ "version": 1, "mainFile": "main.tex", "engine": "xelatex", "custom": { "keep": true } });
    let (dir, scope) = project(&[("pendulum.json", &file.to_string()), ("main.tex", "")]);
    update(&scope, &SettingsUpdate { bibliography: Some(Bibliography::None), ..Default::default() }).unwrap();
    assert_eq!(
        settings_json(&dir),
        json!({ "version": 1, "mainFile": "main.tex", "engine": "xelatex", "bibliography": "none", "custom": { "keep": true } })
    );
}

#[test]
fn updates_reject_main_files_that_cannot_be_used() {
    let (dir, scope) = project(&[("main.tex", ""), ("refs.bib", "")]);
    for main in ["missing.tex", "refs.bib", "../x.tex"] {
        assert!(
            update(&scope, &SettingsUpdate { main_file: Some(main.into()), ..Default::default() }).is_err(),
            "{main}"
        );
    }
    assert!(!dir.path().join("pendulum.json").exists());
}

#[test]
fn a_host_override_takes_the_place_of_the_files_main() {
    let file = json!({ "version": 1, "mainFile": "main.tex" });
    let (_dir, scope) = project(&[("pendulum.json", &file.to_string()), ("main.tex", ""), ("other.tex", "")]);
    assert_eq!(load(&scope, Some("other.tex")).main_file.as_deref(), Some("other.tex"));
}

const DOC: &str = "% A paper\n\\documentclass[11pt]{article}\n\\begin{document}\nx\n\\end{document}\n";

#[test]
fn the_one_file_that_starts_a_document_is_the_main_file() {
    let (_dir, scope) = project(&[
        ("src/Thèse finale.tex", DOC),
        ("src/chapters/one.tex", "\\chapter{One}"),
        ("figures/plot.tex", "\\documentclass[tikz]{standalone}"),
        ("chapters/two.tex", "\\documentclass[../src/Thèse finale.tex]{subfiles}"),
        ("notes.tex", "% \\documentclass{article}\n\\section{x}"),
        ("main.tex", "\\input{src/chapters/one}"),
    ]);
    let settings = load(&scope, None);
    assert_eq!(settings.main_file.as_deref(), Some("src/Thèse finale.tex"));
    assert!(settings.main_candidates.is_empty());
    assert!(settings.issues.is_empty(), "{:?}", settings.issues);
}

#[test]
fn several_documents_need_a_choice_that_is_saved() {
    let files = [("paper.tex", DOC), ("slides/talk.tex", "\\documentclass{beamer}"), ("main.tex", DOC)];
    let (dir, scope) = project(&files);
    let settings = load(&scope, None);
    assert_eq!(settings.main_file, None);
    assert_eq!(settings.main_candidates, ["main.tex", "paper.tex", "slides/talk.tex"]);
    assert_eq!(settings.issues.len(), 1);
    assert!(settings.issues[0].message.starts_with("3 files could be the main file"), "{:?}", settings.issues);

    update(&scope, &SettingsUpdate { main_file: Some("slides/talk.tex".into()), ..Default::default() }).unwrap();
    // Opening the project again reads the choice back from pendulum.json.
    let reopened = Scope::new(dir.path()).unwrap();
    let settings = load(&reopened, None);
    assert_eq!(settings.main_file.as_deref(), Some("slides/talk.tex"));
    assert!(settings.main_candidates.is_empty());
    assert!(settings.issues.is_empty(), "{:?}", settings.issues);
}

/// One document, then enough chapters that the search stops before whatever comes last.
fn too_many_files(last: (&str, &str)) -> (TempDir, Scope) {
    let (dir, scope) = project(&[("000-paper.tex", DOC), last]);
    for i in 0..200 {
        fs::write(dir.path().join(format!("chapter-{i:03}.tex")), "\\chapter{One}").unwrap();
    }
    (dir, scope)
}

#[test]
fn a_search_cut_short_asks_instead_of_picking_the_one_document_it_found() {
    let (_dir, scope) = too_many_files(("zzz-slides.tex", DOC));
    let settings = load(&scope, None);
    assert_eq!(settings.main_file, None);
    assert_eq!(settings.main_candidates, ["000-paper.tex"]);
    let message = &settings.issues[0].message;
    assert!(message.contains("too large to search in full") && message.contains("000-paper.tex"), "{message}");

    // The choice may be a file the search didn't reach, and settles it.
    update(&scope, &SettingsUpdate { main_file: Some("zzz-slides.tex".into()), ..Default::default() }).unwrap();
    let settings = load(&scope, None);
    assert_eq!(settings.main_file.as_deref(), Some("zzz-slides.tex"));
    assert!(settings.issues.is_empty(), "{:?}", settings.issues);
}

#[test]
fn a_search_cut_short_does_not_fall_back_to_main_tex_either() {
    let (dir, scope) = too_many_files(("main.tex", "% no class here"));
    fs::remove_file(dir.path().join("000-paper.tex")).unwrap();
    fs::write(dir.path().join("zzz-slides.tex"), DOC).unwrap();
    let settings = load(&scope, None);
    assert_eq!(settings.main_file, None);
    assert_eq!(settings.main_candidates, ["main.tex"]);
}

#[test]
fn a_folder_too_large_to_list_in_full_needs_a_choice() {
    let (dir, scope) = project(&[("paper.tex", DOC)]);
    fs::create_dir(dir.path().join("data")).unwrap();
    for i in 0..=pendulum_core::scope::MAX_LIST_ENTRIES {
        fs::write(dir.path().join(format!("data/{i}.csv")), "").unwrap();
    }
    let settings = load(&scope, None);
    assert_eq!(settings.main_file, None);
    assert_eq!(settings.main_candidates, ["paper.tex"]);
}

#[test]
fn deeply_nested_documents_are_found() {
    let deep = "a/b/c/d/e/f/g/h/talk.tex";
    let (_dir, scope) = project(&[("paper.tex", DOC), (deep, DOC)]);
    let settings = load(&scope, None);
    assert_eq!(settings.main_file, None);
    assert_eq!(settings.main_candidates, ["paper.tex", deep]);
}

#[test]
fn a_stale_main_file_falls_back_to_the_candidates() {
    let file = json!({ "version": 1, "mainFile": "gone.tex" });
    let (_dir, scope) = project(&[("pendulum.json", &file.to_string()), ("a.tex", DOC), ("b.tex", DOC)]);
    let settings = load(&scope, None);
    assert_eq!(settings.main_file, None);
    assert_eq!(settings.main_candidates, ["a.tex", "b.tex"]);
    assert!(settings.issues[0].message.contains("can't be used"), "{:?}", settings.issues);
    assert!(settings.issues[0].message.contains("2 files could be the main file"), "{:?}", settings.issues);
}

#[test]
fn existing_projects_without_settings_find_their_main_files() {
    // Most of the repository's test projects have no pendulum.json. Each lists its main files; a project
    // with one gets it, a project with several (BibTeX and Biber variants) asks for a choice.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/test-projects");
    let mut checked = 0;
    for entry in fs::read_dir(&root).unwrap() {
        let dir = entry.unwrap().path();
        let Ok(expected) = fs::read_to_string(dir.join("expected.json")) else { continue };
        if dir.join("pendulum.json").exists() {
            continue;
        }
        let expected: Value = serde_json::from_str(&expected).unwrap();
        let mut mains: Vec<String> = expected["mains"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m.as_str().unwrap().to_string())
            .filter(|m| dir.join(m).is_file())
            .collect();
        mains.sort();

        let settings = load(&Scope::new(&dir).unwrap(), None);
        let name = dir.display();
        if let [only] = mains.as_slice() {
            assert_eq!(settings.main_file.as_ref(), Some(only), "{name}");
            assert!(settings.issues.is_empty(), "{name}: {:?}", settings.issues);
        } else {
            assert_eq!(settings.main_file, None, "{name}");
            assert_eq!(settings.main_candidates, mains, "{name}");
        }
        checked += 1;
    }
    assert!(checked >= 5, "only {checked} test projects checked");
}
