//! Crash safety: what is left on disk, and what is offered for recovery, after the app is killed.
//!
//! The interruptions are real. Tests that need one run this test binary again as a child process
//! that plays the app ([`app`]), and kill it.

use pendulum_core::contract::{Recovery, Reply, Request, Response, TextFile};
use pendulum_core::dispatch::{Core, CoreConfig};
use pendulum_core::error::{CoreError, ErrorCode};
use pendulum_core::files::{read_text, version_of, write_text};
use pendulum_core::process::ToolchainSearch;
use pendulum_core::recovery::{DiskState, LIMITS, Limits, RECOVERY_FOLDER, RecoveryStore, RecoveryWrite};
use pendulum_core::scope::{EntryKind, Scope};
use serde_json::json;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const ROLE: &str = "PENDULUM_TEST_APP_ROLE";
const DIR: &str = "PENDULUM_TEST_APP_DIR";
const MAX: u64 = 16 * 1024 * 1024;

/// A project and an app data folder, side by side in one temporary folder.
struct Machine {
    root: tempfile::TempDir,
}

impl Machine {
    fn new(files: &[(&str, &str)]) -> Self {
        let root = tempfile::tempdir().unwrap();
        fs::create_dir_all(root.path().join("project")).unwrap();
        let machine = Self { root };
        for (path, text) in files {
            let path = machine.file(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        machine
    }

    fn file(&self, path: &str) -> PathBuf {
        self.root.path().join("project").join(path)
    }

    fn text(&self, path: &str) -> String {
        fs::read_to_string(self.file(path)).unwrap()
    }

    fn scope(&self) -> Scope {
        Scope::new(self.root.path().join("project")).unwrap()
    }

    fn store(&self) -> RecoveryStore {
        RecoveryStore::new(self.root.path().join("data"))
    }

    fn small_store(&self, bytes: u64, entries: usize) -> RecoveryStore {
        RecoveryStore::with_limits(self.root.path().join("data"), Limits { bytes, entries, ..LIMITS })
    }

    /// The app data folder's recovery files, without locks.
    fn journal(&self) -> Vec<PathBuf> {
        let Ok(files) = fs::read_dir(self.root.path().join("data").join(RECOVERY_FOLDER)) else { return vec![] };
        files.map(|f| f.unwrap().path()).filter(|f| f.extension().is_none_or(|e| e != "lock")).collect()
    }

    /// Start the app in `role` and wait until it says it got to the point that matters.
    fn start(&self, role: &str) -> Child {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "app", "--nocapture"])
            .env(ROLE, role)
            .env(DIR, self.root.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
        assert!(lines.any(|line| line.unwrap().contains("app: ready")), "the {role} app never got ready");
        child
    }

    fn run_and_kill(&self, role: &str) {
        kill(self.start(role));
    }
}

fn kill(mut child: Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

fn ready() {
    println!("app: ready");
    std::io::stdout().flush().unwrap();
}

fn id(n: u32) -> String {
    format!("{n:032x}")
}

fn entry(n: u32, path: &str, text: &str, base: &str) -> RecoveryWrite {
    RecoveryWrite { id: id(n), path: path.into(), text: text.into(), version: version_of(base.as_bytes()) }
}

const BIG: usize = 2 * 1024 * 1024;

/// The child process: not a test of its own.
#[test]
#[ignore = "run by the other tests as a child process"]
fn app() {
    let Ok(role) = std::env::var(ROLE) else { return };
    let root = PathBuf::from(std::env::var(DIR).unwrap());
    let scope = Scope::new(root.join("project")).unwrap();
    let forever = || -> ! {
        loop {
            std::thread::sleep(Duration::from_secs(1));
        }
    };
    match role.as_str() {
        // Saves two versions of a file over and over.
        "save" => {
            ready();
            let versions = ["a".repeat(BIG), "b".repeat(BIG)];
            let mut on_disk = version_of(read_text(&scope, "main.tex", MAX).unwrap().as_bytes());
            for text in versions.iter().cycle() {
                on_disk = write_text(&scope, "main.tex", text, &on_disk, MAX).unwrap();
            }
        }
        // Types in two files that are never saved.
        "type" => {
            let store = RecoveryStore::new(root.join("data"));
            store.write(&scope, &entry(1, "main.tex", "Main, half\n", "Main\n")).unwrap();
            store.write(&scope, &entry(1, "main.tex", "Main, edited: Ünï \u{1F600}\n", "Main\n")).unwrap();
            store.write(&scope, &entry(2, "chapters/intro.tex", "Intro, edited\r\n", "Intro\n")).unwrap();
            ready();
            forever()
        }
        // Moves a folder to the Trash, and gets no further than handing it over.
        "trash" => {
            let _ = scope.trash_entry("chapters", |_| {
                ready();
                forever()
            });
        }
        #[cfg(unix)]
        "full" => {
            // Every write fails partway, as on a full disk.
            let limit = libc::rlimit { rlim_cur: 64 * 1024, rlim_max: 64 * 1024 };
            // SAFETY: plain libc calls on this process, with a valid pointer.
            unsafe {
                libc::signal(libc::SIGXFSZ, libc::SIG_IGN);
                assert_eq!(libc::setrlimit(libc::RLIMIT_FSIZE, &limit), 0);
            }
            let store = RecoveryStore::new(root.join("data"));
            store.write(&scope, &entry(1, "main.tex", "Kept\n", "Main\n")).unwrap();
            let big = "x".repeat(BIG);
            let base = version_of(b"Main\n");
            assert_eq!(write_text(&scope, "main.tex", &big, &base, MAX).unwrap_err().code, ErrorCode::Io);
            assert_eq!(store.write(&scope, &entry(1, "main.tex", &big, "Main\n")).unwrap_err().code, ErrorCode::Io);
            assert_eq!(scope.create_copy("copy.tex", big.as_bytes()).unwrap_err().code, ErrorCode::Io);
            ready();
            forever()
        }
        role => panic!("unknown role {role}"),
    }
}

#[test]
fn killing_the_app_during_a_save_leaves_the_old_or_the_new_file_whole() {
    let old = "old\n".repeat(BIG / 4);
    let machine = Machine::new(&[("main.tex", &old)]);
    let whole = [old.clone(), "a".repeat(BIG), "b".repeat(BIG)];
    let others = || -> Vec<PathBuf> {
        let files = fs::read_dir(machine.root.path().join("project")).unwrap();
        files.map(|f| f.unwrap().path()).filter(|f| !f.ends_with("main.tex")).collect()
    };
    let mut interrupted = 0;
    for round in 0..20 {
        let child = machine.start("save");
        // The new contents go to a file next to the old one: kill once it is there, a little later each round.
        let started = Instant::now();
        while others().is_empty() && started.elapsed() < Duration::from_secs(30) {}
        let writing = started.elapsed() < Duration::from_secs(30);
        std::thread::sleep(Duration::from_micros(round * 250));
        kill(child);
        assert!(writing, "round {round}: nothing was written");
        let text = machine.text("main.tex");
        assert!(whole.contains(&text), "round {round}: {} bytes of a mix", text.len());
        for file in others() {
            interrupted += 1;
            fs::remove_file(file).unwrap();
        }
    }
    assert!(interrupted >= 5, "only {interrupted} kills came during a write");
}

#[test]
fn unsaved_text_outlives_the_app_and_is_offered_once_it_is_gone() {
    let machine = Machine::new(&[("main.tex", "Main\n"), ("chapters/intro.tex", "Intro\n")]);
    let (scope, store) = (machine.scope(), machine.store());
    let app = machine.start("type");
    assert_eq!(store.list(&scope), [], "a running app's work is its own");
    kill(app);

    let edits = store.list(&scope);
    assert_eq!(edits.iter().map(|e| e.path.as_str()).collect::<Vec<_>>(), ["chapters/intro.tex", "main.tex"]);
    assert!(edits.iter().all(|e| e.disk == DiskState::Unchanged && e.saved_at > 0.0 && e.disk_saved_at.is_some()));
    let main = store.read(&scope, &id(1)).unwrap();
    assert_eq!(main.text, "Main, edited: Ünï \u{1F600}\n", "the last text kept, exactly");
    assert_eq!(main.version, version_of(b"Main\n"));
    assert_eq!(store.read(&scope, &id(2)).unwrap().text, "Intro, edited\r\n");
    assert_eq!(machine.text("main.tex"), "Main\n", "the project is untouched");
    assert!(!machine.file(".pendulum").exists() && fs::read_dir(machine.file("")).unwrap().count() == 2);

    // Dismissing one leaves the other.
    store.discard(&id(1)).unwrap();
    store.discard(&id(1)).unwrap(); // already gone
    assert_eq!(store.list(&scope).iter().map(|e| e.id.clone()).collect::<Vec<_>>(), [id(2)]);
    assert_eq!(store.read(&scope, &id(1)).unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn recovery_compares_kept_text_with_the_disk() {
    let machine = Machine::new(&[("main.tex", "Main\n"), ("chapters/intro.tex", "Intro\n")]);
    machine.run_and_kill("type");
    let (scope, store) = (machine.scope(), machine.store());
    let states = || store.list(&scope).into_iter().map(|e| (e.path, e.disk)).collect::<Vec<_>>();
    let main = |state| ("main.tex".to_string(), state);
    let intro = |state| ("chapters/intro.tex".to_string(), state);

    fs::write(machine.file("main.tex"), "Main, from another editor\n").unwrap();
    fs::remove_dir_all(machine.file("chapters")).unwrap();
    assert_eq!(states(), [intro(DiskState::Missing), main(DiskState::Changed)]);
    let versions: Vec<_> = store.list(&scope).into_iter().map(|e| e.disk_version).collect();
    assert_eq!(versions, [None, Some(version_of(b"Main, from another editor\n"))]);
    assert_eq!(machine.text("main.tex"), "Main, from another editor\n");
    fs::write(machine.file("main.tex"), b"\xff\xfe").unwrap();
    assert_eq!(states(), [intro(DiskState::Missing), main(DiskState::Unreadable)]);
    // The save had landed after all: nothing to recover, and the entry goes.
    fs::write(machine.file("main.tex"), "Main, edited: Ünï \u{1F600}\n").unwrap();
    assert_eq!(states(), [intro(DiskState::Missing)]);
    assert_eq!(machine.journal().len(), 1);
}

#[test]
fn another_project_never_sees_the_entries() {
    let machine = Machine::new(&[("main.tex", "Main\n"), ("chapters/intro.tex", "Intro\n")]);
    machine.run_and_kill("type");
    let other = tempfile::tempdir().unwrap();
    fs::write(other.path().join("main.tex"), "Main\n").unwrap();
    let (scope, store) = (Scope::new(other.path()).unwrap(), machine.store());
    assert_eq!(store.list(&scope), []);
    assert_eq!(store.read(&scope, &id(1)).unwrap_err().code, ErrorCode::NotFound);
    // Its files are closed by the time another project is open, so this works from there.
    store.discard(&id(1)).unwrap();
    assert_eq!(machine.journal().len(), 1);
}

#[cfg(unix)]
#[test]
fn a_full_disk_keeps_the_file_and_the_last_recovery_copy() {
    let machine = Machine::new(&[("main.tex", "Main\n")]);
    machine.run_and_kill("full"); // checks the errors itself
    assert_eq!(machine.text("main.tex"), "Main\n");
    assert_eq!(fs::read_dir(machine.file("")).unwrap().count(), 1, "no partial files in the project");
    assert_eq!(machine.journal().len(), 1, "none in the journal either");
    assert_eq!(machine.store().read(&machine.scope(), &id(1)).unwrap().text, "Kept\n");
}

#[test]
fn a_failed_recovery_write_keeps_the_entry_before_it() {
    let machine = Machine::new(&[("main.tex", "Main\n")]);
    let (scope, store) = (machine.scope(), machine.small_store(4096, 10));
    store.write(&scope, &entry(1, "main.tex", "Kept\n", "Main\n")).unwrap();
    let error = store.write(&scope, &entry(1, "main.tex", &"x".repeat(5000), "Main\n")).unwrap_err();
    assert_eq!(error.code, ErrorCode::Io);
    assert_eq!(store.read(&scope, &id(1)).unwrap().text, "Kept\n");
}

#[test]
fn the_journal_stays_within_its_limits_by_dropping_the_oldest_abandoned_entries() {
    let machine = Machine::new(&[("main.tex", "Main\n")]);
    let scope = machine.scope();
    let ids = |store: &RecoveryStore| {
        let mut ids: Vec<_> = store.list(&scope).into_iter().map(|e| e.id).collect();
        ids.sort();
        ids
    };
    for n in 1..=4 {
        // Each from a run of the app that has ended.
        machine.store().write(&scope, &entry(n, &format!("{n}.tex"), &"x".repeat(1000), "")).unwrap();
        let file = machine.journal().into_iter().find(|f| f.to_string_lossy().contains(&id(n))).unwrap();
        let time = SystemTime::now() - Duration::from_secs(1000 - 100 * u64::from(n));
        fs::File::options().write(true).open(file).unwrap().set_modified(time).unwrap();
    }
    assert_eq!(ids(&machine.store()), [id(1), id(2), id(3), id(4)]);

    // By count: this app's own entry counts, and is never the one to go.
    let store = machine.small_store(u64::MAX, 4);
    store.write(&scope, &entry(5, "5.tex", "mine", "")).unwrap();
    assert_eq!(ids(&store), [id(2), id(3), id(4), id(5)]);
    drop(store); // that app has ended
    // By size.
    let store = machine.small_store(3000, 10);
    store.write(&scope, &entry(6, "6.tex", "mine", "")).unwrap();
    assert!(ids(&store).contains(&id(6)));
    let total: u64 = machine.journal().iter().map(|f| fs::metadata(f).unwrap().len()).sum();
    assert!(total <= 3000, "{total} bytes");
    drop(store); // that app has ended
    // By age.
    let store =
        RecoveryStore::with_limits(machine.root.path().join("data"), Limits { age: Duration::from_secs(60), ..LIMITS });
    store.write(&scope, &entry(7, "7.tex", "mine", "")).unwrap();
    assert!(!ids(&store).iter().any(|i| [id(1), id(2), id(3), id(4)].contains(i)));

    drop(store);

    // Text that is still open is never dropped to make room: the new entry is refused instead.
    let store = machine.small_store(u64::MAX, 1);
    store.write(&scope, &entry(8, "8.tex", "mine", "")).unwrap();
    store.write(&scope, &entry(8, "8.tex", "mine, more", "")).unwrap();
    assert_eq!(store.write(&scope, &entry(9, "9.tex", "mine", "")).unwrap_err().code, ErrorCode::Io);
    assert_eq!(store.read(&scope, &id(8)).unwrap().text, "mine, more");
}

#[test]
fn damaged_entries_are_skipped_and_kept() {
    let machine = Machine::new(&[("main.tex", "Main\n")]);
    machine.store().write(&machine.scope(), &entry(1, "main.tex", "x", "Main\n")).unwrap();
    fs::write(&machine.journal()[0], "{ half").unwrap();
    assert_eq!(machine.store().list(&machine.scope()), []);
    assert_eq!(machine.journal().len(), 1);
}

#[test]
fn an_entry_on_its_way_to_the_trash_when_the_app_died_can_be_put_back() {
    let files = [("main.tex", "Main\n"), ("chapters/intro.tex", "Intro\n"), ("chapters/deep/a.tex", "A\n")];
    let machine = Machine::new(&files);
    let scope = machine.scope();
    let app = machine.start("trash");
    assert!(!machine.file("chapters").exists());
    assert_eq!(scope.stranded_entries(), [], "not interrupted while the app is at it");
    kill(app);

    let found = scope.stranded_entries();
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].name.as_str(), found[0].path.as_deref(), found[0].kind),
        ("chapters", Some("chapters"), EntryKind::Folder)
    );
    assert_eq!(scope.stranded_entries(), found, "looking changes nothing");
    assert_eq!(scope.put_back(&found[0].id).unwrap(), "chapters");
    assert_eq!(machine.text("chapters/intro.tex"), "Intro\n");
    assert_eq!(machine.text("chapters/deep/a.tex"), "A\n");
    assert_eq!(scope.stranded_entries(), []);
    assert_eq!(fs::read_dir(machine.file("")).unwrap().count(), 2, "the staging folder is gone");
    assert_eq!(scope.put_back(&found[0].id).unwrap_err().code, ErrorCode::NotFound);
}

#[test]
fn putting_back_never_replaces_what_is_there_now() {
    let machine = Machine::new(&[("main.tex", "Main\n"), ("chapters/intro.tex", "Intro\n")]);
    machine.run_and_kill("trash");
    fs::create_dir(machine.file("chapters")).unwrap();
    fs::write(machine.file("chapters/intro.tex"), "New intro\n").unwrap();
    let scope = machine.scope();
    let id = scope.stranded_entries()[0].id.clone();
    assert_eq!(scope.put_back(&id).unwrap(), "chapters-recovered");
    assert_eq!(machine.text("chapters/intro.tex"), "New intro\n");
    assert_eq!(machine.text("chapters-recovered/intro.tex"), "Intro\n");
}

#[test]
fn a_staging_folder_without_a_record_is_offered_too_and_an_empty_one_is_cleared() {
    // As earlier versions left them.
    let machine = Machine::new(&[("main.tex", "Main\n"), (".pendulum-trash-1-0/intro.tex", "Intro\n")]);
    // Killed before the entry was moved, or after the Trash had taken it.
    fs::create_dir(machine.file(".pendulum-trash-1-1")).unwrap();
    fs::write(machine.file(".pendulum-trash-1-1/.pendulum-origin.json"), r#"{"path":"x.tex"}"#).unwrap();
    let scope = machine.scope();
    let found = scope.stranded_entries();
    assert_eq!(found.iter().map(|e| (e.name.as_str(), e.path.as_deref())).collect::<Vec<_>>(), [("intro.tex", None)]);
    assert!(!machine.file(".pendulum-trash-1-1").exists());
    assert_eq!(scope.put_back(&found[0].id).unwrap(), "intro.tex");
    assert_eq!(machine.text("intro.tex"), "Intro\n");
}

#[test]
fn a_record_that_cannot_be_true_is_not_followed() {
    let machine = Machine::new(&[("main.tex", "Main\n")]);
    let stage = |n: usize, record: &str| {
        let stage = machine.file(&format!(".pendulum-trash-1-{n}"));
        fs::create_dir(&stage).unwrap();
        fs::write(stage.join("a.tex"), "A\n").unwrap();
        fs::write(stage.join(".pendulum-origin.json"), record).unwrap();
    };
    let endless = format!(r#"{{"path":"{}a.tex"}}"#, " ".repeat(1024 * 1024));
    let records =
        [r#"{"path":".pendulum-trash-1-1/a.tex"}"#, r#"{"path":"../a.tex"}"#, r#"{"path":"other?.tex"}"#, &endless];
    for (n, record) in records.into_iter().enumerate() {
        stage(n, record);
    }
    let scope = machine.scope();
    let found = scope.stranded_entries();
    assert_eq!(found.iter().map(|e| e.path.as_deref()).collect::<Vec<_>>(), [None; 4]);
    let back: Vec<_> = found.iter().map(|e| scope.put_back(&e.id).unwrap()).collect();
    assert_eq!(back, ["a.tex", "a-recovered.tex", "a-recovered-2.tex", "a-recovered-3.tex"]);
}

#[cfg(unix)]
#[test]
fn a_record_that_is_a_pipe_or_a_link_is_never_opened() {
    let machine = Machine::new(&[
        ("main.tex", "Main\n"),
        (".pendulum-trash-1-0/a.tex", "A\n"),
        (".pendulum-trash-1-1/b.tex", "B\n"),
        ("elsewhere.json", r#"{"path":"chapters/b.tex"}"#),
    ]);
    let made = Command::new("mkfifo").arg(machine.file(".pendulum-trash-1-0/.pendulum-origin.json")).status().unwrap();
    assert!(made.success());
    std::os::unix::fs::symlink("../elsewhere.json", machine.file(".pendulum-trash-1-1/.pendulum-origin.json")).unwrap();
    let found = machine.scope().stranded_entries(); // would wait for ever
    assert_eq!(
        found.iter().map(|e| (e.name.as_str(), e.path.as_deref())).collect::<Vec<_>>(),
        [("a.tex", None), ("b.tex", None)]
    );
}

#[cfg(unix)]
#[test]
fn a_file_whose_name_no_new_file_may_have_can_still_be_copied() {
    let machine = Machine::new(&[("aux.tex", "Theirs\n")]);
    assert_eq!(machine.scope().create_copy("aux.tex", b"Mine\n").unwrap(), "aux-recovered.tex");
    assert_eq!(machine.text("aux.tex"), "Theirs\n");
}

fn core(machine: &Machine) -> Core {
    let config = CoreConfig::for_folder(&machine.file(""), ToolchainSearch::new(vec![]));
    Core::new(config).unwrap().with_recovery(machine.store()).with_trash(Box::new(|path: &Path| {
        if path.is_dir() { fs::remove_dir_all(path) } else { fs::remove_file(path) }
    }))
}

fn ask(core: &Core, request: serde_json::Value) -> Result<Response, CoreError> {
    core.handle_value(Some(core.session()), request).map(|reply| match reply {
        Reply::Json(response) => response,
        Reply::Bytes(_) => panic!("expected JSON"),
    })
}

#[test]
fn recovers_through_the_core() {
    let machine = Machine::new(&[("main.tex", "Main\n"), ("chapters/intro.tex", "Intro\n")]);
    machine.run_and_kill("type");
    machine.run_and_kill("trash");
    let core = core(&machine);
    let Response::Recovery(Recovery { edits, stranded }) = ask(&core, json!({ "command": "recovery.list" })).unwrap()
    else {
        panic!("wrong response kind")
    };
    assert_eq!(edits.len(), 2);
    let put_back = ask(&core, json!({ "command": "entry.putBack", "args": { "id": stranded[0].id } })).unwrap();
    assert!(matches!(put_back, Response::Written(file) if file.path == "chapters" && file.version.is_none()));
    let read = ask(&core, json!({ "command": "recovery.read", "args": { "id": id(2) } })).unwrap();
    let Response::Text(TextFile { path, text, .. }) = read else { panic!("wrong response kind") };
    let copy = ask(&core, json!({ "command": "file.writeCopy", "args": { "path": path, "text": text } })).unwrap();
    assert!(matches!(copy, Response::Written(file) if file.path == "chapters/intro-recovered.tex"));
    ask(&core, json!({ "command": "recovery.discard", "args": { "id": id(2) } })).unwrap();
    assert_eq!(machine.text("chapters/intro.tex"), "Intro\n");
    assert_eq!(machine.text("chapters/intro-recovered.tex"), "Intro, edited\r\n");
}

/// Saves that race a rename or a trash of the same file never bring it back at its old path.
#[test]
fn saves_racing_a_move_or_trash_never_recreate_the_old_path() {
    for round in 0..60 {
        let machine = Machine::new(&[("main.tex", "Main\n"), ("chapters/intro.tex", "Intro\n")]);
        let core = core(&machine);
        std::thread::scope(|s| {
            let (started, start) = std::sync::mpsc::channel();
            let (core, saver) = (&core, &core);
            s.spawn(move || {
                let mut version = version_of(b"Intro\n");
                for n in 0.. {
                    let file = TextFile { path: "chapters/intro.tex".into(), text: format!("Edit {n}\n"), version };
                    match saver.handle(Some(saver.session()), Request::FileWriteText(file)) {
                        Ok(Reply::Json(Response::Written(file))) => version = file.version.unwrap(),
                        Err(e) if e.code == ErrorCode::NotFound => return,
                        other => panic!("{other:?}"),
                    }
                    let _ = started.send(());
                }
            });
            start.recv().unwrap();
            let change = if round % 2 == 0 {
                json!({ "command": "entry.move", "args": { "from": "chapters/intro.tex", "to": "chapters/one.tex" } })
            } else {
                json!({ "command": "entry.trash", "args": { "path": "chapters/intro.tex" } })
            };
            ask(core, change).unwrap();
        });
        assert!(!machine.file("chapters/intro.tex").exists(), "round {round}");
        let left: Vec<_> = fs::read_dir(machine.file("chapters")).unwrap().map(|f| f.unwrap().file_name()).collect();
        assert_eq!(left.len(), usize::from(round % 2 == 0), "{left:?}");
    }
}
