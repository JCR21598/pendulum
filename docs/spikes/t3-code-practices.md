# Spike: T3 Code architecture, PR/CI practices and token efficiency

- Card: https://trello.com/c/Zz2aCmbS
- Source: [pingdotgg/t3code @ 57ffba5](https://github.com/pingdotgg/t3code/tree/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7) (2026-11-23)
- Status: complete, independently reviewed (GPT-6.2 Sol, high): approved with corrections, all applied
- Labels: O = observed in code/config, D = documented in docs/PR bodies, I = inference for Pendulum

## Findings

All file links are pinned to commit 57ffba5.

### AC1 — Source, inspected areas, sample
**Commit:** [57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7](https://github.com/pingdotgg/t3code/commit/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7), 2026-11-23T18:35:49-08:00 (#41842). Full clone, 13,379 commits.

**Inspected files:**
- Contributor docs: [AGENTS.md](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/AGENTS.md), [CONTRIBUTING.md](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/CONTRIBUTING.md), [PR template](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/.github/pull_request_template.md)
- Internal docs: [01_architecture](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/docs/internals/01_architecture.md), [03_providers](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/docs/internals/03_providers.md), [07_server-updates](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/docs/internals/07_server-updates.md), [15_testing](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/docs/internals/15_testing.md), [16_performance-regressions](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/docs/internals/16_performance-regressions.md)
- Operations/user docs: [03_release](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/docs/operations/03_release.md), [portable-handoffs](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/docs/user/portable-handoffs.md), [evals/README](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/evals/README.md)
- CI and review config: [ci.yml](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/.github/workflows/ci.yml), [agent-context-budget.yml](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/.github/workflows/agent-context-budget.yml), [release.yml](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/.github/workflows/release.yml), [release-desktop.yml](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/.github/workflows/release-desktop.yml), [pr-size.yml](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/.github/workflows/pr-size.yml), [setup-ci-deps](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/.github/actions/setup-ci-deps/action.yml), [check-changed.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/scripts/check-changed.ts), [.coderabbit.config.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/.coderabbit.config.ts), [Macroscope test-signal](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/.macroscope/check-run-agents/test-signal.md)
- Context budget and token use: [AgentContextBudget.test.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/server/src/provider/AgentContextBudget.test.ts), [agentContextBudget.json](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/server/src/provider/agentContextBudget.json), [ClaudeTurnTokenUsage.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/server/src/provider/ClaudeTurnTokenUsage.ts), [handoffBudget.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/packages/provider-core/src/server/handoffBudget.ts)
- MCP server: [McpHttpServer.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/server/src/mcp/McpHttpServer.ts), [McpToolExposure.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/server/src/mcp/McpToolExposure.ts), [OrchestratorMcpService.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/server/src/mcp/OrchestratorMcpService.ts)
- Desktop: [DesktopWindow.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/desktop/src/window/DesktopWindow.ts), [DesktopBackendManager.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/desktop/src/backend/DesktopBackendManager.ts), [desktop updates](https://github.com/pingdotgg/t3code/tree/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/desktop/src/updates), [compileCache.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/desktop/src/compileCache.ts)
- Storage: [WorkspaceFileSystem.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/server/src/workspace/WorkspaceFileSystem.ts), [nodeSqliteClient.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/packages/shared/src/nodeSqliteClient.ts)
- Root config: package.json, pnpm-workspace.yaml

Not inspected: mobile, relay, marketing, and most provider packages. I did not build the repo, run its tests or run its evals.

**Frozen 200-PR cohort:**
- Query: `gh pr list -R pingdotgg/t3code --state merged --limit 200`, retrieved around 2026-11-24 02:43 UTC. Default ordering (newest first), no base-branch filter. It includes #41816, which merged one commit after the pin.
- Merge window: 2026-11-23T05:24Z to 2026-11-24T02:40Z.
- PR numbers: 41237,41238,41239,41241,41242,41243,41244,41245,41252,41253,41255,41256,41258,41260,41262,41263,41264,41269,41270,41271,41274,41276,41277,41280,41281,41282,41301,41307,41309,41312,41317,41318,41325,41326,41327,41330,41334,41340,41342,41344,41353,41361,41362,41364,41365,41370,41371,41372,41373,41375,41378,41379,41383,41386,41393,41397,41401,41402,41411,41414,41415,41416,41420,41421,41430,41431,41432,41435,41438,41441,41446,41454,41456,41461,41464,41472,41478,41484,41486,41488,41489,41490,41495,41497,41500,41505,41508,41511,41514,41518,41521,41523,41526,41537,41539,41540,41547,41550,41552,41553,41554,41561,41567,41574,41578,41579,41581,41582,41585,41595,41596,41597,41598,41603,41607,41609,41610,41611,41616,41620,41626,41627,41629,41630,41634,41636,41639,41641,41645,41647,41649,41652,41659,41666,41669,41671,41674,41677,41685,41686,41687,41692,41694,41697,41699,41702,41708,41709,41716,41722,41723,41725,41730,41731,41737,41738,41740,41742,41743,41745,41746,41747,41749,41751,41752,41753,41756,41757,41760,41761,41762,41763,41764,41765,41767,41769,41773,41774,41775,41777,41778,41779,41782,41784,41787,41790,41795,41798,41803,41808,41809,41813,41814,41815,41816,41818,41838,41842,41844,41848
- Size (additions + deletions): median 62, p90 455 (nearest-rank, sorted[floor(0.9n)]), max 11,150. Median files changed: 2.
- Titles are all conventional: fix 174, feat 12, perf 4, test 4, docs 3, ci 2, refactor 1.
- Size labels: XS 65, S 52, M 37, L 37, XL 6, XXL 3.
- The last 500 first-parent commits on main are all single-parent "(#N)" commits, i.e. squash merges.

**Purposive case studies:**
- [#41842](https://github.com/pingdotgg/t3code/pull/41842): the pinned commit (HEAD)
- [#25785](https://github.com/pingdotgg/t3code/pull/25785): the context-budget gate
- [#25790](https://github.com/pingdotgg/t3code/pull/25790): compact tool schemas
- [#34245](https://github.com/pingdotgg/t3code/pull/34245): deferred tool loading, with a token measurement
- [#39901](https://github.com/pingdotgg/t3code/pull/39901): compact tool results
- [#41816](https://github.com/pingdotgg/t3code/pull/41816): external contributor, merged after the pin
- [#41708](https://github.com/pingdotgg/t3code/pull/41708): external desktop fix
- [#41765](https://github.com/pingdotgg/t3code/pull/41765): CI credential scoping
- [#41330](https://github.com/pingdotgg/t3code/pull/41330): docs pruning
- [#38882](https://github.com/pingdotgg/t3code/pull/38882): large feature that carried the budget-override label
- [#41401](https://github.com/pingdotgg/t3code/pull/41401): desktop recovery

### AC2 — Architecture
**Stack (O):**
- TypeScript pnpm monorepo: 7,609 TS files, about 2.3M lines.
- Node pinned to exactly 26.13.1. Effect 4.1.5 used throughout.
- UI: React 19.3, TanStack Router, Tailwind 4.
- Desktop: Electron 44.10.1, electron-builder, electron-updater 6.8.9 (patched).
- Also node:sqlite, node-pty, a Rust helper, and 37 dependency patches.

**Process boundary (O/D):**
- Electron main spawns the bundled server as a child process.
- The renderer runs with contextIsolation and sandbox on and no Node access. It uses the same authenticated RPC as remote clients.
- Crash-prone native helpers are isolated, with deadlines.
- Startup: a Node compile cache (with an AppImage workaround) and opt-in startup profiling.

**Persistence (D):**
- Event-driven orchestration with durable projections as the source of truth.
- Events, projections and an outbox are committed in one SQLite transaction, and side effects run after the commit.
- The event log is bounded, so it cannot rebuild projections from scratch.
- 141 migration entries. A stable launcher snapshots SQLite before trial migrations; this launcher is separate from Electron's updater.
- Checkpoints are hidden Git refs. A rollback is coordinated with the provider conversation.

**Filesystem (O):**
- Workspace-relative paths and writes are realpath-contained, including through symlinks.
- Git folders are rejected on write.
- Absolute and `~/` reads are deliberately not root-checked ([L253–258](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/server/src/workspace/WorkspaceFileSystem.ts#L253-L258)).

**Agents (D/O):** a ProviderAdapter declares each provider's capabilities. Health checks are passive, tests use replay fixtures, and users bring their own subscription.

**For Pendulum (I):**
- **Adopt early (stack-neutral):** a local backend that owns files, compile and agents, behind a sandboxed renderer. Run LaTeX supervised, with a timeout and process-tree kill.
- **LaTeX isolation is a SEPARATE requirement T3 does not cover:** allowed inputs, where build output goes, restricted host reads, and shell-escape off by default. It matters because Git-shared projects come from other contributors.
- **Defer a versioned network protocol until the online version.** It has its own cost: schemas, compatibility work and contract tests.
- **Bring-your-own-subscription** avoids paying for inference. Provider eligibility, allowed authentication methods and quotas are owner decisions.
- **Live coauthoring and hosted compilation** are separate future designs, each needing storage, auth, concurrency and operating budget.
- **Effect, and Electron vs Tauri,** belong to the stack spike.

### AC3 — Contributor and PR practice
**Contributor guidance (O):**
- AGENTS.md is a set of concise defaults: don't run repo-wide checks, use `check:changed`, CI owns the full suite, a docs-by-area table, and no committed plans.
- CLAUDE.md contains only `@AGENTS.md`.
- CONTRIBUTING.md: bug fixes only, one problem per PR, "tests pass is not evidence", a 3-open-PR limit, vouching, and auto-close.
- The PR template (Problem / Change / Scope / Verification) is guidance. #41842 and #39901 don't follow it.

**Merge gate (O, ruleset read via `gh api`):**
- 8 required checks: Test, Check, Mobile Native Static Analysis, Release Smoke, Test Server 1–3, Rust.
- **0 required approvals.** Squash and rebase are allowed.
- `Agent context budget` is **not** a required check, so it is advisory.

**Reviews in the sample (O):** formal reviews were CodeRabbit on 8 of 10, Macroscope approving 1, and authors commenting on their own PRs. Maintainers left discussion comments on the external PRs (#41816, #41708). PRs ran 36–70 checks at retrieval time.

**Testing (O):** failing test first, at the lowest layer, with no sleeps or polling, enforced by lint. `scenarios:prove` requires a scenario to fail on the base and pass on the head.

**For Pendulum (I):** adopt the AGENTS.md + CLAUDE.md pointer, the PR template, conventional titles, squash merges and the testing rules. Defer PR limits, vouching and bots.

### AC4 — CI/CD, packaging and release
**What T3 does in CI ([ci.yml](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/.github/workflows/ci.yml)) (O):**
- A `changes` job maps changed files to affected packages. If that mapping fails, every job runs.
- A `check` job at the end aggregates the results. A skip only passes when the change map allowed it.
- PR runs cancel when a newer push arrives. The default permission is `contents: read`, and only specific jobs ask for `id-token: write`. Action SHAs are pinned and every job has a timeout.
- Caches cover the toolchain, the Electron download and Playwright. A shared task cache is read-write only on same-repo PRs and main; forks are excluded.
- CI launches the built desktop app as a check. Tests are sharded across paid Blacksmith runners.
- The Windows test workflow only runs on manual dispatch.
- The `pull_request_target` workflows run scripts from the base branch and treat fork commits as passive data.

**How T3 releases (O/D):**
- Nightly builds run on a 30-minute cron, gated on at least 6 hours and new commits since the last one.
- Manual stable releases promote the latest nightly commit. A stable tag builds that exact commit.
- Preview builds are drafts without updater metadata.
- Formats: macOS DMG/ZIP (signed and notarized), Linux AppImage/DEB, Windows NSIS (Azure signing via jsign, plus a WSL runtime archive with a checksum).
- A smoke test runs the packaged app against an old SQLite fixture to prove forward migrations.
- npm publishing uses OIDC.

**What Pendulum could start with (I):**
- **Basic CI:** GitHub-hosted Linux, running on PRs and pushes to main. Steps: lockfile install, format and lint, typecheck, unit tests, build, then upload the build artifact. Use cancel-in-progress, read-only permissions, pinned SHAs, timeouts, caching and a single `check` job.
- **Other platforms:** run macOS/Windows build smoke only on main or nightly.
- **Once there's something to package:** a packaged-launch and migration smoke test on one platform, plus measurements of cold start and first compile.
- **Defer:** signing, updates and channels, WSL, more platforms, sharding, change detection, remote caches and paid runners.

**Cost prerequisites:**
- **Public repo:** standard runners are free, and branch protection with required checks is available on GitHub Free.
- **Private repo:** Free includes 2,000 Linux-equivalent minutes (about $12) at $0.006 per Linux minute. Windows is about $0.010 per minute. macOS is listed at $0.062 only in the Enterprise Server docs, so treat that figure as unconfirmed for github.com.
- **Private merge gates:** a hard required-check gate on a private repo needs a paid plan. On Free, checks only report.
- **Signing (deferred):** Apple is US$99/yr and Azure Artifact Signing Basic is US$9.99/mo, as published (confirm for your region).

### AC5 — Token and context efficiency
1. **Budget ratchet ([#25785](https://github.com/pingdotgg/t3code/pull/25785)) (O).** [AgentContextBudget.test.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/apps/server/src/provider/AgentContextBudget.test.ts) measures UTF-8 **bytes**, not tokens, at the pin:
   - Claude system append: 6,245
   - Codex added context: 7,639
   - model-visible MCP tool list: 61,709

   The workflow fails a PR whose values grow, unless the PR has the `agent-context-increase` label. That check is **not required by the ruleset**, so it flags growth but cannot block a merge.
2. **Growth since the gate started (O).**
   - Tool list: 54,964 → (−23.0%, [#25790](https://github.com/pingdotgg/t3code/pull/25790)) 42,328 → 61,709 at the pin. That is +45.8% from the post-cut low and +12.3% from the original value.
   - Claude append: +28.6%. Codex context: +41.2%.
   - 35 of 65 first-parent commits that touched the budget file raised at least one value.
   - 45 merged PRs carried the override label between 2026-10-27 and 2026-11-23, about 0.8% of ~5,911 merged PRs.
   - None of this says the growth was waste.
3. **Deferred tool loading.**
   - (O) Only `request_secret` and `send_to_user` request eager loading via `anthropic/alwaysLoad`. Whether the rest are actually deferred at runtime depends on the provider.
   - (D) For Copilot, [#34245](https://github.com/pingdotgg/t3code/pull/34245) starts with a 4-tool list that includes `tool_search`. The author reports a paired measurement (Copilot CLI 1.0.109, Claude Haiku 4.5, one-word prompt): **tool-schema tokens 24,915 → 10,540 (−57.7%)** and **input tokens 33,792 → 19,264 (−43.0%)**. This is the strongest measurement available, but it is one narrow workload and was not re-run.
4. **Compact results ([#39901](https://github.com/pingdotgg/t3code/pull/39901)) (D).** `pull_request_read` now returns core fields by default, with opt-in `include`. Sizes are stated in the PR: **24,277 → 496 bytes** on one PR (bytes, not tokens), a median of 15 KB per call before, and fallback to `gh` in 14 of 22 sessions.
5. **Output caps (O).**
   - Thread reads: 30,000 bytes. The code comment says Claude Code saves results over about 25k tokens to a file, and that CJK text is about 1 token per byte.
   - Thread items: 500 chars. Snapshot text: 20,000 bytes. Codex context values: 4,000 bytes.
6. **Context handoff ([handoffBudget.ts](https://github.com/pingdotgg/t3code/blob/57ffba5dfb0a39de4de7abbb6d69ce15ac3074d7/packages/provider-core/src/server/handoffBudget.ts)) (O/D).** It selects history within a budget; it is not an LLM summary.
   - Default cap is 16k, clamped to 1,024–64,000. Imported history and current input are charged conservatively at 1 token per byte. Text already in a native session is estimated at about bytes/4.
   - Window = min(model window, reported usage, 128k fallback). Reserve = min(max(16k, window/4), window/2).
   - Selection order: latest user and assistant messages, then the original request, then the rest newest-first. The result stays in original order.
   - Omitted-item IDs are capped and can be read back later. Delivery deduplicates.
7. **Session reuse (O).** The adapter passes the native resume ID and records cache-read and cache-creation tokens as telemetry. **Savings from caching are not measured anywhere.** [#41816](https://github.com/pingdotgg/t3code/pull/41816) (post-pin) fixed a display-meter over-count from 1,089,209 to 545,196; billing was unchanged.
8. **Contributor side (O/D).** "Don't run repo-wide checks," and `check:changed` reuses a passing result, so less work is repeated. Evals run only the affected cases while iterating, then a full run per model before merge; they are not run in CI. [#41330](https://github.com/pingdotgg/t3code/pull/41330) cut AGENTS.md from 216 to 157 lines (the PR says 238) and the internal docs from 3,703 to 1,122 lines. Shorter inputs; no token measurement.
9. **Gaps.** No per-session or per-turn token benchmark, no measured cache or resume savings, no token cost for AGENTS.md. Review-bot costs come from configuration and published pricing only.

**For Pendulum (I):**
- Add a byte-budget test for model-facing text.
- Use compact tool schemas, compact results by default and output caps.
- Compact the LaTeX log down to errors and warnings with file:line, with the full log available on request.
- Resume native sessions.
- Validate with provider token counts on fixed fixtures.

### AC6 — Prioritized recommendations
- **P0 ADOPT now ($0 on a public repo):** basic CI (S1), the AGENTS.md + CLAUDE.md pointer, the PR template, conventional titles, squash merges, testing rules.
- **P1 ADOPT at first architecture:** the local ownership boundary, the supervised compiler with its own isolation tests, and the BYO-subscription adapter. Scored separately: a versioned network protocol (deferred).
- **P2 ADOPT when agents land:** budget test, compact tools and results, caps, log compaction.
- **P3 ADAPT:** hidden-ref checkpoints (they must not clobber unsaved user edits), path-scoped review rules (CodeRabbit advertises free reviews for public OSS), a fast changed-files check, cross-platform smoke.
- **DEFER:** event sourcing and outbox, WS/relay/auth, the update launcher, signing and update channels, sharding, remote cache and paid runners, PR limits and vouching, custom lint plugins, evals infrastructure.
- **Collaboration implications:** free async GitHub collaboration stays on the local workflow. Live coauthoring and hosted compilation are separate designs with their own costs.

### AC7 — Proposed follow-up stories
**S1 Basic GitHub CI**
- Runs on PRs and pushes to main on GitHub-hosted Linux.
- Lockfile install, format, lint, typecheck, unit tests, build.
- A named build artifact is retained once the stack produces one.
- Cancel-in-progress, `contents: read`, pinned SHAs, job timeouts, caching.
- A `check` aggregator.
- On the chosen visibility and plan, a deliberately failing test is shown to fail `check`, and a passing change is shown to pass. On a public or paid plan, `check` is required and blocks merge.
- Monthly cost is estimated from runs × duration × rate and stays within the plan's allowance.

**S2 Contributor and agent guidance**
- AGENTS.md with a docs-by-area table.
- CLAUDE.md containing `@AGENTS.md`.
- A PR template (Problem/Change/Scope/Verification + model/harness).
- A testing rules doc (failing test first, no sleeps).
- A squash-merge setting.

**S3 Desktop boundary and compiler supervision** (after the stack spike)
- The renderer has no Node or file access, verified by a test.
- Backend calls are schema-validated.
- Compile runs in a child process. On timeout or cancel the whole process tree is killed, verified by a test.
- `..` and symlink escapes are rejected on reads and writes, verified by tests.
- On benign fixtures: shell-escape is off by default, output stays in the build directory, and a project file cannot read an out-of-project host file.

**S4 Provider adapter (BYO subscription)**
- One provider starts and cancels a session.
- A missing capability is shown before execution.
- The health check starts no session.
- Credentials never appear in logs or fixtures.
- Replay-fixture tests.
- The provider's allowed authentication and quotas are documented.

**S5 Context budget and LaTeX log compaction**
- A byte-budget test with a CI ratchet and an override label.
- Compact compile results carry every error and warning with file:line, and the full log can be fetched.
- On a fixed fixture set, with the provider, model and token-count API named: tokens are reduced, and every actionable diagnostic is kept (pass criterion).
- At least one fixture requires fetching the full log.

**S6 Packaging and release** (deferred)
- One platform artifact.
- A packaged-launch smoke test.
- A migration smoke test from an older app state.
- A signing decision with costs.

**S7 Cross-platform build smoke**
- macOS and Windows builds launch on main or nightly.
- Minute cost is recorded.

**Owner decisions (as of 2026-12-02):**
- Repo visibility and plan: **private, GitHub Free.** CI stays within the 2,000 free Linux minutes. `check` reports results but can't block merges until there's a paid plan.
- Stack, including Electron vs Tauri: being decided in the stack spike.
- AI review bots: **none for now.** Kept as an option: revisit if a free tier covers this repo (CodeRabbit is free for public OSS).
- Signing budget: **none at the start.** Revisit before shipping to other people.
- First agent provider: **Claude.** Before S4, confirm how a third-party app may authenticate to Claude (subscription login vs API key) and what quotas apply.
- Whether the backend is network-capable from day one: **no, local only for now.** The online version and live coauthoring are separate later designs.

**Validation needed:**
- Provider token counts for Pendulum prompts and the log fixtures.
- Compiler isolation tests.
- Cold-start and first-compile timing.

**Limitations:**
- Single snapshot of a fast-moving repo (~200 merges in 21h).
- Check counts are as of retrieval, not merge time.
- PR-body measurements were not re-run, and the #34245 checkpoint files were not accessible.
- The macOS github.com rate is unconfirmed.
- The team's scale is very different from Pendulum's.

## Review disposition

| # | Disposition | Verification I ran |
|---|---|---|
| H1 | **Accepted** | `gh pr view 34245` shows the paired table: 92 tools / 24,915 tool-schema tokens / 33,792 input tokens, versus 28 / 10,540 / 19,264 (Copilot CLI 1.0.109, Claude Haiku 4.5, one-word prompt). Recorded as author-reported, single narrow workload, not rerun. |
| H2 | **Accepted** | Docs confirm Linux $0.006/min. $12 equals 2,000 Linux minutes at $0.006, consistent with the 2,000-minute Free allowance. I only found macOS $0.062 on an Enterprise Server docs page, so it is marked unconfirmed for github.com. S1 now makes repo visibility and plan explicit prerequisites; private repos on Free get a report-only check, not a hard gate. |
| H3 | **Accepted** | `WorkspaceFileSystem.ts` L253–258 says absolute and `~/` reads "get no root check". Containment applies to workspace-relative paths and writes only. Corrected the claim, and S3 now requires separate compiler-isolation tests. |
| M1 | **Accepted, with a stronger finding** | `gh api repos/pingdotgg/t3code/rules/branches/main`: 8 required checks (Test, Check, Mobile Native Static Analysis, Release Smoke, Test Server 1–3, Rust), **`required_approving_review_count: 0`**, merge methods squash and rebase. `Agent context budget` is **not** a required check, so the budget gate is advisory: it flags an increase but cannot block merge. My check counts (36–70) are snapshots taken at retrieval time. Reviews and discussion are now reported separately, and the template is described as guidance that PRs sometimes diverge from. |
| M2 | **Partly accepted, partly rejected** | *Rejected:* the claim that the 45 came from gh's default limit of 30. My query used `--limit 100`; rerun now, it returns 45 merged PRs labelled `agent-context-increase`, merged 2026-10-27T21:04Z to 2026-11-23T02:03Z, out of about 5,911 merged PRs in that window (search API). *Accepted:* record the cohort and add the code-level metric. I reproduced 35 of 65 first-parent budget-file commits that raised at least one value. The frozen 200-PR cohort is now listed in full. |
| M3 | **Accepted** | `git log` shows #41816's merge commit `e632155b3a` has parent `57ffba5`, so it is a post-pin example. That fix corrects the display meter only, not billing. `alwaysLoad` is described as observed configuration, runtime deferral as provider-dependent, and cache savings as unmeasured. |
| M4 | **Accepted** | `handoffBudget.ts`: fallback estimate `ceil(bytes/4)`; window = min(known model, reported, 128k); reserve `min(max(16k, window/4), window/2)`; omitted-ID list is capped. |
| M5 | **Accepted** | Added desktop practices: packaging targets, WSL path, opt-in startup profiling, a Node compile cache for the bundled server, the packaged-app migration smoke test, stable from a tag vs from the latest nightly, and `pull_request_target` that runs base-branch scripts only. |
| M6 | **Accepted** | The local ownership boundary is now scored separately from a versioned network protocol. BYO-subscription eligibility and quotas are listed as owner decisions. Live coauthoring and hosted compilation are separate future designs. Checkpoint scope is specified. |
| M7 | **Accepted** | Stories rewritten with observable ACs, below. |
| L1 | **Accepted** | `git show 780db269df^:AGENTS.md` has 216 lines and `780db269df:AGENTS.md` has 157, so the PR body's "238" is wrong. Both stages of the eval guidance are now preserved. |
| L2 | **Accepted** | Bots are described as configured behavior plus published pricing. The cache is read-write on same-repo PRs and main pushes, with forks excluded. |
| N1 | **Accepted** | `git ls-tree HEAD:patches` gives 37. My earlier "39" was a directory link count. Migrations: 141 entries. |

**Unresolved:**
- The #34245 checkpoint files could not be read, so that measurement was not rerun.
- I couldn't find macOS's current per-minute rate on github.com's own pricing page.
- Historical merge-time check states were not captured.
- Signing prices are as published by Apple and Azure (US$99/yr and US$9.99/mo, per the reviewer) and still need owner confirmation for their region.

A fresh re-review was not needed. All corrections are clarifications or narrower claims, each verified above, and none reverses a recommendation.

## Addendum: TeX read restriction (stack spike)

**Validation note from the stack spike** (https://trello.com/c/neymCTHk). This affects S3 and the AC7 validation. The stack spike measured it on benign probes with TeX Live 2026; I have not independently re-run it.

- **Reads:** TeX cannot restrict host-file reads. Setting `openin_any=p` had no effect: an absolute or `../` `\input` placed an outside file's contents in the PDF. texmf.cnf says "as of 2026, openin_any no longer has any effect".
- **Writes:** the default `openout_any=p` keeps writes contained.
- **OS sandbox:** a macOS `sandbox-exec` profile blocked the out-of-project read. The real fixture built in 1.224 s sandboxed vs 1.235 s unsandboxed.

**Implication for S3:** to block an out-of-project read, the compiler has to run inside an OS-level sandbox, because TeX configuration can't do it:
- macOS: a sandbox profile
- Linux: bubblewrap or Landlock
- Windows: AppContainer or a restricted token

Production profiles per platform still need a prototype. That work is now part of the stack card's P0-3 compile story.
