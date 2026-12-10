# Pendulum

A local-first LaTeX editor for the desktop (macOS, Windows and Linux), built with Tauri 2: a Rust core and a
TypeScript/React UI with CodeMirror 6 and PDF.js.

**Status:** early foundation. The app opens a bundled sample project and shows its main source file next to its
compiled PDF. Project opening, compiling and saving come in later stories.

## Requirements

- **Node.js 24** or newer, with npm.
- **Rust**, the current stable toolchain ([rustup](https://rustup.rs)). Tested with 1.100.
- The platform prerequisites for Tauri 2 ([details](https://v2.tauri.app/start/prerequisites/)):
  - **macOS:** Xcode Command Line Tools (`xcode-select --install`).
  - **Linux (Debian/Ubuntu):**
    `sudo apt install libwebkit2gtk-4.1-dev build-essential curl wget file libxdo-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev`
  - **Windows:** Microsoft C++ Build Tools and WebView2 (preinstalled on Windows 10 and 11).
- Optional: TeX Live (or MacTeX/MiKTeX) with `latexmk`. The app only checks for it today and shows the result in
  its header; nothing needs TeX to build or test.

## Commands

Run everything from the repository root.

| Command | What it does |
|---|---|
| `npm ci` | Install the exact dependency versions from `package-lock.json`. Run this first. |
| `npm run dev` | Start the app in development mode (Vite dev server with hot reload, debug Rust build). |
| `npm test` | Run all tests: Vitest for the UI (`npm run test:web`), then `cargo test` for the Rust crates (`npm run test:core`). |
| `npm run lint` | ESLint, TypeScript type checking, `cargo fmt --check` and Clippy (warnings are errors). |
| `npm run build` | Release build and installers for the current OS: `.app` and `.dmg` on macOS, `.deb` and AppImage on Linux, an NSIS installer on Windows. Output goes to `target/release/bundle/`. |
| `npm run build:app` | macOS only: just the `.app` bundle, which is quicker than `npm run build`. |
| `npm run smoke` | Launch the release build, check that the workspace loads the source and the PDF, and exit. Add `-- --runs N` to repeat. |
| `npm run measure` | Launch the release build several times (default 5, `-- --runs N`) and report startup, editor and PDF timings and memory. See [docs/perf/](docs/perf/). |
| `npm run contract` | Regenerate the TypeScript bindings and JSON Schema after changing the Rust contract types. |

Builds are unsigned for now. On macOS, open an unsigned build with right-click → Open the first time.

`npm run smoke` and `npm run measure` need a release build (`npm run build` or `npm run build:app`) and a visible,
unlocked display: web views pause rendering in hidden windows, and the scripts report that when it happens.

## Layout

```
src/                     React UI
  platform/              the only code that talks to the core (Tauri IPC); bindings.ts is generated
  workspace/             editor (CodeMirror 6) and PDF preview (PDF.js) panes
  diagnostics/           measurement workload, loaded only for smoke and measure runs
crates/pendulum-core/    the core: command contract, dispatcher, file scope and process policy (no Tauri)
src-tauri/               Tauri host: window, one IPC command, capability and bundle config
fixtures/sample/         the bundled sample project and its compiled PDF
scripts/                 smoke/measure launcher and contract generator
docs/                    spikes and performance reports
```

## How the UI reaches the platform

The UI never touches files or processes itself. Components call the `Platform` interface in `src/platform/`, which
sends every request as one typed IPC command, `core_call`, carrying `{ command, args }`. The Rust core:

- **validates** each payload against the contract in `crates/pendulum-core/src/contract.rs`: unknown commands,
  unknown or missing fields, wrong types and oversized requests are rejected before anything runs;
- **confines file access** to the project folder (sources) and the build output folder (PDFs). Paths must be plain
  `/`-separated relative paths; absolute paths, `..`, `.git` and symlinks that lead outside are rejected;
- **starts processes only from an allowlist** with fixed arguments, without a shell, with a cleared environment
  (`shell_escape=f`) and a timeout. The UI cannot name a program or pass arguments.

The webview's Tauri capability grants only `core_call`, no plugins are installed, and the content security policy
allows no network access. The contract is transport-agnostic: the TypeScript types (`src/platform/bindings.ts`) and
a JSON Schema (`crates/pendulum-core/schema/contract.schema.json`) are generated from the Rust types, and tests fail
when either is stale.

## Platform status

| Platform | Build | Launch | Evidence |
|---|---|---|---|
| macOS (Apple silicon) | ✅ | ✅ | [docs/perf/2026-12-09-macos.md](docs/perf/2026-12-09-macos.md) |
| Windows | not yet verified | not yet verified | Planned with the CI story. |
| Linux | not yet verified | not yet verified | Planned with the CI story. |
