//! The store with a small stand-in for TeX Live: a repository on a local server, whose installer and
//! `tlmgr` are a few lines of Perl. `crates/fake-latexmk/tests/managed_tex.rs` installs the real one.

use super::download::{Downloads, kept_at};
use super::*;
use crate::process::CancelToken;
use sha2::{Digest, Sha512};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::sync::atomic::AtomicI64;

/// What a server does with the next requests for a file.
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    /// End the connection after this many bytes.
    CutAt(usize),
    /// Answer this status.
    Status(u16),
    /// Send another file of the same length.
    Wrong,
    /// Send all of it, whatever part was asked for.
    NoRanges,
    /// Send a part, and then nothing until the server is dropped.
    Stall(usize),
}

#[derive(Default)]
struct Site {
    files: BTreeMap<String, Vec<u8>>,
    /// Taken in order, one for each request.
    faults: BTreeMap<String, Vec<Fault>>,
    /// `<path>` or `<path> from <byte>`.
    asked: Vec<String>,
    closing: bool,
}

struct Server {
    site: Arc<Mutex<Site>>,
    url: String,
}

impl Server {
    fn new(files: impl IntoIterator<Item = (String, Vec<u8>)>) -> Self {
        let site = Arc::new(Mutex::new(Site { files: files.into_iter().collect(), ..Site::default() }));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let served = Arc::clone(&site);
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let site = Arc::clone(&served);
                std::thread::spawn(move || {
                    let _ = answer(stream, &site);
                });
            }
        });
        Self { site, url }
    }

    fn fail(&self, path: &str, faults: &[Fault]) {
        lock(&self.site).faults.insert(path.into(), faults.to_vec());
    }

    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut lock(&self.site).asked)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        lock(&self.site).closing = true;
    }
}

fn answer(mut stream: std::net::TcpStream, site: &Mutex<Site>) -> std::io::Result<()> {
    let mut lines = BufReader::new(stream.try_clone()?).lines();
    let first = lines.next().unwrap_or_else(|| Ok(String::new()))?;
    let path = first.split(' ').nth(1).unwrap_or_default().trim_start_matches('/').to_string();
    let mut from = None;
    for line in lines {
        let line = line?.to_ascii_lowercase();
        if line.is_empty() {
            break;
        }
        if let Some(range) = line.strip_prefix("range: bytes=") {
            from = range.trim_end_matches('-').parse::<usize>().ok();
        }
    }
    let (file, fault) = {
        let mut site = lock(site);
        site.asked.push(from.map_or(path.clone(), |from| format!("{path} from {from}")));
        let faults = site.faults.get_mut(&path).filter(|faults| !faults.is_empty());
        let fault = faults.map(|faults| faults.remove(0));
        (site.files.get(&path).cloned(), fault)
    };
    let status = match (fault, &file) {
        (Some(Fault::Status(status)), _) => Some(status),
        (_, None) => Some(404),
        _ => None,
    };
    if let Some(status) = status {
        return write!(stream, "HTTP/1.1 {status} No\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    }
    let mut file = file.unwrap_or_default();
    if fault == Some(Fault::Wrong) {
        file.iter_mut().for_each(|byte| *byte = !*byte);
    }
    let from = from.filter(|_| fault != Some(Fault::NoRanges));
    let (status, size) = (if from.is_some() { "206 Partial Content" } else { "200 OK" }, file.len());
    let body = &file[from.unwrap_or(0)..];
    write!(stream, "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n", body.len())?;
    if let Some(from) = from {
        write!(stream, "content-range: bytes {from}-{}/{size}\r\n", size - 1)?;
    }
    write!(stream, "\r\n")?;
    match fault {
        Some(Fault::CutAt(most)) => stream.write_all(&body[..most.min(body.len())]),
        Some(Fault::Stall(most)) => {
            stream.write_all(&body[..most.min(body.len())])?;
            stream.flush()?;
            while !lock(site).closing {
                std::thread::sleep(Duration::from_millis(5));
            }
            Ok(())
        }
        _ => stream.write_all(body),
    }
}

fn sum(bytes: &[u8]) -> String {
    Sha512::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn remote(path: &str, bytes: &[u8]) -> RemoteFile {
    RemoteFile { path: path.into(), bytes: bytes.len() as u64, sha512: sum(bytes) }
}

/// Download `files` from `mirrors` into `dir`. Returns the bytes counted too.
fn fetch(mirrors: &[&Server], dir: &Path, files: &[RemoteFile], cancel: &CancelToken) -> (Result<(), CoreError>, i64) {
    let mirrors: Vec<String> = mirrors.iter().map(|server| server.url.clone()).collect();
    let counted = AtomicI64::new(0);
    let progress = |more| {
        counted.fetch_add(more, Ordering::Relaxed);
    };
    let done = Downloads { mirrors: &mirrors, dir, cancel, progress: &progress }.fetch(files);
    (done, counted.into_inner())
}

fn big() -> Vec<u8> {
    (0..300_000_u32).flat_map(|n| n.to_le_bytes()).collect()
}

#[test]
fn an_interrupted_download_goes_on_where_it_stopped() {
    let (dir, data) = (tempfile::tempdir().unwrap(), big());
    let file = remote("a/big.tar.xz", &data);
    let server = Server::new([("a/big.tar.xz".into(), data.clone())]);
    // Two connections that are lost, and a server that sends the start again.
    server.fail("a/big.tar.xz", &[Fault::CutAt(500_000), Fault::CutAt(100_000), Fault::NoRanges]);
    let (done, counted) = fetch(&[&server], dir.path(), std::slice::from_ref(&file), &CancelToken::default());
    done.unwrap();
    assert_eq!(counted, data.len() as i64);
    assert_eq!(server.asked(), ["a/big.tar.xz", "a/big.tar.xz from 500000", "a/big.tar.xz from 600000"]);
    assert_eq!(fs::read(kept_at(dir.path(), &file)).unwrap(), data);
    // It isn't asked for again, but counts.
    let (done, counted) = fetch(&[&server], dir.path(), std::slice::from_ref(&file), &CancelToken::default());
    assert_eq!((done, counted, server.asked().len()), (Ok(()), data.len() as i64, 0));
    // Unless it was damaged since.
    fs::write(kept_at(dir.path(), &file), &data[1..]).unwrap();
    fetch(&[&server], dir.path(), std::slice::from_ref(&file), &CancelToken::default()).0.unwrap();
    assert_eq!(fs::read(kept_at(dir.path(), &file)).unwrap(), data);
}

#[test]
fn another_site_is_asked_when_one_is_down_or_has_another_file() {
    let (dir, data) = (tempfile::tempdir().unwrap(), big());
    let files = [remote("one", &data), remote("two", b"short")];
    let site = || Server::new([("one".to_string(), data.clone()), ("two".to_string(), b"short".to_vec())]);
    let (down, wrong, good) = (site(), site(), site());
    down.fail("one", &[Fault::Status(503); 9]);
    down.fail("two", &[Fault::Status(404); 9]);
    wrong.fail("one", &[Fault::Wrong; 9]);
    wrong.fail("two", &[Fault::Wrong; 9]);
    let (done, counted) = fetch(&[&down, &wrong, &good], dir.path(), &files, &CancelToken::default());
    done.unwrap();
    assert_eq!(counted, data.len() as i64 + 5);
    assert_eq!(fs::read(kept_at(dir.path(), &files[0])).unwrap(), data);
}

#[test]
fn a_file_with_another_checksum_is_never_kept() {
    let (dir, data) = (tempfile::tempdir().unwrap(), big());
    let server = Server::new([("one".into(), data.clone())]);
    server.fail("one", &[Fault::Wrong; 9]);
    let (done, counted) = fetch(&[&server], dir.path(), &[remote("one", &data)], &CancelToken::default());
    let problem = done.unwrap_err();
    assert!(problem.message.contains("wasn't the expected one"), "{problem:?}");
    assert_eq!((counted, fs::read_dir(dir.path()).unwrap().count()), (0, 0));
}

#[test]
fn a_cancelled_download_keeps_what_came() {
    let (dir, data) = (tempfile::tempdir().unwrap(), big());
    let file = remote("one", &data);
    let server = Server::new([("one".into(), data.clone())]);
    server.fail("one", &[Fault::Stall(700_000), Fault::Stall(700_000)]);
    let cancel = CancelToken::default();
    std::thread::scope(|threads| {
        let download = threads.spawn(|| fetch(&[&server], dir.path(), std::slice::from_ref(&file), &cancel).0);
        while bytes_there(dir.path(), &file) < 700_000 {
            std::thread::sleep(Duration::from_millis(2));
        }
        cancel.cancel();
        lock(&server.site).closing = true; // the silence ends, as it would after a while
        assert!(download.join().unwrap().is_err());
    });
    assert_eq!(bytes_there(dir.path(), &file), 700_000);
    server.asked();
    lock(&server.site).faults.clear();
    fetch(&[&server], dir.path(), &[file], &CancelToken::default()).0.unwrap();
    assert_eq!(server.asked(), ["one from 700000"]);
}

/// The stand-in for TeX Live's installer runs with the system's Perl, which Windows doesn't have.
#[cfg(unix)]
mod store {
    use super::*;
    use snapshot::Size;
    use std::time::Instant;

    /// Puts what the profile says where it says, as `install-tl` does. A file `fail` in the repository's
    /// `basic` package makes it stop halfway.
    const INSTALLER: &str = r##"
use strict;
my ($profile, $repo) = @ARGV[2, 4];
open(my $in, '<', $profile) or die; my %p = map { chomp; split / /, $_, 2 } <$in>;
my $tree = $p{TEXDIR};
my ($platform) = map { /^binary_(.*)/ ? $1 : () } keys %p;
sub make { my $at = ''; for (split m{/}, $_[0]) { $at .= "$_/"; mkdir $at } }
make($_) for "$tree/bin/$platform", "$tree/tlpkg";
print "Installing [1/3, time/total: ??:??/??:??]: basic [1k]\n";
-s "$repo/archive/$_" or die "no $_" for 'basic.tar.xz';
open(my $a, '<', "$repo/archive/basic.tar.xz"); my $kind = <$a>;
if ($kind =~ /fail/) { print "something is wrong\n"; exit 1 }
if ($kind =~ /wait/) { open(my $f, '>', "$tree/waiting"); close $f; sleep 60 }
system('/bin/cp', "$repo/tlpkg/texlive.tlpdb", "$tree/tlpkg/") == 0 or die;
my $bin = "$tree/bin/$platform";
open(my $out, '>', "$bin/latexmk") or die;
print $out $kind =~ /broken/ ? "#!/bin/sh\nexit 3\n" : "#!/bin/sh\necho \"\${0##*/} 1.0 (TeX Live 2025)\"\n";
close $out; chmod 0755, "$bin/latexmk";
symlink "latexmk", "$bin/$_" for qw(pdflatex xelatex lualatex bibtex biber synctex); # macOS checks each new file
open(my $tlmgr, '>', "$bin/tlmgr") or die;
print $tlmgr <<'END';
use strict;
my ($repo, @new) = ($ARGV[1], grep { !/^-/ } @ARGV[4 .. $#ARGV]);
$repo =~ s/#main .*//; $repo =~ s/%20/ /g;
(my $tree = $0) =~ s{/bin/.*}{};
print "[1/1, ??:??/??:??] install: $new[0] [1k]\n";
for (@new) {
    open(my $a, '<', "$repo/archive/$_.tar.xz") or die "no $_"; my $kind = <$a>;
    if ($kind =~ /wait/) { open(my $f, '>', "$tree/waiting"); close $f; sleep 60 }
}
open(my $in, '<', "$repo/tlpkg/texlive.tlpdb"); open(my $out, '>>', "$tree/tlpkg/texlive.tlpdb");
print $out "\n", <$in>;
END
"##;

    struct Fake {
        server: Server,
        snapshot: Snapshot,
        /// The app's data folder.
        data: tempfile::TempDir,
    }

    fn packed(text: &str) -> Vec<u8> {
        let mut out = lzma_rust2::XzWriter::new(Vec::new(), lzma_rust2::XzOptions::with_preset(0)).unwrap();
        out.write_all(text.as_bytes()).unwrap();
        out.finish().unwrap()
    }

    fn installer() -> Vec<u8> {
        let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast()));
        let mut header = tar::Header::new_gnu();
        header.set_size(INSTALLER.len() as u64);
        header.set_mode(0o755);
        tar.append_data(&mut header, "install-tl-20260301/install-tl", INSTALLER.as_bytes()).unwrap();
        tar.into_inner().unwrap().finish().unwrap()
    }

    impl Fake {
        /// TeX Live whose package `basic` says `basic`, and `units` says `units`.
        fn new(basic: &str, units: &str) -> Self {
            let data = tempfile::Builder::new().prefix("App Data ").tempdir().unwrap();
            let (server, snapshot) = Self::release("one", basic, units);
            Self { server, snapshot, data }
        }

        fn release(id: &str, basic: &str, units: &str) -> (Server, Snapshot) {
            let package = |name: &str, contents: &str, more: &str| {
                let (size, sum) = (contents.len(), sum(contents.as_bytes()));
                format!(
                    "name {name}\nrevision {id}\nshortdesc About {name}\n\
                     containersize {size}\ncontainerchecksum {sum}\n{more}\n"
                )
            };
            let database = [
                format!("name {SCHEME}\nrevision 1\ndepend basic\n\n"),
                package("basic", basic, "runfiles size=1\n RELOC/tex/latex/basic/basic.sty\n"),
                package("graphs", "graphs", "runfiles size=1\n RELOC/tex/latex/graphs/graphs.sty\n"),
                package("units", units, "depend graphs\nrunfiles size=1\n RELOC/tex/latex/units/units.sty\n"),
            ]
            .concat();
            let files = [
                ("install-tl.tar.gz", installer()),
                ("tlpkg/texlive.tlpdb.xz", packed(&database)),
                ("archive/basic.tar.xz", basic.into()),
                ("archive/graphs.tar.xz", b"graphs".to_vec()),
                ("archive/units.tar.xz", units.into()),
            ];
            let snapshot = Snapshot {
                id: id.into(),
                release: "2025".into(),
                mirrors: Vec::new(),
                database: remote(files[1].0, &files[1].1),
                database_sha512: sum(database.as_bytes()),
                installer: remote(files[0].0, &files[0].1),
                packages: vec!["basic".into()],
                size: Size { download: 1000, disk: 2000 },
            };
            let server = Server::new(files.map(|(path, bytes)| (path.to_string(), bytes)));
            let snapshot = Snapshot { mirrors: vec![server.url.clone()], ..snapshot };
            (server, snapshot)
        }

        fn tex(&self) -> Arc<ManagedTex> {
            ManagedTex::with_snapshot(self.data.path(), self.snapshot.clone())
        }

        fn dir(&self) -> PathBuf {
            self.data.path().join("tex")
        }

        fn trees(&self) -> Vec<String> {
            let names = fs::read_dir(self.dir()).unwrap().flatten().map(|entry| entry.file_name());
            let mut names: Vec<String> =
                names.map(|name| name.into_string().unwrap()).filter(|name| is_tree(name)).collect();
            names.sort();
            names
        }
    }

    fn wait(tex: &ManagedTex) -> ManagedTexStatus {
        until("it is done", || !tex.is_working());
        tex.status()
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let started = Instant::now();
        while !done() {
            assert!(started.elapsed() < Duration::from_secs(60), "waited too long until {what}");
            std::thread::sleep(Duration::from_millis(3));
        }
    }

    /// Wait until the work is done, which must have gone well.
    fn done(tex: &ManagedTex) -> ManagedTexInstallation {
        let status = wait(tex);
        assert_eq!(status.problem, None);
        status.installed.expect("it is installed")
    }

    #[test]
    fn what_was_installed_is_recorded_and_found_first() {
        let fake = Fake::new("basic", "units");
        let tex = fake.tex();
        let before = tex.status();
        assert_eq!((before.installed, before.work, before.offer.kept_bytes), (None, None, 0));
        let elsewhere = ToolchainSearch::new(vec!["/opt/tex/bin".into()]);
        assert_eq!(tex.search(&elsewhere).dirs, elsewhere.dirs);
        assert!(!fake.dir().exists(), "looking makes nothing");

        tex.install().unwrap();
        assert_eq!(tex.install().unwrap_err().code, ErrorCode::AlreadyExists);
        let installed = done(&tex);
        assert_eq!((&*installed.release, installed.packages), ("2025", 2));
        assert!(installed.disk_bytes > 0 && !installed.outdated && !installed.damaged);
        let bin = tex.search(&elsewhere).dirs.remove(0);
        assert!(bin.starts_with(&installed.location) && bin.join("latexmk").is_file(), "{bin:?}");
        assert!(tex.has(&bin.join("latexmk")) && !tex.has(Path::new("/bin/sh")));

        let record: Record = appdata::read(&fake.dir(), RECORD_FILE).unwrap();
        assert_eq!((&*record.snapshot, &*record.folder), ("one", "2025-1"));
        assert_eq!(record.database_sha512, fake.snapshot.database_sha512);
        let basic = RecordedPackage { name: "basic".into(), revision: "one".into(), bytes: 5, sha512: sum(b"basic") };
        assert!(record.packages.contains(&basic), "{:?}", record.packages);
        // Of the downloads only the list of packages is still needed.
        assert_eq!(fs::read_dir(fake.dir().join("downloads")).unwrap().count(), 1);
        assert_eq!(tex.status().offer.kept_bytes, 0);
        assert!(!fake.dir().join("work").exists());

        fs::remove_dir_all(bin).unwrap();
        assert!(tex.status().installed.unwrap().damaged);
        assert_eq!(tex.search(&elsewhere).dirs, elsewhere.dirs);
    }

    #[test]
    fn an_installation_that_failed_is_not_there() {
        for (kind, problem) in [("fail", "ended with"), ("broken", "doesn't work")] {
            let fake = Fake::new(kind, "units");
            let tex = fake.tex();
            tex.install().unwrap();
            let status = wait(&tex);
            assert!(status.problem.as_ref().is_some_and(|e| e.message.contains(problem)), "{:?}", status.problem);
            assert_eq!((status.installed, fake.trees()), (None, vec![]), "{kind}");
            assert!(!fake.dir().join(RECORD_FILE).exists());
            // Trying again needs no download.
            fake.server.asked();
            tex.install().unwrap();
            assert_eq!(wait(&tex).installed, None);
            assert_eq!(fake.server.asked(), [""; 0], "{kind}");
        }
    }

    #[test]
    fn a_download_that_failed_is_tried_again() {
        let fake = Fake::new("basic", "units");
        let tex = fake.tex();
        fake.server.fail("archive/basic.tar.xz", &[Fault::Status(500); 3]);
        tex.install().unwrap();
        let status = wait(&tex);
        assert!(status.problem.unwrap().message.contains("the server answered 500"));
        assert_eq!((status.installed, fake.trees()), (None, vec![]));
        assert!(status.offer.kept_bytes > 0);
        fake.server.asked();
        tex.install().unwrap();
        done(&tex);
        assert_eq!(fake.server.asked(), ["archive/basic.tar.xz"]);
    }

    #[test]
    fn stopping_leaves_the_installation_that_was_there() {
        let mut fake = Fake::new("basic", "units");
        let tex = fake.tex();
        tex.install().unwrap();
        let before = done(&tex);
        // An update, which hangs in the middle.
        (fake.server, fake.snapshot) = Fake::release("two", "wait", "units");
        let tex = fake.tex();
        assert!(tex.status().installed.unwrap().outdated);
        tex.install().unwrap();
        until("it installs", || fake.dir().join("2025-2/waiting").exists());
        assert!(!tex.status().work.unwrap().cancelling);
        // For another window it is only busy, and what is there can be used.
        let other = fake.tex();
        assert!(other.status().busy_elsewhere && !tex.status().busy_elsewhere);
        assert_eq!(other.install().unwrap_err().code, ErrorCode::AlreadyExists);
        assert_eq!(other.search(&ToolchainSearch::new(vec![])).dirs.len(), 1);
        other.tidy();
        assert_eq!(fake.trees(), ["2025-1", "2025-2"]);

        tex.cancel();
        assert!(tex.status().work.is_none_or(|work| work.cancelling));
        let status = wait(&tex);
        assert_eq!((status.problem, fake.trees()), (None, vec!["2025-1".to_string()]));
        let after = status.installed.unwrap();
        assert_eq!(ManagedTexInstallation { outdated: false, ..after }, before);
    }

    #[test]
    fn what_a_crash_left_is_deleted() {
        let fake = Fake::new("basic", "units");
        let tex = fake.tex();
        fake.tex().tidy();
        assert!(!fake.dir().exists());
        tex.install().unwrap();
        done(&tex);
        for left in ["2025-7/bin", "work/repository", "mine", "2025"] {
            fs::create_dir_all(fake.dir().join(left)).unwrap();
        }
        assert_eq!(tex.status().installed.unwrap().location, fake.dir().join("2025-1").display().to_string());
        tex.tidy();
        assert_eq!(fake.trees(), ["2025-1"]);
        assert!(!fake.dir().join("work").exists());
        assert!(fake.dir().join("mine").exists() && fake.dir().join("2025").exists(), "not the app's");
    }

    #[test]
    fn an_update_takes_the_added_packages_along() {
        let mut fake = Fake::new("basic", "units");
        let tex = fake.tex();
        tex.install().unwrap();
        done(&tex);
        let found = tex.find_packages(&["units.sty".into(), "basic.sty".into(), "mine.sty".into()]).unwrap();
        let units = TexPackage {
            name: "units".into(),
            summary: "About units".into(),
            files: vec!["units.sty".into()],
            download_bytes: 11, // with `graphs`
        };
        assert_eq!(found, [units]);
        assert_eq!(tex.add_packages(vec!["nope".into()]).unwrap_err().code, ErrorCode::NotFound);
        tex.add_packages(vec!["units".into()]).unwrap();
        assert_eq!(tex.status().work.map(|work| work.packages), Some(vec!["units".to_string()]));
        assert_eq!(done(&tex).packages, 4);
        assert_eq!(tex.find_packages(&["units.sty".into(), "graphs.sty".into()]).unwrap(), []);

        (fake.server, fake.snapshot) = Fake::release("two", "basic", "units");
        let tex = fake.tex();
        assert_eq!(tex.find_packages(&["graphs.sty".into()]).unwrap_err().code, ErrorCode::NotFound);
        tex.install().unwrap();
        let installed = done(&tex);
        assert_eq!((installed.packages, installed.outdated), (4, false));
        assert_eq!(fake.trees(), ["2025-2"]);
    }

    #[test]
    fn a_package_that_was_only_half_added_is_finished_later() {
        let mut fake = Fake::new("basic", "wait");
        let tex = fake.tex();
        tex.install().unwrap();
        done(&tex);
        tex.add_packages(vec!["units".into()]).unwrap();
        until("it adds", || fake.dir().join("2025-1/waiting").exists());
        tex.cancel();
        let installed = done(&tex);
        assert_eq!((installed.unfinished, installed.packages), (vec!["units".to_string()], 2));
        // As another app sees it, once whatever stopped it is over. The same release, but it goes on.
        (fake.server, fake.snapshot) = Fake::release("one", "basic", "units");
        let tex = fake.tex();
        assert_eq!(tex.status().installed.unwrap().unfinished, ["units"]);
        tex.install().unwrap();
        let installed = done(&tex);
        assert_eq!((installed.unfinished, installed.packages), (vec![], 4));
    }

    #[test]
    fn removing_deletes_only_what_the_app_made() {
        let fake = Fake::new("basic", "units");
        let tex = fake.tex();
        tex.install().unwrap();
        done(&tex);
        let mine = [fake.data.path().join("Thesis/main.tex"), fake.dir().join("mine/a.sty")];
        for file in &mine {
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "Mine").unwrap();
        }
        // A link out of the installation is deleted, not followed.
        std::os::unix::fs::symlink(mine[0].parent().unwrap(), fake.dir().join("2025-1/link")).unwrap();

        let build = tex.in_use().unwrap();
        tex.remove().unwrap();
        until("it waits", || tex.is_working());
        tex.cancel(); // which it can't be
        std::thread::sleep(Duration::from_millis(50));
        assert!(tex.is_working() && tex.status().installed.is_some(), "a build uses it");
        drop(build);
        let status = wait(&tex);
        assert_eq!((status.installed, status.problem), (None, None));
        assert_eq!(fake.trees(), [""; 0]);
        assert!(!fake.dir().join("downloads").exists());
        assert!(mine.iter().all(|file| fs::read_to_string(file).unwrap() == "Mine"));
        assert_eq!(tex.find_packages(&["units.sty".into()]).unwrap_err().code, ErrorCode::NotFound);
    }

    #[test]
    fn closing_the_app_stops_the_work() {
        let fake = Fake::new("wait", "units");
        let tex = fake.tex();
        tex.install().unwrap();
        until("it installs", || fake.dir().join("2025-1/waiting").exists());
        assert!(tex.shut_down(Duration::from_secs(20)));
        assert_eq!((tex.status().installed, fake.trees()), (None, vec![]));
    }

    #[test]
    fn a_record_that_names_another_folder_is_not_believed() {
        let fake = Fake::new("basic", "units");
        let tex = fake.tex();
        tex.install().unwrap();
        done(&tex);
        let path = fake.dir().join(RECORD_FILE);
        let text = fs::read_to_string(&path).unwrap();
        for folder in ["../../Thesis", "/", "", "2025-1/bin", "downloads"] {
            fs::write(&path, text.replace("\"2025-1\"", &format!("{folder:?}"))).unwrap();
            assert_eq!(tex.status().installed, None, "{folder:?}");
        }
    }
}

#[test]
fn only_the_apps_own_folders_are_taken_for_installations() {
    for (name, ours) in
        [("2025-1", true), ("2025-12", true), ("2025", false), ("2025-", false), ("-1", false), ("mine-1", false)]
    {
        assert_eq!(is_tree(name), ours, "{name}");
    }
}
