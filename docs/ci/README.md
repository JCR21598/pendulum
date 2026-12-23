# GitHub CI and Platform Build Smoke

Pendulum uses two GitHub Actions workflows designed to give fast feedback on every change while staying well inside the GitHub Free private-repository allowance.

## Workflows

### 1. Regular CI ([`.github/workflows/ci.yml`](../../.github/workflows/ci.yml))

Runs on every pull request and every push to `main` on `ubuntu-latest`:

- **`web`**: `npm ci`, `eslint .`, `tsc --noEmit`, `npm run test:web`, `npm run test:scripts`, `npm run build:web`.
- **`rust`**: installs Tauri's Linux GTK/WebKit dev packages and Xvfb, `npm ci`, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, the desktop QA smoke (`xvfb-run -a npm run test:qa`, see [below](#desktop-qa-smoke)), `npx tauri build --bundles deb -- --locked`, and uploads `pendulum-linux-deb` (7-day retention).
- **`tex-security`**: installs `latexmk`, `texlive-latex-base` and `poppler-utils`, then runs the LaTeX build security tests (`cargo test -p fake-latexmk --test security --locked`) with `PENDULUM_REQUIRE_TEX=1`, so a missing TeX install fails the job instead of skipping. The builds run in the app's own sandbox (see [`fixtures/test-projects/README.md`](../../fixtures/test-projects/README.md#security-projects)).
- **`tex-correctness`**: installs TeX Live, Biber and Poppler, then runs `npm run test:tex:required` (see [below](#real-tex-correctness)).
- **`check`**: final aggregator (`needs: [web, rust, tex-security, tex-correctness]`, `if: always()`) that succeeds only when all dependencies report `success`.

### 2. Platform Build Smoke ([`.github/workflows/platform-smoke.yml`](../../.github/workflows/platform-smoke.yml))

Runs on a **weekly schedule** (Mondays at `06:00 UTC`) and on demand via **manual trigger (`workflow_dispatch`)**, with an optional `platform` input (`all`, `linux`, `macos`, `windows`). Every platform also installs a pinned, checksummed TinyTeX and runs the security suite, because the build sandbox is different code on each. The `scope` input (`all`, `sandbox`) limits a run to the sandbox and security tests, for changes to the sandbox:

- **`linux`** (`ubuntu-latest`): `npm ci`, `cargo test --workspace --locked`, `npx tauri build --bundles deb -- --locked`, `xvfb-run -a npm run smoke`, uploads `pendulum-smoke-linux-deb` (7-day retention).
- **`macos`** (`macos-latest`): `npm ci`, `cargo test --workspace --locked`, `npx tauri build --bundles app -- --locked`, `npm run smoke`, `npm run test:qa`, archives `Pendulum.app` as `.tar.gz` (preserving executable permissions), and uploads `pendulum-smoke-macos-app` (7-day retention).
- **`windows`** (`windows-latest`): `npm ci`, `cargo test --workspace --locked`, `npx tauri build --bundles nsis -- --locked`, `npm run smoke`, `npm run test:qa`, uploads `pendulum-smoke-windows-nsis` (7-day retention).

Manual trigger example (once on `main`):

```sh
gh workflow run platform-smoke.yml -f platform=all
# or target one platform: linux | macos | windows
gh workflow run platform-smoke.yml -f platform=windows
# only the build sandbox, on a branch
gh workflow run platform-smoke.yml --ref <branch> -f platform=windows -f scope=sandbox
```

## What each check covers

`Check` is the one required check. It fails unless `web`, `rust`, `tex-security` and `tex-correctness` all succeed.

| Check | Linux | macOS | Windows |
|---|---|---|---|
| Rust tests | every PR and push to `main` | weekly | weekly |
| Release build and `npm run smoke` | build on every PR, launch weekly | weekly | weekly |
| Desktop QA smoke (`npm run test:qa`) | every PR and push to `main` | weekly | weekly |
| Build sandbox tests, without TeX (`--test sandbox`) | every PR and push to `main` | weekly | weekly |
| Real TeX security suite | every PR and push to `main` | weekly | weekly |
| Real TeX correctness suite | every PR and push to `main` | not in CI | not in CI |

Deliberate limits:

- **macOS and Windows run weekly, not per PR.** They bill at 10× and 2×, so a platform-only regression can sit on `main` for up to a week. Before merging a change that is likely to behave differently per platform (windows, files, processes), run `gh workflow run platform-smoke.yml --ref <branch>`.
- **The real TeX correctness suite runs on Linux only.** It checks TeX output and our fixtures, which don't depend on the OS. Run `npm run test:tex` locally on macOS.
- **Screenshots, window titles and the "window isn't drawing" case are macOS-only QA checks**, because QA mode supports them only there.

### Desktop QA smoke

`npm run test:qa` builds the app with the `qa` feature and drives the real window: startup, the QA bridge, editing, saving to disk, compiling (with a stand-in for LaTeX), two apps side by side, stopping and idle exit. It exits non-zero when the app exits or hangs during startup, when the bridge doesn't answer, or when any assertion fails. On Linux it runs in the `rust` job, not its own, to reuse that job's setup and cache and save billed minutes.

### Real TeX correctness

`npm run test:tex:required` ([`scripts/tex/verify.mjs`](../../scripts/tex/verify.mjs)) compiles every non-security project in [`fixtures/test-projects/`](../../fixtures/test-projects/README.md) with real TeX and checks PDF text, page counts, citations, references, figures, SyncTeX both ways and diagnostics. The job fails when:

- any check fails;
- a tool is missing (`latexmk`, `pdflatex`, `xelatex`, `bibtex`, `biber`, `synctex` or Poppler's `pdftotext`, `pdfinfo` and `pdfimages`);
- any document in an `expected.json` was not verified, or any test was ignored or filtered out. `cargo test` alone exits 0 in those cases.

The TeX packages are listed in the job, with the reason for each. A new fixture that needs another package must add it there.

## Security, permissions, and caching

- **Permissions**: workflow-level `permissions: { contents: read }` (read-only default).
- **Pinned actions**: every `uses:` step is pinned to a full 40-character commit SHA.
- **Timeouts & concurrency**: every job has an explicit `timeout-minutes`; superseded PR runs cancel automatically (`cancel-in-progress: true` on non-`main` refs, never cancelling pushes to `main`).
- **Caches**:
  - npm caches use `${{ runner.os }}-npm-${{ hashFiles('package-lock.json') }}` with split `actions/cache/restore` and `actions/cache/save`.
  - Rust caches use `Swatinem/rust-cache` keyed by platform/workflow + `Cargo.lock` + Rust toolchain.
  - `rust-cache` saves only when its key doesn't already exist, so when a job starts building more (as the desktop QA build did), give it a new `key`. Otherwise the old cache keeps being restored without the new build. That is why the keys end in `-qa`.
  - On `pull_request` events, cache writes are gated on `github.event.pull_request.head.repo.full_name == github.repository` (`save-if` / `if`), so untrusted/fork PRs never get write-capable cache access.
- **Line endings**: `.gitattributes` sets `* text=auto eol=lf` so Windows runners check out LF files and pass `artifacts.rs` byte-for-byte contract checks.

## Monthly CI usage estimate (GitHub Free private repo)

GitHub Free for private repositories includes **2,000 Linux-equivalent minutes/month** and **500 MB** of artifact storage. Standard runner minute multipliers are **1×** (Linux), **2×** (Windows), and **10×** (macOS), with each job rounded up to whole minutes.

### Measured run durations (CI: PR #21, 2026-12-21. Platform smoke: PR #24, 2026-12-22)

Cold means the branch's first run, without a cache for what changed. Warm means the Rust cache already holds the QA build. With no Rust cache at all, as after a new cache key or a `Cargo.lock` change, `rust` took 13m 55s ([run 50886417366](https://github.com/JCR21598/pendulum/actions/runs/50886417366), first attempt).

| Workflow / Job | Runner | Cold duration | Warm duration | Billed min (cold / warm) | Artifact size |
|---|---|---:|---:|---:|---:|
| `CI` / `web` | `ubuntu-latest` (1×) | 1m 02s | 46s | 2 / 1 | — |
| `CI` / `rust` (desktop QA: 3m 10s cold, 26s warm) | `ubuntu-latest` (1×) | 6m 23s | 3m 28s | 7 / 4 | `pendulum-linux-deb` (8.26 MB) |
| `CI` / `tex-security` | `ubuntu-latest` (1×) | 1m 04s | 51s | 2 / 1 | — |
| `CI` / `tex-correctness` (1m 42s is installing TeX) | `ubuntu-latest` (1×) | 3m 25s | 2m 44s | 4 / 3 | — |
| `CI` / `check` | `ubuntu-latest` (1×) | 3s | 3s | 1 / 1 | — |
| **CI total per run** | | | | **16 / 10** | **8.26 MB** |
| `Platform Build Smoke` / `linux` | `ubuntu-latest` (1×) | 10m 24s | — | 11 | `pendulum-smoke-linux-deb` (8.26 MB) |
| `Platform Build Smoke` / `windows` (TeX and sandbox checks: 4m 50s, desktop QA: 5m 43s) | `windows-latest` (2×) | 28m 03s | 12m 28s | 58 / 26 | `pendulum-smoke-windows-nsis` (4.97 MB) |
| `Platform Build Smoke` / `macos` (TeX and sandbox checks: 2m 47s, desktop QA: 1m 17s) | `macos-latest` (10×) | 7m 06s | — | 80 | `pendulum-smoke-macos-app` (8.16 MB) |
| **Platform Smoke total per run** | | | | **149** | **21.39 MB** |

### Monthly projection

The projection depends mostly on how often CI runs. The first estimate assumed 60 runs a month, but there were 45 from 2026-12-11 to 2026-12-21, a pace of about 125 a month.

| | 60 CI runs/month | 125 CI runs/month |
|---|---:|---:|
| Regular CI (warm, with about 1 in 12 cold) | 630 | 1,315 |
| Platform Build Smoke (4.3 weekly runs + 2 manual × 149) | ~940 | ~940 |
| **Total billed minutes** | **~1,570 (79%)** | **~2,255 (113%)** |

The smoke figures are cold runs. A warm Rust cache lowers them: a warm Windows run billed 26 minutes instead of 58. At the busier pace they still may not fit the 2,000-minute allowance. If usage gets close, start manual runs for one platform with `scope=sandbox`, run the weekly macOS job every other week (saves about 170 minutes a month), run the two TeX suites in one job (saves 1–2 minutes per run) or drop the CI run on pushes to `main` when the PR was already up to date. Standard runners are free for public repositories, so the limit goes away once the repository is public.

- **Artifact storage**: with 7-day retention, ~29 CI runs/week at the busier pace (~240 MB) plus 1–2 platform smoke runs/week (~21–43 MB) uses up to **~285 MB**, within the **500 MB** Free storage limit.

## Verification record (2026-12-22): build sandbox

Each run built real documents inside the sandbox with upstream TeX Live, and tried every security test project both untrusted and trusted.

- **macOS:** [run 50980278689](https://github.com/JCR21598/pendulum/actions/runs/50980278689) on `1f456ba`: tests, pdfLaTeX, XeLaTeX, LuaLaTeX and Biber builds, app bundle, launch and desktop QA passed.
- **Windows:** [run 51170610611](https://github.com/JCR21598/pendulum/actions/runs/51170610611) on `9ce4a21`: the same with an installer. [Run 51173609677](https://github.com/JCR21598/pendulum/actions/runs/51173609677) on `ae2a7c6` repeated the sandbox, engine and Biber tests after the review fixes, also for a user name with a space, an accent, `%` and `&`, and with a damaged copy of Biber. TeX Live 2025's Biber was only started in the sandbox ([run 51169014692](https://github.com/JCR21598/pendulum/actions/runs/51169014692)), not used for a document. The runner is an administrator, so granting access to TeX without those rights is not covered.
- **Linux:** [run 50976459623](https://github.com/JCR21598/pendulum/actions/runs/50976459623) on `af0f0a1`: sandbox and security tests with all three engines and Biber passed. The package and app launch passed in [run 50972314012](https://github.com/JCR21598/pendulum/actions/runs/50972314012) on `db22510`.

## Verification record (2026-12-21): desktop QA and real TeX

- **Passing CI:** [run 50880272923](https://github.com/JCR21598/pendulum/actions/runs/50880272923) on `cce049e`. The desktop QA smoke passed under Xvfb (4 passed, 1 macOS-only check skipped), all 12 TeX documents were verified, and the security suite passed with its two known `XFAIL`s.
- **Passing platform smoke:** [run 50880243688](https://github.com/JCR21598/pendulum/actions/runs/50880243688) on `cce049e`. The desktop QA checks passed on macOS (5 passed) and Windows (4 passed, 1 macOS-only check skipped).
- **Deliberate failures:** [run 50883325088](https://github.com/JCR21598/pendulum/actions/runs/50883325088), from a throwaway branch that ran the real CI commands with one kind of fault per step. Every step below exited non-zero, `rust` and `tex-correctness` failed, `web` and `tex-security` still passed, and `Check` reported **failure**.

| Injected fault | Result |
|---|---|
| App panics during startup | Desktop QA failed (exit 1) with the app's log |
| QA bridge never answers | Desktop QA failed (exit 1) after its timeouts |
| Save doesn't write the file | Desktop QA failed (exit 1) |
| Wrong text, a missing citation key and no SyncTeX data | 4 TeX tests failed (exit 101) |
| `thesis` test marked `#[ignore]` | `cargo test` passed, but the job failed (exit 1), naming both thesis documents |
| Biber uninstalled | TeX suite failed (exit 101) with `missing: biber` |

## Verification record (2026-12-11)

### Check aggregation and failure/recovery (AC2)

- Initial passing run (`726272a`): [run 48818624221](https://github.com/JCR21598/pendulum/actions/runs/48818624221) — `web` passed, `rust` passed, `check` passed, `pendulum-linux-deb` uploaded (8.26 MB).
- Deliberate failing test (`a2b8987`): [run 48821033900](https://github.com/JCR21598/pendulum/actions/runs/48821033900) — `web` failed (29s), `rust` passed (2m 54s warm), and `check` reported **failure**.
- Recovery after removing the failing test (`69aad0f`): [run 48822102522](https://github.com/JCR21598/pendulum/actions/runs/48822102522) — `web` passed (34s), `rust` passed (2m 38s warm), and `check` reported **success**.

### Cross-platform build and launch smoke (AC5)

- Verified via [run 48822103032](https://github.com/JCR21598/pendulum/actions/runs/48822103032) on `69aad0f` (all three platforms ran `cargo test --workspace --locked`, built their native bundle, launched the app with `npm run smoke`, and uploaded their artifact):
  - **Linux**: passed (8m 01s), `pendulum-smoke-linux-deb` (8.26 MB).
  - **Windows**: passed (15m 06s), `pendulum-smoke-windows-nsis` (4.97 MB).
  - **macOS**: passed on rerun after an initial runner-capacity cancellation (2m 46s), `pendulum-smoke-macos-app` (8.16 MB).

### Private GitHub Free plan behavior and available repository settings (AC7)

Verified via `gh api` against `JCR21598/pendulum` on 2026-12-11:

- **Visibility & plan**: `visibility: "private"` on GitHub Free (preserved per the T3 Code practices spike decision).
- **Reporting vs. merge enforcement**: `Check` reports pass/fail status on PRs and commits, **but cannot hard-block merges** while the repository is private on GitHub Free:
  - `GET /repos/JCR21598/pendulum/branches/main/protection` → **HTTP 403**: `"Upgrade to GitHub Pro or make this repository public to enable this feature."`
  - `GET /repos/JCR21598/pendulum/rulesets` → **HTTP 403**: `"Upgrade to GitHub Pro or make this repository public to enable this feature."`
- **Available repository settings (verified HTTP 200)**:
  - Actions permissions (`actions/permissions`): `enabled: true`, `allowed_actions: "all"`, `sha_pinning_required: false`.
  - Default workflow token (`actions/permissions/workflow`): `default_workflow_permissions: "read"`, `can_approve_pull_request_reviews: false`.
  - General merge settings (`repos/JCR21598/pendulum`): `default_branch: "main"`, `allow_squash_merge: true`, `allow_merge_commit: true`, `allow_rebase_merge: true`, `delete_branch_on_merge: false`, `allow_auto_merge: false`.
- **When made public (or upgraded to Pro)**: add a branch protection rule or repository ruleset on `main` requiring the `Check` status check to enforce the merge gate.
