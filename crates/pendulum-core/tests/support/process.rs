//! Tests with more than one running app: the test program starts itself again to play the other one.
//!
//! A part is a test that does nothing unless it was started by [`start`], which runs only that test.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

const PART: &str = "PENDULUM_TEST_PART";

/// The other app, ended at the latest when this is dropped.
pub struct App {
    child: Child,
    output: BufReader<std::process::ChildStdout>,
}

/// Run the test called `part` in a process of its own, giving it `args`.
pub fn start(part: &str, args: &[&Path]) -> App {
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", part, "--nocapture"])
        .env(PART, std::env::join_paths(args).unwrap())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let output = BufReader::new(child.stdout.take().unwrap());
    App { child, output }
}

/// What [`start`] was given, or `None` when this is the test run itself.
pub fn args() -> Option<Vec<PathBuf>> {
    std::env::var_os(PART).map(|args| std::env::split_paths(&args).collect())
}

/// Tell the test how far this part is.
pub fn say(line: &str) {
    println!("\npart: {line}");
}

impl App {
    /// Wait until the part says something, and return it.
    pub fn hear(&mut self) -> String {
        let mut line = String::new();
        loop {
            line.clear();
            assert_ne!(self.output.read_line(&mut line).unwrap(), 0, "the other app ended without a word");
            if let Some(said) = line.strip_prefix("part: ") {
                return said.trim_end().to_string();
            }
        }
    }

    /// End it the way a crash does, with no chance to clean up.
    pub fn kill(mut self) {
        self.child.kill().unwrap();
        self.child.wait().unwrap();
    }

    /// Wait for it to end by itself, without a failure.
    #[allow(dead_code)] // not every test file that uses this module has such a part
    pub fn finish(mut self) {
        let _ = std::io::copy(&mut self.output, &mut std::io::sink());
        assert!(self.child.wait().unwrap().success());
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
