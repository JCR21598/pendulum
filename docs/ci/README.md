# GitHub CI and Platform Build Smoke

Pendulum uses two GitHub Actions workflows designed to give fast feedback on every change while staying well inside the GitHub Free private-repository allowance.

## Workflows

### 1. Regular CI ([`.github/workflows/ci.yml`](../../.github/workflows/ci.yml))

Runs on every pull request and every push to `main` on `ubuntu-latest`:

- **`web`**: `npm ci`, `eslint .`, `tsc --noEmit`, `npm run test:web`, `npm run test:scripts`, `npm run build:web`.
- **`rust`**: installs Tauri's Linux GTK/WebKit dev packages, `npm ci`, `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `npx tauri build --bundles deb -- --locked`, and uploads `pendulum-linux-deb` (7-day retention).
- **`tex-security`**: installs `latexmk`, `texlive-latex-base` and `poppler-utils`, then runs the LaTeX build security tests (`cargo test -p fake-latexmk --test security --locked`) with `PENDULUM_REQUIRE_TEX=1`, so a missing TeX install fails the job instead of skipping. Escapes not blocked yet show as `XFAIL` warning annotations without failing the job (see [`fixtures/test-projects/README.md`](../../fixtures/test-projects/README.md#security-projects)).
- **`check`**: final aggregator (`needs: [web, rust, tex-security]`, `if: always()`) that succeeds only when all dependencies report `success`.

### 2. Platform Build Smoke ([`.github/workflows/platform-smoke.yml`](../../.github/workflows/platform-smoke.yml))

Runs on a **weekly schedule** (Mondays at `06:00 UTC`) and on demand via **manual trigger (`workflow_dispatch`)**, with an optional `platform` input (`all`, `linux`, `macos`, `windows`):

- **`linux`** (`ubuntu-latest`): `npm ci`, `cargo test --workspace --locked`, `npx tauri build --bundles deb -- --locked`, `xvfb-run -a npm run smoke`, uploads `pendulum-smoke-linux-deb` (7-day retention).
- **`macos`** (`macos-latest`): `npm ci`, `cargo test --workspace --locked`, `npx tauri build --bundles app -- --locked`, `npm run smoke`, archives `Pendulum.app` as `.tar.gz` (preserving executable permissions), and uploads `pendulum-smoke-macos-app` (7-day retention).
- **`windows`** (`windows-latest`): `npm ci`, `cargo test --workspace --locked`, `npx tauri build --bundles nsis -- --locked`, `npm run smoke`, uploads `pendulum-smoke-windows-nsis` (7-day retention).

Manual trigger example (once on `main`):

```sh
gh workflow run platform-smoke.yml -f platform=all
# or target one platform: linux | macos | windows
gh workflow run platform-smoke.yml -f platform=windows
```

## Security, permissions, and caching

- **Permissions**: workflow-level `permissions: { contents: read }` (read-only default).
- **Pinned actions**: every `uses:` step is pinned to a full 40-character commit SHA.
- **Timeouts & concurrency**: every job has an explicit `timeout-minutes`; superseded PR runs cancel automatically (`cancel-in-progress: true` on non-`main` refs, never cancelling pushes to `main`).
- **Caches**:
  - npm caches use `${{ runner.os }}-npm-${{ hashFiles('package-lock.json') }}` with split `actions/cache/restore` and `actions/cache/save`.
  - Rust caches use `Swatinem/rust-cache` keyed by platform/workflow + `Cargo.lock` + Rust toolchain.
  - On `pull_request` events, cache writes are gated on `github.event.pull_request.head.repo.full_name == github.repository` (`save-if` / `if`), so untrusted/fork PRs never get write-capable cache access.
- **Line endings**: `.gitattributes` sets `* text=auto eol=lf` so Windows runners check out LF files and pass `artifacts.rs` byte-for-byte contract checks.

## Monthly CI usage estimate (GitHub Free private repo)

GitHub Free for private repositories includes **2,000 Linux-equivalent minutes/month** and **500 MB** of artifact storage. Standard runner minute multipliers are **1×** (Linux), **2×** (Windows), and **10×** (macOS), with each job rounded up to whole minutes.

### Measured run durations (PR #8, 2026-12-11; `tex-security` from PR #13, 2026-12-13)

| Workflow / Job | Runner | Cold duration | Warm duration | Billed min (cold / warm) | Artifact size |
|---|---|---:|---:|---:|---:|
| `CI` / `web` | `ubuntu-latest` (1×) | 23s | 34s | 1 / 1 | — |
| `CI` / `rust` | `ubuntu-latest` (1×) | 10m 25s | 2m 38s | 11 / 3 | `pendulum-linux-deb` (8.26 MB) |
| `CI` / `tex-security` | `ubuntu-latest` (1×) | 1m 06s | ~1m est. | 2 / ~1 | — |
| `CI` / `check` | `ubuntu-latest` (1×) | 3s | 4s | 1 / 1 | — |
| **CI total per run** | | | | **15 / 6** | **8.26 MB** |
| `Platform Build Smoke` / `linux` | `ubuntu-latest` (1×) | 8m 01s | ~4m est. | 9 / ~4 | `pendulum-smoke-linux-deb` (8.26 MB) |
| `Platform Build Smoke` / `windows` | `windows-latest` (2×) | 15m 06s | ~6m est. | 32 / ~12 | `pendulum-smoke-windows-nsis` (4.97 MB) |
| `Platform Build Smoke` / `macos` | `macos-latest` (10×) | 2m 46s | ~2m est. | 30 / ~20 | `pendulum-smoke-macos-app` (8.16 MB) |
| **Platform Smoke total per run** | | | | **71 / ~36** | **21.39 MB** |

### Monthly projection

- **Regular CI**: assuming 60 PR/main runs/month (55 warm × 6 min + 5 cold × 15 min) = **405 billed min/month**.
- **Platform Build Smoke**: 4.3 weekly runs + 2 manual dispatches/month (conservatively counting all 6 runs as cold: 6 × 71 min) = **426 billed min/month** (or ~297 min/month with typical warm caches).
- **Combined estimate**: **~702–831 billed min/month** (**35–42%** of the 2,000-minute Free allowance), leaving >1,100 minutes/month of headroom.
- **Artifact storage**: with 7-day retention, ~15 CI runs/week (~124 MB) plus 1–2 platform smoke runs/week (~21–43 MB) uses **~145–170 MB**, well within the **500 MB** Free storage limit.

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
