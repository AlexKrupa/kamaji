# kamaji requirements

Each item is a behavior that the user asked for. An item with the `(spec)` marker comes only from a
design spec that the user approved.

## W1 Daemon process

- W1.1 One `kamaji` daemon checks each repo one time in each forge round and sends each event to the
  session that watches it or to the hub.
- W1.2 The `hub`, `mine`, `theirs`, and `bot` watches all use the daemon.
- W1.3 One binary contains the daemon, the forge checks, and the client.
- W1.4 The daemon is a program in Rust with Tokio.
- W1.5 The daemon fetches and processes data in parallel.
- W1.6 The daemon and its clients are separate, and the clients talk to the daemon through `kamaji`
  CLI commands.
- W1.7 Client commands talk to the daemon over a Unix socket, and the daemon pushes events to a
  waiting client.
- W1.8 The daemon is the only writer of the state files: it creates its own state folder and log,
  the client writes nothing, and `kamaji check` is read-only.
- W1.9 If no daemon runs, a client that needs it starts it, and the user never starts the daemon by
  hand.
- W1.10 (spec) If no daemon answers on the socket, the client removes the old socket file and starts
  the daemon.
- W1.11 `kamaji wait` of a session with no watch connects to a running daemon but does not start a
  daemon. A `--dir` in a managed repo starts the daemon (W30.1), and so does a session with a work
  outside git (W33.6).
- W1.12 (spec) Only one daemon runs on each machine, and a start lock stops a second daemon.
- W1.13 (spec) The daemon runs apart from the session that started it, and a stop of that session or
  a Claude Code `TaskStop` does not stop the daemon.
- W1.14 (spec) The daemon needs no installed launchd service or other system service.
- W1.15 (spec) The daemon keeps the environment of the client that starts it, and tests and evals
  can put a fake `glab` on `PATH`.
- W1.16 The inside of the daemon and the client has no Claude Code names or knowledge, a session is
  any agent conversation that has an ID, and only the plugin, or a narrow part at the program
  boundary, knows Claude Code. For example, only that part knows the variable of the session ID.
- W1.17 `kamaji` makes herdr calls only through one explicit interface for agents and panes, and no
  other daemon code calls herdr.
- W1.18 The daemon reacts to events from any data source, and a new source such as Jira needs no new
  architecture.
- W1.19 The macOS code is in a platform layer apart from the core logic.
- W1.20 (spec) Only macOS on Apple Silicon must work.
- W1.21 With no watch, no `follow` client, no attached integration (W11.35), no live session with a
  managed worktree (W30.1), and no waiting `submit-after-turn` request (W11.21) for 10 minutes, the
  daemon stops, and the next client starts it again.

## W2 Managed repos and worktrees

- W2.1 A client request from a folder in a git repo adds the repo to the managed set, and the daemon
  needs no manual list of repos.
- W2.2 (spec) A client request from a folder outside a git repo adds no repo.
- W2.3 (spec) A `follow` client adds no repo and uses the state folder in `XDG_STATE_HOME`.
- W2.4 The daemon manages a repo until the repo folder is gone.
- W2.5 The daemon is the state server of each repo and its worktrees, and clients read the parts of
  the state that they need.
- W2.6 All daemon behavior applies to all worktrees and sessions, also to those with no live watch.
- W2.7 (spec) The daemon finds all worktrees of each managed repo.
- W2.8 The stack of a worktree is the full git-spice tree of its current branch, then the trees of
  the open branches of its works that are not checked out in another worktree. A tree is the lowest
  branch above the trunk and all branches above it, also the other branches of a fork. A branch is
  open while it exists, has no ended PR, and is not a merged branch (W19.33). A tree with no branch
  in a work of the worktree is not in the stack.
- W2.9 A stack is 2 or more own branches above the trunk, all in one worktree.
- W2.10 The daemon reads the stack from the worktree itself, and it also finds stacks made by hand
  and stacks with no watch or PR. On trunk or a detached HEAD, the stack is only the trees of the
  open work branches. A `hub` worktree has only the tree of its current branch.
- W2.11 The daemon finds the PRs of a worktree from the stack branches with a submitted PR, and it
  adds the PR of a branch after its submit.
- W2.12 Each branch of the user's own work is tracked with git-spice, also a single branch with no
  stack.
- W2.13 The review and bot agents that the daemon starts do not track their branch with git-spice,
  and `/work` can track the branch of a different person. When a `theirs` watch becomes `mine` on
  `assigned` (W29.4), the branch starts to track.
- W2.14 For a worktree on the branch of another person, the skill gives the PR number, and with no
  number the daemon finds the PR on the forge by the branch name, read-only.
- W2.15 The daemon keeps the link of a worktree and its PR after the agent ends.
- W2.16 The daemon reads a small git key of each worktree every 5 s, and it reads the stack and runs
  the conflict test only when the key changes.
- W2.17 (spec) The daemon never runs `git status` or another full read of a checkout on each tick.
- W2.18 While a managed repo has a watch, the daemon fetches trunk of the repo on a timer. It tests
  each worktree that is not on trunk for a conflict with it, also a branch with no PR.
- W2.19 (spec) The daemon fetches trunk one time for each repo, for all worktrees of the repo.
- W2.20 (spec) The conflict test merges each top branch of the stack with `origin/<trunk>`. One
  merge test covers all branches below the top branch, and a fork has one test for each side. A
  conflict shows the names of the conflicting files.
- W2.21 The conflict test ignores the branches of merged PRs, in git-spice stacks and in branches
  whose PR comes from the PR lookup.
- W2.22 In a partly merged stack, the conflict test checks only the commits above the highest merged
  branch.
- W2.23 The daemon fast-forwards the main worktree after each fetch, with no agent step.
- W2.24 The daemon skips the fast-forward while the main worktree is on a different branch, has
  changes in tracked files, or cannot fast-forward.
- W2.25 (spec) The fetch continues while the fast-forward is skipped, and the daemon tries the
  fast-forward again in each forge round.
- W2.26 The daemon tests the open works of the user in different worktrees of a repo against each
  other for conflicts, and tells the agents of both works (W32.17). It compares only commits.
- W2.27 (spec) If a PR is in the stacks of several worktrees, only one worktree gets its events: the
  one whose checked-out branch is the branch of the PR, or is below or above it. With no such
  worktree or with several, a live author watch decides.

## W3 Forge rounds and forge access

- W3.1 The daemon checks the forge for the open PRs of each worktree, with or without an agent watch.
- W3.2 The daemon stops the forge checks of a worktree when all its PRs are merged or closed.
- W3.3 While a managed repo has a hub agent, the daemon checks the project target of the repo, the
  hub check. A repo with no hub agent has no hub check and sends no notification from it.
- W3.4 While a managed repo has a hub agent, the hub check finds the open PRs of the user, and the
  daemon checks an own PR that has no managed worktree.
- W3.5 The daemon fetches a PR that two watches or two sources name only one time in each forge
  round.
- W3.6 The interval of a managed repo with a live agent is 120 s after a forge round with activity.
  The interval of a managed repo with no live agent is 15 minutes.
- W3.7 (spec) The fetch of trunk uses the same intervals as the check of the project target.
- W3.8 (spec) After each quiet round, the interval doubles, up to the cap. A quiet round has no
  event and no move of trunk. A forge round with a failed check keeps the interval.
- W3.9 The cap of a repo is the smallest `--max-interval` of its live agents, in minutes. The
  default cap is 2 minutes. With a cap of 120 s or less, the interval is the cap and does not
  double. A running watch keeps its stored cap.
- W3.10 A `wait` of a session sets the interval of its repos back to 120 s. The next forge round
  starts 120 s after the last forge round. A poke also sets the interval back to 120 s, and a poke
  during a forge round starts one more forge round after it. Each forge round checks all
  targets of the repo.
- W3.11 The daemon calls a forge only through child processes of its CLI: `glab api` for GitLab, and
  `gh api` and `gh event listen` for GitHub. It uses the login of the CLI, and the tests can use a
  fake CLI.
- W3.12 (spec) At most 8 calls of each CLI run at the same time for the daemon, and a cancelled call does
  not continue to run. The streams of W31.8 do not count.
- W3.13 The GitLab access works with a fine-grained token that has Read permission for User, Todo,
  Event, Project, Merge Request, Work Item, Pipeline, and Label, with no `read_api`.
- W3.14 The error text of a 401 or 403 error on PR notes contains the Work Item permission.
- W3.15 The check reads more than the oldest 100 discussions of a PR, and it sees new comments also
  on a PR with many system notes.
- W3.16 The forges are GitLab and GitHub (`github.com`). GitHub Enterprise is not supported. After a
  transfer of a GitHub repo to another owner, kamaji finds the PRs of a branch also with the old
  owner in the git remote.
- W3.17 Each forge is behind one interface. Only its own code has its words, queries, and caches.
- W3.18 On GitLab, a forge round with at least one target makes one summary fetch for the repo: one
  `glab api graphql` call for each 50 watched PRs. It gives the PR summary of each watched PR and,
  with a hub target, the open-PR list for the hub check. Each call stays under the complexity limit
  of 250. A round with no target makes no summary fetch. There is no `[forge]` key and no REST mode.
- W3.19 The PR detail is the REST PR, the discussions, the PR emoji, and the note emoji. The check
  reuses the PR detail from the detail cache when the `updatedAt` and the `userNotesCount` of the PR
  summary are the same as in the cache file and the round is not a full round. Else it makes the
  REST calls and writes the file. The daemon deletes the file of a PR that is in no target of the
  round.
- W3.20 A full round fetches the PR detail of every PR. The first round after a daemon start or
  after a failed summary fetch is a full round, then every 5th round.
- W3.21 A failed summary fetch fails each check of the round with its error. A network error takes
  the network path. The next round tries again.
- W3.22 On GitLab, the hub check reads todos, MRs, notes, and note emoji with the GraphQL queries
  `HubTodos`, `HubMrs`, `HubNotes`, and `HubEmoji`. Each query stays under the complexity limit of 250: at most
  100 MRs for `HubMrs` and `HubNotes`, and at most 30 notes for `HubEmoji`.
- W3.23 If an MR has `userNotesCount > 0` and the notes call gives no notes, the hub check goes on
  with no notes for that MR and writes one `notice` event:
  `GraphQL gives no notes on !<iid>. The token needs the Work Item Read permission.` The MR keeps
  its saved state, and the next check fetches its notes again.
- W3.24 (spec) The host of the remote (`origin`, else the first remote) gives the forge of each repo,
  with an SSH alias resolved. `github.com` and `ssh.github.com` are GitHub. Another host with
  `github` in its name, in any case, and a remote with no host have no supported forge. Each other
  host is GitLab. One daemon serves repos of both forges.
- W3.25 (spec) For a repo with no supported forge, the daemon uses only git and makes no forge
  call. The fetch, the fast-forward, and the conflict test go on, and a hub watch stays live and
  gets their events. Each start of the managed loop logs `no supported forge (<reason>): git only`.
  The reason is the host or `no remote host`. A changed remote URL counts from the next forge round.
- W3.26 (spec) In a repo with no supported forge, `kamaji watch` for a `mine`, `theirs`, or `bot`
  watch exits 1 with `kamaji: no supported forge for <repo> (<reason>)`. In a GitHub repo with no
  `gh` on `PATH`, it exits 1 with `kamaji: gh is not installed, and <repo> needs it`.
- W3.27 (spec) On GitHub, the CI of a commit is one result of its newest Actions run for each
  workflow and event, the check runs of other apps, and the commit statuses. Runs of
  `workflow_dispatch` and `schedule` do not count. A canceled run does not count if the commit has a
  newer run of the same workflow for another event. The first state that a unit has gives the
  result: running, failed, held, canceled. Else it is passed, or skipped if all units are skipped. An
  allowed failure does not count. A run that a timeout or a runner failure canceled counts as failed.
  More CI of the same head with the same result gives no second `ci` event, and the item of a failed
  CI stays while it runs.
- W3.28 (spec) If less than 20 % of the GraphQL points of the hour are left, each GitHub repo uses an
  interval of 15 minutes until the reset. After a refused call, the next round comes at the reset.
  The refusal does not end a watch and does not count as an error. A secondary limit with no reset
  time counts as one minute, also if its HTTP status is 200.
- W3.29 (spec) A GitHub query that needs too long runs again with half of its PRs.
- W3.30 (spec) The check reuses the detail of a GitHub PR while `updatedAt`, the count of comments,
  the count of reviews, and the resolved threads stay the same and the round is not a full round.
- W3.31 (spec) On GitHub, the hub makes the to-dos from the open PRs of other people. A review
  request of the user, or of a team of the user, ends when it is gone. An assignment ends when the
  user comments, reviews, or reacts later, or is not an assignee any more. A mention of the last 14
  days in the description, a comment, or a review ends when the user comments, reviews, or reacts
  later. A PR has at most one to-do for its mentions. A mention of a team, a part of a longer name,
  an email address, and a name in code or in an HTML comment give none.
- W3.32 (spec) A git-spice change gives a PR only if its URL is in the project of the repo, and for a
  GitLab host other than `gitlab.com`, the project path in the URL can also end with `/<project>`.
- W3.33 (spec) On GitHub, the trunk CI of the hub is of the newest 20 commits. The CI of a commit has
  only the runs of its push to trunk, the checks of other apps, and the commit statuses. A commit
  that came with a merge has no trunk CI. Each run of `schedule` and `workflow_dispatch` on trunk is
  a CI run of its own, of the newest 50 of each. Runs of other events do not count. `previous` of a
  `trunk-failed` event is the status of the trunk CI before it, of a commit or of a run, as on GitLab.
- W3.34 (spec) In a full round, the hub check does not fetch the detail of a GitHub PR that ended and
  did not change.

## W4 Errors, sleep, and network

- W4.1 The daemon recovers from network errors by itself, and a network error does not stop a watch.
- W4.2 A retriable GitLab server error, for example `graphql: Internal server error`, does not stop
  the watch.
- W4.3 A GitLab token failure ends the affected watches at once.
- W4.4 (spec) Errors that need the user, for example a missing token permission, a forge CLI with no
  login, a wrong repo, or a project that is gone, end the affected watches.
- W4.5 (spec) A permanent forge error, or 5 other errors in a row, ends the watch of the key, and
  the next `wait` of the session gets the error.
- W4.6 (spec) An error ends only the affected watches, and the daemon continues.
- W4.7 (spec) A network error does not count as one of the errors in a row.
- W4.8 The daemon does no checks while the Mac sleeps, and a screen lock does not pause the checks.
- W4.9 Idle sleep pauses the checks the same as a lid close, and the caffeinate plugin does not keep
  the Mac awake for a watch.
- W4.10 (spec) Short maintenance wakes during sleep count as sleep.
- W4.11 After the computer wakes, the watches continue with no user step.
- W4.12 (spec) After a wake, the daemon waits for the network, checks at once, puts the events of
  the sleep into one delivery, and then uses the normal interval again.
- W4.13 During a network outage while the Mac is awake, the daemon waits with no limit and sends no
  report and no notification.
- W4.14 (spec) The sleep and network rules apply to all forge checks: the PR watches, the hub check,
  the fetch, and the job retry. The network test also tries the real host of an SSH
  alias.
- W4.15 A watch has no deadline.
- W4.16 An error while the forge host is unreachable is a network error, also with no network text,
  for example a failed auth check. It ends no watch.
- W4.17 A failed auth check while the host answers is not a permanent error: it ends a watch only
  after 5 errors in a row, and the error text has the text of glab.
- W4.18 The checks of one forge round of a repo share one successful auth check.

## W5 Events

- W5.1 The daemon makes one event set for each PR, with no code path for each skill.
- W5.2 A PR watch reports CI results, comments, reactions, approvals, unapprovals, mergeable changes,
  merges, and closes.
- W5.3 (spec) Each event is one JSON line with `kind`, `number`, `title`, `url`, `actor`, `detail`,
  and `branch`, and a comment or reaction on a diff line also has `path` and `line`.
- W5.4 (spec) Each event line has a `key` and a `role` field, and a session with two watches can
  tell the events apart.
- W5.5 A reaction event has the emoji and the user who reacted, on the PR, on a comment, or on a
  thread message.
- W5.6 A `mergeable` event comes when the PR becomes mergeable, after the checks pass and enough
  reviewers approve. A PR that only open threads block is mergeable too.
- W5.7 The `mergeable` event gives the number of open threads. When open threads block the merge, it
  tells to resolve them first.
- W5.8 (spec) A `conflict` or `mergeable` event comes only when the `conflicts` or `mergeable` field
  of the PR changes to true. If `DISCUSSIONS_NOT_RESOLVED` is the only failed check in
  `mergeabilityChecks`, the `mergeable` field counts as true.
- W5.9 `need_rebase` is not an event, and only a merge conflict is an event.
- W5.10 The watch reports changes to the PR title, description, and labels, except changes that the
  user made.
- W5.11 A `pushed` event comes for each new push to a watched PR.
- W5.12 (spec) The `pushed` event has `old_base`, `old_head`, `new_base`, and `new_head` from the
  GitLab MR versions, or from the base and head commits of the GitHub PR.
- W5.13 The daemon fetches the new commits of a PR before it sends the `pushed` event, and the agent
  can review only the interdiff.
- W5.14 (spec) The fetch of a push gets `refs/merge-requests/<number>/head` (GitLab) or
  `refs/pull/<number>/head` (GitHub) from `origin`, also for a fork PR, and it changes no local ref
  and no `FETCH_HEAD`.
- W5.15 (spec) A failed PR fetch does not stop the event, the daemon logs
  `fetch of PR <number>: <error>`, and the failure does not count as one of the 5 errors of the
  check.
- W5.16 (spec) A `pushed` event gets `local: true` when its new head is an ancestor of the local
  source branch.
- W5.17 A `resolved` event comes when a thread that the user started is resolved.
- W5.18 (spec) The `resolved` event has the user who resolved the thread as `actor`, if GitLab gives
  it.
- W5.19 (spec) Each delivery has one `unaddressed` line for each open thread whose last comment is
  not from the user, and these lines alone never wake the agent.
- W5.20 (spec) Each `unaddressed` event has a flag for a thread with a comment of the user.
- W5.21 The hub check reports new PRs, to-do items, comments in PRs of other people where the user
  commented, and failed CI runs of trunk.
- W5.22 The watch does not report a passed CI run of trunk, also not the first pass after a failure.
- W5.23 (spec) The `trunk-failed` event has the field `previous` with the status of the previous
  finished CI run of trunk, or null if there is none. The `ci` and `trunk-failed` events have the CI
  id in `ci`, for `kamaji ci failed-logs`.
- W5.24 (spec) The daemon reports `trunk-failed` one time for each failed CI run of trunk: also
  for two CI runs that finish between two checks, and for a CI run that finishes after a newer CI
  run. A job retry does not report a failed CI run again.
- W5.25 The first check of an open PR of a `mine` watch reports failed CI of the head and a
  merge conflict, and it reports no other change. CI that failed before the watch started wakes
  the agent.
- W5.26 A stacked PR is not mergeable while the PR below it is open. A PR is stacked when its target
  branch is the source branch of another open PR of the watch. A PR into a release branch stays
  mergeable. The `mergeable` event, the `mergeable` status, and the `ready to merge` PR status
  follow this rule.
- W5.27 A `no-ci` event reports an open PR with no usable CI for its head. GitLab shows
  no pipeline of the head, or a manual, skipped, or canceled pipeline of the head while the merge
  status is `ci_must_pass`. A merged results or merge train pipeline is a pipeline of the head.
  GitHub shows one of W5.30.
- W5.28 (spec) A `no-ci` event comes only if the head is the same as at the last check, because the
  forge starts the CI of a push after the push. On GitLab, it comes only once for each head. On
  GitHub, the next one comes only after a head had CI that finished with no missing check, so that a
  push that starts no CI makes no loop.
- W5.29 A `notice` event has a free-text detail from kamaji, not from the forge. It goes to the hub
  only. It has no item: it is one event, and nothing closes it. The router reports it and sends it
  to no route.
- W5.30 (spec) On GitHub, the cause of a `no-ci` event is one of these: the head has no CI and an
  earlier head had CI, a required check is missing at two checks in a row with no CI that runs or
  failed, a CI run waits for approval, or the newest check with the name of a required check is
  canceled. A PR with a conflict gives none. The URL of a CI run that waits is the URL of the event.
- W5.31 (spec) On GitHub, a review with an empty text gives no `comment` event. Only a thread on the
  diff can give `unaddressed` and `resolved`. The approval of a bot counts.
- W5.32 (spec) While GitHub computes the merge status, the last known one stays. `BLOCKED` is
  `changes-requested` if a review requests changes, else `blocked`.

## W6 Watches

- W6.1 `kamaji watch` in a worktree saves a watch of all PRs of the worktree, with no `--pr` list.
- W6.2 A `mine` watch gets `--pr` only for PRs of its worktree, and `--pr` then narrows the events
  to these PRs.
- W6.3 `kamaji watch --session <id>` saves the watch for the session and exits at once, with no
  `--once` and no `--stream` flag.
- W6.4 The watch of the PRs of one worktree, with one branch or many, has the role `mine`.
- W6.5 In the main worktree on a branch that is not trunk, a watch with no `--pr` has the role
  `mine`, not `hub`.
- W6.6 (spec) Each watch has a key from its role and folder, and a hub, `mine`, and `theirs` watch
  in one worktree have separate state and do not replace each other.
- W6.7 A client that runs `kamaji watch` and takes the events of its key is an agent, and a client
  that runs `kamaji follow` and takes nothing is a follower.
- W6.8 (spec) The CLI names are `watch`, `unwatch`, and `follow`.
- W6.9 Each role has a default event list in one daemon table, with the condition and the exceptions
  of each event.
- W6.10 A `mine` watch gets all PR kinds except `resolved`, and it gets `pushed` only without
  `local`.
- W6.11 A `mine` watch gets a `pushed` event for a push that did not come from the agent.
- W6.12 A bot watch gets a `pushed` event when a different person pushes to the branch.
- W6.13 A `theirs` watch gets all PR kinds. A `bot` watch gets all PR kinds except `resolved`. Both
  get `unaddressed` only for threads with a comment of the user.
- W6.14 `kamaji watch --events <kinds>` can only remove kinds from the list of the role.
- W6.15 `--events` with a kind outside the role list exits 1 with an error that contains the role
  and its kinds.
- W6.16 (spec) A client that sends no `events` field gets the full list of the role.
- W6.17 An event that the role allows and the `--events` list of the watch does not is dropped, and
  it does not go to the hub.
- W6.18 The forge has no role, and the daemon applies the role filter right after each check, before
  the inbox, the items, and the hub.
- W6.19 A `theirs` watch puts no threads of other people on the hub view.
- W6.20 Each watch keeps its own forge state, not one shared state for each PR.
- W6.21 (spec) A new watch of a key with saved state first gets the events since the last check.
- W6.22 (spec) The `draft-pr`, `review-pr`, and `bot` watches work with no hub session and continue
  after the hub session closes.
- W6.23 `unwatch` does not remove a live watch of a different session, for example the hub watch.
- W6.24 (spec) `kamaji unwatch --session <id>` removes the watch of the folder.
- W6.25 The cleanup of sessions never removes a watch that a new session just saved.
- W6.26 A watch ends only when all its PRs are merged or closed, an error needs the user, a newer
  session takes it, the user stops it, its worktree is gone, or its session ends. The daemon ends
  the watch of ended PRs itself: the agent runs no unwatch command (W30.6).
- W6.27 When the worktree folder is gone, the daemon ends the watch with the error
  `the worktree is gone: PATH`.
- W6.28 (spec) `kamaji watch` gives the watch its role one time. With `--review`, a worktree with
  the role `bot` or `mine` gives that role, else the role is `theirs`. The roles are `hub`, `mine`,
  `theirs`, and `bot`.
- W6.29 (spec) The watch key comes from `--review` and the PR number, not from the role. With
  `--review`, the key is the review key `<author key>-review-<number>`, for each role. With no
  `--review`, the key is the author key, and the hub has its repo slug. A `bot` or `theirs` watch
  with no PR number is an error. A watch with a review key acts as a review watch (review link,
  review target, `--review` forge check, review view), also with the role `mine`.
- W6.30 (spec) The repo slug is the folder name of the main checkout, of a bare repo with no `.git`
  suffix, or the last part of the name of a submodule, in lowercase ASCII words with `-` between
  them. All linked worktrees of a repo have one slug. kamaji computes it and runs no script of the
  agent setup.

## W7 Sessions and delivery

- W7.1 (spec) `kamaji wait --session <id> --harness-pid <pid>` blocks until the session has events
  or work lines (W32.12), prints them, and exits 0.
- W7.2 (spec) `kamaji wait` exits with no output when the harness process ends or a newer waiter of
  the session replaces it.
- W7.3 The waiter checks only the harness PID, every 3 seconds, and the end of a process above the
  harness process, for example Ghostty, does not stop the watch.
- W7.4 When the daemon closes the socket, for example at a restart, a waiting client connects again
  to the new daemon.
- W7.5 A forge round with no events gives no output and no message in the agent session.
- W7.6 (spec) Events that come while no waiter is connected wait in the inbox and come in one batch
  to the next waiter. A waiter can also connect while the agent works: the agent then gets the lines
  between two tool calls. All lines come this way, with no priority between them. The guides tell the
  agent to finish and commit its current step first, unless a line makes that step wrong.
- W7.7 (spec) While the watch of a key exists, also during a restart, the events of the key go to
  its inbox, not to the hub.
- W7.8 The hub gets the events of a worktree that has no live agent session, but only as pending
  items.
- W7.9 (spec) An event kind with no item kind, for example `approved` or `merged`, does not go to
  the hub, but the notification and the sidebar still show it.
- W7.10 A session that has no connected waiter between turns keeps its watches.
- W7.11 (spec) A session is live while its harness process is alive, and away when the harness
  process is gone, with its watches and inbox kept. A different process that gets the PID later, for
  example after a computer restart, does not keep the session live.
- W7.12 (spec) An away session is back when a waiter with the same session ID comes, also with a new
  harness PID.
- W7.13 (spec) A session that stays away for the grace period ends, its watches end, and the daemon
  removes its session file.
- W7.14 The grace period of an away session is 30 minutes.
- W7.15 After `/clear`, a waiter with a new session ID and the same harness PID takes the watches of
  the old ID, and the watch continues.
- W7.16 When a second session watches a key that has a watch, the newer session takes the watch, and
  the older session gets one `replaced` event.

## W8 Hub and router

- W8.1 When a session watches a PR, the hub does not show the events and pending items of that PR,
  and the user gets no double report.
- W8.2 For a PR of a work session, the hub gets only the review request and the `opened` event.
- W8.3 The hub hides a PR from the watch start of its session on, with no earlier claim. After the
  first check of the watch, the hub view has no row of the PR, also no Agent or Info row.
- W8.4 (spec) When a watch with a review key starts, the pending hub items of its PR move to that
  watch.
- W8.5 While no hub runs, the daemon keeps only pending items for the hub, not events, and a new hub
  gets these items in its first delivery.
- W8.6 The hub shows a pending item of an own worktree with no agent as one row, and it starts no
  agent for it.
- W8.7 `pull-blocked`, `notice`, to-do items, mentions, and items of own worktrees become report
  rows with no agent.
- W8.8 The router runs in the daemon after each hub check, and agents also start between hub turns
  and the hub session does not stall.
- W8.9 With no hub session open, the router starts no agent.
- W8.10 Each new PR goes through one router that takes one action for each PR.
- W8.11 A bump PR that also requests the review of the user gets only the bump agent. The agent has
  the role `bot`.
- W8.12 (spec) If a PR has an `opened` and a `todo` event in one forge round, the PR action applies
  and the router dismisses the other event.
- W8.13 A bot PR is a PR whose author name or id contains one of the substrings of `bots.authors` of
  the config (default: `renovate`, `dependabot`). The match ignores case. The branch name does not
  count. A bot PR that no custom `author` or `branch` route takes is a bump PR.
- W8.14 For a bump PR, the daemon starts a bump agent that runs the skill and args of `routes.bump`
  of the config (default: the `bump` skill on the PR URL), in a new worktree and workspace.
- W8.15 Auto-bump runs for each bump PR, also when the user is not a reviewer.
- W8.16 Auto-bump has no limit, with one workspace for each bump PR.
- W8.17 Bump PRs that are already open when the watch first starts get no agent.
- W8.18 When a newer bump agent of the same dependency starts, the daemon marks the older bump
  agents as stale.
- W8.19 (spec) Two bump branches are of the same dependency when they are equal with no `renovate/`
  or `dependabot/` prefix and no version suffix.
- W8.20 For a review request from a different person, the daemon starts a review agent that runs the
  skill and args of `routes.review` of the config, in a new worktree of the PR source branch.
- W8.21 (spec) Auto-review starts on a `todo` event with the detail `review_requested`. It starts at
  the first hub check after the check that saw the request, and only while the PR is not a draft. If
  users add themselves as reviewers, GitLab creates no to-do item. An open MR that waits for the
  review of the user and has no `review_requested` to-do item gives the same event.
- W8.22 If a review report for the PR exists in the reviews folder (W8.69), the router starts no
  agent, the row shows `Already reviewed: <path>`, and the to-do item stays pending, also after new
  commits.
- W8.23 A new PR that is not a bump and requests no review of the user gets no row, no output, and
  no notification.
- W8.24 (spec) When an agent already works on the branch, the router starts no agent, and the cell
  is `An agent works on the branch` in the Agent section.
- W8.25 When an agent start fails, its stderr text is the cell, the row stays pending, and the hub
  agent gets the event with the error (W28.25).
- W8.26 (spec) If the list of agents fails in the stale check, the report shows no stale rows, and
  the daemon log has the error.
- W8.27 The router starts review and bump agents on the existing branch with no ticket id or
  placeholder id.
- W8.28 (spec) `work-start.sh` in `--branch` mode accepts no ticket id, and the session name is then
  the title or, with no title, the branch name.
- W8.29 The daemon starts review and bump agents through `work-start.sh` with no harness, and the
  start needs no herdr agent pane: it uses the harness of the only integration.
- W8.30 An agent that `kamaji` starts gets the same sandbox setting as an agent that the user
  starts, and `kamaji` does not change it.
- W8.31 The hub starts agents with no prompt and no keys in the hub pane or in worktree agents, and
  nothing mixes with the typing of the user.
- W8.32 When a trunk job fails for a runner reason, the daemon retries it at most 2 times.
- W8.33 (spec) The runner reasons of GitLab are `runner_system_failure`, `stuck_or_timeout_failure`,
  `scheduler_failure`, and `api_failure`, and a job log with no script steps is not a runner
  failure.
- W8.34 (spec) The retry task reads the job status every 30 seconds for at most 1 hour, with no
  count of sleep time and network outages.
- W8.35 (spec) The retry count of each job is in the hub state, and the limit of 2 retries holds
  across a daemon restart. The count is of the CI run and the job name, because each retry on GitHub
  gives new job ids.
- W8.36 A retry that runs during a daemon stop or restart is not dropped silently: the stop waits
  for it and writes a row.
- W8.37 Each retry result is one short row in the Agent section: passed after retry, retried 2 of 2,
  failed 3 times and stopped, or canceled or skipped after retry.
- W8.38 When a job fails for a reason other than the runner, the hub agent does the triage and
  answers the ask of the `debug` route, and the daemon starts a debug agent (see W28).
- W8.39 (spec) A retried job that fails for another reason becomes a `trunk-failed` event with only
  that job, for the hub agent.
- W8.40 The debug agent runs in a new worktree and herdr workspace, the same as `/work`.
- W8.41 One debug workspace covers all causes of one trunk failure incident, and a new failure in
  the same incident uses it again.
- W8.42 (spec) With a debug workspace open, a failure after a failed `previous` CI run is the same
  incident, and after a passed `previous` the hub starts a new debug workspace and marks the old one
  as stale with no close.
- W8.43 The hub gives its triage findings to the debug agent as the note of its answer.
- W8.44 The debug agent fixes the failure, commits, runs `review-me` in auto mode and then
  `draft-pr`, and does not publish.
- W8.45 The hub and the `draft-pr` watch never name the GitLab debug skill, and the agent selects
  that skill by its description.
- W8.46 The router uses no forge or issue tracker data directly, and the forge and the tracker are
  behind interfaces.
- W8.47 (spec) If a fact for a decision cannot be read, for example a missing PR author, the event
  goes to the hub agent as `AskAgent`.
- W8.48 Events that the router handles do not wake the hub agent, and an `AskAgent` event goes to
  the hub inbox and wakes the agent.
- W8.49 (spec) The hub report merges the saved router outcomes with the rows that the agent sends
  for its own events.
- W8.50 (spec) Each router action of a PR logs the result `bump`, `review`, or `none` for the
  notification.
- W8.51 A review request of a draft PR starts no agent, no worktree, and no workspace. The review
  starts at the first check that sees the PR as not a draft.
- W8.52 (spec) While a review request waits, its row shows the cell
  `Review waits: starts at the next check if the PR is not a draft`.
- W8.53 (spec) The wait uses the draft state of the to-do response and makes no extra GitLab call.
- W8.54 (spec) The daemon wakes the agent of a `mine`, `theirs`, or `bot` watch only for the events
  of its role. `mine`: `comment`, `own-comment`, a failed `ci`, `conflict`, `merged`,
  `pushed`, and `no-ci`. `theirs`: `comment`, `own-comment`, `pushed`, `resolved`, and
  `description`. `bot`: the `mine` set and a passed `ci`. `assigned` and `unassigned` wake
  every role except the hub. The hub router decides for the hub.
- W8.55 (spec) The other events are Info rows of the view, and the agent does not see them. A forge
  round with only such events writes the rows of the key and puts nothing in the inbox. The agent
  report of a later forge round shows them too.
- W8.56 (spec) A comment and the `unaddressed` line of its thread are one row: the row wakes the
  agent if one of its events does. A row that wakes is not handled, also if an earlier forge round
  handled it. A row with a waking event in the inbox stays waking.
- W8.57 (spec) The wake set of each role is in core, next to the router.
- W8.58 `/hub` has two modes, `auto` and `manual`. With no argument, the mode is `auto`.
- W8.59 In manual mode, the daemon starts no review, bump, or debug route agent and retries no job.
- W8.60 (spec) In manual mode, a review request is a pending row `Review requested`, also for a bump
  PR.
- W8.61 (spec) In manual mode, a bump PR with no review request and a failed CI run of trunk give no
  row.
- W8.62 The mode comes only from the argument of `/hub`. No per-repo setting keeps it.
- W8.63 (spec) The built-in config defaults of kamaji have no skill names and no prompts: the user
  file gives the skill or the prompt of each route.
- W8.64 (spec) Two TOML files give the config: the user file `~/.config/kamaji/config.toml` and the
  project file `.kamaji.toml` in the main checkout of the repo. Both have the same keys, and a
  project value replaces the user value for each key. Built-in defaults fill the other keys.
- W8.65 (spec) The `args` of a route is a template with the variables `{url}`, `{number}`,
  `{title}`, and `{branch}`. The harness adapter gets the args as one argument.
- W8.66 (spec) An unknown key or an unknown template variable in a config file is an error.
- W8.67 (spec) The daemon reads a config file again after a change of its modification time. With an
  invalid file, the daemon writes the error with the file path to its log and keeps the last valid
  config of the repo. With no valid config of the repo yet, it uses the user file alone. If the user
  file is invalid too, it uses the defaults.
- W8.68 (spec) A built-in route with no `skill` and no `prompt` is off. The router starts no agent
  and asks nothing for it, and its event is a plain notification, as for an event with no route. A
  review request gives the row `Review requested`. A failed trunk job with no custom route is a row
  with no agent. A runner failure still gets its retry.
- W8.69 (spec) The router reads the reviews of PRs from the artifact folder: the files that match
  `pr_file` of a phase in `workflow.theirs`, in the folder of the phase. The config key
  `artifacts.root` has this folder, by default `~/.ai/{repo}`. `{repo}` in the value is the repo
  slug (W6.30), and a leading `~/` is the home folder. The scripts get the folder from
  `kamaji artifacts-root` (W11.17).
- W8.70 (spec) `work-start.sh` gives `kamaji work` the session name with `--name` in each mode, and
  with `--child` the current worktree with `--parent`. The handoff tells a child work that it is a
  child of the work of the previous session, and to read the shared spec first if the summary has its
  path. `--split` gives no parent, and its handoff does not call the work a child. `--child` in the
  main worktree, and `--child` with `--split`, exit 1 before the script creates a branch.
- W8.71 (spec) In stack mode, `/work` lists the open child works of the worktree and asks where to
  start the new work, because stack mode replaces the session that coordinates them. It recommends a
  new worktree. The list also has the children of an ended or replaced work of the worktree. If the
  user picks this worktree, the handoff has the open child works and the path of the shared spec.
- W8.72 (spec) The agent picks the flag of a split. It uses `--child` only in a linked worktree, for
  the parts of one approved design with a shared spec. All other splits get `--split`. A user who
  asks for a child work gets one, also with no shared spec.

## W9 Pending items

- W9.1 The items that wait for the user are called "pending items", and an event with no row is
  "dismissed".
- W9.2 The router uses the name `ReportOnly` for an outcome that is only a report row.
- W9.3 The daemon adds and removes pending items from events and the state of the forge, and the
  agent adds and dismisses items that have no event of the forge.
- W9.4 An item that the agent added stays pending until the agent dismisses it, also after a reply
  or a reaction of the user. The end of its PR removes it by W12.20.
- W9.5 A pending item goes away when the forge shows that its cause is gone, for example after
  CI passes or a thread is resolved.
- W9.6 A comment item stays pending until the user replies after it, the user reacts to the last
  comment, or the thread is resolved.
- W9.7 A new comment from a different user in the thread opens the item again.
- W9.8 At each hub check, the daemon reads the reactions of each pending comment of other users, on
  GitLab with `HubEmoji` GraphQL queries, and removes the item of a comment that the user reacted to.
- W9.9 A hub `todo` item stays pending until GitLab marks the to-do done, or on GitHub until the
  to-do ends (W3.31).
- W9.10 A hub `trunk-failed` item stays pending until a later CI run of trunk passes.
- W9.11 `reaction` and `opened` events never become pending hub items.
- W9.12 (spec) A review request with no agent start is a pending hub item.
- W9.13 A skipped fast-forward is one pending item until a fast-forward succeeds.
- W9.14 Pending items stay after a compaction, a session restart, and a daemon restart.
- W9.15 When a session ends or a watch is removed with pending items, these items go to the hub.
- W9.16 (spec) The pending items of a watch go away with its other results by the cleanup rules, but
  items that go to the hub stay.
- W9.17 (spec) The row number is the id of the row. A pending item keeps it for its life, and an
  Agent or Info row lives one forge round. Thus the id is stable for the life of the row.
- W9.18 (spec) The client adds the row id to each JSON event line, and the agent knows the key of
  each cell. The user never sees the id.
- W9.19 (spec) Each pending item keeps the time of its first event, and a report shows
  `Since <HH:MM>:` for an item from an earlier forge round.
- W9.20 (spec) The session can add its assessment to a pending item through `kamaji report`, and the
  assessment stays until the item goes away.
- W9.21 The report, the notification, and the sidebar use the same forge state, and they never show
  different states of one item.
- W9.22 (spec) A `no-ci` item stays pending while the open PR has no usable CI for its
  head.

## W10 State, restart, and log

- W10.1 The daemon keeps the watches, forge states, pending items with numbers and agent text,
  waiting events, errors of ended watches, and the event log in state files.
- W10.2 (spec) The daemon writes each change to disk at once, and a crash loses no event.
- W10.3 A daemon restart or upgrade loses no event, sends no event two times, and needs no full
  sync.
- W10.4 The daemon keeps the role, `done`, and `stopped` state of each worktree, and a herdr server
  restart does not lose them.
- W10.5 The daemon keys the role, the work kind, the stage, and the phase by worktree path, outside
  git by session, and keeps no herdr workspace IDs.
- W10.6 The daemon keeps only states, and the display picks the glyphs.
- W10.7 When the `kamaji` binary changes, the daemon completes the current forge round, writes its
  state, and starts the new binary in the same process.
- W10.8 An update of the code takes effect by itself, with no manual restart of the daemon or the
  clients, and with no lost state.
- W10.9 (spec) The upgrade keeps the lock and the socket open, and it stops no running watch.
- W10.10 A restart of Ghostty, herdr, or Claude Code does not stop the watches, also with
  `claude-upgrade`.
- W10.11 `kamaji` has no knowledge of `claude-upgrade`.
- W10.12 After any restart, each session that had a watch has the watch again, with no user input
  and no agent turn, except for a watch that a format change cannot keep (W10.13).
- W10.13 An upgrade has no migrations: at a change of the format version, the daemon deletes all
  state, except the watches, the review links, the works of each repo, and the facts of each worktree
  and of each work outside git that the new format can read. The facts are the path, repo, role, works with their last phases, artifacts, ended PRs,
  merged branches, closed branches, end stage, hub session, and waiting work lines, because the daemon cannot compute them again. A fact
  that the new format cannot read does not drop the others. The rounds compute the rest, for example
  the phase of the active work. A first check fetches the PR state again.
- W10.14 After a format change deletes a watch, the next `wait` of its session gets the upgrade
  error of W10.17, and the agent runs `kamaji watch` again.
- W10.15 A change of the client API keeps no old path for old clients, and the skills change to the
  new names.
- W10.16 After a change of the client API, an old watch client gets an error from the daemon, and
  the user starts each old watch again one time.
- W10.17 At a change of the state format version, the new daemon deletes all state at its first
  start, except the state that W10.13 keeps. The next `wait` of each session with a deleted watch
  then gets an error that tells the agent to run `kamaji watch` again.
- W10.18 The event log has one line for each event with the key, repo, PR title, time, and a sound
  class, and any program can read it.
- W10.19 (spec) The event log keeps 7 days of events.
- W10.20 (spec) The daemon removes the forge state of a key that has had no watch for 7 days.
- W10.21 (spec) The daemon log has one line for each forge round, error, start, stop, watch change,
  and handled event, with the time, repo, and key.
- W10.22 At start, the daemon cuts a log of over 10000 lines to its last 5000 lines.
- W10.23 The error texts of the client, the daemon, and the forge checks start with `kamaji: `.
- W10.24 The error text of an ended watch contains its key, except the upgrade error of W10.17.
- W10.25 (spec) The first event line of a row with an agent start of the hub has a `route` field
  with the action and the `notify` value of the route. The other event lines have no `route` field.
  A row with an ask, also after a failed start, has no `route` field. The router decides before the
  daemon writes the event lines.
- W10.26 (spec) A failed agent start, or a start on a branch with an agent, writes a `start-failed`
  line with the title, the route name as the action, the error text, and the PR number. The number
  is null for a start with no PR, for example `debug`.
- W10.27 (spec) An event line has `"agent_waits": true` if the agent that gets the event waits for the
  user (W11.37). Else it has no such field.

## W11 Client commands

- W11.1 The CLI has the subcommands `watch`, `wait`, `unwatch`, `status`, `watches`, `role`, `kind`,
  `work`, `works`, `message`, `after`, `done`, `ticket`, `route`, `report`, `rows`, `artifact`, `context`, `after-command`, `artifacts-root`, `repo-name`, `pr`, `ci`, `job`,
  `submit-after-turn`, `config`, `branch-name`, `follow`, and `attach`.
- W11.2 `kamaji status` prints the daemon PID, the last round time of each repo, one line for each
  scheduled route of a managed repo with its next time or `due`, and one line for each watch with its
  key, role, PRs, `live` or `away`, and inbox line count.
- W11.3 `live` in `kamaji status` and in the sidebar JSON means that the session is not away.
- W11.4 (spec) `kamaji debug state` prints all state as JSON, also the parts in memory only, and
  with no daemon it reads the disk.
- W11.5 (spec) The role skills set the role of their worktree with `kamaji role` at start, and
  `work-start.sh` sets `mine` for new and stack work. `hub` runs
  `kamaji role hub --session <id> [--manual]` (W30.4).
- W11.6 (spec) `kamaji role` goes through the daemon and starts a stopped daemon.
- W11.7 `kamaji follow` sends the full sidebar state and then a stream of event log lines and
  sidebar changes, with no forge checks.
- W11.8 Each `follow` event line has an id, a new connection with `--after <last id>` loses no
  event, and a new connection first gets the full sidebar.
- W11.9 (spec) The sidebar state of `kamaji follow` has the state of each worktree, keyed by
  worktree path, and the works outside git (W33.7).
- W11.10 `kamaji watches --session ID` prints one line for each watch of the session, with its role,
  repo, and PRs. It reads the state files and starts no daemon. A session with no watch gives no
  output.
- W11.11 (spec) `kamaji config get <key> [--repo PATH]` prints one merged config value, or nothing
  for an unset key. It needs no daemon. With an invalid file or an unknown key, it prints the error
  and exits with code 1.
- W11.12 (spec) The `[skills]` table of the config maps a skill name to the skill that runs in its
  place, for example a wrapper with local conventions. `kamaji config get skills.<name>` prints the
  mapped skill, or `<name>` with no entry. A key or a value that is not a skill name (`a-z`, `0-9`,
  `-`, with an optional `plugin:` prefix) is a config error that names `skills.<name>`.
- W11.13 (spec) `kamaji config get phases.<phase> [--repo PATH]` prints `phases.<phase>.skill`
  resolved with `[skills]`. A phase with no skill is an error with the config key, exit code 1.
- W11.14 (spec) `kamaji root` prints the kamaji folder, with no daemon and also outside a git repo.
  `build.sh` compiles the path into the program. `KAMAJI_ROOT`, if it is not empty, overrides it.
  In a linked worktree, `build.sh` installs nothing and exits with code 1.
- W11.15 (spec) `kamaji config get kinds` prints one line for each kind: its name, then its phases.
  `kamaji config get phases.<phase>.approval` prints `true` or `false`. kamaji does not enforce the
  approval.
- W11.16 (spec) These are config errors with the file and the key: a list with an unknown phase, an
  empty kind, two phases with `starts_on` in one list, a phase with the name of a PR phase, a phase
  or an artifact with the name `handoff`, an artifact with the name of a phase, a `folder` that is
  not the name of one folder, two entries with one folder, only one of `task` and `done_task`, and
  an invalid pattern.
- W11.17 (spec) `kamaji artifacts-root [<repo-name>]` prints the absolute folder of `artifacts.root`
  for the given name, by default for the repo of the current folder. `kamaji repo-name [<folder>]`
  prints the repo slug (W6.30) of the folder, by default of the current folder. Both need no daemon
  and work outside git. An invalid file of the config or a folder that does not exist is an error,
  exit code 1.
- W11.18 (spec) `kamaji pr show <URL | number | branch>` prints a PR as JSON: `number`, `title`,
  `project_path`, `source_branch`, `target_branch`, `web_url`, `state`, `draft`, `labels`, `author`,
  `assignees`, `ci_status`, and `description`. `ci_status` is `running`, `passed`, `failed`, `held`,
  `canceled`, `skipped`, or `none`. A URL of a CI run or a job gives its PR, else the open PR of its
  branch. The URL gives the forge, so a URL of another project works. The exit code is `2` with
  `no open MR for branch '<ref>'` (`PR` on GitHub) for no open PR, `3` for more than one, `4` for no
  forge CLI or no permission, `5` for a network error or a rate limit, and else `1`.
- W11.19 (spec) `kamaji pr fetch <branch>` moves the local branch to the tip of the remote and
  creates it if it is missing. In a worktree that has the branch, it also moves the files. Local
  commits on top of the tip stay. A diverged branch does not move, and the error has the word
  `diverged`.
- W11.20 (spec) `kamaji ci failed-logs <id>` prints the failed jobs of a CI run of
  the repo as JSON, with a verdict and an action from the failure reason. For each job whose reason
  does not show the cause, it prints the end of the trace, the lines with error words, and the
  commands. A job with no trace does not hide the other jobs. On GitHub, the id is a full commit SHA
  or the id of a workflow run, the logs are the ones of the failed steps, and a failed check of
  another app gives its URL. `kamaji pr` and `kamaji ci` need no daemon and only read the forge.
- W11.21 (spec) `kamaji submit-after-turn <pane> [--clear <title>] [<action>...]` gives the actions
  and the prompt on stdin to the daemon, then exits. The daemon waits until the agent in the pane
  ends its turn, at most 10 minutes. Then it submits each action and the prompt, with all lines of
  the prompt. `--clear <title>` is the action `clear <title>` before the others. The attached
  integration of the harness process in the pane runs each text (W11.35). The daemon types a text
  into the pane if no integration is attached, if the integration does not support the text, or if
  the daemon has no state of the session, because it has no watch and no managed worktree.
- W11.22 (spec) The integration of the agent translates each action. An unknown action, a pane with
  no agent, and a call with no prompt and no action other than the clear are errors of the call,
  before anything is submitted.
- W11.23 (spec) After a typed `clear`, the daemon waits for the new session that the multiplexer
  reports, at most 30 s. If it reports no sessions, and after each other typed action, the daemon
  waits 2 s. After a text that the integration ran, it does not wait.
- W11.24 (spec) An error or a timeout after the call ends the request and writes a `submit-failed`
  line to the event log, with the pane, the error, and the file of the prompt in the state folder.
  The file stays for 7 days. An error of the integration, for example after Esc, and the end of its
  connection before its answer are such errors.
- W11.25 (spec) A request survives a restart of the daemon, and no text is submitted two times. A
  restart while the integration has a text is an error (W11.24), because the text can have run.
- W11.26 The requests for one pane run one after the other, in the order of the calls.
- W11.27 (spec) `kamaji job retry <job id> [--interval SECONDS] [--timeout SECONDS]` retries a job of
  the repo and reads the status of the new job at each interval, by default 30 s, until it finishes.
  It needs no daemon and works with each supported forge. It prints one JSON line: `job_id`,
  `new_job_id`, `name`, `status` (`passed`, `failed`, `canceled`, or `skipped`), `failure_reason`
  (the text of the forge, null for a passed job), and `url`.
- W11.28 (spec) The timeout of `kamaji job retry` is 3600 s by default. Sleep time and network
  outages do not count, and the command reads the status at once after them. A network error while
  the host answers, for example HTTP 502, does not stop the wait, and its interval counts. Each
  other error of a status call stops the wait, except an error with an unknown text during an
  outage.
- W11.29 (spec) `kamaji job retry` calls the retry only one time, also after a network error, because
  the forge can have started the job. The exit code is `0` for a finished job with any status, `4`
  for no forge CLI or no permission, `5` for a network error or a rate limit of the retry call, `6`
  for a timeout, and else `1`.
- W11.30 (spec) GitHub refuses a retry while the CI run of the job is active. `kamaji job retry`
  then waits for the end of the run and calls the retry again, and that wait counts for the timeout.
  The new job is the job with the same name in the newest attempt of the run. If that job already
  passed, it starts nothing. A failed read after the retry call does not end the command.
- W11.31 (spec) `branch.format` of the config is the template of the names of new branches, with the
  default `{slug}`. It has the variable `{slug}` exactly one time and `{ticket-id}` at most one
  time. Another variable or count is a config error with the key `branch.format`.
  `kamaji branch-name [--ticket <id>] <slug>` prints the name of a new branch, and `work-start.sh`
  uses it. If the format has `{ticket-id}` and there is no `--ticket`, the name is only the slug.
  The command reads only the config. A ticket id that is empty or has whitespace exits 1.
- W11.32 (spec) `kamaji ticket <id> [--title <title>]` saves the ticket on the work that has the
  checked-out branch, else on the active work. With no work, it starts one, as `kamaji kind` does. A
  new id replaces the old one. If the id changes and there is no `--title`, the old title goes. The
  same id with no `--title` keeps the title. An id that is empty or has whitespace exits 1.
  `kamaji ticket` prints the id of the ticket (W27.3) of the same work, or nothing with no ticket.
  It reads the state files and starts no daemon. Outside a git worktree, both do nothing and exit 0.
- W11.33 (spec) `kamaji pr role <branch>` prints the role of the user for the only open PR of the
  branch, from its author. The user of the forge CLI gives `mine`. An author that contains a line of
  `bots.authors` gives `bot`. Another author gives `theirs`. The matches ignore case. The exit codes
  are the ones of `kamaji pr show`.
- W11.34 (spec) `kamaji pr merged <branch> <commit>` prints the number of the merged PR of the branch
  with this head. The commit is a full SHA. With no such PR, the exit code is `2`.
- W11.35 (spec) `kamaji attach --harness-pid <pid>` connects the integration of a harness process to
  the daemon until its stdin or the daemon closes. It prints one JSON line for each text of
  `submit-after-turn`: `{"type":"submit","id":"7","text":"/clear Old title"}`. The integration
  answers on stdin with `{"type":"submitted","id":"7","result":"ok"}` after the command ran or the
  turn of the prompt started, `unsupported` if it did nothing with the text, or `failed` with an
  `error`. The answer has no time limit.
- W11.36 (spec) A new `attach` connection of a harness process replaces the old one. `attach` adds no
  repo, and in a repo with `kamaji.stateHome`, it starts no daemon.
- W11.37 (spec) An attached integration sends `{"type":"waits","waits":true}` while a dialog blocks
  the agent, and `false` after it. An agent that asks in plain text and ends its turn does not wait,
  because new events wake it. The daemon forgets the value at the end of the connection.

## W12 Reports

- W12.1 The agent writes reports as Markdown tables, not as a code block.
- W12.2 (spec) `kamaji report` saves the report from the JSON cells of the agent and prints nothing
  on success. `--print` prints the Markdown report, for debugging. The agent does not print the
  report.
- W12.3 The daemon keeps only report data and no text layout.
- W12.4 Reports have the sections "Needs you", "Agent", and "Info".
- W12.5 (spec) The report columns are `#`, Section, PR (in the hub only), What happened, and
  Proposal or result.
- W12.6 The hub report is one table for the forge round with a PR column, and the PR links follow
  the table as Markdown bullets.
- W12.7 A work session report has one table for each PR, with the PR title and link above the table.
- W12.8 A report lists the pending items of earlier forge rounds, not only the events of this forge
  round.
- W12.9 (spec) Agent and Info rows show only the events since the last report, and an empty section
  is not shown. If several deliveries come before one report, it has the events of all of them. A
  second report with no delivery in between has the same events. A delivery that did not reach the
  session does not count. A line that comes while the agent writes a report is in that report as an
  Info row, and the next report can miss the result text of an event that the agent handled.
- W12.10 (spec) The agent can move an event to a different section, for example failed CI
  that it fixed goes to Agent.
- W12.11 (spec) The first line of a report is the time as `HH:MM`.
- W12.12 A report shows a PR by its title, and the id shows only next to the link as
  `<PR title> (!<number>) <url>`.
- W12.13 Watch output never shows a PR id or a CI id alone, with no readable name next to it.
- W12.14 Reports and agent replies show no bare ids, such as CI ids, SHAs, pane ids, or space
  numbers, and each id is a URL or a name, for example a commit title with a link.
- W12.15 Reports show no Nerd Font glyphs.
- W12.16 Reports show a merged PR but do not suggest to remove the worktree.
- W12.17 (spec) After a report, the agent writes one short line in the chat, or nothing. A row that
  needs a decision or a conversation goes to Needs you, and the agent writes to the user.
- W12.18 (spec) `kamaji rows` prints the view of the watch as text, in the layout of the band
  (W13.10): the ticket, the stack, each work, and each branch with its rows and artifacts. A row has
  its id, kind, text, result, and URL. With no view, it prints nothing. The agent reads it to find a
  row that the user names in a prompt.
- W12.19 When the daemon removes a pending item, for example after the user reacts to the last
  comment of a thread or resolves the thread, the view drops its Needs you row with no new report.
- W12.20 The pending items of a merged or closed PR, also the items that the agent added, stay for
  24 hours after the merge or close time from the forge, then the daemon removes them. A merged or
  closed PR with no pending items goes away from the hub view at the next check.

## W13 Band

- W13.1 (spec) A hooks module of the Claude Code plugin draws the view of the watch in a band above
  the prompt.
- W13.2 (spec) `kamaji follow` sends a view line for each worktree and for the hub after each change
  of that view, and `{"type": "view", "key": K, "removed": true}` for a removed view. Two ticks with
  no change send no line.
- W13.3 (spec) A view has the key, the worktree path, whether the path is the main worktree, whether
  it is a folder outside git (W33.9), the
  session of the watch of the key or null, the ticket (W27.3) or null, the count of open stack
  branches, and the works, oldest first. A work has its id, its ticket or null, its phase (W19.33)
  or null, its artifacts of work scope (W27.5), and its branches: the ended branches that left the
  stack in end order (W27.11), then the stack order, each branch after the branch below it, then a
  checked-out branch that git-spice does not track. A branch is in its work, else in the active
  work. A worktree with no work has one work with id 0. A work with no branch and no artifact does
  not show, but the active work does.
- W13.4 (spec) A branch has its name, its title (the PR title, else the title of its ended PR, else
  the title of its newest file of branch scope, else the branch name), the PR number or null, its
  place in the stack or null, its end state or null, its ticket or null, the PR status, the rows
  with Needs you first, and the artifacts: the links and its files of branch scope. An open branch
  of a stack of 2 or more has a place: its height among the open branches from the trunk to the
  branch, from 1. The two sides of a fork can have the same place, and each tree starts at 1. A
  stack branch with no PR shows no PR and no CI link. An ended branch has no rows, and its PR
  link is its only artifact.
- W13.5 (spec) The hub view is one work with no ticket and no artifacts. It has one entry for each
  PR or CI run of trunk. Only a PR of the user has a PR status.
- W13.6 (spec) A row has its id, section, kind, text, result, and URL. The kind comes from the
  event: `comment`, `ci`, `review`, `thread`, `commits`, `conflict`, `PR`, `reaction`, `pull`,
  or `status`, and `agent` for a row with no event.
- W13.7 (spec) The PR status of a PR is `merged` or `closed`. Else it is the draft state,
  `ready to merge`, the approvers (3 names, then `+N`), a local conflict, and `CI running`.
  The local conflict shows on the branch whose conflict test found it (W2.20).
- W13.8 (spec) At session start, the mod runs `kamaji follow` and keeps the view of the session
  folder: the view with the longest path that contains it, and the hub view at the same path. If the
  stream ends, the mod starts it again after 2 seconds and keeps the last view until the first new
  line. The first lines of a new stream replace all views.
- W13.9 (spec) The band draws nothing for a folder with no view, for a view with no ticket, no
  phase, no rows, and no artifacts, for a view of the main worktree that is not of the session, for a
  work outside git of another session, and while a survey holds the band. A session in the main worktree with no `/hub` gets no band.
- W13.10 (spec) The band has a dim rounded border and 1 column of padding. Line 1 is the ticket of
  the view in bold, with no ticket no line. Line 2 is `stack of N` with 2 or more open stack
  branches, then the phase as dim ` · phase` if the view has one work. With no `stack of N`, the
  phase is bold. With one work, there is no work line. With several works, each work has a group: a
  bold `work <id>` line with the ticket of the work and a dim ` · phase`, then its artifacts and
  branches, indented. The phase with `starts_on` shows the task counter (W19.35), for example
  `implement N/M`: N tasks done of M. Each open branch shows its place, its title in bold, then dim
  `·` with its ticket, `!number`, and the PR status, then its rows and artifacts. An ended branch is
  one line: the kind `PR`, then the end state, the title, and `!number`, as a link to the PR.
- W13.11 (spec) A row shows a `●` in the theme color `permission` for Needs you or a dim `·` for the
  others, the kind, the text, and a yellow `→ result`. A red bullet looks like an error. An artifact
  shows a dim `↗`, the kind, and the full target. A file under `HOME` shows as `~/...`.
- W13.12 (spec) The kinds of rows and artifacts are in one label column: as wide as the longest kind
  on the band, plus 3 spaces.
- W13.13 (spec) A long text or target wraps and is never cut. A target that does not fit beside its
  label goes on its own line under the label, so that `herdr-pluck` sees more of it on one line.
- W13.14 (spec) The band says `PR`, never `MR`, and shows no row ids.
- W13.15 (spec) With no `kamaji` binary, or a `follow` that fails or exits with a code other than 0,
  the band draws nothing, and the mod writes the error to the debug log.

## W14 Notifications

- W14.1 The herdr `kamaji` plugin sends all watch notifications from the daemon data, and the agent
  sessions and the hub send none.
- W14.2 (spec) The `kamaji` plugin makes the notification and sidebar decisions, and it stays a Bash
  plugin.
- W14.3 A notification shows as soon as the events come, with one notification for each PR in each
  forge round.
- W14.4 The title of a notification is the PR title, never the branch name.
- W14.5 The title of a notification for a CI run of trunk is the branch name, for example `develop`.
- W14.6 The body of a notification shows what happened with names, not ids, and a CI
  notification shows the failed jobs. If the agent that gets the events waits for the user (W11.37),
  the body ends with ` · agent waits for you`. This gives no additional notification, and the
  notification of an agent start does not change.
- W14.7 The sound is `request` for events that need the user and for events whose agent waits for the
  user, and `none` for all other events.
- W14.8 A stopped watch gets a notification with the PR title or `Hub` as the title and
  `Watch stopped: <error text>` as the body.
- W14.9 The own events of the user give no notification, for example an assignment of the user to an
  own PR.
- W14.10 (spec) Each agent start of the hub gives one notification.
- W14.11 (spec) With no hub agent, a new PR gives no notification.
- W14.12 (spec) A group with an event whose `route.notify` is true gives one notification
  `Review agent started` or `Bump agent started`, with the PR title and the sound of the group. With
  `notify = false` in the route config, the events give their usual notification.
- W14.13 (spec) A `start-failed` line gives the notification `Review agent did not start: <error>`
  or `Bump agent did not start: <error>`, with sound.
- W14.14 (spec) The watch works with no herdr, and then nothing sends notifications.
- W14.15 (spec) A `submit-failed` line gives the notification `Prompt not submitted` with the error
  and the path of the prompt file, with sound.

## W15 Agent of own work

- W15.1 When the work has an open PR, the agent watches its PRs in the background (W30.2).
- W15.2 The agent finds the cause of failed CI automatically.
- W15.3 The agent fixes and pushes a failure with no question if the cause is clear, the fix is
  obvious, and the fix needs no decision of the user, for example no behavior change and no large
  change.
- W15.4 Formatter, lint, and obvious compile errors are trivial failures.
- W15.5 The agent retries a failed job only when the cause is not in the branch, for example a
  runner failure.
- W15.6 A failure that needs a decision of the user goes under "Needs you" with the cause and a
  proposed fix.
- W15.7 `roles.mine.skill` of the config is the name of the skill with the steps for a fix, a
  conflict, a restack after a merge, and missing CI. With no value, the agent makes a normal commit
  for a fix, pushes the branch, and does not restack.
- W15.8 The agent pushes fixes with the assumption that a push does not remove approvals.
- W15.11 With no skill, a conflict and a restack go under "Needs you".
- W15.12 On a merge conflict, the idle agent follows the skill to restack the stack and push it. If
  the skill stops, its reason goes under "Needs you".
- W15.13 After a `merged` event, the agent follows the skill to restack and push, only when it is
  idle and a branch of the stack is above, also on a side of a fork, with or without a PR.
- W15.14 The agent does auto-fixes only when the session is idle: a clean working tree, no rebase in
  progress, and no other task.
- W15.15 When the session is not idle, an auto-fix shows under "Needs you" as "fix waits, session
  not idle". The agent does it at the end of its task, before it ends the turn, or when the user
  asks.
- W15.16 For a new comment, the agent assesses if the suggestion is good or the reported bug is
  real, and it answers a question in the session output.
- W15.17 For a valid suggestion, the agent only proposes a fix and does not make it.
- W15.18 The agent never replies to a comment on the forge.
- W15.19 The agent never merges a PR.
- W15.20 (spec) The agent never resolves a thread, reacts, approves, marks a PR ready, or changes
  the title, description, or labels of a PR.
- W15.21 Approvals, unapprovals, reactions, mergeable changes, passed CI, and merged or
  closed PRs go under "Info", with no other action.
- W15.22 The agent reports passed CI and an approval to the user and does not drop Info
  events.
- W15.23 The mergeable row gives the number of open threads, for example "Ready to merge, 2 open
  threads", and the threads with no answer keep their own "Needs you" rows.
- W15.24 (spec) "Needs you" rows have numbers, and the user can say "fix 1".
- W15.25 (spec) On a `pushed` event that did not come from a local branch, the agent does not reset
  the branch, and it reports under "Needs you" that the local branch is behind or diverged.
- W15.26 An agent never commits or pushes on its own on the PR of a different person, unless the
  user is an assignee of the PR, and it commits or pushes when the user tells it to.
- W15.27 After a `no-ci` event, the idle agent follows the skill to restack and push. If the head
  did not change, or with no skill, it starts the CI of the PR. On GitHub, no call starts it, so the
  agent puts the PR under "Needs you". It never approves a CI run that waits, and it never closes
  and reopens a PR.

## W16 Review agent

- W16.1 After `review-pr` reviews a PR, it watches the PR for conversation changes, replies, and
  approvals.
- W16.2 The `theirs` watch starts with no extra argument, also if the review file has no artifact.
- W16.3 A session has one `theirs` watch for one PR, and if a watch for a different PR runs, the
  skill can stop with one line.
- W16.4 The `theirs` watch is read-only: no job retries, no replies, and no reactions.
- W16.5 (spec) During the `theirs` watch, the agent changes the repo only with a fetch of
  remote-tracking refs, and an author force push does not break the watch.
- W16.6 The `theirs` watch also reports comments from other people, not only replies in the threads
  of the user.
- W16.7 (spec) A reply in a thread of the user gets an assessment and a proposed response under
  "Needs you", a comment about the code of a finding or against the review goes under "Needs you",
  and all other comments go under "Info".
- W16.8 For a `theirs` watch, `unaddressed` lists only open threads that the user started or replied
  in and whose last comment is not from the user.
- W16.9 Failed or passed CI, a conflict, an approval, an unapproval, a mergeable change, and
  a reaction go under "Info", with no retry.
- W16.10 A `merged` or `closed` event goes under "Info" and ends the `theirs` watch.
- W16.11 On an author push, the agent reviews only the content change and adds a round to the review
  report, and an amend or a force push gives no review of the whole branch.
- W16.12 A push with no content change gives one Info row and does not change the review report.
- W16.13 The agent follows the skill of the session to get the content change of a push.
- W16.14 (spec) A push review updates the review report in place: the statuses of the findings, the
  verdict, the counts, and one round line with the short new head, the fixed findings, and the new
  findings.
- W16.15 (spec) Right after the `theirs` watch starts, if the remote PR branch is not the reviewed
  head, the agent handles it as a `pushed` event.
- W16.16 (spec) The `theirs` watch report shows if the local branch stays behind the PR after a
  push.
- W16.17 On a `resolved` event, the agent checks that a commit fixes the thread, with an Info row if
  fixed and a "Needs you" row if not.
- W16.18 The agent runs its own `git fetch` only when the new head of a push is not present after
  the daemon fetch.
- W16.19 (spec) After an author push, the daemon moves the local branch of the review worktree to
  the PR head: a fast-forward, or after a force push a reset. Changes in tracked files, commits that
  were never on the remote branch, or another branch keep the branch.

## W17 Bot agent

- W17.1 The bot agent always watches the bot PR (W30.2). The role is `bot`.
- W17.2 On a bot push, if the versions in the diff changed, the `bump` skill checks the new versions
  again, and else the agent writes "Rebased" and waits for CI again.
- W17.3 On failed CI, the bot agent retries jobs that the bot change did not cause. It
  commits and pushes fixes for failures that the change caused only after the user says yes to the
  push in the conversation. A job retry and the start of the CI of a PR need no confirmation.
- W17.4 If a bot force push deletes the fix commits of the bot agent, the agent lists them under
  "Needs you" and does not push them again.
- W17.5 (spec) On `conflict`, the bot agent puts the conflict under Needs you and does not rebase.
  The bot rebases its own branch.
- W17.6 (spec) On `no-ci`, the bot agent starts the CI of the PR, like a `mine` agent. On GitHub, it
  puts the PR under "Needs you".
- W17.7 (spec) After a foreign push, the daemon moves the local branch of a `bot` watch like that of
  a `theirs` watch (W16.19).

## W18 Watch rules in skills

- W18.1 The watch rules that all watching skills share are in one place, and each skill keeps only
  its own role actions.
- W18.2 The Claude Code instructions for the watch are in a separate file from the generic watch
  rules.
- W18.3 The `mine` watch rules have no host-specific commands and no name of a wrapper skill.
- W18.4 The forge commands of the watch come from one forge file for each forge: `gitlab.md` or
  `github.md`. The host of the remote selects it.
- W18.5 The role files define the result of an action and call no git script. The skill of
  `roles.mine.skill` has the steps of the `mine` role, and the skill of the session has the
  comparison of two versions of a PR for the `theirs` role.
- W18.6 When the user says "stop watch", the agent runs the unwatch command, and when the user says
  "watch", the agent runs the watch command (W30.5).
- W18.7 (spec) After the `merged` or `closed` events of all PRs of a watch, the agent runs no
  unwatch command: the daemon ends the watch (W30.6), and an unwatch sets a stop mark.
- W18.8 On a `replaced` event, the agent does not start the watch again.
- W18.9 (spec) On a watch error, the agent reports the error text and does not start the watch
  again.
- W18.10 (spec) The harness file has these rules: the daemon starts the watch, take the events from
  the `Stop` hook feedback as JSON lines, follow the role file of a `watch-started` line, and do not
  start the watch again after a result. The manual watch command runs with `--session` in the Bash
  tool.
- W18.11 The `hub` skill allows `Bash(kamaji *)`, and it runs `kamaji` with no permission prompt.
- W18.12 (spec) The forge file documents the optional `--events <kinds>` flag.

## W19 herdr display states

- W19.1 herdr shows the role and the phase of each workspace at a glance, for 5 to 10 or more
  agents.
- W19.2 The watch display is in herdr.
- W19.3 The roles are `mine`, `theirs`, `bot`, and `hub`.
- W19.4 (spec) A workspace with no role shows no watch glyphs.
- W19.5 Each workspace with an agent shows role and phase glyphs, also for an agent that did not
  start through `/work`. W33.8 has the exception outside git.
- W19.6 A worktree with no role gets its role from its watch, with no extra GitLab call.
- W19.7 A `theirs` worktree never shows the `mine` role. After `assigned`, the worktree is `mine`
  (W29.4).
- W19.8 Own work, review, and bump use one phase model (W19.33): `watching` while a watch runs, and
  then `done` or `stopped`.
- W19.9 There is no `started` phase. Before the first file, a worktree with a work kind shows the
  entry phase of its kind, and a worktree with no kind shows no phase.
- W19.10 (spec) A space never looks like `watching` while no watch runs, and the sidebar shows no
  glyph with no cause.
- W19.11 The `done` phase shows when all PRs are merged or closed, or the branches with no PR are
  merged into the trunk of `origin`. It stays while the workspace is open, until a branch gets a new
  commit or a new PR. It also shows after `kamaji done`, until the work is open again (W32.9). W33.8 has the works outside git. A work
  with an open child work is not `done` (W32.21).
- W19.12 A stack in which only some branches are merged is not `done`, also when the open branches
  have no PR, are on another side of a fork, or are not in the stack of the checked-out branch.
- W19.13 A merged worktree shows `done` and no conflict glyph.
- W19.14 A watch that stopped with PRs still open, after an error or a session end, shows the
  `stopped` phase.
- W19.15 (spec) The hub has no phase, and the phase does not repeat the agent state of the herdr
  dot.
- W19.16 A space shows a primary glyph for the phase and a secondary glyph for the status of the
  worktree.
- W19.17 A status glyph follows the current state of the forge and goes away when its cause is gone.
- W19.18 (spec) A space shows the glyph of the first present status value over all PRs of its stack
  and all watches of its worktree, and the agents panel lists all present values.
- W19.19 (spec) A `mine` worktree has the status values `unaddressed`, `changes-requested`,
  `conflict`, `ci-failed`, `mergeable`, and `draft`, in this order. A person who waits comes
  before a machine.
- W19.20 A `theirs` or `bot` worktree has two status values, in this order: a thread with a comment
  of the user waits for a reply (`unaddressed`), and new commits wait (`new-commits`).
- W19.21 (spec) `unaddressed` shows while an open thread waits for the user, and the separate value
  `unaddressed-to-you` shows while a thread with a comment of the user waits.
- W19.22 (spec) `ci-failed` shows while the CI of the head failed, and `conflict` while the
  merge status is `conflict` or `need_rebase`.
- W19.23 A local conflict with trunk shows the same `conflict` glyph as a PR conflict, with low
  priority.
- W19.24 The conflict glyph shows only for a worktree whose own branches conflict.
- W19.25 `changes-requested` shows while the merge status of the forge is `changes-requested`.
- W19.26 `mergeable` comes from the merge status of the forge, not only from approvals and CI
  status.
- W19.27 A draft PR shows the `draft` value in the `watching` phase.
- W19.28 `new-commits` shows for a review while the head changed after the last comment or approval
  of the user.
- W19.29 The hub status values are `todo` while a review request or mention is pending, and
  `ci-failed` while the newest CI run of trunk failed. The status value `trunk-failed` does not
  exist.
- W19.30 After an agent session ends, the sidebar still shows the status of the PRs of its worktree.
- W19.31 A worktree with a stack of 2 or more own branches shows a `stack` glyph.
- W19.32 The `stack` glyph shows for the full life of the workspace, not only while a watch is live.
- W19.33 (spec) The daemon computes the phase of each work from facts on disk and from the forge.
  The agent never reports it. The facts of a work are its artifacts, the PRs of its branches, and a
  watch of the worktree whose PRs are of the work. A watch with no PR list is of each work with an
  open PR in the stack. If no work has one of its PRs, a watch is of the active work, and so is a
  review link. A work that `kamaji done` ended has the phase `done` until it is open again (W32.9),
  also with a new commit. Each other active work gets the phase of the first matching rule:
  1. The work has one or more branches, none of its branches has an open or ended PR or is a merged
     branch, and none of them exists as a local branch: no phase.
  2. The work has an ended PR or a merged branch, and no open PR: `done`. A local branch of the work
     that has no ended PR and is not merged keeps the work open, also outside the stack.
  3. The watch ended and PRs are open: `stopped`.
  4. The role is `theirs`, and the last phase of `workflow.theirs` has no file: the phase of rules 6
     to 8 for that list. With an empty list, this rule does not apply.
  5. A watch runs: `watching`.
  6. The newest file of a workflow phase gives its phase. If the phase with `starts_on = "commit"`
     comes later in the list of the kind, it is the phase in two cases: an own commit is newer than
     the file, or the file has a task (W19.35). An own commit is not on `origin/HEAD`, and its
     author time counts.
  7. No file, and an own commit: the phase with `starts_on = "commit"`.
  8. No file and no commit: the entry phase of the kind.
  9. No kind and no file: no phase. A kind that is not in the config counts as no kind.

  A merged branch has no PR, its head is on `origin/HEAD`, and its reflog has an own commit since
  the start of the work: a commit, an amend, a cherry-pick, a revert, or `git am`. The commit of
  `git-spice branch create` and the commits of `git-spice branch split` are also own commits. A new
  branch, a restack, a reset, and a fast-forward give no own commit, and a commit that a reset
  dropped does not count. If the branch has a PR, only the PR counts. A branch that the daemon saw
  as merged stays merged after its deletion. A new commit opens the work again, also when the branch
  is not checked out. With no `origin/HEAD`, no branch is merged.

  A file of a phase that is not in the list gives its phase, and commits do not change it.

  An older work gets no phase from rule 1, else the phase of rules 2, 3, and 5 from its own PRs and
  branches, else it keeps its last phase. A last phase `watching` with no live watch, or `done` with
  an open branch, becomes `stopped` while PRs are open, else no phase. The task counter and the
  commit check run only for the active work. A worktree with no work gets a work if the rules give it
  a phase. The sidebar shows the kind and the phase of the newest open work, and `done` only when all
  works ended. An older work is open while it is not `done` and has a local branch that has no ended
  PR and is not merged.

- W19.34 (spec) `kamaji work [--ticket <id>] [--title <ticket title>] [--name <title>]
  [--parent <path>]` starts a new work in the worktree of the current folder, with the saved ticket
  `<id>`. W32 has `--name` and `--parent`. With no `--ticket`, a work whose
  first branch is the first branch of an older work gets the saved ticket and the title of that
  work. `work-start.sh` gives it the ticket id in each mode, but never the placeholder id. Its first
  branch is the checked-out branch, or none on trunk. The branch leaves the work that had it.
  `kamaji kind <kind>` sets the kind of the active work, the newest work of the worktree. With no
  work, it starts one, as `kamaji work` with no flags does. In a repo folder with no worktree, both do nothing and exit 0. W33 has the works outside git. A kind that is not in the config exits 1 with an error that has the value and lists
  the kinds. Each local round puts each stack branch that is in no work into the work of the nearest
  branch below it in the git-spice tree that has a work, else of the nearest branch above it, else
  into the active work. A branch that is not in the git-spice stack goes to the active work. A
  branch stays in its work after it leaves the stack.
- W19.35 (spec) If the config of a phase has the patterns `task` and `done_task`, the daemon counts
  the lines of its newest file that match each pattern. `N` done tasks of `M` give `N/M` after the
  phase with `starts_on`. A file with no task gives no counter.
- W19.36 (spec) The config defines the kinds and the workflow phases. kamaji has no name of a kind,
  and it knows only two names of workflow phases, `pr` and `merge` (W27.14). With no workflow config, it shows only the PR phases, and `/work` tells the
  agent nothing about a workflow. The sidebar gets the name of the kind.
- W19.37 (spec) `references/workflow.md` has the rules to follow the config: pick and record the
  kind, do its phases in order with their skills, stop after a phase with `approval`, and read the
  file of `workflow.instructions` before the entry phase. The config overrides the skills and the
  hooks of workflow plugins. The method and the skills of the phases are not in the folder.

## W20 herdr glyphs and layout

- W20.1 The watch state shows in the spaces part and in the agents part of the herdr sidebar.
- W20.2 The sidebar shows the state with leading glyphs, not with colors.
- W20.3 The glyphs are Octicons from Nerd Fonts.
- W20.4 One space follows each glyph.
- W20.5 In the spaces part, the glyphs go between the slot number and the name.
- W20.6 (spec) Spaces in slot 10 and up show only the glyphs, with no number.
- W20.7 A space keeps the branch name as its name.
- W20.8 Each space stays one row, and over 20 spaces fit.
- W20.9 The sidebar shows no PR numbers.
- W20.10 The `stack` glyph comes after the status glyph. The order is ownership or hub, phase, the
  first status, `stack`, and kind (W20.22).
- W20.11 The `stack` glyph shows in the sidebar row and in the agents panel line.
- W20.12 In the agents panel, the watch glyphs are at the start of the session title row, before the
  session name, with no status words.
- W20.13 In the agents panel, the herdr bullet with a space on each side separates the glyphs from
  the session name.
- W20.14 The session name of an agent that works on a PR is the PR title.
- W20.15 The user picks the glyphs, and they are in one table in the `labels` configuration folder
  that the user can edit.
- W20.16 (spec) A value with no glyph shows nothing.
- W20.17 The role `mine` has a glyph: `code`.
- W20.18 The role glyphs are `code` for `mine`, `code_review` for `theirs`, `package` for `bot`, and
  `home` for `hub`. The kind `problem` has the glyph `bug`. The kinds `change` and `question` have
  none.
- W20.19 The phase glyphs are `light_bulb` for `design`, `search` for `diagnose`, `beaker` for
  `probe`, `file` for `spec`, `checklist` for `plan`, `gear` for `implement`, `codescan` for
  `review`, `pencil` for `pr-draft`, `markdown` for `report`, `sync` for `watching`, `stop` for
  `stopped`, and `trash` for `done`.
- W20.20 The status glyphs are `x_circle` for `ci-failed`, `alert` for `conflict`, `comment`
  for `unaddressed`, `circle_slash` for `changes-requested`, `repo_push` for `new-commits`, `rocket`
  for `mergeable`, `git_pull_request_draft` for `draft`, and `bell` for `todo`.
- W20.21 The `stack` glyph is `oct-stack`.
- W20.22 (spec) A row shows these glyphs in this order: ownership or hub, the phase, the first
  status, `stack`, and the kind if the glyph table has it. A glyph with no value shows nothing.

## W21 herdr plugins

- W21.1 A separate herdr plugin `kamaji` (id `local.kamaji`) follows the daemon and writes the
  sidebar values.
- W21.2 The `kamaji` plugin gets the daemon state through `kamaji follow`, not from the state files.
- W21.3 The `kamaji` plugin joins the herdr workspaces with the worktree state of the daemon.
- W21.4 (spec) The plugin finds the folder of a workspace from its checkout path or else from the
  focused pane of the active tab, and it maps the folder to the worktree with the longest path
  prefix, with no git call. A folder in no worktree gets the tokens of a work outside git (W33.8).
- W21.5 (spec) The `kamaji` plugin starts a separate follower at herdr startup, and a herdr event
  starts a dead follower again.
- W21.6 (spec) At herdr startup the plugin writes all sidebar values again, and it keeps the last
  role and phase of each workspace until the workspace closes. W33.8 has the works outside git.
- W21.7 After the follower starts, its first pass clears old watch tokens on every workspace of its
  own daemon.
- W21.8 During a restart of the agent session, the sidebar drops the watch token for a few seconds.
- W21.9 (spec) A follower writes and clears only the workspaces of its own daemon, and two followers
  can run together.
- W21.10 The `labels` plugin shows the watch data and reads only herdr workspace metadata, no
  `kamaji` files.
- W21.11 The `labels` plugin watcher keeps running and updates the glyph of each workspace each time
  the watch state changes.
- W21.12 One command restarts the running herdr watchers, for use when the watcher files change.
- W21.13 The restart covers the `kamaji`, `labels`, and `caffeinate` watchers, and a watcher that
  does not run stays stopped.
- W21.14 A setup script of the user's dotfiles links the herdr `kamaji` plugin.
- W21.15 (spec) The token `watch_work` is the work id of the work that the sidebar shows. The token
  `watch_child` is `1` if the workspace of its parent work is open in the same repo group.

## W22 herdr workspace order

- W22.1 The `kamaji` plugin sorts the workspaces of a repo by role and then by label.
- W22.2 The sort moves only the linked workspaces inside a repo group, and repo workspaces do not
  move.
- W22.3 The role order is own work (`mine`), bots (`bot`), code reviews (`theirs`), and then other
  roles.
- W22.4 Own work comes in this order: unwatched, then watched or stopped, then done. Only a worktree
  with a live watching agent counts as watched.
- W22.5 The label sort is case-insensitive and natural, and `ABC-23` comes before `ABC-123`.
- W22.6 The sort runs after each token write and sends no move if the order is already correct.
- W22.7 (spec) The sort touches only the worktree groups with at least one workspace that its
  follower knows.
- W22.8 In each other role, the done worktrees come last.
- W22.9 A child work is directly below its parent work and moves with it, at each level and also when
  it is done. The children of one work are in the order of their ids. If the workspace of the parent
  is not open, the child sorts as the other worktrees.

## W23 Claude Code plugin

- W23.1 One Claude Code plugin holds all Claude Code logic of `kamaji`.
- W23.2 The plugin is in `integrations/claude-code/`, in the marketplace `integrations/`.
- W23.3 Claude Code reads the plugin live through its symlink, with no version pins, and a plugin
  change takes effect at the next session start or after `/reload-plugins`.
- W23.4 The plugin runs `kamaji wait` from hooks and wakes Claude with the events, with no `Monitor`
  tool and no `/exit` dialog.
- W23.5 (spec) The plugin gives events as exit 2 with the events on stderr, and the `Stop` hook
  after each turn starts the next waiter.
- W23.6 (spec) The `SessionStart` hook for all sources, the `Stop` hook, and the `StopFailure` hook
  run `wait.sh` with `asyncRewake` and a one-week timeout. After a turn that ends with an API error,
  the `StopFailure` hook starts the next waiter.
- W23.7 (spec) `wait.sh` adds `--inherit-watches` only for the source `clear` in its input. The
  `SessionStart` hook and the first wait of the hooks module after `/clear` have it, because either
  one can connect first.
- W23.8 (spec) After `/resume` in a running process, the old conversation is away and keeps its
  watches and inbox until it comes back or the grace period ends.
- W23.9 The plugin wakes Claude one time for one error text of a session, and the same error text
  again gives no wake. The upgrade error is not in this rule: the daemon gives it one time for each
  format change, and each one wakes Claude.
- W23.10 While a watch runs, the user can use the same session for other prompts.
- W23.11 `integrations/claude-code/install.sh` installs only the plugin `kamaji` and no other
  plugin.
- W23.12 After a compaction, the plugin gives Claude the watches of the session, the path of the
  harness file, and the rule to not start a watch again after a `kamaji error:` text. The upgrade
  error is not in this rule. A session with no watch gets no text.
- W23.13 (spec) The plugin has a hooks module next to its command hooks: it draws the band (W13),
  records artifacts (W27), gives the workflow to the agent (W23.20), gives the lines during a turn
  (W23.16), runs the texts of
  `submit-after-turn` (W23.18), and tells the daemon that the agent waits (W23.19).
- W23.14 (spec) `wait.sh` adds `--dir <cwd>` with the `cwd` of the hook input JSON. With no `cwd`,
  it adds no `--dir`.
- W23.15 (spec) When `wait.sh` gets SIGTERM, SIGINT, or SIGHUP, its `kamaji wait` ends too and takes
  no more lines.
- W23.16 (spec) At the start of each turn of the main agent, the hooks module runs `wait.sh` and
  submits its text into the running turn, and then waits again. A wait with no text starts no new
  wait until the next turn. The turn of a subagent starts no wait. If the module does not load, the
  command hooks give the lines after the turn.
- W23.17 (spec) After Esc, Claude Code drops each text of a mod until the next prompt of the user.
  The module keeps a dropped text and submits it at the start of the next turn. Until then, it starts
  no new wait, so that later lines stay in the daemon. A `/resume` deletes the kept text, because it
  belongs to the old session.
- W23.18 (spec) The hooks module runs `kamaji attach` (W11.35) for its whole life, and again 2 s
  after each end. It runs a text that starts with `/` as a command, and submits another text as a
  prompt of the user. It does not support a text with an unknown command or with a second command
  after the first one, because Claude Code loads only the first one from a mod. A text that Claude
  Code drops, for example after Esc, is a failure with no retry. Claude Code does not expand `@file`
  mentions in a prompt of a mod.
- W23.19 (spec) The hooks module tells the daemon that the agent waits (W11.37) while the state of
  the session is `waiting`, also for a dialog that the user opened, for example `/resume`. The end of
  a session resets it. After a new connection, the module sends the value again.
- W23.20 (spec) The hooks module adds the text of `kamaji context` (W27.13) as a block to the context
  of the conversation. Claude Code builds this context for the first message, and again after
  `/clear` and after a compaction. The other blocks stay. With no text, and if kamaji fails or needs
  more than 2 s, there is no block.
- W23.21 (spec) After each `Bash` call whose command contains `commit` or the name of an artifact
  folder of the config, the hooks module runs `kamaji after-command` (W27.15) with the start time of
  the call, also if the command failed. The main session reads the text with the result of the tool.
  A subagent gets no text. If kamaji fails or needs more than 2 s, the result does not change.

## W24 Sample repo

- W24.1 A sample repo shows the live behavior of the daemon and its herdr plugins inside herdr.
- W24.2 The sample runs in the real herdr session of the user, not in a separate herdr server.
- W24.3 A test daemon is only for the sample repo and runs next to the real daemon, independent of
  it.
- W24.4 The local git key `kamaji.stateHome` selects the test daemon, and all worktrees of the
  sample share it.
- W24.5 (spec) A client in a repo with `kamaji.stateHome` uses that folder for the socket and the
  state, and a client in a repo with no key does not change.
- W24.6 (spec) A client with `kamaji.stateHome` never starts a daemon, and with no daemon it fails
  with `no kamaji daemon in <folder>, run: kamaji/sample/sample start`.
- W24.7 The test daemon has its own state, a fake forge, and a fake `git-spice`, starts no Claude
  agents, and moves between fixture states.
- W24.8 (spec) The test daemon does a forge round every 2 s.
- W24.9 The fakes of the sample are local to the sample and not in the global configuration.
- W24.10 The sample uses the fakes of the tests again, for example one fake `git-spice` for both.
- W24.11 The sample covers the hub, a stacked worktree with PR events and the conflict test, a
  single branch, a review worktree, the watching state, a daemon restart, and an old state format.
- W24.12 The sample also covers a removed worktree, 5 failed checks, a hub job retry, a merged
  bottom PR, and an own PR with no worktree.
- W24.13 (spec) The sample tests the daemon core, the `kamaji` plugin, and the `labels` plugin, and
  not the GitLab checks or the skills.
- W24.14 The sample has separate scenarios, each a short chain of steps from a reset, and a problem
  in one scenario does not block the others.
- W24.15 A control pane shows the current scenario, step, expected view, and daemon facts.
- W24.16 A simple CLI, `sample`, starts and moves through the scenarios.
- W24.17 (spec) The `sample` CLI has `start`, `stop`, `run`, `next`, `back`, `status`, `list`, `ui`,
  and `check`.
- W24.18 `sample check` is a command that the user runs by hand, and it is not a part of
  `kamaji/test.sh`.
- W24.19 (spec) `sample check` runs the scenarios with no herdr and fails a step on a daemon error
  line, a stopped daemon, or a failed settle.
- W24.20 (spec) `sample` makes the sample repo with a local bare repo as `origin`, and the fetch
  stays real with no network.
- W24.21 (spec) `sample start` copies the test binary with a new name, and a running test daemon
  restarts with it.
- W24.22 (spec) `sample start` starts a second `kamaji` plugin follower for the test daemon, with
  its own plugin state.
- W24.23 (spec) Each step has a change script and an `expect.md` list of what the sidebar, the
  output of `kamaji rows`, and the agent panes show.
- W24.24 (spec) After each step, `sample` waits until the daemon takes all fake events, and after 15
  s it fails with the keys that have events.
- W24.25 (spec) A step stops at its first failed command, prints the step and the path of
  `kamaji.log`, and does not move the current step.
- W24.26 (spec) A reset stops the sample agents, workspaces, and test daemon, deletes the sample
  state and repo, and starts again from a new repo.
- W24.27 (spec) The current step is in a file, and `sample status` and `sample ui` show the same
  state, also after a restart.
- W24.28 If the test daemon does not run from the test binary, each `sample` command except `start`
  and `stop` stops with an error that names `sample start`, and `stop` exits 0.
- W24.29 (spec) `SAMPLE_ROOT` and `SAMPLE_STATE` change the two base folders of the sample, for the
  tests of `sample`.
- W24.30 (spec) The sample `agent-loop` runs one `kamaji watch --session $$` and then a loop of
  `kamaji wait`, which shows that an agent other than Claude can use `kamaji`.
- W24.31 `sample ui` draws again only when the status text changes, with no screen clear and no
  blank frame.
- W24.32 `sample ui` shows one flat list of all steps on its main screen at start, under a header
  for each scenario.
- W24.33 In `sample ui`, a step number and Enter go to that step.

## W25 Build and install

- W25.1 One folder has the daemon and its scripts and skills, with no method of working. It depends
  on no file outside it, and it works from any path.
- W25.12 (spec) `integrations/claude-code/install.sh` links the skills of the folder and installs
  its Claude Code plugin. A second run changes nothing.
- W25.13 (spec) An agent calls the `work` skill with no typed `/work` only after the user accepts or
  asks for a split, and only in split mode. Stack mode clears the session of the user. The approval
  of a split with several parts and an order covers its later parts, but no other part.
- W25.2 A skill change and its daemon change go into the same commit.
- W25.3 The binary is not in git, and an update of the source builds it again.
- W25.4 (spec) The binary installs to a folder on `PATH` outside the source, and the agent runs the
  build script after each change.
- W25.5 (spec) No build runs in a session at run time, and a compile error does not stop the
  watches.
- W25.6 The build uses a simple toolchain and dependency manager, with no Gradle-like complexity.
- W25.7 A clean build of about 1 minute after an update is acceptable.
- W25.8 The build can assume Homebrew.
- W25.9 (spec) `dot_brewfile` installs the Rust toolchain.
- W25.10 The old Bash watch scripts are deleted.
- W25.11 The Bash scripts of `kamaji` need Bash 5 or later, and macOS `/bin/bash` 3.2 is not
  supported.

## W26 Tests

- W26.1 The tests use fake `glab`, `gh`, `git-spice`, and `herdr` programs where a real program is not
  possible, and real `git` in temporary repos.
- W26.2 The daemon tests are native tests, and the shell tests run on the default bash only, with no
  run on macOS `/bin/bash` 3.2.
- W26.4 The daemon tests are in separate test files by topic, and each file has its own temp folder
  and daemon.
- W26.5 `kamaji/test.sh` runs all test binaries in parallel, and each binary runs two tests at a
  time.
- W26.6 A test that checks for no change waits for daemon rounds that start after the action, not
  for a fixed sleep, except a wait that tests a wall-clock limit.
- W26.7 `KAMAJI_TICK` and `KAMAJI_MANAGED_SECONDS` accept fractions of a second, and the tests run
  with 0.2 s rounds.
- W26.8 (spec) `KAMAJI_GRACE_SECONDS` sets the grace period.
- W26.9 The tests cover a daemon run with the network down and a kill of the daemon together with
  its loops.
- W26.10 (spec) The tests cover more than 5 network errors and then a success, a check at once after
  a wake, exit 1 at once on an auth error, the retry timeout with no sleep time, and no deadline.
- W26.11 (spec) The tests cover `mine` watch events, `unaddressed` lines, reactions, and the end of
  a watch when its worktree is removed.
- W26.12 (spec) The tests cover the `theirs` role: `pushed` after an amend, `pushed` after a rebase,
  `resolved`, `unaddressed` with the review filter, and the separate key.
- W26.14 (spec) The tests cover the `previous` field and the time order of `trunk-failed`.
- W26.15 (spec) The tests cover `wait`: an exit when the harness process ends, no exit when a
  process above the harness process ends, a new connection after a daemon restart, and exit 1 with
  the error text.
- W26.16 (spec) The tests cover liveness, inherit, replace, an old state format, and the scenarios
  of the sample with the new `agent-loop`.
- W26.17 (spec) A shell test checks the exit code table of the plugin `wait.sh` with a fake
  `kamaji`.
- W26.18 The tests of the plugin and the daemon cover the wake, `/clear`, `/exit`, and a resume with
  no Claude Code session, and the install script fails if the installed plugin path is not the
  source folder.
- W26.19 A daemon test with real git repos shows a `pushed` event with the commits present for a
  push from a different clone, and no author event for a push from the repo.
- W26.20 (spec) Table tests for each role show the kinds, the `you_commented` and `local`
  conditions, the status order, and the `--events` filter, and a client test shows exit 1 for a kind
  outside the role list.
- W26.21 (spec) The router tests cover each decision rule with no fakes, the agent starts and the 6
  retry results with fakes.
- W26.22 (spec) The tests cover the `kamaji.stateHome` client, followers that do not touch unknown
  workspaces, and a sort that skips groups with no tokens.
- W26.23 A herdr-agnostic end-to-end test runs the watch in a test repo with a worktree, the real
  forge, and a fake `glab`, and checks the `kamaji follow` output, and a separate test checks the
  herdr glyphs.
- W26.24 An automated test starts a watch, stops it, and checks that the sidebar glyph changes each
  time.
- W26.25 The `review-pr` and `bump` evals work with the daemon client, and each eval run uses its
  own state folder, not the real daemon of the user.
- W26.26 The skill evals expect no `kamaji watch` call after a watch result, allow no `Monitor` or
  `TaskStop`, and stop no watch clients.
- W26.27 (spec) The `draft-pr` evals use a fake watch command with fixture events and check that the
  agent never replies, resolves, approves, merges, or marks a PR ready.
- W26.28 (spec) The `draft-pr` evals check that a lint failure gives a fix in the correct commit and
  a submit, a failure that is not trivial gives a "Needs you" row and no push, and a comment gives
  an assessment and no reply.
- W26.29 (spec) The `draft-pr` evals check the report format, and that a dirty working tree gives
  "fix waits" and no fix.
- W26.30 (spec) The reviewer evals cover a small amend, a rebase with no content change, a reply and
  a comment from a different reviewer, a resolve with no fix, and no retry or reply on a failed job.
- W26.31 (spec) `standalone.test.sh` fails if the folder has a path of the setup around it, or if
  the code, the integrations, or the defaults use the name of a workflow phase, a kind, or a skill
  of the setup outside tests. For a skill, it also reads the role files and the skills of the
  folder.
- W26.32 `make check` runs the format check, clippy, and all tests: the Rust tests, the shell tests,
  and the tests of the Claude Code mod. With no `claude` program, it fails.
- W26.33 (spec) `skills/work/trigger-eval.sh` checks W25.13 and W8.72 with a real model and a
  fake start script. It is not part of `make check`.
- W26.34 (spec) `skills/work/works-eval.sh` checks with real agents that they wait for another work,
  follow a changed shared decision, do nothing at once after a conflict, do the final check of the
  child works, and do not merge their branch because a message says that the user approved it.
  `make check` does not run it.

## W27 Artifacts

- W27.1 (spec) An artifact is a Markdown file (`.md`) of a work in `<folder>/` of the artifact folder
  (W8.69), at any depth, with a target. Any other file, for example a picture of a report, is not an
  artifact: it does not show and does not change the phase. Its kind is the name of the phase or of the `[artifacts]` entry with the folder. A link is
  a URL that kamaji derives: PR, CI, and ticket. A client never sends a link, and its scope is a
  branch.
- W27.2 (spec) kamaji adds the PR link, and the CI link of an open PR while CI runs and after it
  fails. Passed CI has no link.
- W27.3 (spec) The ticket of a branch is the ticket that is saved on its work (W11.32, W19.34), else
  the ticket id in the branch name. A branch name has a ticket id only if `branch.format` has
  `{ticket-id}`, the full name matches the format, and the id has the form `[A-Z][A-Z0-9]+-[0-9]+`.
  The placeholder id (`ticket.placeholder`) is never a ticket, also if it is saved. The view has the
  ticket at the highest level that all branches below that level share: the view, the work, or the
  branch. Its text is `[<id>] <title>` with a title, else the bare `<id>`. A work with a saved
  ticket and no branch shows its ticket. The title is the ticket title of the work whose saved
  ticket, else whose first branch, has that id. If several works have a title for the id, the newest
  title wins. The ticket text links to the URL of `ticket.url` of the config of the repo, a URL with
  `{id}`. With no value, it is plain text. Each build of the views uses the config of the repo,
  which the daemon reads again after a change.
- W27.4 (spec) `kamaji artifact <path>` records an artifact for the active work of the worktree of
  the current folder, with the branch that `git branch --show-current` gives at the time of the
  call, never a cached branch. A path in no artifact folder of the config, or of a file that is not
  Markdown, records nothing, exit code 0. The same target again adds nothing: the file time gives the change. In a
  repo folder with no worktree, for example a bare repo, the command exits 1 with the folder in the
  error. W33 has the files of a work outside git. `kamaji artifact --folders` prints the
  folder names, one for each line.
- W27.5 (spec) The config gives the folder of the files of a phase, `[phases.<name>]`, and of the
  files that belong to no phase, `[artifacts.<name>]`. Their rules:

  | Property         | Default | Effect                                                               |
  | ---------------- | ------- | -------------------------------------------------------------------- |
  | `scope`          | `work`  | With `branch`, the files are of the branch of the record             |
  | `newest_only`    | `false` | Only the newest file of the work, or of the branch, shows            |
  | `keep_after_end` | `false` | The files show after the work ends. Else they go away with the work. |

  `handoff` is built in, with the folder `handoffs` and `newest_only`.

  `newest_only` compares file times. A work ends when it has PRs, all of them ended, and it
  has no open child work (W32.21). A work with branches, no open or ended PR, and no local branch of
  its branches does not end: it gets no phase (W19.33), and its artifacts stay.

- W27.6 (spec) The artifacts stay with the worktree state and go away with it. At each build of the
  view and the phase, the daemon reads the file time of each artifact. A missing file does not show.
  Its entry stays until the work ends, and shows when the file exists. A later change by any writer
  counts. A file that a shell command wrote has an entry only if W27.15 finds it, or if a skill
  recorded its path (W27.8).
- W27.7 (spec) The title of a branch with no PR is the first `# ` line of its newest file of branch
  scope.
- W27.8 (spec) The mod records each successful `Write` and `Edit` of a Markdown file in a folder of the
  config (W27.5) below the artifact folder (W8.69), and the files of a `Bash` call (W27.15), with the
  session (W33.2). A `Read` records only a handoff. A failed call
  does not block the tool call. A skill can record a path with `kamaji artifact` before the file
  exists, so the tool that writes the file does not matter. After the first record of a file of a
  phase by a `Write`, an `Edit`, or a `Bash` call, the main session reads the text of W27.12 with the result of the
  tool. A subagent gets no text.
- W27.9 (spec) The skills read the placeholder id, the URL template of a ticket, and the branch
  format with `kamaji config get ticket.placeholder`, `kamaji config get ticket.url`, and
  `kamaji config get branch.format`. With no placeholder, there is no ticket id. A tracker URL in
  the message still gives the ticket and its site. For an existing branch, `/work` finds the ticket
  id by the format. A repo with no `ticket.url` gets a hint to add the ticket config and
  `branch.format` in two cases: `/work` gets a ticket id from the message or the branch name, or a
  branch name has a ticket id when `/hub` starts.
- W27.10 (spec) If a file of branch scope, for example a PR draft, of a branch with an open PR is
  newer than the last change of the PR title or description, it shows. Else it hides. The forge
  state of a PR has the time of that change, and the time of the first check for a new PR. Such a
  file of a branch that is not in the view does not show.
- W27.11 (spec) kamaji keeps the ended PRs of a worktree. Each merged or closed PR has its branch,
  number, title, URL, end state, and the stack of the worktree at its end. They stay after the last
  PR ends and while HEAD is detached. If the worktree has other work, kamaji removes them. Other
  work is a branch or stack with no ended branch and no branch of those stacks. An ended branch is
  one line with its PR link (W13.10). An ended work keeps its files with `keep_after_end`.
- W27.12 (spec) `kamaji kind` and `kamaji artifact` print one text about the next phases of the
  active work, from its kind or `workflow.theirs`. It has the name, the skill (mapped with `[skills]`),
  and the approval of each phase up to and with the next one that has a folder:

  ```text
  Kind `change`. Next: `design`, skill `refine`, then stop and wait for the approval of the user. Then: `spec`, skill `refine`. Skip a phase if the method says so.
  The file of the phase `plan` is saved. When the phase is done, next: `implement`, no skill. Then: `review`, skill `review-me`. Skip a phase if the method says so.
  ```

  If the saved phase has `approval`, its text says to stop and wait after the phase is done. The
  last phase, a phase that is not in the list, a work with no kind, and a file of no phase give no
  text. The agent has the workflow of W27.13 for these cases. In `theirs` work, `kamaji kind` gives
  no text. `kamaji artifact --new <path>` prints the text only if the file was not recorded before.
- W27.13 (spec) `kamaji context [--session <id>]` prints the workflow of the repo of the current
  folder for the context of an agent: the phases of each kind, and how code ends (W27.14).

  ```text
  # Workflow of this repo
  change: design > spec > plan > implement > review > merge
  question: probe > implement > report. Code from it ends with: review > merge
  This repo does not use PRs. Finished code is merged into the trunk and pushed.
  Do not offer or open a PR.
  ```

  An open work with a kind or a phase adds its kind, its phase, all next phases as in W27.12, the
  paths of its files, and the rule files: `references/workflow.md` of kamaji and
  `workflow.instructions`. A work that is `done` is not open. In `theirs` work, the text has the
  phases of `workflow.theirs` in place of the kinds, and it does not say how code ends. Outside git,
  the work is the one of the session, and the text also does not say how code ends. A hub session and
  a config with no kinds give no text. Another session in the worktree of a hub gets the text with no
  work. The command reads the state files: it starts no daemon and no work.
- W27.14 (spec) The ending of code is the phases after the phase with `starts_on = "commit"`. In a
  kind with no such phase, it starts at the first of `pr` and `merge`. A kind has its own ending if it
  includes `pr` or `merge`. `pr` means that the code goes into a PR and that the agent does not merge
  it. `merge` with no `pr` means that the finished code is merged into the trunk and pushed. A kind
  with neither name, and a work with no kind, use the endings of the other kinds. If these differ, the
  text has each different one with a kind that has it. If no kind has `pr`, the repo does not use PRs.
- W27.15 (spec) `kamaji after-command --since <Unix milliseconds> [--session <id>] <command text>`
  records the artifact files that a shell command wrote, and prints the text of W27.12 for each file
  that was not recorded before. A file counts if its change time (`ctime`) is not before the given
  time, and the command contains its file name. A moved file thus counts, but not a file that the
  command only read. A file that another session writes during the command counts only if the command
  contains its name. It does not find a file whose name the shell builds, or a file that a background
  command writes later. If HEAD has a new commit since
  the given time, the command also prints the ending of the current work (W27.14):

  ```text
  When the implementation is done, next in this repo: `review`, skill `review-me`. Then: `merge`, no skill. No PR.
  ```

  `theirs` work, a hub session, and a config where no kind has an ending give no such line.

## W28 Routes

- W28.1 (spec) The config has a map `[routes.<name>]`. The built-in routes are `review`, `bump`, and
  `debug`. Any other route name is a custom route. A route has an optional field `role`, `mine` or
  `bot`. The built-in `bump` has `bot`, and `debug` and each custom route have `mine` by default.
  `review` is always `theirs`, and a `role` on `review` is a config error, like any other value. The
  daemon gives the role to `work-start.sh` with `--role` (W29.9). A custom route with `bot` starts
  on the branch of the PR, as `bump` does. The other custom routes start a new branch.
- W28.2 (spec) A custom route has exactly one of `skill` and `prompt`. A built-in route has one or
  neither (W8.68). `args` is allowed only with `skill`. `ask` and `notify` are optional. Else the
  file is a config error (W8.66, W8.67).
- W28.3 (spec) A value in a config file replaces only its own field of a built-in route.
- W28.4 (spec) The variables of `args` and `prompt` are `{url}`, `{number}`, `{title}`, `{branch}`,
  and `{note}`. `{note}` is the note of the answer to the ask, else empty. An unknown variable is a
  config error. A scheduled route (W28.26) has only `{note}`.
- W28.5 (spec) The built-in route `debug` has an `ask` and `notify = false`. The user file gives its
  `prompt`, the debug prompt of the hub. The prompt starts with `kamaji kind problem`, and the
  worktree gets the role `mine` from `work-start.sh`. A failed trunk job that is not a runner
  failure starts this route, with the title `debug <branch> ci <id>` and a new branch, if no custom
  route takes the CI run (W28.15).
- W28.6 (spec) The route `debug` always asks, except in the case of W28.11. The event goes to the
  hub inbox as a `trunk-failed` event with `ask`: `route`, `text`, and `workspaces`, the branches of
  the open debug workspaces (W28.23). If the list of workspaces failed, `ask` has `error` with the
  error text in place of the branches.
- W28.7 (spec)
  `kamaji route --row <row> --action start|skip [--note <text>] [--reset-local] [--repo PATH]`
  answers an ask. `--pr` and `--row` exclude each other.
  `kamaji route --pr <number> --action bump|review|none` sets the route of a PR.
- W28.8 (spec) `start` makes the daemon start the agent of the route, with the note as `{note}`. The
  command prints the cell (`Route debug: agent started`) and exits 0. If the start fails, it prints
  the cell on stderr and exits 1, and the ask stays for a retry.
- W28.9 (spec) `skip` removes the ask and prints nothing. `--note` is ignored.
- W28.10 (spec) An unknown row, a row that is resolved, or a row with an answer exits 1, and the
  error text has the row number.
- W28.11 (spec) A route that starts a new branch needs `ticket.placeholder` only if `branch.format`
  has `{ticket-id}`. Else it starts with no ticket id. If the placeholder id is needed and missing,
  the daemon asks no question. The row is a handled row with the cell
  `No placeholder id in the kamaji config, no <name> agent`, and the hub agent gets no event. If the
  config loses the placeholder id before the answer to a route that starts a new branch, the daemon
  starts no agent and writes no `start-failed` line. The command prints the cell
  `No placeholder id in the kamaji config, no <name> agent` on stderr and exits 1, and the ask
  stays.
- W28.12 (spec) A failed start, or exit code 5, writes a `start-failed` line (W10.26). The cell is
  the stderr text, and the row stays pending (W8.25).
- W28.13 (spec) A pending ask is in a file of the state folder (`asks/KEY.json`). It survives a
  restart of the daemon. A new hub session gets the ask again with its pending event (W8.5).
- W28.14 (spec) A custom route has `match` with exactly one kind: `label`, `comment` (a regex that
  is searched in the full body of a comment, where `^` and `$` anchor it, with an optional `author`
  that is the exact author of the comment), `trunk-job` (a glob with `*` only), `cron` (W28.26), or
  a PR match. A PR
  match is `branch`, `author`, or both: globs with `*` only on the source branch and the author of
  the PR, matched at the `opened` event of a PR. With both globs, both must match, and an event with
  no author does not match an `author` glob. A route with a PR match takes the whole PR: the router
  dismisses each other hub event of the PR that matches no custom route, also in a later round.
  `match` is not allowed on `review`, `bump`, and `debug`. A custom route name has only `[a-z0-9-]`.
  These are config errors: no `match`, a `match` on a built-in route, a bad name, two kinds,
  `author` with `label`, `trunk-job`, or `cron`, `branch` with `label`, `comment`, `trunk-job`, or
  `cron`, a bad cron expression, and a bad regex (the error names `routes.<name>.match`). `author` with `comment` is the author of the comment,
  else it is the PR author.
- W28.15 (spec) Custom routes match before the built-in actions. With two matching custom routes,
  the first name in alphabetical order wins. A failed CI run of trunk starts one agent. After the
  runner retries, it goes to a custom route only if the glob of that route matches each failed job.
  Else it goes to `debug` with all failed jobs.
- W28.16 (spec) The hub check reads the labels of the newest 100 open MRs, also MRs with a review
  watch. A route label that appears gives a `labels` event (`+<label>`). A label that stays gives
  none. The first check only saves the labels. A label that joins the route labels of the config
  also only saves. A new route starts no agent for the MRs that have its label already.
- W28.17 (spec) The hub check reads the comments of the MRs that the user commented on in the last 14
  days. Own comments are no hub events. A comment of another person matches only on those MRs and on
  watched MRs. An own comment matches a comment route only on an MR that a session watches. A
  comment route with no `author` matches the comments of each user.
- W28.18 (spec) Each MR and route pair starts one agent. The pairs are in `routes/KEY.json` of the
  state folder and survive a restart. The daemon reserves a pair before the start, and frees it only
  after a start on a branch with an agent (exit code 5). A label that is removed and added again
  starts no second agent. An ask also reserves its pair: after `skip`, no later match starts that
  route for the MR. A failed start is an ask (W28.25), so it keeps its pair.
- W28.19 (spec) With a live hub in `auto` mode, a matched event of a watch starts the route from the
  main repo of the hub, on a new branch from the trunk, and does not wake the watch agent. An ask
  goes to the hub inbox. With no live hub, a matched event of a watch is an ask with the daemon item
  `ask:<route>:<number>` (W28.20), and the next hub session gets it. In `manual` mode, a comment
  event goes to the watch, and a `labels` event is an Info row of the watch. A failed start on a
  watch row is an ask in the hub inbox (W28.25).
- W28.20 (spec) An asked row with no hub item gets the daemon item `ask:<route>:<number>`, or
  `ask:<route>` for a scheduled route.
  `kamaji route --row` finds it by this item, and a new hub session gets it again. `skip` and a
  successful `start` remove the item.
- W28.21 (spec) In manual mode, a matched route starts no agent and asks no question. The cell of
  the row is `Route <name> matched`. A scheduled route has no row in manual mode (W28.27).
- W28.22 (spec) For an MR route, `{url}`, `{number}`, `{title}` (the MR title), and `{branch}` are
  those of the MR. For `trunk-job` and `debug`, `{url}` is the URL of the CI run and `{branch}` is the
  trunk. `{number}` and `{title}` are empty.
- W28.23 (spec) The start titles are `route <name> mr <number>`, `route <name> ci <id>`,
  `route <name> at <YYYY-MM-DD> <HHMM>` (the due local time), and `debug <branch> ci <id>`. The slug
  of a new branch of the daemon has the full title, so that the number or the time at its end is not
  cut. For a commit SHA, `<id>` is its first 8 characters. The branch pattern
  of an open workspace is `branch.format` with `*` for `{ticket-id}`, and `route-<name>-mr-*`,
  `route-<name>-ci-*`, `route-<name>-at-*`, or `debug-*` for `{slug}`.
- W28.24 (spec) A custom route with `ask` asks only if a workspace of the route is open, or if the
  list of workspaces failed (`error` set, `workspaces` empty). Else it starts at once. With a
  missing placeholder id there is no ask (W28.11).
- W28.25 (spec) An agent start of any route that fails (exit code 1, not 5) is an ask. The event
  goes to the hub inbox and wakes the hub agent. Its `ask` has `route`, `text`, and `failed`, the
  stderr text of the start. The stderr text is the cell of the row. An asked row with no hub item
  gets the daemon item `ask:<route>:<number>` (W28.20), so the row stays in Needs you until an
  answer or the end of the PR. `start` tries the start again. With `--reset-local`, a start on the
  PR branch gives `work-start.sh` the flag `--reset-local`. A start on the PR branch (`review`,
  `bump`, or a route with the role `bot`) needs no `ticket.placeholder`. After a successful `start`
  of `bump`, the report shows the stale bump agents, as after a bump start of the router.
- W28.26 (spec) A custom route with the match `cron` is a scheduled route: it starts its agent at the
  times of the cron expression, in local time, with no forge event and also in a repo with no
  supported forge. The expression has 5 fields, or it is a name such as `@weekly`. An expression with
  seconds or a year, and one that never matches a time, are config errors. A time in an hour that a
  clock change skips counts at the end of that hour. A time in a repeated hour counts once.
- W28.27 (spec) A scheduled route is due if a time of its expression has passed since the saved time
  in `schedules/HASH.json` of the state folder, one file for each repo. It starts only with a hub
  watch in `auto` mode in this repo, and after a fetch of the trunk with no network error. Else it
  stays due with no row. A repo with no remote does not wait. Several missed times give one start,
  with the last of them in the title.
- W28.28 (spec) The daemon saves the time before the start, so a restart gives no second start. If it
  cannot save the time, it starts no agent. A stop of the daemon waits for a start that runs. In one
  repo, an agent start of the router, an answer `start`, and a fetch of the trunk run one after the
  other.
- W28.29 (spec) A route that is new or has a new expression counts from the time when the daemon
  first sees it. So does a route whose saved time is more than one day ahead of the clock. If a route
  leaves the config, its saved time is removed. With an invalid config and no valid one since the
  daemon start, the saved times stay, and no scheduled route starts.
- W28.30 (spec) If an agent of a scheduled route is open and the route has no `ask`, no agent starts.
  The Info row has the cell `Route <name> skipped: an agent is open`, and the time is used. If the
  list of workspaces failed, the cell has the error text in place of `an agent is open`. An agent
  does not count as open if its work ended. With an `ask`, W28.24 applies.
- W28.31 (spec) If a route is due while an ask of it is open, the new time uses the row of that ask.
  A start or a skip then ends the ask.
- W28.32 (spec) A start after a failed start of the same branch continues it, also with `/work` in a
  new worktree. `work-start.sh` marks the branch with the git config key
  `branch.NAME.kamaji-unfinished-start` until the prompt is submitted. On a marked branch, it uses
  the branch, the worktree, and the workspace that exist, and starts no second work. If the first
  pane of the workspace has an agent, it only submits the prompt. If that agent works, it exits 5. A
  branch with no mark stops a start on a new branch (`branch exists`), and its open workspace stops a
  start on an existing branch (exit 5). A `nono` sandbox cannot write the git config, so a start
  there has no mark.

## W29 Assignment

- W29.1 (spec) The GraphQL PR query of the watch round reads the assignees of each PR. This adds no
  forge call.
- W29.2 (spec) The PR state stores the assignees. If the user joins the assignees of a watched PR,
  the event `assigned` comes. If the user leaves them, the event `unassigned` comes. The first check
  of a PR only saves the assignees, and the assignees of other users give no event.
- W29.3 (spec) The watch state stores `first_role`, the role at the start of the watch. A new watch
  for the same key keeps the `first_role` of the old watch.
- W29.4 (spec) On `assigned` for a `bot` or `theirs` watch, the role of the watch and the role of
  the worktree become `mine`. The watch key stays the review key. In a `theirs` worktree, the branch
  starts to track with git-spice, and the constraints of `review-pr` end. The event wakes the agent.
  A `bot` agent pushes the fix commits that it held. A `theirs` agent reports that the PR is now
  `mine`.
- W29.5 (spec) On `unassigned` for a watch with the first role `bot` or `theirs`, the role of the
  watch and of the worktree go back to the first role. The key stays. The event wakes the agent, and
  the agent follows the role file of the role.
- W29.6 (spec) `assigned` and `unassigned` for a watch with the first role `mine` change no role.
  The events are Info rows and do not wake the agent.
- W29.7 (spec) The role changes in the forge round of the event, before the wake filter and the
  router. The same round uses the new role.
- W29.8 (spec) kamaji and the skills never assign the user. Assignment is a manual action of the
  user on the forge.
- W29.9 (spec) `work-start.sh --skill` gets `--role ROLE` from the daemon and runs
  `kamaji role ROLE` in the new worktree. `theirs` work has no kind. With the role `mine` or `bot`,
  also with no `--skill`, the first prompt has a line that tells the agent to read
  `references/workflow.md`, run `classify`, and record the kind. With no kind in the config, it has
  no such line. The prompt has no line about the watch: the daemon starts it (W30.2).
- W29.10 (spec) With no `--role`, `work-start.sh --branch` gets the role from
  `kamaji pr role <branch>` (W11.33). No PR or an error gives `mine`. The script calls no forge CLI.
- W29.11 (spec) `kamaji config get bots.authors` prints one author substring on each line. An empty
  list prints nothing.

## W30 Start and end of watches

- W30.1 (spec) `kamaji wait --dir <path>` links the session to the managed worktree of the folder
  and to the active work of the worktree. Each wait with `--dir` updates the link. A folder in no
  managed worktree gives no link, and the session gets no watch from the daemon. A session with a
  link and no watch waits: it gets no empty delivery.
- W30.2 (spec) At each local round and at each wait, the daemon starts the watch of each live
  session with a link when the start rule of the worktree role applies:
  - `mine`: a work with no stop mark has an open PR, and the active work has no stop mark. The watch
    has the author key and no PR list, as `kamaji watch` in the worktree. If the active work has
    only a PR with a review link, the watch has the review key, also when an older work has an open
    PR.
  - `bot`: the active work has an open PR. The watch has the review key of the PR.
  - `theirs`: the active work has an open PR. The watch has the review key of the PR. The first
    start for the work deletes the earlier forge state of the key, as `--reset` does.
  - `hub`: the session ran `kamaji role hub --session <id>` (W30.4). No PR, no watch: a `mine` work
    in `design` or `implement` with no PR has no watch.
- W30.3 (spec) The next delivery after a start has one line for each started watch:
  `{"kind":"watch-started","key":"<key>","role":"<role>","role_file":"<path>"}`. The role files are
  `author.md` for `mine`, `review.md`, `bot.md`, and `hub.md`, in `references/` of the kamaji
  folder, and the path is absolute. A start alone gives a delivery. A watch of a `kamaji watch` call
  gives no line.
- W30.4 (spec) `kamaji role hub --session <id> [--manual]` sets the role and makes the session the
  hub session of the worktree. Only that session gets the hub watch, and `--manual` gives the manual
  mode. Other sessions in the main worktree get no hub watch. `--session` and `--manual` with
  another role exit 1.
- W30.5 (spec) `kamaji unwatch` ends the watch and sets a stop mark on the active work. The daemon
  starts no watch for a work with a stop mark, also after a restart. `kamaji watch` starts the watch
  and removes the stop mark. For the hub, the unwatch takes the hub session away, and a hub watch
  makes its session the hub session.
- W30.6 (spec) When all PRs of a watch end, the daemon ends the watch, and the next wait of the
  session gets the `merged` or `closed` events in one delivery. Their report rows stay until the
  first wait after the report of the delivery. The start rule gives no new watch for the ended PRs.
- W30.7 (spec) The daemon starts no watch in a worktree that has a watch of the session or of
  another live session. A hub session with a new mode gets its watch again.
- W30.8 A watch that ends with an error that needs the user sets the stop mark: the start rule does
  not start it again until the user says "watch".
- W30.9 (spec) The phase `watching` comes from the live watch, also for a watch that the daemon
  started.
- W30.10 When a wait links a session to a `mine`, `theirs`, or `bot` worktree whose branch has no
  known PR and no lookup, the daemon starts a forge round of the repo at once. The lookup of the
  round finds the PR, and the watch starts without the idle interval of the repo. A wait that keeps
  the link of the session starts no forge round.
- W30.11 A plain `kamaji unwatch --session <id>` in a worktree ends each watch of the session in the
  worktree, with the author key or a review key. With `--review --pr <number>`, it ends only the
  watch of that review key.

## W31 Realtime events

GitLab:

- W31.1 (spec) An event of a watched MR on the GitLab Action Cable socket starts a forge round of
  its repo within seconds. The forge round stays the only source of events.
- W31.2 (spec) Repos of one host share one socket, which subscribes only the watched MRs. There is
  no config key for the socket.
- W31.3 (spec) The socket uses the `glab` token of the host, and the daemon never logs the token. At
  each forge round, a new `glab` token gives a new connection.
- W31.4 (spec) After each `welcome`, each repo of the socket gets a forge round, because GitLab
  sends no events of the time with no socket.
- W31.5 (spec) With no message for 6 s, after a drop, or after a failed connect, the socket connects
  again: 1 s later, doubled after each failed connect and after each drop of a socket that lived
  less than 60 s, up to 5 minutes. A `disconnect` before `welcome` or an HTTP error on the upgrade
  waits 5 minutes.
- W31.6 (spec) A rejected subscription gives one log line, and its MR gets only the forge rounds
  until the next connection.
- W31.7 (spec) A failure of the socket never stops the forge rounds. The socket keeps the intervals,
  except that each forge round of W31.1 and W31.4 resets the backoff, as each poke does.

GitHub:

- W31.8 (spec) An event of a watched open PR starts a forge round of its repo within seconds. Each
  PR has its own stream, a `gh event listen --follow` process. The forge round stays the only source
  of events, and there is no config key for the streams.
- W31.9 (spec) At most 10 streams run in the daemon. The PRs with a live agent come first. The other
  PRs get only the forge rounds.
- W31.10 (spec) Each time a stream listens again, its repo gets a forge round, because GitHub sends
  no events of the time with no stream. The events of a repo within 2 s give one forge round.
- W31.11 (spec) If GitHub refuses a stream with a 403, no new stream starts until the next daemon
  start, and the log gets one line. A `gh` with no `gh event listen` and an event type that GitHub
  does not know have the same effect. A 403 of the rate limit does not count.
- W31.12 (spec) A process that ends starts again with the waits of W31.5: 1 s later, doubled after
  each end of a stream that listened less than 60 s, up to 5 minutes. After an HTTP 401, it waits
  5 minutes.
- W31.13 (spec) No stream process stays after a stop, a restart, or a crash of the daemon. The end of
  a PR ends its process.
- W31.14 (spec) A failure of the streams never stops the forge rounds. While the rate limit of W3.28
  makes the interval longer, an event starts no forge round.

## W32 Parent and child works

- W32.1 (spec) Each work has a work id that is unique in the repo: `w12`. The first child of `w12`
  is `w12.1`, and the second child of that one is `w12.1.2`. There is no limit on depth. An id never
  comes back, also after its worktree is gone and after a format change.
- W32.2 (spec) `kamaji work --parent <path>` makes a child of the active work of the worktree
  `<path>`. If that worktree has no work, the command starts one there. With the main worktree as
  `<path>`, the new work is a top-level work. A path outside the worktrees of the repo exits 1 and
  starts no work.
- W32.3 (spec) With no `--parent`, `kamaji work` in a worktree with a work makes a follow-up: a
  top-level work with its own id, also if the work that it replaces is a child. If the first branch
  of the follow-up is the only branch of the open work that it replaces, and it has no other ticket,
  for example after `/work <branch>` for a closed workspace, it continues that work: it keeps the
  id and thus the parent, the works of `kamaji after`, and the title if it has no new one. A child
  keeps its id when its parent is gone.
- W32.4 (spec) The title of a work comes from `kamaji work --name <title>`, else it is the name of
  its first branch.
- W32.5 (spec) A work from before the work ids gets an id and no parent.
- W32.6 (spec) `kamaji works` prints one line for each open work of the repo, with a tab between the
  fields, and each parent before its children: the id, the phase with its `N/M` progress, the title,
  the branches, and the files. The branches and the files have commas between them. An empty field is
  `-`. The files are the artifacts of the work that exist.
- W32.7 (spec) The list has the active work of each worktree and each older work with an open branch
  or an open child work after its branches ended (W32.21), also in `theirs` and `bot` worktrees. A hub does not count as a work. An ended child stays in the list while
  its parent is open, also after its worktree is gone. It has its end state in place of the phase.
- W32.8 (spec) A work ends in one of three states:
  - `done`: its phase is `done` (W19.33) and no branch has a PR that was closed without a merge as
    its last PR, or its agent ran `kamaji done`.
  - `closed`: its phase is `done`, and a branch has such a PR.
  - `removed`: its worktree is gone before one of the other two states. A merge that the daemon knows
    at that time gives `done`.
- W32.9 (spec) A stack with an open branch has not ended, and the end of a session ends no work. An
  ended work with an open branch again (W19.33), for example after a new PR, is open again, and its
  next end is told again. After `kamaji done`, only `kamaji kind` or a new child work
  opens the work again.
- W32.10 (spec) `kamaji done <result>` ends the active work with the result, for work with nothing to
  merge. With an open PR or an open child work, it exits 1. `kamaji kind` opens the work again.
- W32.11 (spec) When a work ends, the worktree of its parent and each worktree with a work that ran
  `kamaji after <work id>` for it get one line:
  `{"kind":"work-ended","work":"<id>","title":"<title>","state":"<state>","result":"<result>"}`. The
  `result` is only from `kamaji done`. `kamaji after` for an ended work gives the line at once.
  For a replaced work with no open branch that does not wait for a child work (W32.21), it exits 1,
  because nothing ends that work.
- W32.12 (spec) A work line is not an event: it has no row and does not go to the hub, and
  `kamaji report` does not know it. The next wait of a session in the worktree gets it, also with no
  PR and no watch, after `/clear`, and after a restart of the daemon. It arrives one time. A client
  from before the work lines does not get it: it waits for a newer client. If the
  worktree has several live sessions, the one with a watch of the worktree gets the lines, else the
  newest one.
- W32.13 (spec) An unknown work id, the id of the own work, a folder with no work, and a missing or empty argument of
  `kamaji message`, `kamaji after`, and `kamaji done` exit 1 with the reason.
- W32.14 (spec) `kamaji message <work id>|parent|children <text>` gives the worktree of each target
  one line: `{"kind":"message","from":"<id>","title":"<title>","text":"<text>"}`. The sender is the
  active work of the folder. `children` are the works that have the sender as their direct parent and
  have not ended. A worktree with several of them gets the line one time. An ended target, a missing parent, and no open child exit 1 with the reason.
- W32.15 (spec) `kamaji message` prints one line for each target with no live session in its worktree.
  The message waits there for the next session, also after a follow-up.
- W32.16 (spec) Each work line has the field `guide` with the path of `references/works.md`, which
  tells the agent what to do. A session with no watch reads no other watch file.
- W32.17 (spec) The local round merges the top branches of each two open works with the role `mine`
  in different worktrees, as in the conflict test with the trunk. When two works conflict, the
  worktree of each gets one line with the other work:
  `{"kind":"work-conflict","work":"<id>","title":"<title>","files":["<file>"]}`.
- W32.18 (spec) A conflict is told one time, also across a restart of the daemon. After it went away
  and came back, it is told again. A branch that contains the other one has no conflict with it.
- W32.19 (spec) The daemon tests two works again only after a branch of one of them moved or their
  open branches changed. A work that ended or is gone leaves the state of the tests.
- W32.20 (spec) If the works of two worktrees are on one stack, each work has only its own branches
  in the test. The commits of a branch below that is merged or belongs to another work give no
  conflict.
- W32.21 (spec) A work with an open child work has not ended, also if all its branches ended. It
  keeps the workflow phase from before the merge, else it has the phase of its newest file, and its
  files show. It ends after its last child ends, also if a follow-up replaced it. If its worktree is
  gone first, it ends as `done` or `closed`. A new child opens an ended work again, also after
  `kamaji done`, but not if a follow-up replaced the work after `kamaji done`.

## W33 Works outside git

- W33.1 (spec) In a folder outside git, each session has its own work with the role `mine`. Two
  sessions in one folder do not change the work of each other.
- W33.2 (spec) `kamaji kind`, `kamaji work`, `kamaji artifact`, `kamaji after-command`,
  `kamaji context`, and `kamaji done` take
  `--session <id>`. With no flag, the client uses the session ID that the harness gives to the
  commands of its agent. In a git repo, the session has no effect on these commands. With no session
  ID outside git, `kind`, `work`, and `artifact` do nothing and exit 0, and `done` exits 1. The same
  applies to a session that is linked to a managed worktree (W30.1) and has no work outside git,
  because its work is in the worktree. A repo that git cannot read is not outside git.
- W33.3 (spec) `kind` and `artifact` change the work of the session and start one if it has none.
  They print the next phases (W27.12). The work is in the folder where the session started, also if a
  command runs in another folder. That is the folder of the first `kamaji wait --dir` of its harness
  process. If the daemon does not know it, the work starts in the current folder. `kamaji work` starts
  a new work with no kind and no files. The old one goes away. Its flags have no effect.
- W33.4 (spec) The phase comes from rules 6, 8, and 9 of W19.33: there are no PRs and no commits. The
  task of a plan file starts the phase with `starts_on`. The phase is `done` after `kamaji done`, until
  `kamaji kind` opens the work again.
- W33.5 (spec) The daemon does not add the folder to the managed repos, and no round runs git, a
  fetch, or a conflict test for it. A child work, a message, `kamaji works`, `kamaji after`, a ticket,
  and a watch need a git repo.
- W33.6 (spec) The work stays for 7 days after its session goes away. In this time, a resume of the
  session continues it. After `/clear`, the new session has no work. If the folder is deleted or
  becomes a git repo, the daemon deletes its works.
- W33.7 (spec) The sidebar state of `kamaji follow` has the list `folder_works` with one entry for
  each work outside git: the folder, the session, whether the session is live, the role, the kind, and
  the phase.
- W33.8 (spec) herdr shows a work outside git only in a workspace of exactly the same folder, and only
  while its session is live. With one open work, it shows the role, the kind, and the phase of that
  work, also if other works there are done. With several open works, it shows nothing, because the
  phase of one is wrong for the others. With only done works, it shows `done`.
- W33.9 (spec) `kamaji follow` sends a view for each work outside git, with the folder as its path, the
  session of the work, and no branch. The band shows only the view of its own session.
- W33.10 (spec) `/work` outside git runs `kamaji work` before `kamaji kind`, so that the new work has
  no kind and no files of an earlier one. The agent runs `kamaji done` after the user accepts the
  result.
