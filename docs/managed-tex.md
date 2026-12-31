# The app's own TeX Live

Pendulum can install a TeX Live for people who have none that builds their project. This page says how that works,
what it took on each platform and how to maintain it. The code is in `crates/pendulum-core/src/managed/`, the UI in
`src/workspace/ManagedTex.tsx`.

## What is installed

TeX Live 2025 as it was frozen on 2026-03-01, from the public archive of old releases. Not 2026: it still changes, so
its files have no lasting checksums, and its Biber needs macOS 27.

`snapshot.rs` names the packages: LaTeX with its recommended packages and fonts, pdfLaTeX, XeLaTeX, LuaLaTeX, BibTeX,
Biber and biblatex, latexmk, and packages and classes that papers and theses often use. Documentation and sources are
left out. Two packages are a large part of the download and are there on purpose:

- **Biber**, up to 70 MB because it brings its own Perl. biblatex documents don't build without it.
- **cm-super**, about 65 MB. Without it, documents with `\usepackage[T1]{fontenc}` get bitmap fonts.

## How it works

1. **Download.** The app knows the size and SHA-512 of the installer and of the package database. The database has the
   SHA-512 of every package. Four sites have the same files, and it doesn't matter which one answers: a file with
   another checksum is dropped.
2. **Install.** The archives are copied into a small repository on this computer and checked again there. TeX Live's own
   `install-tl` installs from it. It uses no network, its home and temporary folders are the app's, and it ends with the
   app, also when that crashes.
3. **Finish.** Every program has to answer. Then `managed.json` records the release, each package with its revision,
   size and SHA-512, and the checksum of the database. Only now does the installation count.

An update installs next to the old installation and replaces it at the end, with the packages the user added.

Adding a package downloads that package and what it depends on, and has `tlmgr` put them into the installation in use.
That takes a second or two. It waits for builds that run, builds that start meanwhile wait for it, and it can't be
cancelled in the middle.

Builds are not involved. They run in the sandbox, without network, and can read the installation but not change it. When
one stops at a file that isn't there, the app looks the file up in the database it has and offers the package. Only a
click installs it.

On Linux and macOS, TeX Live uses the system's Perl. macOS has one. On a Linux without it, the app says to install it
before it downloads anything.

The app writes only to `tex` in its local data folder: no `PATH`, no registry, no other TeX installation, no project.
In there, it writes down each folder before it makes it (`folders.json`) and deletes no other. It doesn't follow links,
so `tex` and `tex/downloads` have to be real folders.

## When something fails

| What happens | What the app does |
|---|---|
| The connection breaks or a site is down | Goes on where it stopped, with the next site, up to three rounds. After that it says why it stopped and keeps what came. |
| The user cancels, or the app or computer stops while downloading | Nothing counts as installed. **Resume Installation** downloads only the rest. After 30 days the kept files are deleted. |
| A file has another checksum | It is deleted and downloaded from another site. |
| Setup is cancelled, crashes or a program doesn't answer | The half-made folder is deleted, now or when the app starts next. An older installation stays in use. |
| The app or computer stops while a package is added, or adding it fails | This LaTeX isn't used until that is finished, not even to check its programs. The app does that when it starts next if every download is still there and right. If not, Compile Settings offers to finish. |
| The disk is full or the folder can't be written | It says so. What was downloaded is kept. |
| Files of the installation, or the list of packages, are gone | It is shown as damaged and can be installed again. |
| `managed.json` is damaged | Nothing counts as installed and nothing is deleted, not even when asked to, until LaTeX is installed again. |
| `managed.json` is from a newer version of the app | This version changes nothing. |
| A lock can't be taken, for example because the disk has none | Nothing is installed, changed, deleted or used, and it says why. |
| Something of the user's is in the place of a file or folder of the app's | It stays, and the app says what to move away. |
| Another Pendulum window works on it or builds with it | Only one works on it at a time. Deleting waits 10 seconds for a running build, then asks to try again later. |

`tex/setup.log` has what TeX Live's programs printed last. The unit tests in `managed/tests.rs` play these through with a small
local site and stand-in programs, except a full disk and the 30 days.

## Measurements

On GitHub's machines on 2026-12-27, by the job in step 3 below. It installs, extends, uses, replaces and removes the
app's TeX Live from the public archive. Times are for one or two runs, so take them as an idea.

| | macOS 26 (Apple silicon) | Linux (x64) | Windows (x64) |
|---|---:|---:|---:|
| Download | 227 MB | 169 MB | 227 MB |
| On disk | 462 MB | 396 MB | 556 MB |
| Packages | 452 | 452 | 453 |
| Downloading, after the first 40 MB | 6–8 s | 14–18 s | 21 s |
| Installing | 27–28 s | 18–19 s | 48–60 s |
| Finishing (formats, and the first start of each program) | 33–38 s | 41–44 s | 46–69 s |
| Adding a package | 1 s | 1 s | 2 s |
| Removing | 1 s | 1 s | 4 s |

These machines have much faster connections than most homes: at 50 Mbit/s, downloading 227 MB takes about 40 seconds
at best. While it installs, the disk needs room for the download too, twice where copies take space (macOS shares it),
and during an update for both installations.

**Failure recovery.** Each run cancels the first download after 40 MB. 38 to 47 MB were kept, nothing counted as
installed, and the second try went on from there and finished.

**Compiling offline.** With that installation alone, the job builds every project in
[`fixtures/test-projects`](../fixtures/test-projects/README.md), including the paper and the thesis with BibTeX and
Biber, and runs the security projects. Builds have no network, so nothing can be fetched on the side. On Windows all of
it runs as a user who isn't an administrator.

**Not measured:** Macs with Intel processors, Linux on ARM, and Windows on ARM. TeX Live has programs for the first two,
and Windows on ARM runs the ones for x64.

## Moving to another release

1. Pick a release that is frozen: its `tlnet-final` folder exists and the next release is out.
2. In `snapshot.rs`, change `id`, `release`, the mirrors' paths, and the sizes and SHA-512 of the installers and the
   database. Check TeX Live's signature of the `.sha512` files first (`gpg --verify`, key on
   [tug.org](https://tug.org/texlive/verify.html)).
3. Run `gh workflow run platform-smoke.yml --ref <branch> -f platform=all -f scope=managed-tex`. It prints the sizes
   on lines with `MEASURED`, and fails if the offer's sizes are more than 10% off.
4. Update the table above. Users are then offered the update in Compile Settings.
