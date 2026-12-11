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

use crate::error::{CoreError, ErrorCode};
use crate::files::read_text;
use crate::scope::{EntryKind, Scope};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use ts_rs::TS;

pub const SETTINGS_FILE: &str = "pendulum.json";
/// The format version this build reads and writes.
pub const SETTINGS_VERSION: u64 = 1;
/// Largest settings file read; real ones are a few lines.
const MAX_SETTINGS_BYTES: u64 = 64 * 1024;
/// The main file used when the settings don't name one and it exists.
const DEFAULT_MAIN: &str = "main.tex";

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
        has_file: false,
        writable: true,
        issues: Vec::new(),
    };
    let fields = match read_object(scope) {
        Ok(Some(fields)) => {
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

    let fallback = default_main(scope);
    let using = |fallback: &Option<String>| match fallback {
        Some(main) => format!("Using {main}."),
        None => "Choose a main file in the file tree.".to_string(),
    };
    let named = match main_override {
        Some(main) => Some(Value::String(main.to_string())),
        None => fields.get("mainFile").cloned(),
    };
    settings.main_file = match named {
        None => {
            if fallback.is_none() {
                issue("mainFile", "There is no main.tex and no single .tex file at the top level. Choose a main file in the file tree.".into());
            }
            fallback
        }
        Some(Value::String(main)) => match check_main(scope, &main) {
            // Reported at its real location, so a name through a linked folder opens the file at
            // the one path the file tree shows and moves keep up to date.
            Ok(()) => Some(scope.physical_path(&main).unwrap_or(main)),
            Err(e) => {
                issue("mainFile", format!("The main file can't be used: {}. {}", e.message, using(&fallback)));
                fallback
            }
        },
        Some(other) => {
            issue(
                "mainFile",
                format!("mainFile should be a path like \"thesis.tex\", not {other}. {}", using(&fallback)),
            );
            fallback
        }
    };
    settings.issues.extend(issues);
    settings
}

/// Apply `update` to `pendulum.json`, creating it if needed. Refuses while the file can't be read
/// in full, so a hand-written file is never clobbered.
pub fn update(scope: &Scope, update: &SettingsUpdate) -> Result<(), CoreError> {
    if let Some(main) = &update.main_file {
        check_main(scope, main)?;
    }
    let existing = read_object(scope).map_err(|issue| {
        CoreError::new(
            ErrorCode::InvalidRequest,
            format!("{SETTINGS_FILE} can't be changed until it is fixed: {}", issue.message),
        )
    })?;
    let exists = existing.is_some();
    let mut fields = existing.unwrap_or_default();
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
    if exists {
        scope.replace(SETTINGS_FILE, text.as_bytes())
    } else {
        scope.create_file_with(SETTINGS_FILE, text.as_bytes())
    }
}

/// The settings file's fields: `None` when there is no file, an issue when it can't be used.
fn read_object(scope: &Scope) -> Result<Option<Map<String, Value>>, SettingsIssue> {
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
    Ok(Some(fields))
}

/// A main file must be an existing `.tex` file inside the project.
fn check_main(scope: &Scope, main: &str) -> Result<(), CoreError> {
    if !main.to_ascii_lowercase().ends_with(".tex") {
        return Err(CoreError::invalid(format!("{main} is not a .tex file")));
    }
    scope.resolve(main).map(drop)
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
