# Agent guidelines

This repo will be public: never commit secrets, personal contact details or local machine paths.

## Before opening a PR

Run `npm run check` from the repository root for lint, type checking, Rust formatting, Clippy and all default tests.
If a step fails, rerun it with `npm run <step>` for focused output, then run the full check again.

For changes to native windows, files, processes or the build sandbox, also check macOS locally
with an unlocked display. Run `npm run build:app && npm run smoke` and `npm run test:qa`.
For sandbox changes run `PENDULUM_REQUIRE_TEX=1 npm run test:security` with TeX Live and Poppler.
If the local environment cannot cover these checks, use the full macOS
[platform smoke workflow](docs/ci/README.md#platform-build-smoke). Run full smoke on all
three platforms before a release.

## Running the app

People keep working while agents run the app, so never open a visible Pendulum window unless asked to. Check the real app
with [QA mode](README.md#qa-mode), `npm run smoke` or `npm run measure`, which stay in the background on macOS.
Don't start `npm run dev`, open the built `.app` or pass `--window visible` for your own checks.

## Trello workflow

Stories are tracked on the Pendulum Trello board.

- Board: Pendulum Project (`6b0493d13faa1923651fae5e`, https://trello.com/b/0rKID5Tp/pendulum-project)
- Post-merge column: `✅ Done` (`6b0493d13faa1923651fae56`)

Only Juan's explicit `cleanup` command for a story's PR starts the Trello update. A merge report alone
does nothing. After the command, the Builder first verifies that the PR is merged, then delegates the
update to the Trello cleanup role. The Builder never writes to Trello.

The Trello cleanup role checks each Acceptance Criterion against the merged PR and its tests, ticks the
ones that are met, comments the PR link and any AC that couldn't be confirmed, and moves the card to
the top of the post-merge column.
