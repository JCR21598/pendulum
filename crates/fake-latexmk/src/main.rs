//! Test-only stand-in for `latexmk`.
//!
//! Reads `fake-latexmk.json` next to the path it was launched by (so it works even when the caller
//! runs with a cleared environment, as `pendulum-core::process` does), optionally sleeps or hangs
//! with a child process, writes saved log/artifact files into `-outdir`, prints saved stdout and
//! stderr, and exits with the configured exit code.

use fake_latexmk::scenario::{FakeScenario, RecordedInvocation};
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
        && !scenario.hang
        && let Some(ver) = &scenario.version
    {
        if scenario.delay_ms > 0 {
            thread::sleep(Duration::from_millis(scenario.delay_ms));
        }
        println!("Latexmk, John Collins, Fake. Version {ver}");
        return ExitCode::SUCCESS;
    }

    if scenario.hang {
        if let Some(pid_file) = &scenario.pid_file {
            // Spawn a child in the same process group so callers can verify process-group kills.
            if let Ok(child) = Command::new(&exe).arg(SLEEP_CHILD_FLAG).spawn() {
                // Callers may kill this process as soon as the file appears, so it must appear complete.
                let partial = format!("{pid_file}.partial");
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

    let outdir = parse_outdir(&args).unwrap_or_else(|| PathBuf::from("."));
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
