# Spike: desktop-first app stack and LaTeX performance

- **Card:** [Trello `neymCTHk`](https://trello.com/c/neymCTHk). All 10 ACs are checked. The card's comments are the full report; this page is the overview and the map of the materials in this folder.
- **Review:** independent review by GPT-6.2 Sol (high). Every finding was dispositioned, and the corrections were rerun (see the card's "Review disposition" comment).
- **Measured on:** Apple M3 Pro, 18 GiB, macOS 26.6.2 arm64. Compilation 2026-11-24; shell traces 2026-12-02.
- **Evidence labels used on the card:** [M] measured here · [S] primary source · [A] assumption · [P] needs a later prototype.

## Conclusions (reviewed)

- **Shell:** Tauri 2 first, with a Rust core and a TypeScript/React UI. Electron stays the fallback. P0-1 includes validation of the platform-specific web views on Windows and Linux.
  - Tauri's unsigned arm64 DMG is 2.2 MiB against Electron's 125 MiB. It starts faster (0.38 s against 0.66 s warm) and idles about 18% lower.
  - Tauri's weak spot is PDF.js in WebKit. Open and render take about 2× as long, and the paper's synced-page reload is 154 ms, just over the 150 ms budget. P0-1 should address this with caching or a worker/OffscreenCanvas render.
- **Edit → visible PDF is compile-bound in both shells.** latexmk is about 97% of the time; the shell adds under 50 ms. Both shells meet the budgets: paper p95 about 2.0–2.2 s against 2.5 s, thesis p95 about 4.3–4.4 s against 5 s, with 300/300 edits rendered correctly.
- **Shared parts regardless of shell:** CodeMirror 6 editor, PDF.js preview, the TeX Live `synctex` CLI, and a core the UI reaches only through a typed, transport-agnostic contract, so the UI can move online later.
- **Compiler:** on-device TeX Live with latexmk.
  - Use an existing TeX Live/MacTeX/MiKTeX install when it qualifies. Otherwise offer a managed per-user download of a pinned snapshot, about 64–120 MiB to download. Don't bundle TeX in the installer.
  - Incremental builds are 2.5–4× faster than clean ones.
- **Imported projects are untrusted:**
  - build with `latexmk -norc` and `shell_escape=f`;
  - mirror nested subfolders in the out-of-tree build folder, since latexmk creates only one level;
  - compile inside the OS sandbox. This is agreed with the GitHub spike.
- **Cancellation is clean:** killing the process group tears down in 0.6–20 ms, with no leftover processes, including during Biber. Windows Job Objects are untested.
- **No Pendulum-operated service for the MVP:**
  - GitHub OAuth without a backend;
  - agents run on the user's own Claude Code/Codex accounts, so Pendulum pays $0 for inference;
  - releases are distributed through GitHub Releases.

## Owner decisions (2026-12-02, current)

1. **Shell:** Tauri-first prototype with a Rust core. Accepted.
2. **OS scope:** macOS, Windows and Linux. Mobile and an online version are future considerations.
3. **GitHub sign-in:** the conventional browser OAuth flow with PKCE.
4. **Licence:** open source under the [MIT License](../../../LICENSE) since 2026-12-28; closed source before that. These still apply:
   - no secrets in the repo;
   - permissive dependencies;
   - publish the bundled Git (GPLv2) source.
5. **Code signing:** deferred until the product shows traction. Early builds are unsigned or ad-hoc.
6. **Agents:** follow the T3 Code pattern. Use the user's own CLIs, with sign-in only through the vendors' flows, and abide by each provider's terms. Re-check the terms before any public release (the P1-5 gate).
7. **Build output:** an app-data cache outside the project.
8. **Project settings:** a small settings file committed to the project, holding the main file, engine and bibliography backend.
9. **Tectonic:** dropped as a product option, so follow-up P2-10 is removed. Its benchmark results below are kept as historical evidence only.
10. **Performance budgets:** guides that we validate as we go, not hard gates.

The follow-up stories P0-1…P2-12 and their proposed ACs are in the card's "Spike findings 5/5" comment.

## Materials in this folder

| Path | What it is |
|---|---|
| [`latex-bench/`](latex-bench/README.md) | LaTeX compile harness: fixture generator, `bench.py`, `cancel.py`, matrix/verify/original-fixture runners, `summarize.py`, `tlsize.py` (TeX Live size estimates) |
| [`latex-bench/fixtures/original-small/`](latex-bench/fixtures/original-small/) | The recovered earlier one-page multi-file fixture (AC2), run by `run_original.sh` |
| [`latex-bench/worker-overhead/`](latex-bench/worker-overhead/) | Process-spawn overhead probes in Python, Node and Rust (core-language comparison) |
| [`shell-probe/`](shell-probe/README.md) | Electron vs Tauri probe (same CodeMirror + PDF.js page), with `drive.py` launcher, edit→PDF and project-switch traces, and `summarize.py` |
| [`results-2026-11-24/`](results-2026-11-24/) | Compile matrix, cold rerun, post-review verification (108/108), original fixture (195/195), cancellation, spawn and TeX Live size data, manual measurements, first shell-probe run |
| [`results-2026-12-02/`](results-2026-12-02/shell-trace-summary.md) | Visible-window Electron vs Tauri traces that closed AC7 |

### Historical evidence

The two `results-*` folders are snapshots of the runs as recorded. They are kept unchanged and are not regenerated.

- `results-2026-11-24/shell-probe.jsonl` came from a locked screen, so its Tauri active metrics are incomplete. `results-2026-12-02/` supersedes it.
- Tectonic appears in the harness, in its requirements and in the 2026-11-24 results because it was evaluated. It is no longer a product option (decision 9).
- The harness and probe are spike code, not product code. They were restored here unchanged from commit `3098f79`. Relative paths between `latex-bench/` and `shell-probe/` still resolve, because the two folders moved together.

## Rerunning

Follow the READMEs in [`latex-bench/`](latex-bench/README.md) and [`shell-probe/`](shell-probe/README.md). Put work folders under `docs/spikes/desktop-stack/runs/`, which is gitignored, or anywhere outside the repo. The generated Tauri bindings (`shell-probe/src-tauri/gen/`) and the build outputs (`node_modules/`, `dist/`, `out/`, `target/`) are also ignored.
