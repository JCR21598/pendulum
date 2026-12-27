# GitHub CI and Platform Build Smoke

## Regular CI

[CI](../../.github/workflows/ci.yml) runs on every pull request. On `main` it runs again only for
changes to GitHub configuration, Cargo or npm manifests, lockfiles or toolchain configuration.
This refreshes shared caches when dependencies change. Use **Actions → CI → Run workflow** to
check any branch in full, for example when two merges may interact.

- **Web, Rust and desktop QA** shares one Linux machine and one npm install. It runs ESLint,
  web and script tests, type checking as part of `build:web`, Rust formatting, Clippy
  (including the core's Windows target), workspace tests and [desktop QA](#desktop-qa-smoke).
- **Determine TeX coverage** compares the PR merge commit against its base. Only changes confined
  to `src/`, `docs/`, the root README and AGENTS files can skip real TeX. Moves out of other
  directories count as deletions. An unknown base or failed diff requests both suites.
- **Real TeX security and correctness** installs TeX Live, Biber and Poppler once. It runs the
  [security projects](../../fixtures/test-projects/README.md#security-projects) in the app's
  sandbox with `PENDULUM_REQUIRE_TEX=1`, then [verifies the other projects](#real-tex-correctness).
  The sandbox probes that need no TeX still run in the Rust tests on every PR.
- **Check** requires successful change detection and app checks. It accepts a skipped TeX job
  only when detection explicitly requested a skip. Both lightweight jobs use `ubuntu-slim`.

The [main branch ruleset](https://github.com/JCR21598/pendulum/rules/30589423) requires
`Check` from GitHub Actions before merging. It does not require reviewer approval or an
up-to-date branch. Scheduled platform checks run independently of this rule.

## Platform Build Smoke

[Platform Build Smoke](../../.github/workflows/platform-smoke.yml) runs full builds on Linux,
macOS and Windows every Monday at 06:00 UTC. Manual runs default to the Windows sandbox
and security tests. Every selected platform uses pinned, checksummed TinyTeX with upstream Biber.

| What to check | Platform | Scope |
|---|---|---|
| Sandbox and security tests only | `windows`, `linux`, `macos` or `all` | `sandbox` |
| Linux release build, launch under Xvfb and .deb | `linux` | `all` |
| macOS release build, launch, desktop QA and .app | `macos` | `all` |
| Windows release build, launch, desktop QA and NSIS installer | `windows` | `all` |
| All three before a release | `all` | `all` |
| Only the [app's own TeX Live](../managed-tex.md): install, extend, compile, replace, remove | any | `managed-tex` |

Monday's runs and `scope=all` include `managed-tex`. It downloads TeX Live from its public archive
like the app does, so it can also fail because of those sites. On Windows it runs as a user without
administrator rights ([`managed-windows.ps1`](../../scripts/tex/managed-windows.ps1)).

Full runs include Rust tests and keep the native packages for seven days. Regular CI builds
the QA app and publishes no installer. To get a package, choose both inputs explicitly.

```sh
gh workflow run platform-smoke.yml --ref <branch> -f platform=linux -f scope=all
gh workflow run platform-smoke.yml --ref <branch> -f platform=windows -f scope=sandbox
gh workflow run platform-smoke.yml -f platform=all -f scope=all
```

### Coverage trade-offs

An ordinary merge gets no second integration check. Packaging and platform-specific
regressions can wait until Monday unless someone starts a full run earlier. Before merging platform-sensitive changes, check the affected platform. On macOS,
follow the [local checks](../../AGENTS.md#before-opening-a-pr) with an unlocked display.
Screenshots, window titles and detecting a window that fails to draw are macOS-only QA checks.

### Desktop QA smoke

`npm run test:qa` builds the app with the `qa` feature and drives the real window: startup, the QA bridge, editing, saving to disk, compiling (with a stand-in for LaTeX), two apps side by side, stopping and idle exit. It exits non-zero when the app exits or hangs during startup, when the bridge doesn't answer, or when any assertion fails. On Linux it shares the Rust setup and cache.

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

## Estimating private repository usage

[GitHub Pro](https://docs.github.com/en/billing/concepts/product-billing/github-actions)
includes $18 of shared monthly compute and 1 GB of artifact storage. At the December 2026
[runner rates](https://docs.github.com/en/billing/reference/actions-runner-pricing), round
each job up to a minute and multiply by $0.002 for Linux slim, $0.006 for Linux, $0.010 for
Windows or $0.062 for macOS. Include retries and cancelled jobs that started.

For example, assume one successful PR update followed by one merge. The old workflow
averaged about 8¢ per run across 17 successful PR runs with both TeX suites. Reusing setup,
removing packaging and adding the two slim jobs gives these estimates from the same step times.

| Change | Previous PR + merge | Estimated PR + merge |
|---|---:|---:|
| Frontend only | 8¢ + 8¢ | 4¢ + 0¢ |
| Rust source | 8¢ + 8¢ | 6¢ + 0¢ |
| Cargo.lock | 8¢ + 8¢ | 6¢ + 6¢ |

Cache misses can make dependency changes more expensive. Budget separately for manual runs
and four or five full Monday runs each month. For example, 11 Linux minutes, 29 Windows
minutes and 8 macOS minutes cost about 85¢ together. Check the
[account billing dashboard](https://github.com/settings/billing/usage) for actual usage.
Filter by repository and Actions to isolate this project, then check the account total.
Other repositories and services can draw from the same allowance.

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
- **Update (2026-12-26)**: the repository now uses the required `Check` ruleset described [above](#regular-ci).
