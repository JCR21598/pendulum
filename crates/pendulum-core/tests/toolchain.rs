//! TeX detection: which installation is there, where each program is, what version it reports, and
//! what stops a project with given settings from building. Installs are faked with small scripts
//! laid out like TeX Live, MacTeX and MiKTeX.

#[cfg(unix)]
use pendulum_core::process::Program;
#[cfg(unix)]
use pendulum_core::settings::{Bibliography, Engine, ProjectSettings};
use pendulum_core::toolchain::{DistributionKind, MIN_TEX_LIVE, classify};
use std::path::Path;

mod support;

#[cfg(unix)]
fn settings(engine: Engine, bibliography: Bibliography) -> ProjectSettings {
    ProjectSettings {
        file: "pendulum.json".into(),
        main_file: Some("main.tex".into()),
        engine,
        bibliography,
        main_candidates: vec![],
        has_file: true,
        writable: true,
        issues: vec![],
    }
}

#[test]
fn classifies_installations_from_their_banners() {
    let tl = classify(
        "pdfTeX 3.141592653-2.6-1.40.29 (TeX Live 2026)\n",
        Path::new("/usr/local/texlive/2026/bin/x86_64-linux/pdflatex"),
    )
    .unwrap();
    assert_eq!((tl.kind, tl.version.as_deref(), tl.supported), (DistributionKind::TexLive, Some("2026"), true));

    let brew = classify("pdfTeX 3.14 (TeX Live 2026/Homebrew)\n", Path::new("/opt/homebrew/bin/pdflatex")).unwrap();
    assert_eq!((brew.kind, brew.version.as_deref()), (DistributionKind::TexLive, Some("2026")));

    let mactex = classify("XeTeX 3.14 (TeX Live 2025)\n", Path::new("/Library/TeX/texbin/xelatex")).unwrap();
    assert_eq!(
        (mactex.kind, mactex.version.as_deref(), mactex.supported),
        (DistributionKind::MacTex, Some("2025"), true)
    );

    let miktex = classify(
        "MiKTeX-pdfTeX 4.19 (MiKTeX 24.1)\n",
        Path::new("C:/Program Files/MiKTeX/miktex/bin/x64/pdflatex.exe"),
    )
    .unwrap();
    assert_eq!(
        (miktex.kind, miktex.version.as_deref(), miktex.supported),
        (DistributionKind::Miktex, Some("24.1"), true)
    );

    let old_miktex = classify("MiKTeX-pdfTeX 2.9.6 (MiKTeX 2.9.7000)\n", Path::new("C:/MiKTeX/pdflatex.exe")).unwrap();
    assert!(!old_miktex.supported);
    let old_tl =
        classify(&format!("pdfTeX 3.14 (TeX Live {})\n", MIN_TEX_LIVE - 1), Path::new("/usr/bin/pdflatex")).unwrap();
    assert!(!old_tl.supported);

    assert_eq!(classify("pdfTeX 3.14 (some other TeX)\n", Path::new("/usr/bin/pdflatex")), None);
}

#[cfg(unix)]
mod installs {
    use super::*;
    use pendulum_core::process::ToolchainSearch;
    use pendulum_core::sandbox::{IsolationCapability, Unavailable};
    use pendulum_core::toolchain::{Severity, ToolState, ToolchainStatus, detect};
    use std::fs;
    use std::path::PathBuf;

    /// A fake program: logs its arguments next to itself, then prints `banner` (or fails).
    fn program(dir: &Path, program: Program, banner: Option<&str>) {
        let body = match banner {
            Some(banner) => format!("echo '{banner}'"),
            None => "echo 'Can't locate Perl' >&2; exit 2".to_string(),
        };
        support::write_script(&dir.join(program.name()), &format!("echo \"$*\" >> \"$0.args\"\n{body}"));
    }

    /// A whole TeX Live-style install in `dir`, with banners naming `release` (`TeX Live 2026`).
    fn install(dir: &Path, release: &str, skip: &[Program]) {
        fs::create_dir_all(dir).unwrap();
        let banners = [
            (Program::Latexmk, "Latexmk, John Collins, 15 June 2025. Version 4.87".to_string()),
            (Program::Pdflatex, format!("pdfTeX 3.141592653-2.6-1.40.29 ({release})")),
            (Program::Xelatex, format!("XeTeX 3.141592653-2.6-0.999998 ({release})")),
            (Program::Lualatex, format!("This is LuaHBTeX, Version 1.24.0 ({release})")),
            (Program::Bibtex, format!("BibTeX 0.99e ({release})")),
            (Program::Biber, "biber version: 2.22".to_string()),
            (Program::Synctex, "This is SyncTeX command line utility, version 1.5".to_string()),
        ];
        for (p, banner) in banners {
            if !skip.contains(&p) {
                program(dir, p, Some(&banner));
            }
        }
    }

    fn status(dirs: &[PathBuf], settings: &ProjectSettings) -> ToolchainStatus {
        support::starting(|| detect(&ToolchainSearch::new(dirs.to_vec()))).status(settings, &Ok(()))
    }

    fn defaults() -> ProjectSettings {
        settings(Engine::Pdflatex, Bibliography::Auto)
    }

    /// All but latexmk and pdfLaTeX. macOS checks every new script before its first run, so the
    /// tests that don't need them leave them out.
    const EXTRAS: &[Program] =
        &[Program::Xelatex, Program::Lualatex, Program::Bibtex, Program::Biber, Program::Synctex];

    #[test]
    fn a_missing_sandbox_is_an_error_that_blocks_builds() {
        let root = tempfile::tempdir().unwrap();
        install(root.path(), "TeX Live 2026", EXTRAS);
        let toolchain = support::starting(|| detect(&ToolchainSearch::new(vec![root.path().to_path_buf()])));
        assert!(toolchain.status(&defaults(), &Ok(())).isolated);

        let missing = Unavailable { capability: IsolationCapability::Files, why: "Update the system.".into() };
        let status = toolchain.status(&defaults(), &Err(missing.into()));
        assert!(!status.isolated);
        let errors: Vec<_> = status.issues.iter().filter(|i| i.severity == Severity::Error).collect();
        assert_eq!(errors.len(), 1, "{errors:?}");
        let message = &errors[0].message;
        assert!(message.starts_with("Builds are blocked because"), "{message}");
        assert!(
            message.contains("which files a build can read") && message.ends_with("Update the system."),
            "{message}"
        );
    }

    /// Without it, nothing says which folders to open to the sandbox.
    #[test]
    fn isolation_needs_kpsewhich_and_a_supported_distribution() {
        let check = |release: &str, kpsewhich: Option<&str>| {
            let root = tempfile::tempdir().unwrap();
            install(root.path(), release, EXTRAS);
            if let Some(output) = kpsewhich {
                support::write_script(&root.path().join("kpsewhich"), &format!("echo '{output}'"));
            }
            let search = ToolchainSearch::new(vec![root.path().to_path_buf()]);
            support::starting(|| detect(&search).check_isolation(&search)).map_err(|e| e.message)
        };
        assert_eq!(check("TeX Live 2026", Some("/usr/share:$TEXMFDEBIAN")), Ok(()));
        assert!(check("TeX Live 2026", None).unwrap_err().contains("kpsewhich"));
        assert!(check("MiKTeX 24.1", Some("/usr/share")).unwrap_err().contains("Install TeX Live"));
        let home = std::env::home_dir().unwrap();
        let home = home.parent().unwrap().display().to_string();
        assert!(check("TeX Live 2026", Some(&home)).unwrap_err().contains("home folder"));
    }

    #[test]
    fn finds_a_tex_live_install_with_paths_and_versions() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("texlive/2026/bin/x86_64-linux");
        install(&bin, "TeX Live 2026", &[]);

        let status = status(std::slice::from_ref(&bin), &defaults());
        assert!(status.compatible);
        assert!(status.issues.is_empty(), "{:?}", status.issues);
        let distribution = status.distribution.unwrap();
        assert_eq!((distribution.kind, distribution.version.as_deref()), (DistributionKind::TexLive, Some("2026")));

        let versions: Vec<_> = status.tools.iter().map(|t| (t.program, t.state, t.version.as_deref())).collect();
        assert_eq!(
            versions,
            [
                (Program::Latexmk, ToolState::Ready, Some("4.87")),
                (Program::Pdflatex, ToolState::Ready, Some("3.141592653-2.6-1.40.29")),
                (Program::Xelatex, ToolState::Ready, Some("3.141592653-2.6-0.999998")),
                (Program::Lualatex, ToolState::Ready, Some("1.24.0")),
                (Program::Bibtex, ToolState::Ready, Some("0.99e")),
                (Program::Biber, ToolState::Ready, Some("2.22")),
                (Program::Synctex, ToolState::Ready, Some("1.5")),
            ]
        );
        for tool in &status.tools {
            assert_eq!(tool.path.as_deref(), Some(bin.join(tool.program.name()).to_str().unwrap()));
        }
    }

    #[test]
    fn detection_only_asks_for_versions_and_builds_nothing() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("bin");
        install(&bin, "TeX Live 2026", &[]);
        let project = tempfile::tempdir().unwrap();
        fs::write(project.path().join("main.tex"), "\\documentclass{article}").unwrap();

        status(std::slice::from_ref(&bin), &defaults());
        for p in Program::ALL {
            let args = fs::read_to_string(bin.join(format!("{}.args", p.name()))).unwrap();
            assert_eq!(args.trim(), p.version_args().join(" "), "{p:?}");
        }
        let mut written: Vec<_> = fs::read_dir(project.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
        written.sort();
        assert_eq!(written, ["main.tex"]);
    }

    #[test]
    fn paths_with_spaces_and_unicode_need_no_quoting() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("Program Files/TeX Live ü 2026/bin; echo pwned");
        install(&bin, "TeX Live 2026", &[]);

        let status = status(std::slice::from_ref(&bin), &defaults());
        assert!(status.compatible, "{:?}", status.issues);
        let latexmk = &status.tools[0];
        assert_eq!(latexmk.path.as_deref(), Some(bin.join("latexmk").to_str().unwrap()));
        assert_eq!(latexmk.version.as_deref(), Some("4.87"));
        assert!(!root.path().join("pwned").exists());
    }

    #[test]
    fn takes_every_tool_from_the_install_latexmk_belongs_to() {
        let root = tempfile::tempdir().unwrap();
        let stray = root.path().join("stray");
        install(&stray, "TeX Live 2019", &[Program::Latexmk]);
        let texlive = root.path().join("texlive");
        install(&texlive, "TeX Live 2026", &[]);

        let status = status(&[stray.clone(), texlive.clone()], &defaults());
        for tool in &status.tools {
            assert!(tool.path.as_deref().unwrap().starts_with(texlive.to_str().unwrap()), "{tool:?}");
        }
        assert_eq!(status.distribution.unwrap().version.as_deref(), Some("2026"));
    }

    #[test]
    fn miktex_without_perl_explains_what_to_install() {
        let root = tempfile::tempdir().unwrap();
        let bin = root.path().join("MiKTeX/miktex/bin/x64");
        install(&bin, "MiKTeX 24.1", &[Program::Latexmk]);
        program(&bin, Program::Latexmk, None);

        let status = status(std::slice::from_ref(&bin), &defaults());
        assert_eq!(status.distribution.as_ref().unwrap().kind, DistributionKind::Miktex);
        assert!(!status.compatible);
        assert_eq!(status.tools[0].state, ToolState::Failed);
        let issue = &status.issues[0];
        assert_eq!((issue.severity, issue.program), (Severity::Error, Some(Program::Latexmk)));
        assert!(issue.message.contains("didn't run"), "{}", issue.message);
        assert!(issue.message.contains("Perl"), "{}", issue.message);
    }

    #[test]
    fn an_old_release_is_reported() {
        let root = tempfile::tempdir().unwrap();
        install(root.path(), "MiKTeX 2.9.7000", &[]);
        let status = status(&[root.path().to_path_buf()], &defaults());
        assert!(!status.distribution.unwrap().supported);
        assert!(
            status
                .issues
                .iter()
                .any(|i| i.severity == Severity::Warning && i.message.contains("older than Pendulum supports"))
        );
    }

    #[test]
    fn an_old_engine_from_another_install_is_not_hidden_by_a_current_one() {
        let root = tempfile::tempdir().unwrap();
        let (current, old) = (root.path().join("2026"), root.path().join("2019"));
        install(&current, "TeX Live 2026", &[Program::Xelatex]);
        install(&old, "TeX Live 2019", &[]);
        let dirs = [current, old];

        let xelatex = status(&dirs, &settings(Engine::Xelatex, Bibliography::None));
        let distribution = xelatex.distribution.unwrap();
        let found = (distribution.version.as_deref(), distribution.supported);
        assert_eq!(found, (Some("2019"), false), "{:#?}", xelatex.tools);
        assert_eq!(xelatex.issues.len(), 1, "{:?}", xelatex.issues);
        let issue = &xelatex.issues[0];
        assert_eq!((issue.setting.as_deref(), issue.program), (Some("engine"), Some(Program::Xelatex)));
        assert!(issue.message.contains("xelatex comes from TeX Live 2019, which is older"), "{}", issue.message);
        assert!(issue.message.contains("switch the project to pdflatex or lualatex"), "{}", issue.message);

        // A project on an engine of the current install has nothing to fix.
        let pdflatex = status(&dirs, &defaults());
        assert_eq!(pdflatex.distribution.unwrap().version.as_deref(), Some("2026"));
        assert!(pdflatex.issues.is_empty(), "{:?}", pdflatex.issues);
    }

    #[test]
    fn an_install_that_is_too_old_is_not_compatible_or_offered_instead() {
        let root = tempfile::tempdir().unwrap();
        install(root.path(), "TeX Live 2019", &[Program::Xelatex]);
        let status = status(&[root.path().to_path_buf()], &settings(Engine::Xelatex, Bibliography::None));
        assert!(!status.compatible);
        assert!(status.issues.iter().all(|i| !i.message.contains("switch the project")), "{:?}", status.issues);
    }

    #[test]
    fn bibliography_tools_from_another_install_are_reported() {
        let root = tempfile::tempdir().unwrap();
        let (current, other) = (root.path().join("2026"), root.path().join("2024"));
        install(&current, "TeX Live 2026", &[Program::Bibtex, Program::Biber]);
        install(&other, "TeX Live 2024", &[]);

        let dirs = [current.clone(), other.clone()];
        let mixed = status(&dirs, &defaults());
        assert_eq!(
            mixed.issues.iter().map(|i| i.program).collect::<Vec<_>>(),
            [Some(Program::Bibtex), Some(Program::Biber)]
        );
        assert!(mixed.issues[0].message.contains("bibtex comes from TeX Live 2024"), "{:?}", mixed.issues);
        // Biber's banner names no release, so its folder says which install it is.
        assert!(mixed.issues[1].message.contains(other.to_str().unwrap()), "{:?}", mixed.issues);
        assert!(status(&dirs, &settings(Engine::Pdflatex, Bibliography::None)).issues.is_empty());

        // Biber on its own in another folder (a package manager's) belongs to no other install.
        let alone = root.path().join("alone");
        fs::create_dir(&alone).unwrap();
        program(&alone, Program::Biber, Some("biber version: 2.22"));
        let separate = status(&[current, alone], &settings(Engine::Pdflatex, Bibliography::Biber));
        assert!(separate.issues.is_empty(), "{:?}", separate.issues);
    }

    #[test]
    fn biber_beside_links_to_the_same_install_is_not_another_install() {
        let root = tempfile::tempdir().unwrap();
        let (texlive, package, shared) =
            (root.path().join("texlive"), root.path().join("biber/bin"), root.path().join("shared"));
        install(&texlive, "TeX Live 2026", &[Program::Biber]);
        fs::create_dir_all(&package).unwrap();
        program(&package, Program::Biber, Some("biber version: 2.22"));
        fs::create_dir(&shared).unwrap();
        for (p, from) in [(Program::Biber, &package), (Program::Pdflatex, &texlive)] {
            std::os::unix::fs::symlink(from.join(p.name()), shared.join(p.name())).unwrap();
        }
        let status = status(&[texlive, shared], &settings(Engine::Pdflatex, Bibliography::Biber));
        assert!(status.issues.is_empty(), "{:?}", status.issues);
    }

    #[test]
    fn a_folder_of_links_into_an_install_is_the_same_install() {
        let root = tempfile::tempdir().unwrap();
        let (links, texlive) = (root.path().join("links"), root.path().join("texlive"));
        install(&texlive, "TeX Live 2026", &[]);
        fs::create_dir(&links).unwrap();
        for p in [Program::Latexmk, Program::Pdflatex] {
            std::os::unix::fs::symlink(texlive.join(p.name()), links.join(p.name())).unwrap();
        }
        let status = status(&[links, texlive], &settings(Engine::Pdflatex, Bibliography::Biber));
        assert!(status.issues.is_empty(), "{:?}", status.issues);
    }

    #[test]
    fn nothing_installed_is_one_clear_error() {
        let empty = tempfile::tempdir().unwrap();
        let status = status(&[empty.path().to_path_buf()], &defaults());
        assert!(!status.compatible);
        assert_eq!(status.distribution, None);
        assert!(status.tools.iter().all(|t| t.state == ToolState::Missing && t.path.is_none()));
        assert_eq!(status.issues.len(), 1);
        assert!(status.issues[0].message.starts_with("No TeX installation was found."));
    }

    #[test]
    fn missing_latexmk_is_an_error_with_how_to_install_it() {
        let root = tempfile::tempdir().unwrap();
        install(root.path(), "TeX Live 2026", &[Program::Latexmk]);
        let status = status(&[root.path().to_path_buf()], &defaults());
        assert!(!status.compatible);
        let issue = status.issues.iter().find(|i| i.program == Some(Program::Latexmk)).unwrap();
        assert_eq!(issue.severity, Severity::Error);
        assert!(issue.message.contains("tlmgr install latexmk"), "{}", issue.message);
    }

    #[test]
    fn a_project_engine_that_is_missing_offers_the_installed_ones() {
        let root = tempfile::tempdir().unwrap();
        install(root.path(), "TeX Live 2026", &[Program::Xelatex, Program::Lualatex]);
        let status = status(&[root.path().to_path_buf()], &settings(Engine::Xelatex, Bibliography::Auto));
        assert!(status.compatible, "pdflatex can still build other projects");
        let issue = &status.issues[0];
        assert_eq!((issue.severity, issue.setting.as_deref()), (Severity::Error, Some("engine")));
        assert!(issue.message.contains("uses xelatex, which isn't installed"), "{}", issue.message);
        assert!(issue.message.contains("switch the project to pdflatex"), "{}", issue.message);
    }

    #[test]
    fn a_missing_bibliography_tool_is_an_error_only_when_chosen() {
        let root = tempfile::tempdir().unwrap();
        install(root.path(), "TeX Live 2026", &[Program::Biber]);
        let dirs = [root.path().to_path_buf()];

        let chosen = status(&dirs, &settings(Engine::Pdflatex, Bibliography::Biber));
        let issue = &chosen.issues[0];
        assert_eq!((issue.severity, issue.setting.as_deref()), (Severity::Error, Some("bibliography")));
        assert!(issue.message.contains("switch the bibliography to BibTeX"), "{}", issue.message);

        let auto = status(&dirs, &defaults());
        assert!(auto.issues.iter().all(|i| i.severity == Severity::Warning), "{:?}", auto.issues);
        assert!(auto.issues.iter().any(|i| i.program == Some(Program::Biber)));

        assert!(status(&dirs, &settings(Engine::Pdflatex, Bibliography::Bibtex)).issues.is_empty());
        assert!(status(&dirs, &settings(Engine::Pdflatex, Bibliography::None)).issues.is_empty());
    }

    #[test]
    fn missing_synctex_is_a_warning() {
        let root = tempfile::tempdir().unwrap();
        install(root.path(), "TeX Live 2026", &[Program::Synctex]);
        let status = status(&[root.path().to_path_buf()], &defaults());
        assert!(status.compatible);
        assert_eq!(status.issues.len(), 1);
        assert_eq!((status.issues[0].severity, status.issues[0].program), (Severity::Warning, Some(Program::Synctex)));
    }
}
