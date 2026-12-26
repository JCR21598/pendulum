//! A project's shared compile settings, kept in `pendulum.json` at the project root so they travel
//! with the project (unlike recent projects, which stay on this machine; see [`crate::recent`]).
//!
//! ```json
//! { "version": 1, "mainFile": "thesis.tex", "engine": "xelatex", "bibliography": "biber" }
//! ```
//!
//! Every field is optional. Reading never fails: a missing file or field means the default, and an
//! unreadable file or a bad value becomes a [`SettingsIssue`] the UI shows, with the default used in
//! its place. A file Pendulum can't fully understand (invalid JSON, a newer version) is never
//! rewritten; updates keep any keys they don't know.
//!
//! Without a usable `mainFile`, the main file is the one `.tex` file that starts a document
//! (`\documentclass`). When several do, none is picked: the UI asks the user, and the choice is
//! saved here so it holds when the project is opened again. The same goes for a project too large
//! to search in full, where a file that wasn't looked at might start a document too.

use crate::error::{CoreError, ErrorCode};
use crate::files::{read_text, version_of};
use crate::scope::{EntryKind, Scope};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::VecDeque;
use std::io::Read;
use ts_rs::TS;

pub const SETTINGS_FILE: &str = "pendulum.json";
/// The format version this build reads and writes.
pub const SETTINGS_VERSION: u64 = 1;
/// Largest settings file read; real ones are a few lines.
const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
/// The main file used when the settings don't name one, no file starts a document, and it exists.
const DEFAULT_MAIN: &str = "main.tex";
/// Limits on the search for files that start a document: how many folders it lists, how many
/// `.tex` files it opens, and how much of each it reads.
const SCAN_MAX_FOLDERS: usize = 1_000;
const SCAN_MAX_FILES: usize = 200;
const SCAN_MAX_BYTES: u64 = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    #[default]
    Pdflatex,
    Xelatex,
    Lualatex,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Bibliography {
    /// Whatever the document needs: latexmk runs BibTeX or Biber when the build asks for it.
    #[default]
    Auto,
    Bibtex,
    Biber,
    /// Never run a bibliography tool.
    None,
}

/// The settings in effect: `pendulum.json` with defaults filled in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSettings {
    /// The document to compile, relative to the project folder. `null` when there is none to use.
    pub main_file: Option<String>,
    pub engine: Engine,
    pub bibliography: Bibliography,
    /// When the user has to choose the main file, the files found that could be it: several start a
    /// document, or the project is too large to search in full. Empty otherwise.
    pub main_candidates: Vec<String>,
    /// The canonical path of `pendulum.json`, as `file.readText` names it: elsewhere in the project
    /// when it is a link.
    pub file: String,
    /// Whether `pendulum.json` exists.
    pub has_file: bool,
    /// Whether updates may write `pendulum.json`: false while it can't be read in full.
    pub writable: bool,
    /// Problems found while reading, each with what was used instead.
    pub issues: Vec<SettingsIssue>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct SettingsIssue {
    /// The setting concerned (`mainFile`, `engine`, ...), or `null` for the file as a whole.
    pub field: Option<String>,
    pub message: String,
}

/// Changes to the shared settings. Fields left out (`null`) stay as they are.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsUpdate {
    #[serde(default)]
    pub main_file: Option<String>,
    #[serde(default)]
    pub engine: Option<Engine>,
    #[serde(default)]
    pub bibliography: Option<Bibliography>,
}

/// Read the settings, with `main_override` (from the host, e.g. QA's `--main`) taking the place
/// of the file's `mainFile`.
pub fn load(scope: &Scope, main_override: Option<&str>) -> ProjectSettings {
    let mut settings = ProjectSettings {
        main_file: None,
        engine: Engine::default(),
        bibliography: Bibliography::default(),
        main_candidates: Vec::new(),
        file: scope.canonical_path(SETTINGS_FILE).unwrap_or_else(|_| SETTINGS_FILE.into()),
        has_file: false,
        writable: true,
        issues: Vec::new(),
    };
    let fields = match read_object(scope) {
        Ok(Some((fields, _))) => {
            settings.has_file = true;
            fields
        }
        Ok(None) => Map::new(),
        Err(issue) => {
            settings.has_file = true;
            settings.writable = false;
            settings.issues.push(issue);
            Map::new()
        }
    };
    let mut issues = Vec::new();
    let mut issue = |field: &str, message: String| {
        issues.push(SettingsIssue { field: Some(field.to_string()), message });
    };

    for key in fields.keys() {
        if !matches!(key.as_str(), "version" | "mainFile" | "engine" | "bibliography") {
            issue(key, format!("\"{key}\" isn't a setting this version of Pendulum knows, so it is ignored."));
        }
    }
    if let Some(value) = fields.get("engine") {
        match serde_json::from_value(value.clone()) {
            Ok(engine) => settings.engine = engine,
            Err(_) => issue(
                "engine",
                format!(
                    "engine {value} isn't supported. Use \"pdflatex\", \"xelatex\" or \"lualatex\". Using pdflatex."
                ),
            ),
        }
    }
    if let Some(value) = fields.get("bibliography") {
        match serde_json::from_value(value.clone()) {
            Ok(bibliography) => settings.bibliography = bibliography,
            Err(_) => issue(
                "bibliography",
                format!(
                    "bibliography {value} isn't supported. Use \"auto\", \"bibtex\", \"biber\" or \"none\". Using auto."
                ),
            ),
        }
    }

    let named = match main_override {
        Some(main) => Some(Value::String(main.to_string())),
        None => fields.get("mainFile").cloned(),
    };
    // Why the named main file can't be used; `None` when nothing is named.
    let problem = match named {
        None => None,
        Some(Value::String(main)) => match check_main(scope, &main) {
            // Reported at its real location, so a name through a linked folder opens the file at
            // the one path the file tree shows and moves keep up to date.
            Ok(()) => {
                settings.main_file = Some(scope.physical_path(&main).unwrap_or(main));
                settings.issues.extend(issues);
                return settings;
            }
            Err(e) => Some(format!("The main file can't be used: {}.", e.message)),
        },
        Some(other) => Some(format!("mainFile should be a path like \"thesis.tex\", not {other}.")),
    };

    // No usable main file is named, so look for one.
    let DocumentFiles { files, complete } = document_files(scope);
    let (main, candidates) = match files.as_slice() {
        // A file that wasn't looked at might start a document too, so nothing is picked.
        [] if !complete => (None, default_main(scope).into_iter().collect()),
        _ if !complete => (None, files),
        [] => (default_main(scope), Vec::new()),
        [only] => (Some(only.clone()), Vec::new()),
        _ => (None, files),
    };
    let next = match (&main, problem.is_some()) {
        (Some(main), true) => format!("Using {main}."),
        (Some(_), false) => String::new(),
        (None, _) if !complete => {
            let found = match candidates.as_slice() {
                [] => String::new(),
                files => format!(" Found so far: {}.", files.join(", ")),
            };
            format!(
                "This project is too large to search in full for its main file.{found} Choose which file Pendulum builds; any .tex file can be chosen in the file tree."
            )
        }
        (None, _) if !candidates.is_empty() => format!(
            "{} files could be the main file: {}. Choose which one Pendulum builds.",
            candidates.len(),
            candidates.join(", ")
        ),
        (None, true) => "Choose a main file in the file tree.".into(),
        (None, false) => "No file starts a document with \\documentclass, and there is no main.tex or single .tex file at the top level. Choose a main file in the file tree.".into(),
    };
    let message = [problem.unwrap_or_default(), next].join(" ").trim().to_string();
    if !message.is_empty() {
        issue("mainFile", message);
    }
    settings.main_file = main;
    settings.main_candidates = candidates;
    settings.issues.extend(issues);
    settings
}

type Fields = Map<String, Value>;

/// How often to start over when something else writes `pendulum.json` during an update.
const UPDATE_TRIES: usize = 5;

/// Apply `update` to `pendulum.json`, creating it if needed. Refuses while the file can't be read
/// in full, so a hand-written file is never clobbered. What another program writes meanwhile is kept
/// too: the update is then made to that.
pub fn update(scope: &Scope, update: &SettingsUpdate) -> Result<(), CoreError> {
    update_around(scope, update, || {})
}

/// `meanwhile` is called between reading the file and writing it, for tests to change it then.
fn update_around(scope: &Scope, update: &SettingsUpdate, mut meanwhile: impl FnMut()) -> Result<(), CoreError> {
    if let Some(main) = &update.main_file {
        check_main(scope, main)?;
    }
    let mut tries = 1;
    loop {
        match update_once(scope, update, &mut meanwhile) {
            Err(e)
                if tries < UPDATE_TRIES
                    && matches!(e.code, ErrorCode::ChangedOnDisk | ErrorCode::AlreadyExists | ErrorCode::NotFound) =>
            {
                tries += 1;
            }
            result => return result,
        }
    }
}

/// Fails if the file is changed, created or removed between reading and writing it.
fn update_once(scope: &Scope, update: &SettingsUpdate, meanwhile: &mut impl FnMut()) -> Result<(), CoreError> {
    let existing = read_object(scope).map_err(|issue| {
        CoreError::new(
            ErrorCode::InvalidRequest,
            format!("{SETTINGS_FILE} can't be changed until it is fixed: {}", issue.message),
        )
    })?;
    let (mut fields, version) = match existing {
        Some((fields, version)) => (fields, Some(version)),
        None => (Fields::new(), None),
    };
    fields.insert("version".into(), Value::from(SETTINGS_VERSION));
    let mut set = |key: &str, value: Value| {
        fields.insert(key.into(), value);
    };
    if let Some(main) = &update.main_file {
        set("mainFile", Value::String(main.clone()));
    }
    if let Some(engine) = update.engine {
        set("engine", serde_json::to_value(engine).expect("enums serialize"));
    }
    if let Some(bibliography) = update.bibliography {
        set("bibliography", serde_json::to_value(bibliography).expect("enums serialize"));
    }
    let mut text = serde_json::to_string_pretty(&Value::Object(fields)).expect("JSON values serialize");
    text.push('\n');
    meanwhile();
    match version {
        Some(version) => scope.replace_version(SETTINGS_FILE, text.as_bytes(), &version),
        None => scope.create_file_with(SETTINGS_FILE, text.as_bytes()),
    }
}

/// The settings file's fields and the version they are from: `None` when there is no file, an issue
/// when it can't be used.
fn read_object(scope: &Scope) -> Result<Option<(Fields, String)>, SettingsIssue> {
    let whole = |message: String| SettingsIssue { field: None, message };
    let text = match read_text(scope, SETTINGS_FILE, MAX_SETTINGS_BYTES) {
        Ok(text) => text,
        Err(e) if e.code == ErrorCode::NotFound => return Ok(None),
        Err(e) => {
            return Err(whole(format!("{SETTINGS_FILE} could not be read ({}). The defaults are used.", e.message)));
        }
    };
    let value: Value = serde_json::from_str(&text).map_err(|e| {
        whole(format!(
            "{SETTINGS_FILE} isn't valid JSON (line {}, column {}). The defaults are used until it is fixed.",
            e.line(),
            e.column()
        ))
    })?;
    let Value::Object(fields) = value else {
        return Err(whole(format!(
            "{SETTINGS_FILE} should hold a JSON object. The defaults are used until it is fixed."
        )));
    };
    match fields.get("version") {
        // A file written by hand may leave it out; it is added on the next update.
        None => {}
        Some(Value::Number(n)) if n.as_u64() == Some(SETTINGS_VERSION) => {}
        Some(Value::Number(n)) if n.as_u64().is_some_and(|v| v > SETTINGS_VERSION) => {
            return Err(whole(format!(
                "{SETTINGS_FILE} is version {n}, from a newer Pendulum. Its settings are ignored and it won't be changed. Update Pendulum to use them."
            )));
        }
        Some(other) => {
            return Err(whole(format!(
                "{SETTINGS_FILE} has version {other}; this Pendulum reads version {SETTINGS_VERSION}. The defaults are used until it is fixed."
            )));
        }
    }
    Ok(Some((fields, version_of(text.as_bytes()))))
}

/// A main file must be an existing `.tex` file inside the project.
fn check_main(scope: &Scope, main: &str) -> Result<(), CoreError> {
    if !main.to_ascii_lowercase().ends_with(".tex") {
        return Err(CoreError::invalid(format!("{main} is not a .tex file")));
    }
    scope.resolve(main).map(drop)
}

/// The files found by [`document_files`].
struct DocumentFiles {
    files: Vec<String>,
    /// The whole project was searched. When false, files that weren't looked at may start a
    /// document too.
    complete: bool,
}

/// The `.tex` files that start a document, shallowest first. Classes for parts of a document
/// (`standalone` figures, `subfiles` chapters) don't count. The search is bounded (see
/// [`SCAN_MAX_FOLDERS`] and [`SCAN_MAX_FILES`]) and says when it stopped short. Folders that can't
/// be read are passed over: a file in one couldn't be the main file anyway.
fn document_files(scope: &Scope) -> DocumentFiles {
    let mut files = Vec::new();
    let mut complete = true;
    let mut opened = 0;
    let mut listed = 0;
    let mut folders = VecDeque::from([String::new()]);
    while let Some(folder) = folders.pop_front() {
        if listed == SCAN_MAX_FOLDERS {
            return DocumentFiles { files, complete: false };
        }
        listed += 1;
        let Ok(listing) = scope.list(&folder) else { continue };
        complete &= !listing.truncated;
        for (name, kind) in listing.entries {
            let path = if folder.is_empty() { name.clone() } else { format!("{folder}/{name}") };
            match kind {
                EntryKind::Folder => folders.push_back(path),
                EntryKind::File if name.to_ascii_lowercase().ends_with(".tex") => {
                    if opened == SCAN_MAX_FILES {
                        return DocumentFiles { files, complete: false };
                    }
                    opened += 1;
                    if starts_document(scope, &path) {
                        files.push(path);
                    }
                }
                _ => {}
            }
        }
    }
    DocumentFiles { files, complete }
}

/// Whether the start of a file has an uncommented `\documentclass` for a whole document.
fn starts_document(scope: &Scope, path: &str) -> bool {
    let Ok(file) = scope.open(path) else { return false };
    let mut head = Vec::new();
    if file.take(SCAN_MAX_BYTES).read_to_end(&mut head).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&head);
    text.lines()
        .map(uncommented)
        .find_map(document_class)
        .is_some_and(|class| !matches!(class, "standalone" | "subfiles"))
}

/// A line without its `%` comment (an escaped `\%` is kept).
fn uncommented(line: &str) -> &str {
    let bytes = line.as_bytes();
    let end = (0..bytes.len()).find(|&i| bytes[i] == b'%' && (i == 0 || bytes[i - 1] != b'\\')).unwrap_or(bytes.len());
    &line[..end]
}

/// The class named by a `\documentclass[...]{class}` on this line.
fn document_class(line: &str) -> Option<&str> {
    let rest = &line[line.find("\\documentclass")? + "\\documentclass".len()..];
    let open = rest.find('{')?;
    let close = rest[open..].find('}')? + open;
    Some(rest[open + 1..close].trim())
}

/// `main.tex`, or else the only `.tex` file at the top level.
fn default_main(scope: &Scope) -> Option<String> {
    if scope.resolve(DEFAULT_MAIN).is_ok() {
        return Some(DEFAULT_MAIN.to_string());
    }
    let listing = scope.list("").ok()?;
    let mut tex = listing
        .entries
        .into_iter()
        .filter(|(name, kind)| *kind == EntryKind::File && name.to_ascii_lowercase().ends_with(".tex"))
        .map(|(name, _)| name);
    match (tex.next(), tex.next()) {
        (Some(only), None) => Some(only),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn engine(engine: Engine) -> SettingsUpdate {
        SettingsUpdate { engine: Some(engine), ..Default::default() }
    }

    #[test]
    fn an_update_keeps_what_another_program_writes_at_the_same_time() {
        for before in [None, Some(r#"{"version": 1}"#)] {
            let dir = tempfile::tempdir().unwrap();
            let file = dir.path().join(SETTINGS_FILE);
            if let Some(text) = before {
                fs::write(&file, text).unwrap();
            }
            let scope = Scope::new(dir.path()).unwrap();
            let mut other = Some(r#"{"version": 1, "engine": "xelatex", "bibliography": "biber"}"#);
            let write_once = || other.take().into_iter().for_each(|text| fs::write(&file, text).unwrap());
            update_around(&scope, &engine(Engine::Lualatex), write_once).unwrap();
            let settings = load(&scope, None);
            assert_eq!((settings.engine, settings.bibliography), (Engine::Lualatex, Bibliography::Biber));
        }
    }

    #[test]
    fn an_update_gives_up_on_a_file_that_never_rests() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(SETTINGS_FILE);
        fs::write(&file, r#"{"version": 1}"#).unwrap();
        let scope = Scope::new(dir.path()).unwrap();
        let mut n = 0;
        let write = || {
            n += 1;
            fs::write(&file, format!(r#"{{"version": 1, "note": {n}}}"#)).unwrap();
        };
        let error = update_around(&scope, &engine(Engine::Lualatex), write).unwrap_err();
        assert_eq!(error.code, ErrorCode::ChangedOnDisk);
        assert!(fs::read_to_string(&file).unwrap().contains(&UPDATE_TRIES.to_string()));
    }
}
