//! Test-only stand-in for `latexmk`.
//!
//! Reads `fake-latexmk.json` next to the path it was launched by (so it works even when the caller
//! runs with a cleared environment, as `pendulum-core::process` does), optionally sleeps or hangs
//! with a child process, writes saved log/artifact files into `-outdir`, prints saved stdout and
//! stderr, and exits with the configured exit code.

use fake_latexmk::scenario::{FakeScenario, RecordedInvocation, fake_pdf};
use fake_latexmk::typeset::typeset;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::thread;
use std::time::Duration;

const SLEEP_CHILD_FLAG: &str = "--pendulum-fake-sleep-child";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.first().map(String::as_str) == Some(SLEEP_CHILD_FLAG) {
        loop {
            thread::sleep(Duration::from_secs(60));
        }
    }

    let exe = match launch_path() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("fake-latexmk: could not locate own executable: {e}");
            return ExitCode::from(2);
        }
    };
    // One of the other programs of a TeX installation, staged next to latexmk.
    match exe.file_stem().and_then(|name| name.to_str()) {
        Some("kpsewhich") => {
            println!();
            return ExitCode::SUCCESS;
        }
        Some(engine @ ("pdflatex" | "xelatex" | "lualatex")) => {
            println!("{engine} 3.14 (TeX Live 2026)");
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    let config_path = exe.parent().unwrap_or_else(|| Path::new(".")).join("fake-latexmk.json");
    let config_text = match fs::read_to_string(&config_path) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("fake-latexmk: could not read {}: {e}", config_path.display());
            return ExitCode::from(2);
        }
    };
    let scenario: FakeScenario = match serde_json::from_str(&config_text) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("fake-latexmk: invalid scenario json: {e}");
            return ExitCode::from(2);
        }
    };

    if let Some(record_path) = &scenario.record_file {
        let entry = RecordedInvocation {
            args: args.clone(),
            cwd: std::env::current_dir().ok().map(|p| p.display().to_string()),
            shell_escape: std::env::var("shell_escape").ok(),
        };
        if let Ok(line) = serde_json::to_string(&entry)
            && let Ok(mut f) = OpenOptions::new().create(true).append(true).open(record_path)
        {
            let _ = writeln!(f, "{line}");
        }
    }

    if args.iter().any(|a| a == "-v" || a == "-version")
        && let Some(ver) = &scenario.version
    {
        if scenario.delay_ms > 0 {
            thread::sleep(Duration::from_millis(scenario.delay_ms));
        }
        println!("Latexmk, John Collins, Fake. Version {ver}");
        return ExitCode::SUCCESS;
    }

    let outdir = parse_outdir(&args).unwrap_or_else(|| PathBuf::from("."));
    if let Some(file) = &scenario.wait_for {
        while !Path::new(file).exists() {
            thread::sleep(Duration::from_millis(5));
        }
    }
    if let Some(file) = &scenario.fails_with
        && outdir.join(file).exists()
    {
        thread::sleep(Duration::from_millis(scenario.delay_ms));
        println!("{}/main.aux:3: File ended while scanning use of \\@newl@bel.", outdir.display());
        return ExitCode::from(12);
    }

    if scenario.hang {
        if let Some(pid_file) = &scenario.pid_file {
            // Spawn a child in the same process group so callers can verify process-group kills.
            if let Ok(child) = Command::new(&exe).arg(SLEEP_CHILD_FLAG).spawn() {
                // Callers may kill this process as soon as the file appears, so it must appear complete.
                let pid_file = outdir.join(pid_file);
                let partial = pid_file.with_extension("partial");
                let _ = fs::write(&partial, child.id().to_string()).and_then(|()| fs::rename(&partial, pid_file));
            }
        }
        loop {
            thread::sleep(Duration::from_secs(60));
        }
    }

    if scenario.delay_ms > 0 {
        thread::sleep(Duration::from_millis(scenario.delay_ms));
    }

    if scenario.pdf_from_main
        && let Err(e) = build_main(&args, &outdir)
    {
        eprintln!("fake-latexmk: could not build the document: {e}");
        return ExitCode::from(2);
    }
    if scenario.typesets
        && let Err(e) = typeset_main(&args, &outdir)
    {
        eprintln!("fake-latexmk: could not typeset the document: {e}");
        return ExitCode::from(2);
    }
    for (rel, content) in &scenario.output_files {
        let target = outdir.join(rel);
        if let Some(parent) = target.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Err(e) = fs::write(&target, content) {
            eprintln!("fake-latexmk: failed to write {}: {e}", target.display());
            return ExitCode::from(2);
        }
    }

    let line = [b'x'; 1024];
    for _ in 0..scenario.chatter_kib {
        let _ = std::io::stdout().write_all(&line);
        let _ = std::io::stderr().write_all(&line);
    }
    if !scenario.stdout.is_empty() {
        let _ = std::io::stdout().write_all(scenario.stdout.as_bytes());
        let _ = std::io::stdout().flush();
    }
    if !scenario.stderr.is_empty() {
        let _ = std::io::stderr().write_all(scenario.stderr.as_bytes());
        let _ = std::io::stderr().flush();
    }

    let code = u8::try_from(scenario.exit_code).unwrap_or(1);
    ExitCode::from(code)
}

/// Write what an engine would: `<stem>.pdf`, `.synctex.gz` and `.log`, and an `.aux` file for each
/// `\include`, for which the folder must be there.
fn build_main(args: &[String], outdir: &Path) -> std::io::Result<()> {
    let main = Path::new(args.last().expect("latexmk is given a main file"));
    let text = fs::read_to_string(main)?;
    let file = |extension: &str| outdir.join(main.file_stem().unwrap()).with_extension(extension);
    for part in text.split("\\include{").skip(1).filter_map(|rest| rest.split_once('}')) {
        fs::write(outdir.join(part.0).with_extension("aux"), "")?;
    }
    fs::write(file("pdf"), fake_pdf(&text))?;
    fs::write(file("synctex.gz"), format!("synctex of {text}"))?;
    fs::write(file("log"), "This is a fake engine\n")
}

fn typeset_main(args: &[String], outdir: &Path) -> std::io::Result<()> {
    let main = args.last().expect("latexmk is given a main file");
    let (pdf, synctex) = typeset(&std::env::current_dir()?, main)?;
    let file = |extension: &str| outdir.join(Path::new(main).file_stem().unwrap()).with_extension(extension);
    fs::write(file("pdf"), pdf)?;
    fs::write(file("synctex.gz"), synctex)?;
    fs::write(file("log"), "This is a fake engine\n")
}

/// The path this program was launched by. Tests launch it through a symlink in the folder that holds
/// the scenario file, and `current_exe` would follow that link on Linux.
fn launch_path() -> std::io::Result<PathBuf> {
    match std::env::args_os().next().map(PathBuf::from) {
        Some(path) if path.is_absolute() => Ok(path),
        _ => std::env::current_exe(),
    }
}

fn parse_outdir(args: &[String]) -> Option<PathBuf> {
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if let Some(rest) = arg.strip_prefix("-outdir=") {
            return Some(PathBuf::from(rest));
        }
        if let Some(rest) = arg.strip_prefix("--outdir=") {
            return Some(PathBuf::from(rest));
        }
        if arg == "-outdir" || arg == "--outdir" {
            return iter.next().map(PathBuf::from);
        }
    }
    None
}
