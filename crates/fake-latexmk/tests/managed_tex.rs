//! Installs the app's own TeX Live for real: hundreds of megabytes from the internet, so only when
//! `PENDULUM_MANAGED_TEX` names a data folder to put it in. `platform-smoke.yml` does that on every platform,
//! and `docs/managed-tex.md` has what it measured.
//!
//! ```text
//! export PENDULUM_MANAGED_TEX="/some/folder"
//! cargo test -p fake-latexmk --test managed_tex installs -- --ignored --nocapture
//! cargo test -p fake-latexmk --test managed_tex extends -- --ignored --nocapture
//! cargo test -p fake-latexmk --test real_tex --test security     # with that installation
//! cargo test -p fake-latexmk --test managed_tex removes -- --ignored --nocapture
//! ```
//!
//! `PENDULUM_TEX_MIRROR` takes the place of the sites it downloads from.

use pendulum_core::contract::{BuildOutcome, BuildReport};
use pendulum_core::managed::snapshot::Snapshot;
use pendulum_core::managed::{ManagedTex, ManagedTexStatus, ManagedTexStep, ManagedTexTask};
use pendulum_core::process::ToolchainSearch;
use pendulum_core::sandbox::{Limits, system_dirs};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use support::app::App;

mod support;

const MB: f64 = 1e6;

fn data() -> PathBuf {
    std::env::var_os("PENDULUM_MANAGED_TEX").expect("PENDULUM_MANAGED_TEX names a folder").into()
}

fn managed() -> Arc<ManagedTex> {
    let mut snapshot = Snapshot::pinned();
    if let Ok(mirror) = std::env::var("PENDULUM_TEX_MIRROR") {
        snapshot.mirrors = vec![mirror];
    }
    ManagedTex::with_snapshot(data(), snapshot)
}

/// Wait until it is done. `watch` gets every status until then. Returns how long each step took.
fn wait(tex: &ManagedTex, mut watch: impl FnMut(&ManagedTexStatus)) -> [(ManagedTexStep, f64); 3] {
    let mut times =
        [ManagedTexStep::Downloading, ManagedTexStep::Installing, ManagedTexStep::Finishing].map(|step| (step, 0.0));
    let mut before = Instant::now();
    loop {
        let status = tex.status();
        let Some(work) = &status.work else { return times };
        watch(&status);
        std::thread::sleep(Duration::from_millis(20));
        let time = before.elapsed();
        before += time;
        times.iter_mut().find(|(step, _)| *step == work.step).unwrap().1 += time.as_secs_f64();
    }
}

/// Whether the installation in the folder is one: a record of it, and nothing half done.
fn trees() -> Vec<String> {
    let names = fs::read_dir(data().join("tex")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
    let mut names: Vec<String> = names.filter(|name| name.starts_with("20")).collect();
    names.sort();
    names
}

fn compile(tex: &Arc<ManagedTex>, source: &str) -> BuildReport {
    let project = tempfile::tempdir().unwrap();
    fs::write(project.path().join("main.tex"), source).unwrap();
    // The system's own folders have the Perl that latexmk needs.
    let app = App::with_search(project.path(), ToolchainSearch::new(system_dirs()), Limits::default())
        .with_managed_tex(Arc::clone(tex));
    let report = app.build("manual");
    if report.outcome != BuildOutcome::Succeeded {
        eprintln!("{}", app.log());
    }
    report
}

#[test]
#[ignore = "downloads TeX Live"]
fn installs_a_managed_tex_live() {
    let tex = managed();
    assert_eq!(tex.status().installed, None, "the folder has an installation already");
    let offer = tex.status().offer;

    // Interrupted: nothing counts as installed, and what was downloaded is kept.
    tex.install().unwrap();
    wait(&tex, |status| {
        if status.work.as_ref().unwrap().done > 40_000_000 {
            tex.cancel();
        }
    });
    let status = tex.status();
    assert_eq!((status.installed, status.problem), (None, None));
    assert!(status.offer.kept_bytes > 30_000_000, "{:?}", status.offer);
    assert_eq!(trees(), [""; 0]);
    let kept = status.offer.kept_bytes;

    let mut resumed_at = None;
    let mut total = 0;
    let started = Instant::now();
    tex.install().unwrap();
    let times = wait(&tex, |status| {
        let work = status.work.as_ref().unwrap();
        if work.step == ManagedTexStep::Downloading {
            total = work.total;
            if started.elapsed() > Duration::from_millis(1500) {
                resumed_at.get_or_insert(work.done);
            }
        }
    });
    let all = started.elapsed().as_secs_f64();
    let status = tex.status();
    assert_eq!(status.problem, None, "{}", fs::read_to_string(data().join("tex/setup.log")).unwrap_or_default());
    let installed = status.installed.expect("it is installed");
    assert!(!installed.outdated && !installed.damaged, "{installed:?}");
    assert_eq!(trees(), ["2025-1"]);
    let mb = |bytes: u64| bytes as f64 / MB;
    println!("MEASURED {} {}", std::env::consts::OS, std::env::consts::ARCH);
    println!("MEASURED download: {:.0} MB (offered: about {:.0} MB)", mb(total), mb(offer.download_bytes));
    println!("MEASURED on disk: {:.0} MB (offered: about {:.0} MB)", mb(installed.disk_bytes), mb(offer.disk_bytes));
    println!("MEASURED {} packages", installed.packages);
    println!("MEASURED kept after cancelling: {:.0} MB; soon after resuming: {:?} bytes", mb(kept), resumed_at);
    println!("MEASURED seconds, after resuming: {all:.0} {times:.0?}");
    for (what, real, offered) in
        [("download", total, offer.download_bytes), ("disk", installed.disk_bytes, offer.disk_bytes)]
    {
        assert!((real as f64 / offered as f64 - 1.0).abs() < 0.1, "the offer's {what} size is far off");
    }

    assert!(tex.shut_down(Duration::from_secs(5)));
}

#[test]
#[ignore = "downloads TeX Live"]
fn extends_a_managed_tex_live() {
    let tex = managed();
    let source = "\\documentclass{article}\\usepackage{chemfig}\\begin{document}\\chemfig{A-B}\\end{document}\n";
    let report = compile(&tex, source);
    assert_eq!(report.outcome, BuildOutcome::Failed);
    assert_eq!(report.missing_files, ["chemfig.sty"]);
    // It needs another one, which TeX Live's database doesn't say.
    for name in ["chemfig", "simplekv"] {
        let report = compile(&tex, source);
        let found = tex.find_packages(&report.missing_files).unwrap();
        assert_eq!(found.iter().map(|package| package.name.as_str()).collect::<Vec<_>>(), [name]);
        let started = Instant::now();
        tex.add_packages(vec![name.into()]).unwrap();
        assert_eq!(tex.status().work.unwrap().kind, ManagedTexTask::AddPackages);
        wait(&tex, |_| {});
        println!("MEASURED adding a package: {:.1} seconds", started.elapsed().as_secs_f64());
        let status = tex.status();
        assert_eq!(status.problem, None, "{}", fs::read_to_string(data().join("tex/setup.log")).unwrap_or_default());
        assert_eq!(status.installed.unwrap().unfinished, [""; 0]);
    }
    assert_eq!(compile(&tex, source).outcome, BuildOutcome::Succeeded);
    assert_eq!(tex.find_packages(&["chemfig.sty".into()]).unwrap(), []);
    assert!(tex.shut_down(Duration::from_secs(5)));
}

#[test]
#[ignore = "downloads TeX Live"]
fn replaces_and_removes_a_managed_tex_live() {
    let tex = managed();
    let beside = data().join("My Thesis/main.tex");
    fs::create_dir_all(beside.parent().unwrap()).unwrap();
    fs::write(&beside, "Mine").unwrap();
    assert_eq!(trees(), ["2025-1"]);

    // As an update does. What the user added is there again.
    tex.install().unwrap();
    wait(&tex, |_| {});
    assert_eq!(tex.status().problem, None);
    assert_eq!(trees(), ["2025-2"]);
    assert_eq!(tex.find_packages(&["chemfig.sty".into()]).unwrap(), []);
    let report = compile(&tex, "\\documentclass{article}\\usepackage{chemfig}\\begin{document}A\\end{document}\n");
    assert_eq!(report.outcome, BuildOutcome::Succeeded);

    let started = Instant::now();
    tex.remove().unwrap();
    wait(&tex, |_| {});
    let status = tex.status();
    assert_eq!((status.installed, status.problem, status.offer.kept_bytes), (None, None, 0));
    println!("MEASURED removing: {:.1} seconds", started.elapsed().as_secs_f64());
    assert_eq!(trees(), [""; 0]);
    assert_eq!(size(&data().join("tex")), 0, "only empty lock files are left");
    assert_eq!(fs::read_to_string(beside).unwrap(), "Mine");
    assert!(tex.shut_down(Duration::from_secs(5)));
}

fn size(dir: &Path) -> u64 {
    let entries = fs::read_dir(dir).unwrap().map(|entry| entry.unwrap().path());
    entries.map(|path| if path.is_dir() { size(&path) } else { fs::metadata(path).unwrap().len() }).sum()
}
