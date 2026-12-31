# Pendulum

A local-first LaTeX editor for the desktop (macOS, Windows and Linux), built with Tauri 2: a Rust core and a
TypeScript/React UI with CodeMirror 6 and PDF.js.

**Status:** early foundation. Open any folder as a project (Open Folder…, or Recent), browse and organize its
files in a tree, edit them, and compile them with the LaTeX installed on your computer, with the PDF alongside. On
first launch, and whenever the last project's folder is gone, the app opens a bundled sample project.

## Projects

A project is an ordinary folder of LaTeX sources; Pendulum never moves its files into a store of its own.

- **Files** shows the folder as a tree, listed one folder at a time as you open them, so it works at any depth.
  Right-click (or Shift+F10) for New File, New Folder, Rename or Move, Move to Trash and Set as Main File. F2 renames,
  Delete moves to the Trash.
- **Nothing is overwritten.** Creating, renaming or moving onto a name that is taken fails with a message instead.
  New names must work on macOS, Windows and Linux (no `\ / : * ? " < > |`, no trailing dot or space, no reserved
  Windows names such as `CON`).
- **Deleting moves to the operating system's Trash**, after a confirmation, so it can be restored from there. Unsaved
  changes are saved first; any that can't be are kept for recovery. (The item is staged in a hidden folder at the
  project's top level on its way, so the Trash's "Put Back" may not know its original folder; drag it back instead.)
- Folders are shown at their own location only: a symlink to a folder shows as unavailable, so every file has one
  path in the tree. A main file named in `pendulum.json` through such a link is opened at its real location.
- **One file, one tab.** A link to a file inside the project, or its name in other letter case on a disk that ignores
  case, opens the file itself: one tab, one set of unsaved changes, saved at its real path. (Hard links are separate
  files, since saving replaces the file.)
- Open files follow renames and moves, keeping unsaved changes and undo history.
- **Files save themselves** a second after you stop typing. Every save, automatic or not, writes a complete new file
  and then swaps it in, so a crash leaves either the old file or the new one, never half of one. The bundled sample
  is saved only when you ask. See [Autosave and recovery](#autosave-and-recovery).
- **Unsaved changes are never dropped silently.** Closing a tab, closing the window or quitting asks whether to save,
  discard or cancel. The app closes only once every write has finished; if one fails, it stays open and says why.
  After a force-quit or a crash, the next launch offers to recover them.
- **Recent projects** are kept on this machine, in the app's data folder (`recent-projects.json`), never in the
  project. The app reopens the most recent project on launch.
- **Shared settings** live in `pendulum.json` at the project root, so they travel with the project:

  ```json
  { "version": 1, "mainFile": "thesis.tex", "engine": "xelatex", "bibliography": "biber" }
  ```

  Every field is optional, and all three can be changed in **Compile Settings** (click the TeX badge in the header).
  Without `mainFile`, the main file is the one `.tex` file that starts a document with `\documentclass` (`standalone`
  and `subfiles` parts don't count), else `main.tex` or the only `.tex` file at the top level. When several files
  start a document, or the project is too large to search in full (over 200 `.tex` files or 1,000 folders), the app
  asks which one to build and saves the choice here. `engine` is
  `pdflatex`, `xelatex` or `lualatex` (default `pdflatex`); `bibliography` is `auto`, `bibtex`, `biber` or `none`
  (default `auto`: latexmk runs what the document needs; a build says so when the document needs the other one than
  was chosen). Missing or invalid values fall back to the defaults and are
  listed under the header. A file Pendulum can't fully read (invalid JSON, or a newer `version`) is never rewritten.
  Unknown keys are kept when the app updates the file. Moving the main file updates `mainFile`.
- **Build trust** is off for every project until it is turned on in **Compile Settings**. It is kept on this machine
  only (`trusted-projects.json` in the app's data folder), so a project can't declare itself trusted. See
  [How builds are isolated](#how-builds-are-isolated).

## Compiling

- **Compile** (⌘↩, or Ctrl+Enter on Windows and Linux) saves every open file and builds the main file with the
  project's engine and bibliography tool. If a file can't be saved, nothing is built and the app says which one.
- **Trusted projects also compile by themselves**: when opened, and one second after the last change. Compile Settings
  has a switch and a longer wait. Untrusted projects compile only when you ask.
- **Changing something during a build** lets it finish, then builds once more with the latest text. A build stops early
  when you press **Cancel**, press Compile after a change, change the settings it was built with, or close the project.
- **The last good PDF stays** when a build fails, is cancelled or runs out of time. The status bar gives the first
  error with its file and line, and clicking the build status opens the complete log. A new PDF keeps your place and
  zoom.
- **Nothing is written to the project.** PDFs, logs and LaTeX's working files are kept in the `builds` folder of the
  app's data folder, and removed for projects that haven't been built in 90 days. Until a project has been compiled
  here, the app shows the PDF next to its main file, if there is one, marked "From your project folder".
- A build may take up to 5 minutes. See [How builds are isolated](#how-builds-are-isolated).

## The PDF preview

- **Pages:** the arrows and the page number above the preview turn to a page; ← and → do too, unless the page is zoomed
  in wider than the preview. Zoom goes from 25% to 400%, or fits the width.
- **From the source to the PDF:** **Show in PDF** (Mod+J) marks what the line under the cursor became, in included files
  too.
- **From the PDF to the source:** double-click the PDF (or Mod+click) to put the cursor on the line that made that text.
  Mod+J in the preview does it for the middle of the view.
- **Jumps are about the PDF on screen.** Lines that changed since it was compiled can be a little off until the next
  compile. A PDF from the project folder, which wasn't compiled here, has no jumps. TeX records whole lines or
  paragraphs, not words, and text from a generated file, such as BibTeX's bibliography, leads to the source just before
  it on the page.
- **If a new PDF can't be shown**, the one before it stays, with the reason above it. A new one takes its place once all
  pages in view are drawn, so what is on screen is always of one version.
- **It works offline.** The standard fonts, the character maps for Chinese, Japanese and Korean, and the decoders for
  JPEG 2000 and JBIG2 images come with the app, and its security policy allows no network access.
- **Memory:** the drawn pages take 256 MiB at most. Those not looked at for longest go first, and are drawn again when
  needed. See [docs/perf/](docs/perf/README.md#the-previews-memory-budget).

## Changes from elsewhere

- **Files changed by another program show up by themselves.** Pendulum watches the project folder and everything in it.
  An open file without unsaved changes takes in the new text, with the cursor, the selection and the place on screen
  left where they were in the rest of it; Undo brings the earlier text back. The Files tree and the settings in
  `pendulum.json` follow too, and a trusted project compiles again. Only a PDF from the project folder itself, shown
  until the app has compiled the project, is not reloaded.
- **Unsaved changes are never replaced.** If their file changes, or is deleted, a banner lets you choose; see below.
  A deleted file without unsaved changes stays open too, until you close it or the file is back.
- Where the system can't tell about changes (some network drives, or more folders than it can watch), Pendulum looks
  at the folder every few seconds, or at least each time you come back to its window.
- **One window edits a project at a time.** If a project is already open in another running Pendulum, the second one
  shows it read-only and follows what the first one saves. Once the first one has closed it, or has crashed,
  **Edit Here** takes over. It doesn't matter which path the folder was opened by.
- Recent projects and build trust are shared by every running Pendulum, and each sees the others' changes.

## Autosave and recovery

- **Unsaved text is also kept outside the project**, in the `recovery` folder of the app's data folder, within about
  half a second of an edit (longer for very large files). It goes away once the file is saved, or when you choose
  not to save it.
- **After a crash or force-quit**, opening the project shows what was unsaved, against the file on disk. One button
  restores it all, without losing anything: a file that changed on disk in the meantime keeps both versions. For each
  file you can choose something else first: put your edits over the newer version, leave it for later, or discard the
  edits. Nothing happens until you press the button. "Decide Later" keeps everything; Recover… in the status bar
  brings it back.
- **A file changed by another program is never overwritten.** Each save checks that the file on disk is still the
  version you started from. If it isn't, or the change is noticed before that, autosave stops for that file and a
  banner lets you compare the versions, keep both (yours becomes `<name>-recovered.tex`), or choose one. A file deleted
  or moved elsewhere isn't brought back unless you ask. Another program writing in the instant between a save's check
  and its swap can still be missed.
- **Interrupted moves to the Trash** are listed too. The file is still in the project's hidden staging folder, and
  Put Back returns it to where it was. Nothing in there is deleted automatically.
- **Limits.** Recovery data is kept for 90 days, up to 500 files and 256 MiB across all projects. Beyond
  that the oldest entries of earlier sessions go first, and only after the newer one is safely written. Entries of a
  running app are never removed to make room; if there is no space left, the app says that edits aren't being kept.
- Recovery data is plain text, readable only by your user account on macOS and Linux. Entries belong to the project's
  folder, so they aren't offered after the folder is moved or renamed outside Pendulum.
- A crash in the middle of a save can leave a hidden `.<name>.pendulum-….tmp` file next to the original. It is safe to
  delete.

## Keyboard shortcuts

Mod is Command (⌘) on macOS and Ctrl on Windows and Linux.

| Shortcut | Action |
|---|---|
| Mod+0, Mod+1, Mod+2 | Move to Files, the editor or the preview, from any pane |
| F6, Shift+F6 | Move to the next or previous of Files, tabs, editor and preview |
| Mod+S, Mod+Alt+S | Save the current file, or every changed file |
| Mod+W | Close the current tab |
| Ctrl+Tab, Ctrl+Shift+Tab | Next or previous tab |
| Mod+J | Show the cursor's line in the PDF or, from the preview, the source of what is in the middle of it |
| ←, → | In the preview: previous or next page |
| Mod+=, Mod+-, Mod+9 | In the preview: zoom in, zoom out, fit the width |

## Requirements

- **Node.js 24** or newer, with npm.
- **Rust**, the current stable toolchain ([rustup](https://rustup.rs)). Tested with 1.100.
- The platform prerequisites for Tauri 2 ([details](https://v2.tauri.app/start/prerequisites/)):
  - **macOS:** Xcode Command Line Tools (`xcode-select --install`).
  - **Linux (Debian/Ubuntu):**
    `sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`
  - **Windows:** Microsoft C++ Build Tools and WebView2 (preinstalled on Windows 10 and 11).
- Optional: TeX Live 2020+ or MacTeX. MiKTeX 20+ is detected, but builds with it are blocked for now because it can't
  run in the build sandbox yet. On Linux, builds need kernel 6.2 or newer. The app finds TeX on `PATH` and in the
  usual install folders, and Compile Settings says whether the project has what it needs, or what to install.
  **Details** there lists each program (latexmk, pdfLaTeX, XeLaTeX, LuaLaTeX, BibTeX, Biber, SyncTeX) with its version
  and location. Detection only asks each program for its version. Nothing needs TeX to build or test.

## Commands

Run everything from the repository root.

| Command | What it does |
|---|---|
| `npm ci` | Install the exact dependency versions from `package-lock.json`. Run this first. |
| `npm run dev` | Start the app in development mode (Vite dev server with hot reload, debug Rust build). Uses port 1420, or the next free port when another dev app holds it, so several can run at once. |
| `npm run check` | **Run before opening a PR.** Runs `npm run lint` and `npm test` in order. Prints one line per passing step and stops at the first failure with its name, output and a non-zero exit code. |
| `npm test` | Run all tests: Vitest for the UI (`npm run test:web`), script tests (`npm run test:scripts`), then `cargo test` for the Rust crates (`npm run test:core`). |
| `npm run lint` | ESLint, TypeScript type checking, `cargo fmt --check` and Clippy (warnings are errors). |
| `npm run build` | Release build and installers for the current OS: `.app` and `.dmg` on macOS, `.deb` and AppImage on Linux, an NSIS installer on Windows. Output goes to `target/release/bundle/`. |
| `npm run build:app` | macOS only: just the `.app` bundle, which is quicker than `npm run build`. |
| `npm run smoke` | Launch the release build, check that the workspace loads the source and the PDF, and exit. Add `-- --runs N` to repeat. |
| `npm run measure` | Launch the release build several times (default 5, `-- --runs N`) and report startup, editor and PDF timings and memory. See [docs/perf/](docs/perf/). |
| `npm run contract` | Regenerate the TypeScript bindings and JSON Schema after changing the Rust contract types. |
| `npm run qa` | Build and start a QA app that automated checks drive from the command line. See [QA mode](#qa-mode). |
| `npm run qa:stop` | Stop this checkout's QA app and delete its temporary folder. |
| `npm run test:qa` | End-to-end checks of QA mode against the real app. Needs an unlocked, awake display, so it isn't part of `npm test`. CI runs it on Linux for every PR, and weekly on macOS and Windows. |
| `npm run test:tex` | Compile all LaTeX test projects in `fixtures/test-projects/` with real TeX Live and check expected results (skips cleanly when TeX is missing). |
| `npm run test:tex:required` | The same, but fails when TeX tools are missing or any project was skipped. See [when CI runs it](docs/ci/README.md#regular-ci). |

Builds are unsigned for now. On macOS, open an unsigned build with right-click → Open the first time.

`npm run smoke` and `npm run measure` need a release build (`npm run build` or `npm run build:app`) and an awake,
unlocked display: web views pause rendering in hidden windows, and the scripts report that when it happens.
Both run in the background, with the same unseen window as [QA mode](#qa-mode), so you can keep working. On macOS and
Windows `npm run smoke` fails if the app takes focus. On Linux they need Xvfb (Debian and Ubuntu:
`sudo apt install xvfb`), which draws in software, so timings there don't compare with those on a real display.

## QA mode

QA mode lets agents and scripts check the real app's behaviour through commands: open a project, read what the app
shows as JSON, edit a line, save, and take a screenshot. It never touches your own app data or windows.

```sh
npm run qa                                   # build (if needed) and start; prints the state once it's ready
npm run qa -- state                          # what the app shows, as JSON (add --text for file contents and the PDF page)
npm run qa -- edit main.tex 3 "% a new line"  # replace line 3 in the editor (one past the end appends)
npm run qa -- save                           # save every file with unsaved changes (or: save <file>)
npm run qa -- screenshot                     # PNG in target/qa/screenshots/ (or: --out <file.png>); macOS only
npm run qa -- open ../my-paper [--main thesis.tex]   # open another project folder
npm run qa -- ping                           # pid, branch, window mode and folders of the running app
npm run qa:stop
```

| Command | Arguments | Reply |
|---|---|---|
| (none) / `start` | `--window invisible\|visible`, `--project <dir>`, `--idle <seconds>`, `--build-limit <seconds>` (stop a build after this long; default 5 minutes), `--no-build` | The app's details and its state once ready. Returns the running app if there already is one. |
| `state` | `--text` | The state (below). |
| `edit` | `<file> <line> <text>` | The state after the edit. Opens and shows the file first. |
| `save` | `[<file>]` | The state after saving. Without a file, saves every file with unsaved changes. |
| `compile` | `--no-wait` | The state once this build has ended, whichever way, and its PDF is drawn: see `compile.status` below. Exits with 1 unless it succeeded. With `--no-wait`, the state once it has been asked for. |
| `to-pdf` | `<file> <line>` | The state, with `--text`, once that line's place in the PDF is marked and drawn; `pdf.mark` says where it is. Fails with `notFound` if the PDF shows nothing of the file. |
| `to-source` | `<page> <x> <y>` (in points from the page's top left corner) | The state once the cursor is on the source of that place: `activeFile` and `activeLine`. Fails with `notFound` if it has none in the project. |
| `preview` | `--page <n>`, `--zoom <scale\|fit>` | The state, with `--text`, once the pages then in view are drawn. |
| `cancel` | | The state after stopping the build under way. |
| `open` | `<dir>`, `--main <file>` (default: the project's `pendulum.json`, else the one file that starts a document, `main.tex` or the only top-level `.tex` file) | The state once the project is on screen. Unsaved edits are dropped. |
| `recover` | `<id> <restore\|keepBoth\|discard>` | The state after settling that entry of `recovery`. An interrupted move to the Trash is put back by any action. |
| `close` | `--via window\|quit` (default `window`; `quit` is macOS only) | `{ asked }`. Closes the window, or quits, as the user would, so the app asks first when there are unsaved changes. |
| `screenshot` | `--out <file.png>` | `{ path, width, height }`. |
| `ping` | | `{ pid, branch, title, window, runDir, appDataDir }`. |
| `kill` | | `{ killed, pid, runDir }`. Kills the app outright, as a crash would, and keeps its run folder. |
| `start --resume` | as `start` | Starts again in the last run's folder, with the same project and app data. |
| `stop` (`npm run qa:stop`) | | `{ stopped, pid }`, plus a `reason` when it left the process running. |

Each reply is JSON on stdout. Errors are `{ "error": { "code", "message" } }` on stderr with exit code 1; the codes
are the core's (`notFound`, `pathRejected`, …) plus `timeout`, `notRendering`, `notRunning`, `busy` and `unsupported`.
The app runs commands one at a time, except that `compile` and `cancel` don't wait for others or hold them up. `open` fails with `busy` while an edit, save or reload that timed out may
still be writing to the current project.

The state has `ready`, `workspace`, `error`, `activeFile`, `activeLine`, `openFiles` (path, line count, `dirty`, `conflict`, and the
text with `--text`), `unsavedChanges`, `recovery` (`edits` and `stranded`, each with the `id` that `recover` takes), `toolchain.status` (the search for LaTeX: `checking`, `checked` or `failed`), `compile.status`, `diagnostics`, `pdf` (status, file, page count, current page, zoom, the `build` that made it, the last `mark` and, with `--text`, what is `shown`: the text of the page at the top and how much of it isn't white) and
`window` (`visible`, `rendering`). `compile.status` is `notCompiled`, `building`, `succeeded`, `failed`, `timedOut`,
`cancelled`, `superseded` (another build took its place) or `notRun` (a file couldn't be saved, say, or LaTeX isn't
installed), with the reason in `compile.message`. `diagnostics` has the last build's errors and warnings. The types are `QaState` in `src/platform/bindings.ts`, generated from
`crates/pendulum-core/src/qa.rs`.

How it works:

- **Separate build.** `npm run qa` builds with the `qa` Cargo feature into `target/qa/`. Release builds never enable
  it, so the control server, the QA window and screenshots aren't compiled into builds given to users, and the core
  rejects QA replies without it.
- **Throwaway data.** Every run gets a new temporary folder for app data and a copy of the sample project, so saves
  never change `fixtures/`. The web view uses a non-persistent data store. `qa:stop` deletes the folder, but only a
  real folder directly in the system temp folder that holds the run's token.
- **One app per checkout.** Each checkout records its app in `target/qa/run.json` (pid, port, token). QA apps from
  different checkouts run side by side, each with `Pendulum QA · <branch>` as its window title, and `qa:stop` stops
  only its own: it signals the recorded pid only while that pid runs this checkout's QA binary, and leaves it alone if
  the app there turns down the run's token. The app listens on 127.0.0.1 and answers only requests that carry the run's
  token.
- **Never in the way.** On macOS the window is invisible (transparent, click-through, no Dock icon, never focused)
  but keeps drawing; [docs/qa/2026-12-11-macos-window.md](docs/qa/2026-12-11-macos-window.md) has the evidence. On
  Windows it is beyond every display, out of the taskbar and Alt+Tab, and can't be focused. On Linux the app runs on a
  virtual display of its own, which needs Xvfb. [docs/qa/2026-12-28-windows-linux.md](docs/qa/2026-12-28-windows-linux.md)
  covers both. With `--window visible` it is an on-top window labelled with the branch. Either way it closes itself after
  30 idle minutes.
- **No silent hangs.** Web views stop drawing on a locked or sleeping screen. Then `state` reports
  `window.rendering: false`, `screenshot` fails with `notRendering`, and commands that wait for the UI fail with
  `timeout` after 20 s. `compile` waits as long as a build may take, and a minute more.

## Layout

```
src/                     React UI
  platform/              the only code that talks to the core (Tauri IPC); bindings.ts is generated
  workspace/             file tree (tree/), editor (CodeMirror 6) and PDF preview (PDF.js) panes, dialogs
  diagnostics/           measurement workload, loaded only for smoke and measure runs
  qa/                    QA bridge: runs QA commands in the UI, loaded only in QA mode
crates/pendulum-core/    the core: command contract, dispatcher, file scope and process policy (no Tauri)
crates/fake-latexmk/     test-only stand-in for latexmk and test-project verification helpers (never ships)
src-tauri/               Tauri host: window, one IPC command, capability and bundle config; QA server in src/qa/
fixtures/sample/         the bundled sample project and its compiled PDF
fixtures/test-projects/  repeatable working and broken LaTeX projects with expected-result files
scripts/                 smoke/measure launcher, QA launcher (scripts/qa/) and contract generator
docs/                    spikes, performance reports and QA window evidence
```

## How the UI reaches the platform

The UI never touches files or processes itself. Components call the `Platform` interface in `src/platform/`, which
sends every request as one typed IPC command, `core_call`, carrying `{ command, args }` and the project session it
belongs to (see below). The Rust core:

- **validates** each payload against the contract in `crates/pendulum-core/src/contract.rs`: unknown commands,
  unknown or missing fields, wrong types and oversized requests are rejected before anything runs;
- **confines file access** to the project folder (sources) and the build output folder (PDFs). Paths must be plain
  `/`-separated relative paths; absolute paths, `..`, `.git` and symlinks that lead outside are rejected, for
  listing, create, move and trash as for reads, and listing, create, move and trash also refuse paths through a
  symlinked folder. Saving replaces an existing source file atomically,
  and only while it still has the version (a hash of its contents) that the UI sends along. Renaming or trashing a symlink acts on the
  link, never on what it points to. The Trash only takes paths, so an entry is first moved through the checked
  folder handle into a fresh staging folder at the project's top level, and only that path is handed over;

- **opens only folders the user picked**: `project.choose` shows the native folder picker from Rust, and
  `project.openRecent` accepts only a path already in the recent list, so the UI can't name a folder itself;
- **keeps unsaved text** for the UI (`recovery.write`) in the app's data folder, one entry per open document. Each
  running app holds a lock on its session, so another one never offers or removes entries still in use. See
  `crates/pendulum-core/src/recovery.rs`;
- **lets one running app change a project** (`ownership.rs`): the first one to open it holds a lock on a file in the app's
  data folder, named after the folder's identity on disk, so links and other spellings of its path count as the same
  project. The system lets go of the lock when an app ends, however it does, so there is no stale lock to clean up. In
  any other app, commands that change the project fail with `readOnly` until `project.claim` succeeds;
- **shares its lists between running apps** (`appdata.rs`): recent and trusted projects are read, changed and replaced
  whole under a lock, so no app undoes another's change and a crash leaves the list from before;
- **asks the UI before closing**: on a quit or a closed window the host keeps the app open and sends the page an event;
  the page answers with `app.close` once nothing is left to save. If the page doesn't react within five seconds, a
  native dialog offers to close anyway or keep waiting. See `src-tauri/src/closing.rs`;
- **finds places in PDFs** (`synctex.rs`): it reads the SyncTeX data of the builds it keeps by itself, with limits on its
  size, and answers only with files of the project. The UI names a build by its number, never a path;
- **starts processes only from an allowlist** with fixed arguments, without a shell, with a cleared environment
  (`shell_escape=f`) and a timeout. The UI cannot name a program or pass arguments. LaTeX builds also run in an
  operating-system sandbox (next section).

The webview's Tauri capability grants only `core_call`, no plugins are installed (the folder picker is the `rfd`
crate, called from Rust), and the content security policy
allows no network access. The contract is transport-agnostic: the TypeScript types (`src/platform/bindings.ts`) and
a JSON Schema (`crates/pendulum-core/schema/contract.schema.json`) are generated from the Rust types, and tests fail
when either is stale.

### Project sessions and background work

Each time a project is opened, that opening is a **session** with an id of its own, also when it is the same folder
again. The id comes with the workspace description, and it is what ties work to the project it was started for:

- **Commands** about the open project (`platform.project(session)` in the UI) carry the id. The core refuses one from a
  session that has ended with `sessionEnded` and does nothing, since the same path may now name another file.
- **Background work**, such as looking for TeX, runs as a task of the session in the core (`session.rs`). The command
  that starts it returns at once, and the task reports through typed events (`ProjectEvent` in `contract.rs`) that carry
  the session and a task number. Opening a project, starting the same kind of task again or quitting cancels the task,
  stops the programs it runs and sends nothing more from it.
- **In the UI**, a `ProjectSession` (`src/workspace/session.ts`) is the open project's session. Work compares it with the
  current one after each wait, and ending it unsubscribes everything that listens through it.

- **Watching the project** (`watch.rs`) is such a task, and doesn't end by itself. Its `files.changed` events say where to
  look, never what is there: the UI (`useDiskChanges.ts`, and `reconcile` in `Workspace.tsx`) reads those files and
  compares versions. So the app's own saves, and events that come late, twice or out of order, find nothing new, and
  reading leads to no further event. Whatever may have been missed (before the watch was in place, or when the system
  drops events or the watch breaks) is made up for by one event that says to look everywhere. Git's files,
  Pendulum's temporary ones and its data folder, where build output goes, are left out.

To add background work: add its events to `ProjectEvent` and a `TaskKind`, start it with `Session::start`, and run
`npm run contract`. The type checker then points at every place in the UI that has to decide about the new events. A new
`ErrorCode` works the same way (`src/platform/errors.ts`).

The one step that isn't cancelled is unpacking Biber on Windows (see below), because every project uses the result.

## How builds are isolated

A LaTeX project is a program: it can read files into its PDF, and its `.latexmkrc` is Perl code. Two separate
protections apply to every build. The code is in `build.rs` and `sandbox/`, both in `crates/pendulum-core/src/`;
`builds.rs` there queues a project's builds and keeps their results.

**Build trust** decides whether a project's own settings run. By default latexmk ignores the project's `.latexmkrc`
(`-norc`) and LaTeX can't start other programs (`shell_escape=f`). Trusting the project turns both on.

**The sandbox** always applies, trusted or not, to latexmk and everything it starts:

| | macOS | Linux (kernel 6.2+) | Windows |
|---|---|---|---|
| Files | Seatbelt | Landlock | AppContainer |
| Network | Seatbelt | seccomp | AppContainer |
| Stopping every process | Seatbelt marker | process group, kept closed by seccomp | Job Object |

- **Reads:** the project, the TeX installation, the user's own TeX packages and fonts, and the system's libraries and
  fonts. Nothing else, whether by absolute path, `..` or symlink.
- **Writes:** only the build's output, cache and temporary folders. The project folder is read-only. Each project has
  its own cache, so one project can't tamper with another's builds. Trusted and untrusted builds of a project use
  separate parts of it, so nothing a trusted build left there runs after trust is revoked.
- **Network:** none, including programs on this computer.
- **Environment:** built from scratch, so tokens and other variables from the user's session are never passed on.
- **Limits:** 5 minutes, 4 GiB of memory and 64 processes, plus 2 GiB per file on macOS and Linux. Reaching one, or
  cancelling, stops the whole process tree. So does a crash of the app, and what that build left isn't used again.

If any part can't be set up, the build is blocked and the message says which protection is missing. There is no
unsandboxed fallback. The app checks this when it looks for TeX, by trying to read a forbidden file from inside the
sandbox.

Known limits:

- **Linux:** a build can learn whether a path outside its folders exists, and can change the timestamps (not the
  contents) of any file the user owns. Changing a file's permissions silently does nothing, and a build can't send
  signals, not even to its own processes.
- **macOS and Linux:** memory is measured several times a second rather than capped by the kernel.
- **Windows:** the app adds an entry for its builds to the access lists of the project and TeX folders, and lets them
  see the names (not the contents) of what is in the folders above the TeX installation, which TeX's programs need to
  start. For TeX outside `Program Files`, such as in `C:\texlive`, only an administrator can allow that, because the
  drive's root is one of those folders. Compile Settings then shows a command to run once,
  `pendulum.exe --open-to-builds <TeX folder>`, which changes these permissions and nothing else. There is no limit on
  the size of a file, and builds can't open the `NUL` device.
- **Biber on Windows:** Windows refuses to start TeX Live's `biber.exe` in an AppContainer, because the program has a
  fixed address. The app has Biber unpack itself once per version into a folder of its own (about 85 MB in the user's
  local app data, which builds can read but not change), and starts it there with a copy of the small `perl.exe` that
  TeX Live brings for latexmk. The TeX installation isn't changed. If that fails, Compile Settings says so, and biblatex
  documents can use `backend=bibtex`. It does fail for a user whose name has letters outside Windows' own language
  setting, which Biber's Perl can't open. The code is in `crates/pendulum-core/src/biber.rs`.

## Platform status

| Platform | Build | Launch | Evidence |
|---|---|---|---|
| macOS (Apple silicon) | ✅ | ✅ | [docs/perf/2026-12-28-macos.md](docs/perf/2026-12-28-macos.md), [docs/ci/README.md](docs/ci/README.md) |
| Windows | ✅ | ✅ | [docs/ci/README.md](docs/ci/README.md) |
| Linux | ✅ | ✅ | [docs/ci/README.md](docs/ci/README.md) |

## License

[MIT](LICENSE)
