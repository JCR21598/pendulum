# Spike: GitHub collaboration and simplified Git workflows

Card: https://trello.com/c/7MjKpHhx — all 10 ACs checked. Reviewed by gpt-6.2-sol (high); 5 High + 5 Medium findings accepted and fixed.
Full text below is a copy of the card's final comments (2026-11-24), oldest first. The card is the source of truth if they diverge.

## Decision (2026-12-02)

Go with take-turns collaboration over local Git + GitHub. It's free for users and for us (no server), so free-tier users can collaborate without limit. Live co-editing needs a sync server that costs money, so it's out of scope for now. It could come back later as a paid feature.

Next: a small proof story against real GitHub (sign-in, protected-branch publish, fork + PR) before building the three buttons.

## Key findings

- **Model:** local Git working copies in folders the author picks; the app drives a bundled, pinned Git CLI (≥2.38) through a per-repo queue.
- **Three actions only:** Commit selected changes · Get updates · Publish. Branches, rebase and force-push stay hidden.
- **Sign-in:** GitHub OAuth App, browser + PKCE + loopback port. `client_secret` is still required and ships in the app (rotate per release). No device flow (phishing risk). Scopes start at `public_repo`, escalate to `repo` only when needed. Tokens live in the OS keychain.
- **Get updates** snapshots index + working tree (incl. untracked) outside the repo first, so it can always undo.
- **Publish** previews outgoing commits/files/large blobs, then pushes a pinned SHA with a compare-and-swap lease (fast-forward only). A journal makes lost responses recoverable.
- **Routing:** push direct → else branch + PR → else fork + PR, based on branch rules the user can read. Signed-commit/ruleset rejections can't be bypassed via PR.
- **Conflicts:** Git's merge handles them; the commit guard checks for unmerged index entries (markers alone miss cases). Case-collision pre-check on macOS/Windows.
- **Security:** repo-local `core.fsmonitor` runs code on `git status` — neutralize for untrusted folders. Projects from others compile only in the OS sandbox (TeX can read host files into the PDF otherwise); "trust build settings" never disables it.
- **Limits:** 100 MiB file block, 2 GB push, 5000 API req/hr; LFS free tier 10 GiB.
- **Deferred/rejected:** GitHub App (deferred), cloud drafts (rejected).
- **Still unverified live (now P0 ACs):** real OAuth exchange, org/SSO restrictions, Windows/Linux keychains, lease/protected pushes on real GitHub, fork/PR with lost responses, kill-mid-write, rate-limit responses.
- **Open question:** rulesets on Free public repos — docs ambiguous; no design impact.

---

## FINAL FINDINGS (1/7), reviewed and corrected: MVP recommendation, authentication, trust
Revised after the GPT-6.2 Sol High review; the review report and disposition are in 7/7.

### MVP recommendation
**Local-first working copies.** Each project is an ordinary Git working copy in a folder the author chooses, with any nesting.
- Pendulum runs a bundled, pinned Git CLI (≥2.38, for `merge-tree --write-tree`) from a local backend process.
- Each repository has a serialized operation queue.
- Git runs with `GIT_TERMINAL_PROMPT=0`, timeouts, cancellation and structured error parsing.
- **No Pendulum-operated backend, so $0 hosting.** Remaining operating work: desktop distribution and updates, and rotating the OAuth App secret.

**Identity: a Pendulum GitHub OAuth App** (free; no per-account installation).
- **Sign-in:** system browser, web flow, PKCE S256, and a single-use listener on `127.0.0.1` with an OS-assigned port. GitHub accepts any port on a registered loopback callback and discourages `localhost`.
- **Checks during sign-in:** validate `state`, send the same `redirect_uri` at exchange, and confirm the GitHub account afterwards.
- **Device flow stays disabled.** GitHub advises it only for constrained environments because of phishing risk.
- **The client secret is shipped in the app.** GitHub lists `client_secret` as **Required** for the code exchange even with PKCE, and its best-practices page says native public clients "will have to ship the client secret". Pendulum treats the secret as public and rotates it with app releases. If the owner rules out shipping it, the alternatives are a confidential token-exchange service (a hosting cost) or accepting device flow's phishing risk.
- **Scopes are incremental.**
  - Start with `public_repo`.
  - Ask for `repo` when the author connects or creates a private repository, explaining that it covers every repo the account can reach.
  - `workflow` is requested only if a push changing workflow files is rejected. Merging existing workflow files is covered by GitHub's same-path-and-contents exception.
  - Anonymous public reads need no sign-in.
- **Token handling.**
  - Tokens are stored in the OS credential store.
  - Each Git invocation gets the token through `-c credential.helper= -c credential.helper=<pendulum helper>`.
  - The helper answers only for `protocol=https` with `host=github.com` (validated), and Pendulum checks the effective push URL first.
  - Tokens never appear in command arguments, URLs, logs, git config, or child processes such as TeX.
  - If expiring tokens are adopted, refresh is serialized and the token pair is replaced atomically.
- **Health check:** `GET /user` (which also returns X-OAuth-Scopes) at startup and before publishing. Public reads succeed even with an invalid token (validated).
- **Existing Git credentials** (SSH or a system credential manager) remain an option for transport. Pendulum identifies the transport account separately from the API account (see S17).

**Trust model.**
- A fresh Pendulum clone has no executable Git config, because `.git/config` and hooks are never cloned.
- An existing folder Pendulum didn't create is untrusted until the author confirms. Repository config can run programs: a repo-local `core.fsmonitor` executed during a plain `git status` (validated). Until the folder is trusted, Pendulum overrides command-executing settings per invocation (`core.fsmonitor=false`, an empty hooks path, no repo-defined external diff, merge or filter drivers, no repo `core.sshCommand`).
- Builds of untrusted projects run with `latexmk -norc` and shell escape off. Automatic builds are disabled until the author trusts the project or the build runs in a sandbox with limited filesystem, resource and network access. The sandbox belongs to the stack spike.
- Submodule initialization is a separate action that shows the URLs and checks their transport.

**Three author actions.**
1. **Commit selected changes.** Commits are deliberate and default to the current project's paths. Pendulum never auto-commits to the author's branches.
2. **Get updates.** Integrating needs a clean repository, or a tested preservation transaction:
   1. Take a snapshot.
   2. Set aside the remaining changes.
   3. Integrate.
   4. Restore the set-aside changes with a three-way apply. If a conflict occurs, the snapshot is kept.
   - **The snapshot** records two trees, the index and the working tree including untracked files. It goes to an app-data snapshot store outside the working repository, so `push --mirror` can never upload it.
   - Exact restoration was validated: status, the staged diff and the unstaged diff all matched.
   - Ignored build files are intentionally not captured.
   - A crash journal of unsaved editor buffers also lives in app data.
3. **Publish.** A preview shows:
   - the destination repository and branch;
   - every outgoing commit, with changed paths across the whole repo;
   - the largest outgoing blobs, including files added and later deleted inside unpublished commits (validated).

   Pendulum then pins the reviewed SHA and pushes an explicit refspec as a compare-and-swap: `--force-with-lease=refs/heads/<b>:<expected>` from `<sha>:refs/heads/<b>`, where `<sha>` must descend from `<expected>`. The push is rejected as "stale info" if the remote advanced or the branch was deleted after review. A plain push silently re-creates a deleted branch; both were validated.
   - On rejection: refresh and return to review, a bounded number of times.
   - On an unknown outcome: reconcile by equality and ancestry. Never blindly re-push.

**Operation journal.** Each operation is journaled per repo in app data: repository identity, exact ref, attempted SHA, expected remote SHA, phase, and observed remote tips. The journal is kept separately from confirmed publications. Restart resumes from the recorded phase.

**Background fetch** runs about every 5 minutes, and on reconnect. It only notifies; publishing always needs an author action.

**Publishing routes** are chosen from permissions plus the branch and rules checks, applied to the base AND to the proposed head branch.
- Direct when allowed.
- Otherwise branch and PR in the same repo.
- Fork and PR when the author can't push. The author confirms the destination and visibility, and maintainer edits are off by default.
- An opt-in PR-only mode.
- Remote enforcement is authoritative. Rejections (GH006, rules, required signatures) show the real blocker, keep the commits, and offer a browser handoff.

### Earlier proposals, reassessed
- **GitHub App: DEFER.** It needs installation and org-owner approval, and its user tokens reach only installed repos the author can access. Some repo admins can install it with limited permissions. Revisit for org or premium tiers.
- **Cloud drafts: REJECT** for the MVP. Local snapshots replace them now; optional private draft branches come later.
- **Stored upstream SHA: KEEP, generalized** into the per-operation journal (expected and attempted SHAs, observed tips).
- **Three-way merges: KEEP.** Git's ort strategy handles sync, and `git merge-file` handles merging an external edit into an open editor buffer.
- **PR publishing: KEEP** as a route chosen automatically and as an opt-in mode, not the only mode.

---

## FINAL FINDINGS (2/7), reviewed and corrected: Scenario matrix and publishing comparison

### Repository and persona scenario matrix
| # | Scenario | Permission needed | Detection | Behavior | Publishing |
|---|---|---|---|---|---|
| S1 | Solo author, new personal repo created in Pendulum | `public_repo` for a public repo, `repo` for a private one | n/a | `POST /user/repos`, with a TeX .gitignore and `.gitattributes` (`* text=auto`) | Direct |
| S1b | New organization repo | Org member, subject to the org's repo-creation policy; scope as for S1 | `POST /orgs/{org}/repos` returns 403/422 | Report the specific denial (policy, membership, scope) and offer a personal repo instead | Per role |
| S2 | Solo author, existing personal repo | Owner | `GET /repos` → `permissions` | Clone, or open an existing folder (trust prompt) | Direct; PR when rules require it |
| S3 | Shared personal repo, collaborator | Write access (personal repos have no read-only collaborators) | `permissions.push` | Sync | Direct. Private Free repos can't enforce branch rules, but voluntary PR review still works |
| S4 | Org repo, Write/Maintain/Admin role | Role | `permissions`, plus branch and rules checks for the base and the proposed head | Sync | Direct, or branch + PR when a rule requires review |
| S5 | Org that hasn't approved the OAuth app (restrictions are on by default for new orgs) | Org approval | API 403/404 on private org repos | "Your organization hasn't approved Pendulum yet", with a link to request approval. Local work is kept. Treat Git over HTTPS with the OAuth token as blocked (unverified). Existing SSH or credential-manager transport may still work | — |
| S6 | Org using SAML SSO | Active SSO session; reauthorize after SSO is enforced | 403 with an SSO hint | "Sign in again through your organization's SSO" | — |
| S7 | Org repo, Read/Triage role | Pull only | `push=false` | "View only" badge; edit and compile locally | Fork + PR if the org allows private forks (an org on Free cannot host a fork of a private repo). Otherwise "Ask an owner for write access" |
| S8 | Public repo, outside contributor | None (anonymous clone) | `push=false` | Edit locally | Fork + PR, after confirming the destination and visibility. Maintainer edits are off by default (they can expose workflow secrets) |
| S9 | Private repo with forking disabled | — | `allow_forking=false` | Readers stay local only. Writers still publish through the original repo | Writers: direct or branch + PR |
| S10 | Permissions revoked or downgraded mid-project | — | Push 403, then re-check `permissions`; or a 404 | Keep all local work; offer an available route; warn that GitHub deletes private forks when access is removed | Rerouted |
| S11 | Repo deleted, renamed or transferred | — | Rename and transfer redirect (Pendulum updates the remote from the API). A deleted repo returns a 404, identical to losing access (validated) | "Can't reach this repository on GitHub. It may have been deleted, or you no longer have access." Keep working locally, or "Publish to a new GitHub repository". The owner can restore within 90 days | — |
| S12 | Archived repo | Read-only | `archived=true` | Publishing disabled, with an explanation | — |
| S13 | One repo holding several LaTeX projects | Per role | Several `\documentclass` roots | A project is (repo, subdirectory, main file). Commits default to the project's paths. **Publish previews every outgoing commit and path across the whole repo** | Per role |
| S14 | Existing local folder, or a clone made by another tool | — | Whether `.git` exists | "Put this project on GitHub" initializes the folder, creates a repo and pushes. An existing clone gets the trust prompt; its existing remotes and SSH setup are used | Per role |
| S15 | Fork used for your own work vs to contribute to the parent | — | `fork` / `parent` | `origin` = the fork, `upstream` = the parent; "Get updates from the original project" | Fork branch, or PR to upstream |
| S16 | Non-GitHub host, or GitHub Enterprise Server | The author's own credentials | Remote host | Plain Git sync; GitHub-only features hidden | Direct |
| S17 | Git transport account differs from the API account | — | Compare `GET /user` with the account Git authenticates as (the HTTPS helper is Pendulum's; SSH identity via a `ssh -T git@github.com` probe) | Warn before publishing: "Git will publish as X, but you're signed in as Y" | Blocked until confirmed |

### Direct push vs branch + PR vs fork + PR
- **Direct push.**
  - Fewest steps, and conflicts are resolved locally in "Get updates".
  - No review step.
  - Pushes use the compare-and-swap lease, so nothing is published over a remote change the author hasn't reviewed.
  - Use for solo authors and trusted small teams.
- **Branch + PR in the same repo.**
  - Chosen automatically when branch protection or rulesets require a PR, required reviews, required checks or linear history.
  - Rules can also restrict creating or updating the topic branch itself. Pendulum checks rules for the proposed branch name first (GitHub's rules endpoint works for branch names that don't exist yet) and treats GitHub's response as authoritative.
  - **Required signed commits are NOT bypassed by a PR.** Unsigned commits on the head branch can block even a squash merge. Commit signing is deferred, so Pendulum shows the blocker and hands off to GitHub or external tooling.
  - Required checks run on GitHub. The PR card shows their state.
  - "Update from main" merges main into the PR branch locally.
- **Fork + PR.**
  - The only route for readers and outside contributors.
  - Before creating anything, Pendulum confirms the fork owner, visibility and branch.
  - Fork creation is asynchronous, so Pendulum waits until the fork is ready, with a time limit.
  - Maintainer edits are opt-in and impossible on org-owned forks.
  - GitHub deletes private forks when access is revoked.

**Recommendation per scenario:**
| Scenarios | Route |
|---|---|
| S1–S3, and S4 without blocking rules | Direct |
| S4 with rules | Branch + PR |
| S7 and S8, when forking is allowed | Fork + PR |
| S9 readers, S5, S6 | Local only, with a clear handoff |

---

## FINAL FINDINGS (3/7), reviewed and corrected: Git capability matrix
| Capability | Handling | Rationale | What the author sees, including in existing repos that already use it |
|---|---|---|---|
| Clone, open, init, create | MVP | Core | Guided dialogs and location chooser. Existing folders get a trust prompt |
| Branches (create, switch, publish) | MVP basic. Deleting remote branches: external | Needed for PRs | Branch picker |
| Default branch changed or renamed | MVP: detect it | GitHub doesn't redirect `git pull` to a renamed branch | "The main branch on GitHub is now 'X'. Switch to it?" runs GitHub's documented local steps |
| Forks | MVP, for contributing | Readers and outside contributors | Confirmed fork creation, `upstream` remote |
| Commits, history | MVP. Amending unpublished commits: later | Core | "Commit selected changes", "History" |
| Diffs | MVP text and word diff. Image diff: later | LaTeX prose | "Review changes" |
| Merges | MVP, only inside "Get updates" | Small mental model | Preview first |
| Merge conflicts | MVP: text, binary, modify/delete, rename/rename, add/add, directory move, **case-only name collisions** | All validated. On macOS a merge left `Figure.tex` and `figure.tex` both tracked, with one file on disk | Resolver. Case collisions are blocked with an explanation |
| PRs, review | MVP: create, link, status, merged/closed outcomes. Review and merge happen on GitHub; in-app reading later | GitHub's UI | "Proposed on GitHub: #12 · checks running · waiting for review" |
| Protected branches, rulesets | MVP: check the base and the proposed head, re-route, hand off. Configuring them: external | GitHub's enforcement is final | The specific blocker, plus "Open on GitHub" |
| Required checks | MVP: state and link on the PR card. Inline logs later | Checks run on GitHub | — |
| Required signed commits | External or later (commit signing) | A PR doesn't bypass it; unsigned head commits can block a squash merge | "This branch requires signed commits, which Pendulum can't create yet" |
| Tags | MVP: shown read-only. Creating tags later | — | Badges |
| Revert, restore | MVP: restore a file as a new change; discard changes (after a snapshot); undo the last unpublished commit. Reverting published commits: later | Safe operations first | "Restore this version" |
| Stash / unfinished edits | MVP: snapshots in app data (index tree plus working tree, including untracked files; exact restore validated), and "Bring my changes" / "Leave them on this branch". Existing `git stash` entries are shown read-only | Keeps refs in the working repo clean; `git stash create` leaves out untracked files | "Unfinished work saved" |
| Rebase | External, or internal only for a reviewed recovery transplant. Repos requiring linear history go through a PR | Confusing per-commit conflicts | Explanation |
| Cherry-pick | External | — | — |
| Reset | Only "Undo last unpublished commit" | Risk of losing work | — |
| Force-push | Never (the lease push only succeeds as a fast-forward). Others' force-pushes are detected | Protects collaborators | "History on GitHub was rewritten…" |
| Multiple remotes | MVP: `origin` and `upstream`; any others read-only | — | — |
| Git LFS | Later (bundled git-lfs) | Without git-lfs, committing a pointer file succeeds silently (validated) | MVP detects `filter=lfs`. Commits and publishes touching LFS paths are blocked. Builds whose images are still pointers say "figure.png is stored with Git LFS and isn't downloaded". Existing unpublished LFS objects get a handoff: "Publish with Git LFS installed" |
| Submodules | Later | Rare; an init fetches from other URLs | MVP lists them. "Download submodules" is a separate action that shows the URLs. Editing inside a submodule is blocked. Submodule pointer conflicts get an external handoff |
| Sparse checkout | Later | — | Detected ("Some folders aren't downloaded"). Sparse settings are never changed |
| Shallow clone | Later | Merges can need deeper history | Detected via `.git/shallow`. "Download full history" (`fetch --unshallow`) is offered when needed |
| Partial clone | Later | Fetches missing objects on demand | Offline reads may fail: "This file hasn't been downloaded yet" |
| Linked worktrees | External | — | Supported per folder. "This branch is open in another folder" when Git refuses to switch |
| .gitignore | MVP: TeX template for new repos; existing rules respected | — | Ignored files greyed out |
| Build artifacts | MVP: default build directory in an app-data cache outside the repo, mirroring the source tree (latexmk doesn't create nested output directories). Building inside the repo is optional and uses `.git/info/exclude` | An already-tracked PDF isn't untracked by an exclude | Warning when the output path is tracked. "Stop tracking compiled files" later |
| Large or binary assets | MVP: pre-commit size checks on the selection, AND a check of every outgoing blob before publishing, including blobs deleted later (validated). Block over 100 MiB per file and near the 2 GiB push limit. Repo size, directory depth and width are shown as health advice | GitHub's hard limits vs its guidance | Dialog naming the file and commit |
| Line endings | MVP: respect `.gitattributes` | — | — |
| Repo hooks and config | Trusted repos: run hooks and show their output. Untrusted repos: command-executing settings are overridden | `core.fsmonitor` ran during a plain `git status` (validated) | Trust prompt |
| Commit identity | MVP: GitHub name and the noreply email suggested, stored in repo-local config only when nothing is set globally | Privacy | First-commit dialog |

---

## FINAL FINDINGS (4/7), reviewed and corrected: Walkthroughs, wording, conflicts and recovery

### Walkthroughs
- **Solo author**
  1. Sign in (public repos only), then New project → choose a folder → "Create on GitHub (private)". Pendulum asks for private-repo access and explains what it covers.
  2. Write. Files save automatically.
  3. The status shows "4 changes not committed". Commit selected changes ("Draft intro").
  4. The status shows "1 commit on this computer only". Choose Publish. The preview shows the destination, the outgoing commits and the files across the repo. Confirm.
  5. The status shows "Up to date with GitHub · checked just now".
  6. On a second computer: Open from GitHub → choose a folder → clone → Get updates → work → Publish.
  7. Quitting with unpublished work shows a reminder.
- **Shared repository**
  1. Bob publishes first. Alice sees "Updates available from GitHub (1)".
  2. Alice chooses Get updates. Her uncommitted work is either committed or set aside in a snapshot.
  3. The preview says "2 files update automatically; intro.tex needs your decision".
  4. She resolves the conflict (Keep mine / Keep theirs / Keep both / Edit). Pendulum validates the result and creates the merge commit, and any set-aside work is restored.
  5. She chooses Publish. If Bob published after her review, the lease rejects the push. Pendulum refreshes and returns her to review: "GitHub changed since you reviewed. Review again."
- **Read-only contributor**
  1. The project shows the badge "View only. You can edit and compile on this computer."
  2. Get updates works as usual.
  3. "Propose changes" asks for confirmation: "Create your fork at you/repo (private, like the original)?", then branch → PR. If forking is impossible, Pendulum offers "Ask an owner for write access" and the work stays local.
- **Fork-based contributor (public upstream)**
  1. Clone, edit, commit.
  2. Choose "Propose changes to owner/repo". Pendulum confirms the fork destination, waits until the fork is ready, publishes `pendulum/<topic>` to the fork, and opens the PR. Maintainer edits are offered as an opt-in with the secrets warning.
  3. The PR card shows its state: open, checks, review, merged or closed.
  4. "Get updates from the original project" merges `upstream`.
  5. After the merge, Pendulum offers cleanup.
- **Choosing the directory and branch:** after cloning, Pendulum scans for `\documentclass` roots and asks which project to open. The branch picker defaults to the repository's default branch. Switching with unfinished work asks "Bring my changes" or "Leave them on this branch".

### Wording
| Term | Meaning shown to authors |
|---|---|
| Save | Written to this computer, automatically |
| Commit | A named version on this computer |
| Get updates | Bring in others' published changes |
| Publish | Send your commits to GitHub; the preview always comes first |
| Propose changes | Open a pull request |
| Get updates from the original project | Bring in changes from the upstream repository |

**Status messages**
- "Up to date with GitHub · checked 3 min ago"
- "N changes not committed"
- "N commits on this computer only"
- "Published to your fork (not proposed yet)"
- "Proposed: #12 · checks running · waiting for review"
- "Updates available from GitHub (N)"
- "Offline. Your work is saved on this computer"
- "Sign in to publish"
- "Needs your decision: N conflicts"
- "Publishing…"
- "Publish didn't finish. Nothing was lost. Check again"

Status is shown as text plus an icon, never color alone. Updates are announced in an aria-live polite region, and every action is reachable by keyboard.

### Conflict resolver rules
- Group conflicts by logical operation. One conflict can touch several paths; S8 did.
- Resolve the index stages explicitly, then validate the final staged diff.
- **Commit is allowed only when** `git ls-files -u` is empty and no operation is half-finished. Conflict markers (`git diff --check` plus a marker scan) are an extra diagnostic. Validated: with unmerged entries still present, `diff --check` found no markers, and the merge stayed uncommitted.
- Destination collisions are checked first, including names that differ only in case. On macOS, Git kept both `Figure.tex` and `figure.tex` in the index with only one file on disk.
- "Keep both" for binaries uses a collision-safe name.
- Keyboard and screen readers: predictable focus order, named versions and paths, and a lasting "Back to unresolved conflicts" entry.
- Before applying any change, re-check HEAD, the index and the affected files.

### Cancelling, by phase
| Phase | What cancel does |
|---|---|
| Before the merge | Nothing has changed. |
| During resolution | Resolver edits are saved to the snapshot store, then `merge --abort`. The author can restore them later. |
| After a local merge that hasn't been published | Keep the merge (the branch is ahead), or "Undo update". Undo resets to the pre-merge HEAD recorded in the journal, and only for unpublished commits. |
| After a remote change may have happened | No cancel. Pendulum reconciles. |

### Recovery and concurrency
- **On startup:** read the journal phase, detect MERGE_HEAD/AUTO_MERGE and any rebase in progress, and offer resume or cancel. Never delete `index.lock` automatically. Offer to remove it only after confirming no Git process is running, with a warning.
- **Rewritten remote history** is detected through ancestry against recorded remote tips. Pendulum never merges the old history back.
  - First a backup ref is created.
  - It offers a reviewed transplant of commits that are provably unpublished (not reachable from any recorded remote tip).
  - If where a commit came from is unclear, it offers a new branch instead.
- **Deleted remote branch:** the lease push refuses to re-create it.
  - If the PR was merged (looked up with `state=all`): "Your changes were merged. Switch to main?"
  - Otherwise: "Publish again as a new branch".
- **Two Pendulum sessions** on one folder: a lock in `.git/pendulum.lock` (PID, host, heartbeat). A stale lock is one whose process is gone on the same host. The second window opens read-only. Folders inside Dropbox, iCloud or OneDrive get a warning.
- **External Git clients** can't be stopped. Pendulum watches HEAD, refs and the index. It pauses while another tool holds a lock or a merge is in progress, and re-checks optimistically before every change it makes.
- **External file edits:** clean buffers reload. Dirty buffers offer "Compare / Keep mine / Reload / Merge", where Merge uses `git merge-file` with the last loaded version as base. Edits made on GitHub arrive as remote commits.
- **Switching branches:** "Bring my changes" uses a snapshot plus a three-way apply, and keeps the snapshot if there are conflicts. "Leave them on this branch" stores a snapshot for the branch and restores it on return. Git silently carries non-overlapping changes and refuses overlapping ones (validated with the exit code), so Pendulum always asks first. Unpublished commits stay on their branch.
- **Remote moves during review or publish:** the lease rejects the push. Pendulum refreshes and returns to review, a limited number of times.
- **Unknown outcome:**
  - Remote equals the attempted commit: published.
  - Remote contains the attempted commit: published, and someone has added commits since.
  - Remote rewritten or deleted: not confirmed. Pendulum keeps the work and returns to review.

---

## FINAL FINDINGS (5/7), reviewed and corrected: Reliability, cost, decisions, evidence, limitations

### Reliability and local storage
**Offline.** Editing, saving, committing, history and branch switching all work. Get updates and Publish are disabled with "Offline. Your work is saved on this computer". On reconnect Pendulum fetches and notifies; publishing stays manual.

**Expired or revoked access.** Causes: revoked by the user, unused for a year, the 10-token-per-user/app/scope cap, SSO reauthorization, or a refresh failure. Pendulum tells these apart where GitHub allows:
- missing scope (from X-OAuth-Scopes);
- SSO required;
- the organization hasn't approved the app;
- rate limited;
- an ambiguous 404.

The message is "Sign in again to publish. Your work is safe."

**Partial operations.** Each step is journaled. Phases: snapshot → fetched → merging → merged locally → pushing → push confirmed → fork ready → PR confirmed.
- After a restart, Pendulum resumes from the recorded phase.
- Pushes are reconciled by equality and ancestry.
- PRs are reconciled by exact head repository, head branch and base with `state=all`, because the API's default `state` is `open`. The PR number is stored once known.
- Forks are matched by owner and parent, with readiness polling under a time limit. The fork API says creation "happens asynchronously".

**API limits.** 5,000 REST requests per hour per user token. Content-creating requests are limited to about 80 per minute and 500 per hour.
- Conditional requests with ETags (a 304 is free).
- Requests run one at a time, with 1 s between writes.
- Pendulum honors `retry-after` and `x-ratelimit-reset` and backs off.
- Background fetch runs at most every 5 minutes.
- Assumption, unverified: Git transport doesn't count against the REST limits.

**Size.** GitHub's hard limits are 100 MiB per file and 2 GiB per push. Health guidance: a repo ideally under 1 GB (under 5 GB strongly recommended), directory depth 50, and 3,000 entries per directory.

**Device to device.** GitHub is the transport. Uncommitted work and snapshots don't travel, so Pendulum reminds the author on quit. Private draft branches come later.

**Local storage.**
- The working copy is in a folder the author chooses.
- App data holds the snapshot store (with retention and size limits, and a tested restore), the operation journal, the editor crash journal, and the build cache.

### Cost
- **MVP:** $0 hosting.
- **GitHub Free:** unlimited public and private repos and collaborators.
- **Actions:** the repo owner pays. Public repos are free on standard runners. Private repos draw on the plan's included metered allowance (currently $12/month of compute).
- **Git LFS:** 10 GiB storage plus 10 GiB bandwidth per month on Free, with separate quota behavior.
- **Operating work, not hosting:** code signing, distributing updates, rotating the OAuth secret.
- **Later premium coauthoring:** a hosted real-time relay (WebSocket plus a CRDT such as Yjs). Git stays the system of record. This is the first real hosting cost.
- **Later online version:** a confidential server-side OAuth exchange, plus either a CORS proxy for Git over HTTPS or GitHub's contents/GraphQL APIs.

### Provider-neutral project model
Fields: local path, repo root, project subdirectory, main file, remote URLs, branch, provider-adapter id, journal. GitHub features (permissions, PRs, forks, rules) sit behind the adapter. No GitHub IDs go into committed files.

### Owner decisions
1. OAuth App (recommended) or GitHub App.
2. Shipping the public client secret (recommended), a confidential exchange service, or device flow.
3. Start with `public_repo` and upgrade (recommended), or ask for `repo` up front.
4. Git terms or plainer wording.
5. Manual publish (recommended) or auto-publish.
6. Whether to commit the compiled PDF.
7. An optional committed `.pendulum/` settings file.
8. Expiring OAuth tokens.
9. Which platforms the MVP supports.
10. Bundle Git or require a system install, and the minimum Git version.
11. Commit signing timing (needed for repos that require signatures).

### Evidence
- **Local validation:** disposable scripts v1–v4, Git 2.54 on macOS, two clones plus a bare remote.
  - v1: every conflict class, plus merge-tree predictions.
  - v2/v3: status, snapshot capture, push rejection, reconciliation, rewritten history, deleted branch, index lock, credential helper, LFS, submodules, the commit-markers hazard, crash state, branch switching.
  - v4 (post-review): exact two-tree snapshot and restore from an external store; lease compare-and-swap rejecting both remote advance and deletion, with a plain push re-creating the branch; outgoing large-blob detection; the helper refusing non-GitHub hosts; a case-collision merge; `core.fsmonitor` running from repo config; switch refusal measured by exit code; the unmerged-index guard.
  - The reviewer independently re-ran v1–v3, which reproduced; they skipped the token step.
- **Read-only GitHub checks.**
  - Permissions object, `branches/{b}` protection visible to read users, the rules endpoint, and a protection endpoint that returns 404 to non-admins.
  - The same 404 for a missing repo and for one without access.
  - With an invalid token, public reads still succeed.
  - A dry-run push without access returns 403.
- **Sources:** docs.github.com and git-scm.com, listed in 7/7.

### Assumptions and limitations
- No live GitHub writes were made: no repo, fork or PR was created, no lease push or protected push was sent to GitHub, and no OAuth loopback exchange was tested.
- Not observed: the GH013 ruleset message, the duplicate-PR error, and GH007.
- Ruleset availability on Free public repos is unresolved: the reviewer cites the docs, but my fetch found only "Team and Enterprise" wording. The design checks and reacts the same way on any plan.
- Unverified: whether OAuth restrictions block Git transport, the `ssh -T` identity probe, and keychains on Windows and Linux.
- Only Git 2.54 on macOS was tested. No kill-mid-write tests were run.

---

## FINAL FINDINGS (6/7), reviewed and corrected: Follow-up stories with proposed ACs and the verification matrix
After review, the P0 release path now includes the workflows the walkthroughs promise: permission-aware routes, branch switching, and handling of external changes.

### P0: release path
**P0-1 Git runner and repository trust**
- AC: every operation runs through the per-repo queue, can be cancelled, and has a timeout.
- AC: no writes to global or system config (compare before and after).
- AC: an untrusted folder cannot execute code through repository config (v4-X6 fixture).
- AC: the minimum Git version is enforced with a clear message.

**P0-2 GitHub sign-in and credentials**
- AC: browser sign-in uses PKCE S256 and a single-use listener on `127.0.0.1` with an OS-assigned port. `state` is validated.
- AC: device flow is disabled.
- AC: tokens live only in the OS credential store, and a scan of files, config, logs and process args finds none.
- AC: the helper answers only for `https` with `github.com` (v4-X4).
- AC: the scope upgrade from `public_repo` to `repo` is explained.
- AC: after a token is revoked, the next operation asks to sign in again and no work is lost.
- AC: live tests pass on macOS, Windows and Linux for consent, private repos, org restrictions (including Git transport), SSO and revocation.

**P0-3 Open, clone or create, plus build trust**
- AC: personal and org repo creation each report their specific denials.
- AC: deeply nested projects open, and the author can choose among several projects in one repo.
- AC: an existing folder shows the trust prompt.
- AC: an untrusted `.latexmkrc` never runs, and automatic builds stay off until the project is trusted or sandboxed.
- AC: repo-local identity is written only with consent.

**P0-4 Commit selected changes**
- AC: changes are grouped "this project" and "elsewhere".
- AC: commit is blocked while unmerged entries or markers exist (W2, X8).
- AC: per-file size and LFS-path guards apply.

**P0-5 Get updates**
- AC: a two-tree snapshot goes to the app-data store before integrating, and an exact restore test passes (X1).
- AC: the `merge-tree` preview matches the real result in S1–S11.
- AC: case-only path collisions are blocked before the merge (X5).
- AC: cancel behaves as specified for each phase.
- AC: killing the process at each journaled phase leads to resume or cancel with no data loss.

**P0-6 Publish**
- AC: the preview shows the destination, outgoing commits, repo-wide paths and the largest outgoing blobs (X3).
- AC: the push uses the pinned SHA, an explicit refspec and a lease (X2).
- AC: when the remote advanced or the branch was deleted, Pendulum returns to review and never re-creates the branch silently.
- AC: an unknown outcome is reconciled by equality and ancestry (V5).
- AC: the journal is persisted.

**P0-7 Permission-aware routes**
- AC: a route decision table covers the base and the proposed head, using permissions, `branches/{b}` and `rules/branches/{b}`.
- AC: same-repo branch + PR works.
- AC: fork + PR confirms the destination and visibility, keeps maintainer edits off by default, and polls for fork readiness with a time limit.
- AC: PR reconciliation uses `state=all` with the exact head repo, branch and base, and stores the PR number.
- AC: GH006, rule and signature rejections keep the commits and show the blocker plus a browser handoff.

**P0-8 Conflict resolver**
- AC: conflicts are grouped by logical operation, stages are resolved explicitly, and the final staged diff is validated.
- AC: binary "keep both" uses collision-safe names.
- AC: every class can be resolved using only the keyboard and with a screen reader (focus order, named versions).
- AC: resolver edits survive a cancel.

**P0-9 Status and background fetch**
- AC: every status state in 4/7 appears, including fork, PR and last-checked time.
- AC: offline is detected.
- AC: announcements use aria-live, and color is never the only signal.
- AC: fetch runs no more often than every 5 minutes.

**P0-10 Branch switching and unfinished work**
- AC: "Bring my changes" and "Leave them on this branch" are always offered when there is uncommitted work.
- AC: the W4 and W5 behaviors are handled explicitly.
- AC: changes left on a branch are restored when returning to it.
- AC: a default-branch change is detected and the documented local steps are run.

**P0-11 External changes and concurrency**
- AC: the file watcher covers nested trees.
- AC: activity from external Git tools is detected and Pendulum pauses.
- AC: Pendulum's lock makes a second instance read-only.
- AC: HEAD, the index and files are re-checked before every change.
- AC: cloud-synced folders trigger a warning.
- AC: dirty open buffers get the external-edit merge.

### P1
- **P1-12 Recovery center:** snapshot list with retention, size limits and restore; reviewed transplant after rewritten history; flows for deleted branches and repos (S11).
- **P1-13 History:** word diff and restoring a file from history.
- **P1-14 Existing repos using deferred features:** LFS pointer-aware builds and handoffs, a separate "Download submodules" action, and detection of sparse, shallow, partial clones and worktrees with the messages listed in 3/7.

### P2
Bundled git-lfs, tag creation, reverting published commits, in-app PR checks and review, commit signing, private draft branches for device handoff, other providers, a GitHub App option, real-time coauthoring, an online version.

### Verification matrix
Each row lists: scenario → fixture → injected failure → expected Git, filesystem and user result → test type.
- **S1–S11 conflict classes and X5:** two clones and a bare remote. Expected: the preview matches the merge, the resolver result is validated, no loss. Integration and conflict tests in CI.
- **Uncommitted work during Get updates:** dirty, staged and untracked files plus unsaved buffers. Expected: exact restore (X1). Recovery test.
- **Remote advances after review:** a second clone pushes between preview and publish. Expected: the lease rejects the push and Pendulum returns to review (X2). Concurrency test.
- **Branch deleted after review:** expected: the lease rejects the push and the branch isn't re-created (X2). Concurrency test.
- **Lost push response:** kill the network or process after the push. Expected: reconciled by equality and ancestry with no double publish (V5). Recovery test.
- **Rewritten history:** another clone force-pushes. Expected: detected, backup made, reviewed transplant (V6). Recovery test.
- **Crash at each journal phase:** kill the process mid-merge, mid-push, mid-commit and mid-PR. Expected: restart resumes or cancels safely. Recovery test.
- **Two instances, or an external CLI during an operation:** expected: second instance read-only, Pendulum pauses, re-checks before mutating. Concurrency test.
- **Untrusted folder:** `core.fsmonitor`, hooks, filters, `.latexmkrc`. Expected: nothing executes. Security test.
- **Live GitHub fixtures:** test account and org with public protected and ruled repos, a read-role member, forking on and off, OAuth restriction on, SSO where available, and private protected repos (needs a paid plan, or mocks). Expected: correct route and message. Authorization integration test.
- **Revoked, downgraded or wrong-account token, S17:** expected: the specific message, and no loss. Authorization test.
- **Rate limit:** mocked 403, 429 and `retry-after` responses. Expected: back-off. Integration test.
- **Size:** a 101 MiB file, a large blob in an earlier outgoing commit, a near-2 GiB push. Expected: blocked with the file and commit named (X3). Integration test.
- **Deferred features:** LFS without git-lfs, submodules, shallow and sparse clones, a worktree. Expected: the specified messages. Integration test.
- **Accessibility:** keyboard-only and screen-reader passes through the resolver and status. Manual and automated a11y tests.
- **Nested builds:** nested `\include`, a bib file, assets, a mirrored output tree. Integration test, shared with the stack spike.

---

## REVIEW (7/7, part A): independent reviewer report
The verdict, authentication check and High findings below are verbatim. Medium, Low, Missing verification and the AC sections are lightly abridged (some sentences and links trimmed) to fit Trello's comment limit. The unabridged report is published in the Opus lead thread.

Reviewer: GPT-6.2 Sol, reasoning effort high, cyberAccessProgram standard. This is a read-only review of the pre-review draft. It is the second attempt; the first ended at a ChatGPT usage limit.

## Verdict — Accept with corrections

Keep the local-first Git working copy, deliberate commits, manual publishing, and zero Pendulum hosting for the MVP. Before implementation, revise the authentication decision, define exactly what a publish operation can send, and make recovery durable across cancellation, external changes, and ambiguous remote outcomes.

## Required authentication check

I checked the current GitHub Docs directly on November 24, 2026.

| Check | Verified result |
|---|---|
| **a. OAuth App web exchange with PKCE** | The `POST /login/oauth/access_token` parameter table lists **`client_secret` \| `string` \| Required \| The client secret you received from GitHub for your OAuth app.** The `code_verifier` is separately required if the authorization request included `code_challenge`. GitHub supports `S256`. Both parameters apply when using PKCE. [OAuth App authorization and exchange](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps#2-users-are-redirected-back-to-your-site-by-github) |
| **b. Native public clients and device flow** | GitHub classifies native apps as public clients. For web flow it says, “You will have to ship the client secret” and recommends PKCE. It also says to leave device flow disabled unless the app runs in a constrained environment. Device flow has no redirect URI, which GitHub says permits remote impersonation of the app in phishing. [OAuth App best practices](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/best-practices-for-creating-an-oauth-app#client-secrets) |
| **c. Loopback redirect** | GitHub shows a registered `http://127.0.0.1/path` callback accepting `http://127.0.0.1:1234/path` and says the redirect URI “does not need to match the port specified” in the callback. An OS-assigned port on the loopback listener fits the documented exception. The section points to the RFC’s guidance against `localhost` and recommends literal `127.0.0.1` or `::1`. [GitHub loopback redirect section](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps#loopback-redirect-urls) · [RFC 8252 loopback guidance](https://www.rfc-editor.org/rfc/rfc8252.html#section-8.3) |
| **d. GitHub App exchange and refresh** | The GitHub App web code exchange requires `client_secret`, including with PKCE. Its device grant exchanges using `client_id`, `device_code`, and `grant_type`. The refresh table says `client_secret` is “Required unless the user access token was generated using the device flow.” OAuth Apps also document the device-origin exception for refreshing expiring tokens. GitHub App docs explicitly list desktop applications as a device-flow example in the section for headless or browser-limited apps. [GitHub App token generation](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app) · [GitHub App refresh](https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/refreshing-user-access-tokens#refreshing-a-user-access-token) · [OAuth App refresh](https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps#refreshing-an-access-token-with-a-refresh-token) |
| **e. Secretless public-client web flow** | I found no documented GitHub authorization-code flow that omits `client_secret` for a public client. Device authorization is the documented secretless grant. Its browser confirmation step does not change the grant type. |

**Recommendation.** Use an OAuth App with system-browser web authorization, S256 PKCE, and a one-shot listener bound to `127.0.0.1` on an OS-assigned port. Disable wildcard redirect matching and leave device flow disabled for this browser-capable desktop MVP. Validate `state`, send the same redirect URI at exchange, and confirm the GitHub account after sign-in. Treat the shipped OAuth App secret as public, plan how app releases will rotate it, and keep user tokens in the OS credential store. Offer anonymous public reads and existing Git credentials for plain transport. Request `public_repo` for public publishing and ask for `repo` when the author connects or creates a private repository, with clear disclosure of its account-wide reach subject to GitHub policy. If the owner rules out shipping the public-client secret, the choices are a confidential exchange service or an explicit decision to accept device-flow phishing risk. Test expiring tokens with serialized refresh and atomic replacement of the stored token pair.

## Severity-ranked findings
### High
1. **A project-scoped commit review can result in a repository-wide push the author did not review.** In S13 the commit screen defaults to the selected LaTeX project, but a push sends the commits reachable from the source ref that the destination lacks. Earlier local commits can include other projects or material the author has since deleted. A path-limited commit also leaves other staged or dirty paths that can interfere with integration. **Correction:** separate *Commit selected changes*, *Get updates*, and *Publish* in the UI. Preview the exact destination, branch, outgoing commits, and changed paths across the repo. Pin the reviewed source SHA and push an explicit branch refspec. Invalidate the review when its source or destination meaningfully changes. Before integration, require a clean repository or use a tested preservation and restoration transaction for all remaining changes.
2. **A PR does not clear every protection rule, and automatic fork settings can change who gets access.** GitHub evaluates commits from the PR head for signature requirements. Unsigned commits can block even a squash merge. Rules can also block creation or updates of the proposed topic branch, and some push rules apply across the fork network. GitHub warns that allowing maintainer edits on workflow-bearing forks can expose secrets. **Correction:** preflight both base and proposed head, treat remote enforcement as authoritative, and show the actual blocker with a browser handoff when Pendulum cannot satisfy it. Confirm repository, visibility, branch, and fork destination before changing publishing routes. Default maintainer edits off and make them an informed opt-in. Private forking disabled blocks the fork route for readers. Writers can still publish through the original repo if policy allows.
3. **The recovery snapshot is insufficient to promise exact restoration or local-only retention.** V2 copies the real index and then stages the working tree into that copy. The resulting tree can contain the current file contents while losing the separately staged version of that file. The test shows unchanged status and capture of an untracked file. It does not demonstrate a restore. Git also documents that mirror pushes include all refs under `refs/`, including a private namespace like `refs/pendulum/`. `merge --abort` has narrower guarantees when a merge starts dirty and ends once the merge completes. **Correction:** journal the operation phase, pre-operation HEAD, staged and unstaged state, untracked inputs, and unsaved buffers. Preserve edits made in the resolver before aborting. Store private recovery data outside the repository with explicit retention, size limits, and a tested restore. Define cancellation separately before merge, during conflict resolution, after a local merge, and after a remote mutation may have succeeded.
4. **One last-synced ref and a generic retry loop are too weak for concurrent publication.** V5 proves success when the remote still points at the attempted SHA. The target may since have advanced and still contain that SHA, or it may have been rewritten or deleted. V6 tests only one unpublished commit. A single checkpoint cannot distinguish observed remote progress, confirmed publication to a fork versus upstream, and which local commits are safe to transplant. A normal push can also recreate a branch deleted before the push advertises refs. **Correction:** persist the repository identity, exact ref, attempted SHA, and expected remote SHA per operation. Reconcile ancestry as well as equality. On divergence, deletion, or unverified access, preserve local commits, refresh, and return to review with a bounded retry. Record observed remote tips separately from confirmed publication. For rewritten history, offer a backup and a reviewed transplant of demonstrably unpublished commits. Use a new branch or an external recovery path when provenance is ambiguous.
5. **The draft leaves executable project behavior outside its trust model.** `latexmk -norc` disables automatic rc-file loading. Disabling shell escape reduces executable behavior. Neither setting establishes filesystem isolation for a TeX build. Git also supports local hooks, external filters, helpers, and other configurable programs, which matters especially when Pendulum opens an existing clone. **Correction:** disable automatic untrusted builds until they run in a process with bounded filesystem access, resources, and network access. Make repository trust explicit for invoking local Git integrations. Validate the effective push URL, constrain the Pendulum helper to the authorized HTTPS host and operation, and keep tokens out of command arguments, logs, URLs, and child processes that do not need them. Make submodule initialization a separate action with URL and transport checks.

### Medium (abridged)
6. **Authorization needs a decision table that includes the credential each operation uses.**
   - Org repos are created through `/orgs/{org}/repos`, which depends on membership and the org's creation policy.
   - `GET /user` identifies the API account, not the SSH or credential-manager account.
   - **Correction:** add rows for org creation, approved and unapproved orgs, private-fork eligibility, and API/transport account mismatch. Distinguish missing scope, SSO, approval, rate limits and ambiguous 404s. For a GitHub App, distinguish installation-limited writes and admin installs with limited permissions.
7. **PR and fork retries need a durable workflow.**
   - Listing PRs defaults to `open` only.
   - Forks are created asynchronously.
   - **Correction:** make publish, fork-ready and PR-created separate persisted phases. Match forks by identity and parent. Reconcile PRs by exact head repo, head branch and base with `state=all`, and store the PR number. Show merged and closed outcomes, bound polling, and honor rate limits.
8. **The resolver and project lock need precise invariants.**
   - Conflicts and paths are many-to-many.
   - A heartbeat lock can't stop external Git, and an old lock isn't proof that deleting it is safe.
   - **Correction:** group conflicts logically and resolve stages explicitly. Validate the staged diff. Before committing, check for unmerged entries and operation state; markers are only an extra check. Check case-insensitive collisions and use safe names for binary copies. Re-check HEAD, the index and files before every change. Keep the resolver accessible, with a durable way back to unresolved work.
9. **Existing repos need defined behavior for deferred features and host limits.**
   - Unspecified today: LFS pointer builds, unpublished LFS objects, submodule init fetching, sparse, shallow and partial clones, and worktrees.
   - An exclude doesn't untrack a PDF that is already tracked.
   - A size guard limited to the selection misses large blobs in earlier outgoing commits.
   - **Correction:** define safe operations and handoffs per feature. Keep build output outside tracked paths. Check the whole outgoing range. Distinguish hard limits from guidance.
10. **P0 can ship without the workflows the MVP depends on** (permission-aware publishing, branch switching, external changes). **Correction:** put them on the release path, give each story observable ACs, and map each scenario to a fixture, injected failure, expected state and message.

### Low (abridged)
11. Free-tier wording and sync status need precision.
    - The docs confirm rulesets for public Free repos.
    - LFS on Free is 10 GiB storage and 10 GiB bandwidth.
    - The $12 is a metered allowance.
    - Distribution, updates and secret rotation are operating work.
    - Status should distinguish local commit, published to fork, PR awaiting checks, and last-checked time.
    - Voluntary PR review works on private Free repos.

## Missing verification (abridged)
The reviewer re-ran v1–v3, which reproduced. W6 was skipped because it needs a token. The v2 HTTPS probe couldn't resolve. W4's exit code measured the pipeline instead of `git switch`. W3 doesn't test a kill during a write. Needed before release:
- **Auth:** live loopback exchange, refresh rotation and revocation, org restrictions on transport, SSO, account mismatch, keychains.
- **Publishing:** approved and denied writes, branch-creation rules, signed commits, checks, fork readiness and revocation, lost responses for repo, fork and PR creation, PR reconciliation after close or merge.
- **Git and recovery:** minimum Git version, partial staging, resolver edits then cancel, external mutation between review and execution, kills at each phase, remote advance, deletion or rewrite after review and after a lost response.
- **Desktop:** nested builds, untrusted builds, symlinks, case collisions, the watcher, accessibility, LFS and submodule repos.
- **Limits:** real rate-limit responses, old large blobs, peak disk use.

## AC assessment (of the draft)
| AC | Rating |
|---|---|
| AC1 | Partially |
| AC2 | Partially |
| AC3 | Partially |
| AC4 | Partially |
| AC5 | Partially |
| AC6 | Partially |
| AC7 | Partially |
| AC8 | Partially |
| AC9 | Met |
| AC10 | Partially |

---

## REVIEW (7/7, part B): Opus validation, corrections and disposition
Each finding was validated against primary docs or a disposable Git test. Agreement between agents was not counted as evidence. Post-review checks used script v4 (X1–X8) and a fresh doc fetch.

### Authentication check: ACCEPTED
- My own docs reading matches the reviewer's:
  - `client_secret` is Required in the web-flow exchange even with PKCE.
  - Native apps are public clients that "will have to ship the client secret".
  - GitHub cautions against device flow (phishing).
  - Loopback redirects to `127.0.0.1` accept any port.
- **Correction:**
  - Browser sign-in with PKCE and a single-use `127.0.0.1` listener; device flow disabled.
  - Validate `state` and use the same redirect URI.
  - Rotate the secret with releases.
  - Start with `public_repo` and upgrade to `repo` only when a private repo is involved.
  - If owner policy forbids shipping the secret, the fallback is a confidential exchange service (cost) or accepted device-flow risk (owner decision #2).

### High findings
- **H1. Project-scoped commit, repo-wide push: ACCEPTED.**
  - Correction: separate Commit selected changes, Get updates and Publish. Publish shows a repo-wide preview of outgoing commits, paths and blobs, then pushes the pinned SHA with an explicit refspec.
  - Validated: X3 detected a 3 MB blob that was added and later deleted inside unpublished commits.
- **H2. PRs don't bypass every rule; fork consent: ACCEPTED.**
  - My fetch confirmed: "unsigned commits on the head branch can block a squash merge". The workflow-secrets warning on maintainer edits is confirmed.
  - Correction: rules are checked on both the base and the proposed head; required signatures are external or later; fork creation needs confirmation; maintainer edits are off by default; writers keep their route when forking is disabled.
- **H3. Snapshot can't guarantee exact restore: ACCEPTED.**
  - X1 now stores two trees (index and working tree, including untracked files) in an app-data store outside the repo, so nothing sits under `refs/` in the working repo. After a hard reset and clean, it restored status, the staged diff and the unstaged diff exactly.
  - Ignored files aren't captured, by design. Cancellation is now defined for each phase, and resolver edits are saved before any abort.
- **H4. One last-synced ref is too weak: ACCEPTED.**
  - Correction: a per-operation journal plus a compare-and-swap push (`--force-with-lease=<ref>:<expected>`, accepted only as a fast-forward).
  - X2: the push was rejected as "stale info" both when the remote advanced and when the branch was deleted. A plain push silently re-created a deleted branch, which is why the plain push was replaced.
  - Reconciliation uses equality plus ancestry. Rewritten-history recovery transplants only provably unpublished commits, after review.
- **H5. Trust model gaps: ACCEPTED.**
  - X6: a repo-local `core.fsmonitor` executed during a plain `git status`, and `-c core.fsmonitor=false` prevented it.
  - X4: the helper sees `protocol` and `host` and can refuse any host other than github.com.
  - Correction: a trust prompt for folders Pendulum didn't create, per-invocation overrides of command-executing config until trusted, no automatic builds until trusted or sandboxed (the sandbox is handed to the stack spike), and submodule init as a separate action.

### Medium findings
- **M6 Authorization decision table: ACCEPTED.**
  - Added S1b, org repo creation via `POST /orgs/{org}/repos`. Docs confirm membership is required and that `repo` is needed for private repos.
  - Added S17, API vs transport account mismatch, plus finer-grained error diagnostics.
  - The SSH identity probe is unverified.
- **M7 Durable PR and fork workflow: ACCEPTED.**
  - Docs confirm that listing PRs defaults to `state=open` and that forks are created "asynchronously".
  - Correction: persisted phases, `state=all`, exact head and base matching, and the PR number stored once known.
- **M8 Resolver and lock invariants: ACCEPTED.**
  - X8: unmerged index entries were present while `diff --check` reported no markers, so the commit guard now checks the index.
  - X5: on macOS, a case-only collision left two index entries and one file on disk. Pendulum now blocks this before merging.
  - Stale-lock handling is conservative, and external clients are handled by re-checking before each change.
- **M9 Deferred features in existing repos: ACCEPTED.**
  - The capability matrix now states per-feature behavior and handoffs for LFS, submodules, sparse, shallow and partial clones, and worktrees.
  - Build output moves to an app-data cache outside the repo.
  - The size check now covers the whole outgoing object range (X3).
- **M10 P0 missing workflows: ACCEPTED.**
  - Permission-aware routes, branch switching and external-change handling are now P0. Every P0 story has observable ACs, and the verification matrix maps scenario → fixture → failure → expected result.

### Low finding
- **L11: PARTIALLY ACCEPTED.**
  - Accepted: the Actions allowance wording, operating work, finer status states, and voluntary PR review on private Free repos.
  - No change needed for LFS: the draft already said 10 GiB storage plus 10 GiB bandwidth.
  - **UNRESOLVED:** rulesets on Free public repos. Two fetches of about-rulesets show only "GitHub Team and GitHub Enterprise plans" wording, while the reviewer cites the docs as confirming availability. This has no design impact: Pendulum checks rules and reacts to rejections the same way on every plan.

### Reviewer process notes
- W4 exit code: ACCEPTED. Re-measured in X7, where `git switch` returned exit 1 and the dirty edit survived.
- W3 doesn't kill the process mid-write: ACCEPTED as a limitation. It is now a P0-5 AC and a verification-matrix row.

### Rejected
None. Every finding was supported by docs or by a test.

### Still unverified
These require live GitHub writes or other platforms. They are now explicit ACs in P0-2, P0-5, P0-6 and P0-7:
- live OAuth loopback exchange;
- whether org restrictions apply to Git transport;
- SSO;
- keychains on Windows and Linux;
- lease pushes against GitHub, including protected and signed-commit branches;
- fork, PR and repo creation with lost responses;
- GH013 and GH007 messages;
- kill-mid-write tests;
- rate-limit responses.

### AC status
All ten ACs are checked. The reviewer's Partially ratings applied to the pre-review draft. Each stated gap now has a specification correction in comments 1–6 of the final findings, backed by docs or tests. Items that can only be verified against live GitHub, other OSes or real implementation have become follow-up ACs and verification-matrix rows, which is the deliverable AC10 asks for.

No second review was run, to respect the single-retry instruction and the reviewer's usage allowance. The owner can request a fresh re-check.

---

## SOURCES (7/7, part C), fetched 2026-11-24
**GitHub: authentication**
- https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/authorizing-oauth-apps
- https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/best-practices-for-creating-an-oauth-app
- https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/scopes-for-oauth-apps
- https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/generating-a-user-access-token-for-a-github-app
- https://docs.github.com/en/apps/creating-github-apps/authenticating-with-a-github-app/refreshing-user-access-tokens
- https://docs.github.com/en/apps/oauth-apps/building-oauth-apps/differences-between-github-apps-and-oauth-apps
- https://docs.github.com/en/authentication/keeping-your-account-and-data-secure/token-expiration-and-revocation
- https://www.rfc-editor.org/rfc/rfc8252.html#section-8.3

**GitHub: access, organizations, forks**
- https://docs.github.com/en/account-and-profile/setting-up-and-managing-your-personal-account-on-github/managing-personal-account-settings/permission-levels-for-a-personal-account-repository
- https://docs.github.com/en/organizations/managing-user-access-to-your-organizations-repositories/managing-repository-roles/repository-roles-for-an-organization
- https://docs.github.com/en/organizations/managing-oauth-access-to-your-organizations-data/about-oauth-app-access-restrictions
- https://docs.github.com/en/enterprise-cloud@latest/authentication/authenticating-with-saml-single-sign-on/about-authentication-with-saml-single-sign-on
- https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/working-with-forks/about-permissions-and-visibility-of-forks
- https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/working-with-forks/allowing-changes-to-a-pull-request-branch-created-from-a-fork
- https://docs.github.com/en/pull-requests/collaborating-with-pull-requests/working-with-forks/syncing-a-fork

**GitHub: repository lifecycle**
- https://docs.github.com/en/repositories/creating-and-managing-repositories/renaming-a-repository
- https://docs.github.com/en/repositories/creating-and-managing-repositories/transferring-a-repository
- https://docs.github.com/en/repositories/creating-and-managing-repositories/deleting-a-repository
- https://docs.github.com/en/repositories/creating-and-managing-repositories/restoring-a-deleted-repository
- https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-branches-in-your-repository/renaming-a-branch
- https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/configuring-pull-request-merges/managing-the-automatic-deletion-of-branches

**GitHub: branch rules**
- https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-protected-branches/about-protected-branches
- https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/about-rulesets
- https://docs.github.com/en/repositories/configuring-branches-and-merges-in-your-repository/managing-rulesets/troubleshooting-rules

**GitHub: REST API**
- https://docs.github.com/en/rest/repos/rules
- https://docs.github.com/en/rest/branches/branch-protection
- https://docs.github.com/en/rest/branches/branches#merge-upstream
- https://docs.github.com/en/rest/repos/repos
- https://docs.github.com/en/rest/repos/forks#create-a-fork
- https://docs.github.com/en/rest/pulls/pulls
- https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api
- https://docs.github.com/en/rest/using-the-rest-api/best-practices-for-using-the-rest-api

**GitHub: limits and billing**
- https://docs.github.com/en/repositories/working-with-files/managing-large-files/about-large-files-on-github
- https://docs.github.com/en/repositories/creating-and-managing-repositories/repository-limits
- https://docs.github.com/en/billing/concepts/product-billing/git-lfs
- https://docs.github.com/en/billing/concepts/product-billing/github-actions
- https://docs.github.com/en/get-started/learning-about-github/githubs-plans

**GitHub Desktop (reference for comparable UX)**
- https://docs.github.com/en/desktop/making-changes-in-a-branch/managing-branches-in-github-desktop
- https://docs.github.com/en/desktop/making-changes-in-a-branch/stashing-changes-in-github-desktop
- https://docs.github.com/en/desktop/adding-and-cloning-repositories/cloning-and-forking-repositories-from-github-desktop
- https://docs.github.com/en/desktop/working-with-your-remote-repository-on-github-or-github-enterprise/syncing-your-branch-in-github-desktop
- https://docs.github.com/en/desktop/managing-commits/reverting-a-commit-in-github-desktop
- https://docs.github.com/en/desktop/managing-commits/undoing-a-commit-in-github-desktop
- https://docs.github.com/en/desktop/installing-and-authenticating-to-github-desktop/authenticating-to-github-in-github-desktop

**GitHub: credentials and remotes**
- https://docs.github.com/en/get-started/git-basics/caching-your-github-credentials-in-git
- https://docs.github.com/en/get-started/git-basics/about-remote-repositories

**Git**
- https://git-scm.com/docs/git-merge
- https://git-scm.com/docs/git-merge-tree
- https://git-scm.com/docs/merge-strategies
- https://git-scm.com/docs/git-merge-file
- https://git-scm.com/docs/git-push
- https://git-scm.com/docs/git-stash
- https://git-scm.com/docs/gitcredentials
- https://git-scm.com/docs/git-config

**Other**
- https://isomorphic-git.org/docs/en/clone
- latexmk manual, via the stack spike: https://tug.ctan.org/support/latexmk/latexmk.pdf

**Disposable validation scripts**
- `v1.sh` to `v4.sh`, with logs `run1.log` to `run4.log`. They exist only in the session scratchpad and were not committed. No product code was written and no PR was opened.

---

## ADDENDUM (after review): untrusted builds can read host files
This replaces the build-trust wording in 1/7 and P0-3 in 6/7.

The desktop-stack spike (https://trello.com/c/neymCTHk) measured this on TeX Live 2026 with harmless test files:
- **Reads are not contained.** TeX can't restrict reading files on the host. Even with `openin_any=p`, `\input` of an absolute path or a `../` path pulled that file into the PDF. TeX Live's texmf.cnf says `openin_any` no longer has any effect as of 2026.
- **Writes stay contained** under the default `openout_any=p`.
- **The OS sandbox closed the gap.** A macOS sandbox-exec profile blocked the read while a normal build still worked.

This confirms reviewer finding H5, which this card had already accepted. I did not reproduce the measurement myself.

**Correction**
- Projects cloned or opened from other people compile only inside the OS sandbox. That applies to manual builds too, not only automatic ones.
- "Trust this project's build settings" now covers only `.latexmkrc`/rc files and shell escape. It does not turn the sandbox off.
- The reason: without a sandbox, someone else's repo can copy files you can read into its PDF, and you might then publish that PDF.

**Updated P0-3 AC:** compiling an untrusted project can't read files outside the project and the TeX distribution, tested with an out-of-project `\input` probe. The sandbox itself is built in the stack spike's compile story (its P0-3).

The other ACs are unaffected.

---

