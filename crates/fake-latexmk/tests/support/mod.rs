//! Builds test projects the way the app does: its latexmk command, inside its sandbox.

#![allow(dead_code)] // each test file uses a part of it

pub mod app;

use fake_latexmk::projects::{Engine as ProjectEngine, mirror_subdirs};
use pendulum_core::build::{self, Build, TexInstallation};
use pendulum_core::managed::ManagedTex;
use pendulum_core::process::ToolchainSearch;
use pendulum_core::sandbox::{Finished, Limits};
use pendulum_core::settings::{Bibliography, Engine};
use pendulum_core::toolchain::detect;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::AtomicBool;

/// Where to look for TeX: on this computer, or first in the TeX Live that `tests/managed_tex.rs` installed in
/// the data folder `PENDULUM_MANAGED_TEX`.
pub fn tex_search() -> ToolchainSearch {
    let search = ToolchainSearch::from_environment();
    let Some(data) = std::env::var_os("PENDULUM_MANAGED_TEX") else { return search };
    let with_managed = ManagedTex::new(data).search(&search);
    assert_ne!(with_managed.dirs, search.dirs, "PENDULUM_MANAGED_TEX has no installation");
    with_managed
}

pub fn tex_installation() -> &'static TexInstallation {
    static TEX: OnceLock<TexInstallation> = OnceLock::new();
    TEX.get_or_init(|| {
        let search = tex_search();
        let toolchain = detect(&search);
        TexInstallation::locate(&toolchain, &search)
            .unwrap_or_else(|e| panic!("the TeX installation can't be located: {e}\n{toolchain:#?}"))
    })
}

/// The folders the app would keep for one project, outside it.
pub struct BuildFolders {
    pub output: PathBuf,
    pub cache: PathBuf,
}

impl BuildFolders {
    pub fn create(work: &Path, project: &Path) -> Self {
        let folders = Self { output: work.join("out"), cache: work.join("cache") };
        fs::create_dir_all(&folders.cache).unwrap();
        // latexmk only creates one level of folders for nested `\include`s.
        mirror_subdirs(project, &folders.output).expect("mirror subdirs");
        folders
    }
}

pub fn build(project: &Path, main: &str, engine: ProjectEngine, trust_settings: bool, folders: &BuildFolders) -> Build {
    Build {
        project: project.to_path_buf(),
        main_file: main.to_string(),
        engine: match engine {
            ProjectEngine::Pdflatex => Engine::Pdflatex,
            ProjectEngine::Xelatex => Engine::Xelatex,
            ProjectEngine::Lualatex => Engine::Lualatex,
        },
        bibliography: Bibliography::Auto,
        trust_settings,
        afresh: false,
        output: folders.output.clone(),
        cache: folders.cache.clone(),
    }
}

pub fn app_build(
    project: &Path,
    main: &str,
    engine: ProjectEngine,
    trust_settings: bool,
    folders: &BuildFolders,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Finished {
    let build = build(project, main, engine, trust_settings, folders);
    build::run(&build, tex_installation(), limits, cancel)
        .unwrap_or_else(|e| panic!("{main}: the build didn't run: {e}"))
}
