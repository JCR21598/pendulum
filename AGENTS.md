# Agent guidelines

## Open source: keep personal and private details out

Pendulum is an open-source project. Anything that lands in this repository or on GitHub is public,
including files, commit messages, branch names, and PR or issue titles, bodies, and comments.
Never include:

- Personal details of maintainers or contributors: real names beyond GitHub handles, personal email
  addresses (commit as the GitHub `noreply` address), phone numbers, locations, or employers.
- Local machine details: absolute paths such as `/Users/<name>/...`, home-directory tool folders,
  host names, or usernames. Use repo-relative paths instead.
- Links to private resources, such as project boards, chat or agent threads, private documents,
  and the internal IDs that point to them.
- Secrets of any kind: tokens, API keys, passwords, or `.env` contents.
- Details of anyone's private tooling, accounts, subscriptions, or personal workflow notes.

Before every commit and before opening or updating a PR, check the diff and the PR text against
this list. If research or a spike needs any of this context, summarize it without the private
details, or keep it out of the repository.
