// Spawn the same engine pass N times from Rust; print per-run wall seconds.
use std::process::{Command, Stdio};
use std::time::Instant;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let n: usize = a[1].parse().unwrap();
    for _ in 0..n {
        let t = Instant::now();
        let s = Command::new(&a[3]).args(&a[4..]).current_dir(&a[2])
            .stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
        assert!(s.success());
        println!("{:.4}", t.elapsed().as_secs_f64());
    }
}
