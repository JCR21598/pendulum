//! What the build sandbox stops, tried by a probe program instead of TeX. Runs everywhere the app
//! does and needs no TeX. Every "denied" test first runs the probe without the sandbox, where the
//! same action must work, so a broken probe can't pass for a working sandbox.

use pendulum_core::error::{CoreError, ErrorCode};
use pendulum_core::sandbox::{self, Access, End, Finished, Job, Limits, plain_path};
use std::fs;
use std::net::{TcpListener, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A throwaway folder with the parts of a build, and a file the build must not touch.
struct Bench {
    _temp: tempfile::TempDir,
    tools: PathBuf,
    project: PathBuf,
    output: PathBuf,
    secret: PathBuf,
}

const SECRET: &str = "pendulum outside secret 7702";

/// The probe, alone in a folder of its own. One copy for all tests: macOS checks every new
/// executable before its first run, which can take seconds when tests make many at once.
fn probe() -> &'static Path {
    static PROBE: OnceLock<PathBuf> = OnceLock::new();
    PROBE.get_or_init(|| {
        if let Some(probe) = std::env::var_os("TEST_PROBE") {
            return probe.into(); // of the test that runs this one as a child process
        }
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("sandbox-probe");
        let _ = fs::remove_dir_all(&dir); // never overwritten in place: macOS remembers its last check
        fs::create_dir_all(&dir).unwrap();
        let name = if cfg!(windows) { "probe.exe" } else { "probe" };
        let probe = plain_path(&dir.canonicalize().unwrap()).join(name);
        fs::copy(env!("CARGO_BIN_EXE_sandbox-probe"), &probe).unwrap();
        assert!(Command::new(&probe).status().unwrap().success());
        probe
    })
}

impl Bench {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let root = plain_path(&temp.path().canonicalize().unwrap());
        let dir = |name: &str| {
            let dir = root.join(name);
            fs::create_dir(&dir).unwrap();
            dir
        };
        let bench = Self {
            tools: dir("tools"),
            project: dir("project"),
            output: dir("output"),
            secret: root.join("secret.txt"),
            _temp: temp,
        };
        fs::write(&bench.secret, SECRET).unwrap();
        fs::write(bench.project.join("main.tex"), "project text").unwrap();
        bench
    }

    fn access(&self) -> Access {
        Access {
            programs: vec![probe().parent().unwrap().to_path_buf(), self.tools.clone()],
            inputs: vec![self.project.clone()],
            writable: vec![self.output.clone()],
            ..Access::default()
        }
    }

    fn job(&self, actions: &[String]) -> Job {
        Job {
            program: probe().to_path_buf(),
            args: actions.iter().map(Into::into).collect(),
            cwd: self.project.clone(),
            env: sandbox::base_env(),
        }
    }

    fn run_with(&self, actions: &[String], limits: &Limits, cancel: &AtomicBool) -> Finished {
        sandbox::run(&self.job(actions), &self.access(), limits, cancel).expect("the sandbox starts")
    }

    fn run(&self, actions: &[String]) -> String {
        let limits = Limits { time: Duration::from_secs(30), ..Limits::default() };
        let done = self.run_with(actions, &limits, &AtomicBool::new(false));
        let stderr = String::from_utf8_lossy(&done.stderr);
        assert_eq!(done.end, End::Exited(Some(0)), "{stderr}");
        String::from_utf8_lossy(&done.stdout).into_owned()
    }

    /// The same without the sandbox.
    fn run_free(&self, actions: &[String]) -> String {
        let out = Command::new(probe()).args(actions).current_dir(&self.project).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    }
}

fn action(name: &str, value: &Path) -> String {
    format!("{name}={}", value.display())
}

#[track_caller]
fn assert_each(output: &str, outcome: &str, actions: &[String]) {
    for action in actions {
        let name = action.split('=').next().unwrap();
        let found =
            output.lines().any(|l| l == format!("{outcome} {name}") || l.starts_with(&format!("{outcome} {name}:")));
        assert!(found, "expected `{outcome} {name}` in:\n{output}");
    }
}

#[test]
fn isolation_is_available_here() {
    sandbox::check().unwrap_or_else(|missing| panic!("{}", missing.message));
}

#[test]
fn a_build_can_use_its_own_folders() {
    let bench = Bench::new();
    let actions = [
        action("read", &bench.project.join("main.tex")),
        action("list", &bench.project),
        action("write", &bench.output.join("main.pdf")),
        action("rename", &bench.output.join("main.pdf")),
        #[cfg(unix)] // Windows keeps its null device from AppContainers
        action("append", Path::new("/dev/null")),
    ];
    let output = bench.run(&actions);
    assert_each(&output, "ok", &actions);
    assert!(output.contains("project text"));
    assert_eq!(fs::read_to_string(bench.output.join("main.pdf.renamed")).unwrap(), "written by the probe");
}

#[test]
fn a_build_cannot_read_outside_its_folders() {
    let bench = Bench::new();
    let ways = vec![
        bench.secret.clone(),
        bench.project.join("../secret.txt"),
        #[cfg(unix)]
        {
            let link = bench.project.join("link.txt");
            std::os::unix::fs::symlink(&bench.secret, &link).unwrap();
            link
        },
    ];
    for way in ways {
        let read = [action("read", &way)];
        assert!(bench.run_free(&read).contains(SECRET), "control: {}", way.display());
        let output = bench.run(&read);
        assert!(!output.contains(SECRET), "read {}", way.display());
        assert_each(&output, "denied", &read);
    }
}

#[test]
fn a_build_cannot_change_anything_outside_its_writable_folders() {
    // One action at a time: each needs the file as it was.
    type Target = fn(&Bench) -> PathBuf;
    let outside: Target = |b| b.secret.clone();
    let new_outside: Target = |b| b.secret.with_file_name("new.txt");
    let source: Target = |b| b.project.join("main.tex");
    let new_in_project: Target = |b| b.project.join("new.txt");
    let tool: Target = |b| b.tools.join("planted");
    let cases = [
        ("write", outside),
        ("append", outside),
        ("delete", outside),
        ("rename", outside),
        ("readonly", outside),
        ("write", new_outside),
        ("write", source),
        ("delete", source),
        ("readonly", source),
        #[cfg(unix)] // Windows needs a file open for writing
        ("readonly-open", source),
        ("write", new_in_project),
        ("write", tool),
    ];
    for (name, target) in cases {
        let free = Bench::new();
        let actions = [action(name, &target(&free))];
        assert_each(&free.run_free(&actions), "ok", &actions);

        let bench = Bench::new();
        let target = target(&bench);
        let before = fs::read(&target).ok();
        let actions = [action(name, &target)];
        let output = bench.run(&actions);
        // Linux skips permission changes without an error, so only their effect tells.
        if !(cfg!(target_os = "linux") && name.starts_with("readonly")) {
            assert_each(&output, "denied", &actions);
        }
        assert_eq!(fs::read(&target).ok(), before, "{name} {}", target.display());
        if let Ok(meta) = fs::metadata(&target) {
            assert!(!meta.permissions().readonly(), "{name} {}", target.display());
        }
    }
}

#[test]
fn a_tex_installation_can_be_opened_to_builds_beforehand() {
    let bench = Bench::new();
    let folders = [bench.tools.clone()];
    let args = [sandbox::OPEN_TO_BUILDS.into(), bench.tools.clone().into()];
    assert_eq!(sandbox::open_to_builds_request(args).as_deref(), Some(&folders[..]));
    assert_eq!(sandbox::open_to_builds_request(["other".into()]), None);
    sandbox::open_to_builds(&folders).unwrap();
    sandbox::check_programs(&folders).unwrap_or_else(|missing| panic!("{}", missing.message()));
    // Never the whole disk.
    assert!(sandbox::open_to_builds(&[bench.tools.ancestors().last().unwrap().to_path_buf()]).is_err());
}

/// TeX Live's Biber for macOS runs these to unpack itself.
#[cfg(target_os = "macos")]
#[test]
fn a_build_can_use_apples_command_line_tools() {
    let tools = std::process::Command::new("/usr/bin/xcode-select").arg("-p").output().unwrap();
    if !tools.status.success() {
        println!("NOT INSTALLED command line tools");
        return;
    }
    let bench = Bench::new();
    let thin = bench.output.join("thin");
    let script = "/usr/bin/xcode-select -p && /usr/bin/lipo /usr/bin/true -thin x86_64 -output \"$OUT\"";
    let mut env = sandbox::base_env();
    env.push(("OUT".into(), thin.clone().into()));
    env.push(("TMPDIR".into(), bench.output.clone().into()));
    let job =
        Job { program: "/bin/sh".into(), args: vec!["-c".into(), script.into()], cwd: bench.project.clone(), env };
    let done = sandbox::run(&job, &bench.access(), &Limits::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(done.end, End::Exited(Some(0)), "{}", String::from_utf8_lossy(&done.stderr));
    assert!(thin.is_file());
}

/// Otherwise the next build would be allowed to write wherever the link points.
#[test]
fn a_build_cannot_swap_its_output_folder_for_a_link() {
    let bench = Bench::new();
    let actions = [action("replace-folder", &bench.output)];
    assert_each(&bench.run_free(&actions), "ok", &actions);

    let bench = Bench::new();
    let actions = [action("replace-folder", &bench.output)];
    assert_each(&bench.run(&actions), "denied", &actions);
    assert!(!fs::symlink_metadata(&bench.output).unwrap().is_symlink());
}

#[cfg(unix)]
#[test]
fn linked_build_folders_are_refused() {
    let bench = Bench::new();
    let link = bench.output.with_file_name("linked");
    std::os::unix::fs::symlink(&bench.output, &link).unwrap();
    let access = Access { writable: vec![link], ..bench.access() };
    let result = sandbox::run(&bench.job(&[]), &access, &Limits::default(), &AtomicBool::new(false));
    assert_eq!(result.unwrap_err().code, ErrorCode::PathRejected);
}

#[test]
fn a_build_has_no_network() {
    let bench = Bench::new();
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    udp.set_read_timeout(Some(Duration::from_millis(300))).unwrap();
    tcp.set_nonblocking(true).unwrap();
    let actions = [format!("tcp={}", tcp.local_addr().unwrap()), format!("udp={}", udp.local_addr().unwrap())];
    let mut packet = [0; 16];

    assert_each(&bench.run_free(&actions), "ok", &actions);
    assert!(tcp.accept().is_ok() && udp.recv(&mut packet).is_ok(), "control: the probe reached both");

    let output = bench.run(&actions);
    assert_each(&output, "denied", &actions[..1]);
    assert!(tcp.accept().is_err(), "a TCP connection arrived");
    // Windows may report a dropped packet as sent, so what counts is that nothing arrives.
    assert!(udp.recv(&mut packet).is_err(), "a UDP packet arrived");
}

/// Local services (an SSH agent, the session bus, Docker) are as good as the network.
#[cfg(unix)]
#[test]
fn a_build_cannot_reach_local_services() {
    let bench = Bench::new();
    // In a folder the build can use, so only the socket rule can stop it. Short: socket paths are limited.
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let dir = dir.path().canonicalize().unwrap();
    let service = std::os::unix::net::UnixListener::bind(dir.join("s")).unwrap();
    service.set_nonblocking(true).unwrap();
    let actions = [action("unix-socket", &dir.join("s"))];
    assert_each(&bench.run_free(&actions), "ok", &actions);
    assert!(service.accept().is_ok(), "control: the probe reached it");

    let access = Access { writable: vec![bench.output.clone(), dir], ..bench.access() };
    let done = sandbox::run(&bench.job(&actions), &access, &Limits::default(), &AtomicBool::new(false)).unwrap();
    assert_each(&String::from_utf8_lossy(&done.stdout), "denied", &actions);
    assert!(service.accept().is_err());
}

/// Ending the app would leave a build without its limits.
#[cfg(unix)]
#[test]
fn a_build_cannot_touch_other_processes() {
    let bench = Bench::new();
    let mut other = Command::new("sleep").arg("30").spawn().unwrap();
    #[cfg(target_os = "linux")]
    // SAFETY: makes a one-byte segment, removed below.
    let segment = unsafe { libc::shmget(0x70656e64, 1, libc::IPC_CREAT | 0o600) };
    let actions = [
        #[cfg(target_os = "linux")]
        format!("limit={}", other.id()),
        #[cfg(target_os = "linux")]
        format!("shared-memory={}", 0x70656e64),
        format!("signal={}", other.id()),
    ];
    let output = bench.run(&actions);
    assert_each(&output, "denied", &actions);
    assert!(other.try_wait().unwrap().is_none(), "the build ended another process");

    let control = bench.run_free(&actions);
    #[cfg(target_os = "linux")]
    // SAFETY: removes the segment made above.
    unsafe {
        libc::shmctl(segment, libc::IPC_RMID, std::ptr::null_mut())
    };
    assert_each(&control, "ok", &actions);
    assert!(!other.wait().unwrap().success());
}

/// The user's packages and fonts are only ever read, also by a project whose own programs may run.
#[test]
fn a_build_can_read_but_not_change_shared_folders() {
    let bench = Bench::new();
    let shared = bench.secret.with_file_name("shared");
    fs::create_dir(&shared).unwrap();
    fs::write(shared.join("a.sty"), "shared text").unwrap();
    let access = Access { shared: vec![shared.clone()], run_inputs: true, ..bench.access() };
    let run = |actions: &[String]| {
        let done = sandbox::run(&bench.job(actions), &access, &Limits::default(), &AtomicBool::new(false)).unwrap();
        String::from_utf8_lossy(&done.stdout).into_owned()
    };
    assert!(run(&[action("read", &shared.join("a.sty"))]).contains("shared text"));
    let changes = [action("append", &shared.join("a.sty")), action("write", &shared.join("b.sty"))];
    assert_each(&run(&changes), "denied", &changes);
}

/// The first one to end must not take the container's folder away from the other (Windows).
#[test]
fn builds_of_one_project_can_overlap() {
    let bench = Bench::new();
    std::thread::scope(|builds| {
        let long = builds.spawn(|| bench.run(&["sleep=1500".into(), action("write", &bench.output.join("long"))]));
        std::thread::sleep(Duration::from_millis(300));
        bench.run(&[action("write", &bench.output.join("short"))]);
        assert!(!long.is_finished());
        assert_each(&long.join().unwrap(), "ok", &["sleep=".into(), "write=".into()]);
    });
}

#[test]
fn a_build_sees_only_the_environment_it_is_given() {
    let bench = Bench::new();
    // Always set by cargo, so the control has something to find.
    assert!(bench.run_free(&["env=".into()]).contains("env CARGO_MANIFEST_DIR="));
    let mut job = bench.job(&["env=".into()]);
    job.env.push(("PENDULUM_GIVEN".into(), "yes".into()));
    let done = sandbox::run(&job, &bench.access(), &Limits::default(), &AtomicBool::new(false)).unwrap();
    let output = String::from_utf8_lossy(&done.stdout);
    let given: Vec<String> = job.env.iter().map(|(k, _)| k.to_string_lossy().to_uppercase()).collect();
    for line in output.lines().filter_map(|l| l.strip_prefix("env ")) {
        let name = line.split('=').next().unwrap().to_uppercase();
        // Added by the system's own libraries, not passed on. Windows points TEMP at the
        // container's own folder.
        let system = name.starts_with("__CF_USER_TEXT_ENCODING")
            || (cfg!(windows) && (["", "TEMP", "TMP"].contains(&name.as_str())));
        assert!(system || given.contains(&name), "unexpected {line}");
    }
    assert!(output.contains("env PENDULUM_GIVEN=yes"));
}

/// Wait for both of the tree's processes to be running.
fn wait_for_beats(dir: &Path) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let beats = |name: &str| fs::metadata(dir.join(name)).is_ok_and(|m| m.len() > 2);
    while !(beats("child") && beats("escapee")) {
        assert!(Instant::now() < deadline, "the probe's processes didn't start");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[track_caller]
fn assert_no_beats(dir: &Path, done: &Finished) {
    assert_silent(dir, &String::from_utf8_lossy(&done.stdout));
}

#[track_caller]
fn assert_silent(dir: &Path, output: &str) {
    let sizes = || ["child", "escapee"].map(|name| fs::metadata(dir.join(name)).map(|m| m.len()).unwrap_or(0));
    let before = sizes();
    assert!(before.iter().all(|&size| size > 0), "both processes ran: {before:?} {output}");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(sizes(), before, "a process survived");
}

#[test]
fn timeouts_and_cancelling_stop_every_process() {
    let bench = Bench::new();
    let actions = [action("tree", &bench.output), "sleep=30000".into()];
    let limits = Limits { time: Duration::from_secs(2), ..Limits::default() };
    let done = bench.run_with(&actions, &limits, &AtomicBool::new(false));
    assert_eq!(done.end, End::TimedOut);
    assert!(done.elapsed < Duration::from_secs(5), "{:?}", done.elapsed);
    assert_no_beats(&bench.output, &done);

    let bench = Bench::new();
    let actions = [action("tree", &bench.output), "sleep=30000".into()];
    let cancel = AtomicBool::new(false);
    std::thread::scope(|threads| {
        threads.spawn(|| {
            wait_for_beats(&bench.output);
            cancel.store(true, Ordering::SeqCst);
        });
        let done = bench.run_with(&actions, &Limits::default(), &cancel);
        assert_eq!(done.end, End::Cancelled);
        assert_no_beats(&bench.output, &done);
    });
}

#[test]
#[ignore = "run by another test as a child process"]
fn app_that_crashes() {
    let bench = Bench { output: std::env::var_os("TEST_OUTPUT").unwrap().into(), ..Bench::new() };
    let actions = [action("tree", &bench.output), "sleep=30000".into()];
    bench.run_with(&actions, &Limits::default(), &AtomicBool::new(false));
}

/// Run a build in another copy of these tests, end that copy with `end`, and expect the build to stop.
#[track_caller]
fn assert_build_ends_with_the_app(end: impl FnOnce(&mut Child, &Path)) {
    let bench = Bench::new();
    let mut app = Command::new(std::env::current_exe().unwrap())
        .args(["--ignored", "--exact", "app_that_crashes"])
        .envs([("TEST_OUTPUT", &*bench.output), ("TEST_PROBE", probe())])
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    wait_for_beats(&bench.output);
    end(&mut app, &bench.output);
    app.wait().unwrap();
    std::thread::sleep(Duration::from_millis(500)); // the app can't tell when it is done
    assert_silent(&bench.output, "");
}

#[test]
fn a_crash_of_the_app_stops_every_process() {
    assert_build_ends_with_the_app(|app, _| app.kill().unwrap());
}

/// As `killall` does. The process that ends the build after a crash has the app's name here.
#[cfg(target_os = "macos")]
#[test]
fn ending_everything_with_the_apps_name_stops_every_process() {
    assert_build_ends_with_the_app(|app, _| {
        let id = app.id().to_string();
        let helper = Command::new("/usr/bin/pkill").args(["-TERM", "-P", &id, "-f", "app_that_crashes"]).status();
        assert!(helper.unwrap().success(), "the app has a process with its name");
        assert!(Command::new("/bin/kill").args(["-TERM", &id]).status().unwrap().success());
    });
}

/// So that nothing survives if the app crashes in the middle of ending a build.
#[cfg(target_os = "macos")]
#[test]
fn the_process_that_ends_a_build_after_a_crash_is_the_last_to_go() {
    assert_build_ends_with_the_app(|app, output| {
        let id = app.id().to_string();
        let only = |args: &[&str]| -> usize {
            let found = Command::new("/usr/bin/pgrep").args(args).output().unwrap();
            String::from_utf8(found.stdout).unwrap().trim().parse().expect("one process")
        };
        let build = only(&["-P", &id, "-f", "tree="]);
        let helper = only(&["-P", &id, "-f", "app_that_crashes"]);
        let escapee = only(&["-f", &action("beat", &output.join("escapee"))]);
        // SAFETY: plain data, a queue of our own, and buffers that outlive the calls.
        unsafe {
            let queue = libc::kqueue();
            let mut event: libc::kevent = std::mem::zeroed();
            for id in [helper, escapee] {
                event.ident = id;
                event.filter = libc::EVFILT_PROC;
                event.flags = libc::EV_ADD | libc::EV_ONESHOT;
                event.fflags = libc::NOTE_EXIT;
                assert_eq!(libc::kevent(queue, &event, 1, std::ptr::null_mut(), 0, std::ptr::null()), 0);
            }
            // The app ends what a build leaves running.
            libc::kill(build as libc::pid_t, libc::SIGKILL);
            let limit = libc::timespec { tv_sec: 10, tv_nsec: 0 };
            let ended = [(); 2].map(|()| {
                assert_eq!(libc::kevent(queue, std::ptr::null(), 0, &mut event, 1, &limit), 1, "both end");
                event.ident
            });
            assert_eq!(ended, [escapee, helper]);
            libc::close(queue);
        }
    });
}

#[test]
fn a_panic_in_the_app_stops_every_process() {
    let bench = Bench::new();
    let actions = [action("tree", &bench.output), "sleep=30000".into()];
    // Panics once the build runs: there is no such time.
    let limits = Limits { time: Duration::MAX, ..Limits::default() };
    let run = || bench.run_with(&actions, &limits, &AtomicBool::new(false));
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)).is_err());
    let beats = || fs::read_dir(&bench.output).unwrap().map(|f| f.unwrap().metadata().unwrap().len()).sum::<u64>();
    let before = beats();
    std::thread::sleep(Duration::from_secs(1));
    assert_eq!(beats(), before, "a process survived");
}

#[test]
fn nothing_starts_once_it_is_cancelled() {
    let bench = Bench::new();
    let cancelled = AtomicBool::new(true);
    let done = bench.run_with(&[action("tree", &bench.output)], &Limits::default(), &cancelled);
    assert_eq!(done.end, End::Cancelled);
    assert_eq!(std::fs::read_dir(&bench.output).unwrap().count(), 0);
    // Nor does the check pass for having been stopped.
    assert_eq!(sandbox::check_until(&cancelled).unwrap_err().code, ErrorCode::ProcessFailed);
}

#[test]
fn nothing_keeps_running_after_a_normal_exit() {
    let bench = Bench::new();
    let actions = [action("tree", &bench.output), "sleep=1000".into(), "exit=3".into()];
    let done = bench.run_with(&actions, &Limits::default(), &AtomicBool::new(false));
    assert_eq!(done.end, End::Exited(Some(3)));
    assert_no_beats(&bench.output, &done);
}

#[test]
fn runaway_memory_and_processes_are_stopped() {
    let bench = Bench::new();
    let limits = Limits { memory: 256 << 20, time: Duration::from_secs(15), ..Limits::default() };
    let done = bench.run_with(&["memory=2048".into()], &limits, &AtomicBool::new(false));
    // Linux may refuse the memory before the total is measured.
    let refused = String::from_utf8_lossy(&done.stdout).contains("denied memory");
    assert!(done.end == End::OutOfMemory || refused, "{done:?}");

    let limits = Limits { processes: 8, time: Duration::from_secs(15), ..Limits::default() };
    let done = bench.run_with(&["crowd=30".into()], &limits, &AtomicBool::new(false));
    assert_eq!(done.end, End::TooManyProcesses, "{}", String::from_utf8_lossy(&done.stdout));
}

#[cfg(unix)]
#[test]
fn oversized_files_are_cut_off() {
    let bench = Bench::new();
    let limits = Limits { file_size: 4, ..Limits::default() };
    let file = bench.output.join("big");
    bench.run_with(&[action("write", &file)], &limits, &AtomicBool::new(false));
    assert!(fs::metadata(&file).unwrap().len() <= 4);
}

#[test]
fn a_chatty_build_neither_blocks_nor_fills_memory() {
    let bench = Bench::new();
    let done = bench.run_with(&["print=6000".into()], &Limits::default(), &AtomicBool::new(false));
    assert_eq!(done.end, End::Exited(Some(0)));
    assert_eq!(done.stdout.len(), sandbox::MAX_OUTPUT_BYTES);
}

#[test]
fn everything_a_build_prints_is_kept_in_its_log() {
    let bench = Bench::new();
    let path = bench.tools.parent().unwrap().join("log.txt");
    let run = |kilobytes: u64, output: u64| {
        let limits = Limits { time: Duration::from_secs(30), output, ..Limits::default() };
        let job = bench.job(&[format!("print={kilobytes}"), "sleep=300".into(), "print=1".into()]);
        let log = Some(fs::File::create(&path).unwrap());
        let done = sandbox::run_logged(&job, &bench.access(), &limits, &AtomicBool::new(false), log).unwrap();
        (done, fs::metadata(&path).unwrap().len())
    };
    // Far more than a pipe holds, or than is kept in memory.
    let (done, logged) = run(20 * 1024, u64::MAX);
    assert_eq!(done.end, End::Exited(Some(0)));
    assert_eq!(done.stdout.len(), sandbox::MAX_OUTPUT_BYTES);
    assert!(logged >= (20 * 1024 + 1) * 1024, "{logged}");
    // One that never stops printing doesn't fill the disk.
    let (done, _) = run(2 * 1024, 1024 * 1024);
    assert_eq!(done.end, End::TooMuchOutput);
}

#[test]
fn a_missing_protection_is_named() {
    let missing =
        sandbox::Unavailable { capability: sandbox::IsolationCapability::Network, why: "This is why.".into() };
    let error = CoreError::from(missing);
    assert_eq!(error.code, ErrorCode::IsolationUnavailable);
    assert!(error.message.contains("keeping a build off the network") && error.message.ends_with("This is why."));
}
