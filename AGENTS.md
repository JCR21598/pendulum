# Agent guidelines

This repo will be public: never commit secrets, personal contact details or local machine paths.

## Before opening a PR

Run `npm run check` from the repository root for lint, type checking, Rust formatting, Clippy and all default tests.
If a step fails, rerun it with `npm run <step>` for focused output, then run the full check again.

## Trello workflow

Stories are tracked on the Pendulum Trello board.

- Board: Pendulum Project (`6b0493d13faa1923651fae5e`, https://trello.com/b/0rKID5Tp/pendulum-project)
- Post-merge column: `✅ Done` (`6b0493d13faa1923651fae56`)

When a story's PR is merged, check each Acceptance Criterion against the merged PR and its tests,
tick the ones that are met, comment the PR link and any AC that couldn't be confirmed, and move the
card to the top of the post-merge column.
