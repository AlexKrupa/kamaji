# kamaji

`kamaji` keeps the local git state and the GitLab state of each managed repo and worktree, with or
without an agent session. The daemon starts and ends the watch of an agent session from the state of
its work, and `kamaji watch` saves a watch by hand. `kamaji wait` waits, then prints the new GitLab
events (comments, failed pipelines, approvals) as JSON lines. The build and the tests are in
"Development". The behaviors that the user asked for are in [REQUIREMENTS.md](REQUIREMENTS.md).

The terms of this README are in the [glossary](GLOSSARY.md).

## Install

kamaji runs on macOS. It needs cargo, bash 5, jq, git, git-spice, and glab, and herdr or Rex for the
workspaces of the agents. `~/.local/bin` must be on `PATH`. The repo depends on no file outside it,
and the clone can be in any folder.

```sh
git clone https://github.com/AlexKrupa/kamaji.git
cd kamaji
./build.sh
integrations/claude-code/install.sh
herdr plugin link "$PWD/integrations/herdr"  # Only with herdr
```

1. `build.sh` builds the program and installs it to `~/.local/bin/kamaji`. It compiles the path of
   the clone into the program, so keep the clone. If you move it, do the update steps again, and link the herdr plugin again.
2. `integrations/claude-code/install.sh` links the skills of `skills/` into `~/.claude/skills/`,
   adds the marketplace `integrations/`, and installs the plugin. It prints a status for each entry:
   `linked`, `relinked`, `NEW`, `local` (a file of the user, not changed), `removed` (a stale link),
   `installed`, `STALE`, or `FAILED`. The last two give exit code 1.
3. In `~/.config/kamaji/config.toml`, set the skills of the routes, the kinds, and the phases (see
   "Config"). kamaji has no skills of the phases and no method: `workflow.instructions` is the path
   of your own file.
4. With Rex, run `integrations/rex/kamaji.sh` in a pane for the notifications.

`kamaji root` prints the folder of the clone. The daemon and the skills find `skills/`,
`references/`, and `bin/` below it. `KAMAJI_ROOT`, if it is not empty, overrides the compiled path.

### Update

```sh
git pull
./build.sh
integrations/claude-code/install.sh
```

The skills and the scripts run from the clone, so always build after a pull. A running daemon
restarts with the new program (see "Single instance and restart"). An update can delete old state
(see "Migration").

## Overview

```mermaid
flowchart LR
  agent["Agent session<br/>(Claude Code + skill)"] -->|"runs"| watch["kamaji watch<br/>(saves the watch)"]
  plugin["Plugin hooks<br/>(wait.sh)"] -->|"runs"| wait["kamaji wait<br/>(blocks for events)"]
  plugin -->|"wakes with the events"| agent
  watch <-->|"Unix socket<br/>JSON lines"| daemon["kamaji daemon<br/>(one process)"]
  wait <-->|"Unix socket<br/>JSON lines"| daemon
  daemon -->|"runs"| git["git, git-spice<br/>(child processes)"]
  git --> repos[("Repos and<br/>worktrees")]
  daemon -->|"runs, max 8 at a time"| glab["glab api<br/>(child processes)"]
  glab -->|"HTTPS"| gitlab[("GitLab")]
  daemon -->|"only writer"| files[("State files<br/>~/.local/state/kamaji")]
  herdr["herdr plugin<br/>watch.sh"] -->|"runs"| follow["kamaji follow<br/>(follower)"]
  band["Claude Code band<br/>(band.tsx)"] -->|"runs"| follow
  band -->|"runs"| artifact["kamaji artifact"]
  follow <-->|"Unix socket"| daemon
  artifact <-->|"Unix socket"| daemon
```

One binary has three parts:

- Client: each `kamaji watch`, `wait`, `status`, `role`, `kind`, `route`, `report`, `rows`,
  `artifact`, `submit-after-turn`, or `follow` call is a process that sends one JSON line to the
  daemon on `daemon.sock` and prints the answer (`src/protocol.rs`). `kamaji watches` reads the
  state files and `kamaji config get` and `kamaji artifacts-root` read the config files.
  `kamaji repo-name` asks git, and `kamaji root` prints the kamaji folder. `kamaji pr show`,
  `kamaji pr fetch`, and `kamaji pipeline failed-logs` ask GitLab through `glab`. They do not
  connect.
- Daemon: `kamaji daemon` is one process for each user. It reads git and git-spice, checks GitLab,
  creates its state folder and log, writes all state files, and answers the clients. If no daemon
  runs, the first client starts it. A repo with `kamaji.stateHome` has its own daemon (see "Managed
  repos").
- Forge: the daemon calls the forge through the `Forge` trait for each check. The `Gitlab` forge
  runs `glab api` child processes. `kamaji check` runs one check, for debugging. It checks a copy of
  the forge state and does not save the state.

Two types of client stay connected:

- Waiter: `kamaji wait` gets the events of all watches of one session. A `kamaji watch` call is
  short: it writes a watch for the key of its folder and role, with the session ID, and exits. A
  watch selects events. The forge round checks the PRs of a managed repo with no agent too. The
  project target has a check only with a hub agent (see "Targets").
- Follower: `kamaji follow` gets the sidebar state, then each new event log line, each sidebar
  change, and each new, changed, or removed view (`src/view.rs`). The herdr plugin `watch.sh` and
  the band of the Claude Code plugin are followers.

Callers:

- The skills run `kamaji status`, `route`, `report`, `rows`, `pr`, and `pipeline`, as
  `references/gitlab.md` tells them. The agent runs `kamaji watch` and `unwatch` only when the user
  says "watch" or "stop watch".
- The Claude Code plugin (`integrations/claude-code/`) runs `kamaji wait` and `kamaji watches` in
  its command hooks, and `kamaji follow` and `kamaji artifact` in its hooks module (see "Claude Code
  plugin").
- `hub` and `skills/work/work-start.sh` run `kamaji role`. It sets the role of the worktree of the
  current folder. `hub` runs `kamaji role hub --session <id> [--manual]`: the session gets the hub
  watch (see "Start and end of watches"). `skills/work/work-start.sh` first runs `kamaji work`,
  which starts a new work in the worktree. `kamaji kind <kind>` sets the kind of the active work,
  one of the kinds of the config, and prints the text for its first phases (see "Inside the
  daemon").
- The herdr plugin `watch.sh` reads the stdout of `kamaji follow`. It does not read the state files.

## Managed repos

The managed set (`repos.json`) has the repos that the daemon watches:

- A client request from a folder in a git repo adds the repo. A `follow` or `wait` request adds no
  repo. `kamaji watch --repo PATH` adds the repo of `PATH`.
- At start, the daemon adds the repo of each watch.
- If the folder of a repo is gone, the main loop removes the repo.

A repo with the git configuration key `kamaji.stateHome` has its own daemon. Its clients use the
value as the base folder of the state files, and they start no daemon. The
[sample](sample/README.md) uses it for its test daemon. A `wait` selects the daemon from its working
folder, not from the watched repo: an agent in a different folder waits on the default daemon and
gets no event of a `kamaji.stateHome` watch.

The daemon calls herdr and Rex only through its scripts, for example `bin/mux.sh`.

## GitLab token

A fine-grained token needs these Read permissions. It needs no `read_api`.

| Permission (Read) | Used for                            |
| ----------------- | ----------------------------------- |
| User              | Current user, todos, user events    |
| Project           | Project id, default branch          |
| Merge Request     | MR lists, PR summaries, counts      |
| Work Item         | Notes, discussions, note emoji      |
| Todo              | Todos                               |
| Event             | User events                         |
| Pipeline          | Trunk pipelines, PR pipelines, jobs |
| Label             | MR labels                           |

The realtime socket uses the `glab` token of the host. With no token, it connects as an anonymous
user, and GitLab rejects the subscriptions of a private project. The subscriptions need the scope
`api` or `read_api`. A fine-grained token can fail there: then the daemon logs the rejected
subscription and checks that MR with the forge rounds only.

## Config

Two TOML files give the config of a repo (`src/config.rs`):

1. User file: `~/.config/kamaji/config.toml`
2. Project file: `.kamaji.toml` in the main checkout of the repo. `git rev-parse --git-common-dir`
   gives the main checkout. A bare repo and a folder outside git have no project file. The file is
   personal: git ignores it.

Both files have the same keys. A project value replaces the user value for each key. The built-in
defaults in `defaults.toml` give the keys that neither file sets. The build puts that file into the
binary, so a change needs `build.sh`. A missing file is the same as an empty file. An unknown key or
an unknown template variable is an error. The defaults give no skill and no prompt to the built-in
routes, so the user file gives them.

```toml
# The folder of the specs, plans, reviews, and other artifacts of a repo. Variable: {repo}, the repo
# slug. This is the default.
[artifacts]
root = "~/.ai/{repo}"

# The agent that the hub starts for each route, and its notification.
[routes.review]
skill = "review-pr"
args = "{url}"      # Variables: {url}, {number}, {title}, {branch}, {note}
notify = true       # One notification "Review agent started" in place of the event notification

[routes.bump]
skill = "bump"
args = "{url}"
role = "bot"        # The role of the agent: "mine" (the default of a custom route) or "bot"
notify = true

# The PRs of these authors are bot PRs: substrings of the author name or id. The match ignores case.
[bots]
authors = ["renovate", "dependabot"]

# The debug agent of a failed trunk job. `{note}` is the note of the answer to the ask. A `prompt`
# takes the place of `skill`.
[routes.debug]
prompt = "Run `kamaji kind problem` first. Find why the trunk pipeline {url} fails. Triage: {note}"
ask = "Find the cause of each failed job. If an open debug workspace has this incident, skip."
notify = false

# A custom route: the match decides when it starts. Name: `[a-z0-9-]` only.
[routes.flaky]
skill = "fix-flaky"
args = "{url}"
ask = "Is a flaky-test agent open for this MR?"  # Optional
match = { label = "flaky" }                      # Or { comment = "^/fix", author = "anna" }
                                                 # Or { trunk-job = "detekt*" }
                                                 # Or { author = "copy-bot*" }, the PR author
                                                 # Or { branch = "renovate/major-*" }, the PR source
                                                 # branch, alone or with the PR author

# No defaults
[ticket]
url = "https://acme.atlassian.net/browse/{id}"  # The ticket link of a branch. Variable: {id}
placeholder = "ABC-0"                           # The ticket id of work with no ticket yet

[workflow]
instructions = "~/my-workflow/rules.md"  # The file that the agent reads before the entry phase
theirs = ["review"]                      # The phases of `theirs` work, which has no kind

# Each kind is a list of phases in their order. The first one is the entry phase.
[kinds]
change = ["design", "spec", "implement", "review", "pr-draft"]
problem = ["diagnose", "implement", "review", "pr-draft"]

# The phases. All properties are optional, and the defaults have no kind and no phase.
[phases.design]
skill = "refine"
approval = true                  # The agent stops after the phase and waits for the user

[phases.diagnose]
skill = "diagnose"
approval = true

[phases.spec]
skill = "refine"
folder = "specs"                 # The folder of the files of the phase, below artifacts.root
keep_after_end = true            # The files show after the work ends
task = '^### Task '              # The task counter: a regex for the line of a task,
done_task = '\*\*Status:\*\* done *$'  # and of a done task

[phases.implement]
starts_on = "commit"             # An own commit starts the phase

[phases.review]
skill = "review-me"
folder = "reviews"
newest_only = true               # Only the newest file shows
pr_file = "*-pr-{number}-*.md"   # The file name of a PR: a glob with the variable {number}

[phases.pr-draft]
skill = "draft-pr"
folder = "prs"
scope = "branch"                 # The files are of a branch, not of the work ("work")
newest_only = true

# The skill that tells how to fix, restack, and push the PRs of a `mine` watch. No default.
[roles.mine]
skill = "fix-pr"

# Files that belong to no phase: `folder`, `scope`, `newest_only`, and `keep_after_end`
[artifacts.ticket-draft]
folder = "tickets"
```

- Routes: `[routes.<name>]` maps a route name to its agent. The built-in names are `review`, `bump`,
  and `debug`. Any other name is a custom route. `role` is `mine` or `bot`: `bump` has `bot`, and
  `debug` and a custom route have `mine` by default. `review` is always `theirs`, and a `role` on
  `review` is a config error. The daemon gives the role to `work-start.sh` with `--role`. A custom
  route with `bot` starts on the PR branch, as `bump` does. The other custom routes start a new
  branch. A custom route has exactly one of `skill` (with optional `args`) or `prompt`: `args` is
  not allowed with `prompt`. A built-in route with neither is off: the router starts no agent and
  asks nothing for it, and its event is a plain notification. A review request is then the row
  `Review requested`, and a failed trunk job with no custom route is a row with no agent. `ask` is
  an optional text for the hub agent (see "Router"), and `notify` is as above. Variables of `args`
  and `prompt`: `{url}`, `{number}`, `{title}`, `{branch}`, `{note}`. A value in a file replaces
  only that field of a built-in route.
  - For an MR route, `{url}`, `{number}`, `{title}` (the MR title), and `{branch}` are those of the
    MR. For `trunk-job` and `debug`, `{url}` is the pipeline URL and `{branch}` is the trunk.
    `{number}` and `{title}` are empty.
- Match: a custom route needs `match` with exactly one kind. A built-in route does not allow
  `match`. A name has only `[a-z0-9-]`.
  - `label`: the MR gets this label.
  - `comment`: a regex that is searched in the full body of a note (`^` and `$` anchor it). The
    optional `author` must be the exact author of the note.
  - `trunk-job`: a glob with `*` only, for the name of a failed trunk job.
  - `branch`, `author`, or both, with no `comment`: globs with `*` only on the source branch and the
    author of the PR. `*` also matches `/`, and case counts. With both globs, both must match. An
    event with no author does not match an `author` glob.
    - They match at the `opened` event of the PR. Own PRs have no `opened` event, and a new route
      starts no agent for the PRs that the hub already knows.
    - The route takes the whole PR before the built-in routes: the other events of the PR start no
      `bump` and no `review` agent, also in a later round. For example, a route can take bot PRs
      that are not dependency bumps, or only major bumps.
    - A branch name does not prove who opened the PR. Add `author` if the author is important.
- Config errors of routes: no `match`, a `match` on a built-in route, a bad name, two kinds in one
  `match`, `author` with `label` or `trunk-job`, `branch` with `label`, `comment`, or `trunk-job`,
  and a bad regex (the error names `routes.<name>.match`). `author` with `comment` is the author of
  the note, else it is the PR author.
- `artifacts.root`: the artifact folder of a repo. `{repo}` is the repo slug, and a leading `~/` is
  the home folder. `kamaji config get artifacts.root` prints the template, and
  `kamaji artifacts-root [<repo-name>]` prints the absolute folder. The router looks for the review
  of a PR: the first file that matches `pr_file` of a phase in `workflow.theirs`, in the folder of
  the phase. A PR with such a file gets no review agent, and its row shows
  `Already reviewed: <path>`.
- Repo slug (`src/key.rs`): the folder name of the main checkout, of a bare repo with no `.git`
  suffix, or the last part of the name of a submodule, in lowercase ASCII words with `-` between
  them. All linked worktrees of a repo have one slug, and a folder outside git has `_no-repo`. The
  watch keys and `{repo}` use it. `kamaji repo-name [<folder>]` prints it.
- The ticket id of a branch name links to `ticket.url`. The skills read `ticket.url` and
  `ticket.placeholder` with `kamaji config get`.
- Kinds and phases: kamaji defines only the PR phases `watching`, `stopped`, and `done`. The config
  defines all other phases, the workflow phases. The agent can skip a phase of the list: kamaji
  shows the phase and does not start the next skill. With no workflow config, kamaji shows only the
  PR phases, and `/work` tells the agent nothing about a workflow.
- `references/workflow.md` tells the agent how to follow the kinds and the phases. `/work` adds the
  path to the first prompt of the agent. The agent then reads the file of `workflow.instructions`:
  it has the method, for example when to skip a phase.
- Files: kamaji finds the phase of a file from its folder below `artifacts.root`. `handoff` is built
  in, with the folder `handoffs`: `/work` writes handoffs.
- `kamaji config get kinds` prints one line for each kind: its name and its phases.
  `kamaji config get phases.<phase>.approval` prints `true` or `false`.
- `roles.mine.skill` is the skill that tells how the agent of the role `mine` changes the branches
  of its PRs: a fix, a conflict, a restack after a merge, and a missing pipeline. With no value,
  `kamaji config get roles.mine.skill` prints nothing. The agent then makes a normal commit, pushes
  the branch, and does not restack.
- Config errors of the workflow, with the file and the key: a list with an unknown phase, an empty
  kind, two phases with `starts_on` in one list, a phase with the name of a PR phase, a phase or an
  artifact with the name `handoff`, an artifact with the name of a phase, a `folder` that is not the
  name of one folder, two entries with one folder, only one of `task` and `done_task`, and an
  invalid pattern.
- `[skills]` maps a skill name to the skill that runs in its place, for example a wrapper with local
  conventions: `draft-pr = "mr"`. `kamaji config get skills.draft-pr` prints `mr`, and a name with
  no entry prints the same name. `kamaji config get phases.<phase>` prints the skill of a phase,
  resolved this way. A phase with no skill is an error with the config key, exit code 1.
- The daemon reads the files at each forge round of a repo, and again only after a change of the
  modification time of a file. With an invalid file, it writes the error with the file path to its
  log one time and keeps the last valid config of the repo. With no valid config of the repo yet, it
  uses the user file alone. If the user file is invalid too, it uses the defaults.
- `kamaji config get <key> [--repo PATH]` prints one merged value, for example
  `kamaji config get routes.review.skill`. A list, for example `bots.authors`, prints one item on
  each line. An unset key gives no output. An invalid file or an unknown key gives the error on
  stderr and exit code 1. It needs no daemon.

## Start and end of watches

- Session link: the plugin hook runs `kamaji wait --dir <cwd>`. The daemon links the session to the
  managed worktree of the folder, in `sessions/ID.json`. Each wait with `--dir` updates the link. A
  folder in no managed worktree gives no link. A session with a link and no watch keeps its waiter,
  and keeps the daemon running.
- Start rule: at each local round and at each wait, the daemon starts the watch of each live session
  with a link when the rule of the worktree role applies (`src/core/start.rs`):

  | Role     | Start rule                                                                                                          | Key                             |
  | -------- | ------------------------------------------------------------------------------------------------------------------- | ------------------------------- |
  | `mine`   | A work with no stop mark has an open PR, and the active work has no stop mark                                       | The author key, with no PR list |
  | `bot`    | The active work has an open PR                                                                                      | The review key of the PR        |
  | `theirs` | The active work has an open PR. The first start for the work deletes the forge state of the key, as `--reset` does. | The review key of the PR        |
  | `hub`    | The session ran `kamaji role hub --session <id>`, with `--manual` for the manual mode                               | The repo slug                   |

  An open PR comes from git-spice, for a branch of the work, or from the review link of the
  worktree. A `mine` PR with only a review link gives the review key, also when an older work has an
  open git-spice PR. The watch gets the same key, role, and events as `kamaji watch` in that folder:
  `key_of` in `src/key.rs` gives the key for both.

- Lookup: a wait that links a session to a `mine`, `theirs`, or `bot` worktree whose branch has no
  known PR and no lookup pokes the managed loop of the repo. The lookup of the forge round gives the
  PR number of the start rule at once, not after the idle interval.
- No takeover: the daemon starts no watch in a worktree that has a watch of the session or of
  another live session. A hub session with a new mode gets its watch again.
- `watch-started`: the next delivery after a start has one line for each started watch, before the
  events: `{"kind":"watch-started","key":"<key>","role":"<role>","role_file":"<path>"}`. The start
  alone ends the waiter.
- End: when all PRs of a watch end, the daemon removes the watch. The next wait takes the `merged`
  or `closed` events, and the results stay for `kamaji report` until the wait after it. The rule
  gives no new watch for ended PRs.
- Stop mark: `kamaji unwatch` sets the stop mark on the active work (`stop_mark` in the work). The
  rule starts no watch for a work with the mark. A plain `unwatch` ends each watch of the session in
  the worktree, also a watch with a review key. `--review --pr <number>` ends only that review key.
  `kamaji watch` starts the watch and removes the mark. For the hub, `unwatch` takes the hub session
  away, and a hub `watch` makes its session the hub session. A watch that ends with an error that
  needs the user also sets the mark.

## One watch

A `watch` call saves the watch and exits at once. A `wait` call keeps its socket connection open
until a watch of the session has events.

```mermaid
sequenceDiagram
  participant A as Agent
  participant C as kamaji watch
  participant H as Plugin hook
  participant W as kamaji wait
  participant S as Server task
  participant R as Managed loop task
  participant E as Forge + glab
  participant F as State files
  A->>C: kamaji watch --session ID
  C->>S: connect (start the daemon if needed), send watch
  S->>F: write watches/KEY.json
  S->>R: poke: start a forge round now
  S-->>C: ok
  C-->>A: exit 0
  H->>W: kamaji wait --session ID --harness-pid PID
  W->>S: connect (start the daemon if sessions/ID.json exists or --dir is in a managed repo), send wait
  S->>F: update sessions/ID.json
  R->>E: check(target)
  E-->>R: new events
  R->>F: write items, inbox, and events.jsonl
  R-->>S: notify "changed"
  S->>F: take the inbox
  S-->>W: events
  W-->>H: JSON lines on stdout, exit 0
  H-->>A: wake with the lines on stderr, exit 2
```

- An idle session has a connected waiter. A delivery ends the waiter. During the turn that the
  delivery starts, no waiter is connected, and the events wait in the inbox. The `Stop` hook at the
  end of that turn starts the next waiter. A new waiter replaces the old one of the session.
- `kamaji wait` checks the harness PID each 3 seconds, only that PID. In three cases it exits 0 with
  no output: the harness process ends, the session has no watch and no link, or a newer waiter
  replaces it.
- If the daemon closes the socket, for example at a restart, `kamaji wait` connects again. If the
  send of the events fails, the server puts the events back in the inbox.
- Role: `kamaji watch` gives the watch its role one time. With `--review`, the role is the role of
  the worktree if it is `bot` or `mine`, else `theirs`. With no `--review`, the role is `hub` in the
  main worktree on trunk with no `--pr`, else `mine`. The roles are `hub`, `mine`, `theirs`, and
  `bot`.
- Key: `--review` and the PR number give the key `<author key>-review-<number>`, for each role. A
  watch with a review key acts as a review watch. A `bot` or `theirs` watch needs a PR number.
- Assignment: the forge round reads the assignees of each PR. If the user joins them, the event
  `assigned` comes, and if the user leaves them, `unassigned` comes. The first check of a PR only
  saves the assignees. The watch stores `first_role`, the role at its start. On `assigned`, a `bot`
  or `theirs` watch and its worktree become `mine`, and the key stays. On `unassigned`, they go back
  to `first_role`. The new role applies in the same round. A watch that starts as `mine` keeps its
  role, and both events are Info rows for it.
- Replace: a `watch` of a second session for a key with a watch takes the watch. The next `wait` of
  the first session gets one `replaced` event for the key.
- Inherit: a `wait` with `--inherit-watches` and a new session ID takes the watches of the live
  session with the same harness PID. An away session keeps its watches. The Claude Code plugin sets
  the flag only after `/clear`.

## Inside the daemon

The daemon is one process with many tokio tasks. All tasks share one `Daemon` object
(`src/daemon/mod.rs`).

```mermaid
flowchart TB
  main["main loop: run()<br/>every 5 s"]
  local["local round: local_round()<br/>git, git-spice"]
  serve["server: serve()<br/>accepts connections"]
  handle["one task per connection: handle()"]
  managed["one task per managed repo: managed_loop()"]
  check["one task per target: check()"]
  glab["glab child processes<br/>max 8"]
  main -->|"runs"| local
  main -->|"starts"| managed
  serve -->|"starts"| handle
  handle -->|"poke"| managed
  managed -->|"starts"| check
  check --> glab
```

- Main loop: each tick (`KAMAJI_TICK`, default 5 s), the loop checks the harness process of each
  session. It ends the watches of a session that is away for the grace period, and the watches with
  a gone worktree folder. It removes the gone repos, starts a managed loop for each managed repo,
  and runs the local round. It restarts on a new binary. It stops after 10 minutes with no watch and
  no follower. The session rules:
  - Live: the harness process is alive.
  - Away: the harness process is gone. The loop sets `harness_gone_at`. The watches and the inbox
    stay. The events wait for the return of the session. A `wait` of a different session with the
    same harness PID also makes a live session away, for example after `/resume`.
  - Back: a `wait` of the session ID clears `harness_gone_at`, also with a new harness PID.
  - Ended: the session is away for the grace period (`KAMAJI_GRACE_SECONDS`, default 1800 s). The
    loop ends each watch of the session, and the pending items go to the hub. Then it removes the
    session file.
  - Worktree gone: the loop ends the watch with the error `the worktree is gone: PATH`. The next
    `wait` of the session gets the error.
- Local round: for each managed repo, one `git worktree list` and one read of the shared refs
  (`refs/spice/data`, `origin/HEAD`, and the local branch names). The key of a worktree is its HEAD,
  its branch, and the shared refs. When the key changes, the local round reads the git-spice stack
  and keeps the work branches with no local branch as `deleted_branches`. One
  `git-spice log short --all --json` call for each repo and round gives the stacks of all changed
  worktrees. The stack is the full tree of the checked-out branch, then the trees of the work
  branches that exist, did not end, and are not checked out in another worktree. A tree is the
  lowest branch above the trunk and all branches above it, also the other branches of a fork. After
  the merge of the lower branches, the sides of a fork are separate trees, and the works keep them
  in the stack. These branches are part of the key. The trunk and a detached HEAD have no tree of
  their own, and a `hub` worktree gets no trees of its works. With no tree, there is no stack and no
  call. Then it runs the conflict test: `git merge-tree` of each top branch and `origin/<trunk>`.
  The test does not use trunk or the branches of merged or closed PRs. If a branch below the top has
  an ended PR, only the commits above that branch count. When a PR ends, the next local round runs
  the test again.
- Works: a worktree keeps a list of works (`src/core/worktrees.rs`). `kamaji work [--title TITLE]`
  starts one, with the checked-out branch as its first branch, or none on trunk. `kamaji kind` sets
  the kind of the active work, the newest one, and starts a work if there is none. Each local round
  puts each stack branch that is in no work into the work of the nearest branch below it in the tree
  that has a work, else of the nearest branch above it, else into the active work. A branch stays in
  its work after it leaves the stack.
- Artifacts: the mod sends each `Write` and `Edit` of a file in a folder that
  `kamaji artifact --folders` lists, and a `Read` of a handoff, with `kamaji artifact <path>`. The
  client drops a path that is not in such a folder of `artifacts.root`. A skill can send a path
  before the file exists. The entry gets the active work and the checked-out branch that git reads
  at the time of the call. The daemon reads the file time at each build of the view and the phase,
  and a missing file does not show. Its entry stays until the work ends. The config of a folder
  tells if only the newest file shows, if the files are of the branch, and if they stay after the
  end of the work (`src/core/artifacts.rs`).
- Text for the next phase: `kamaji kind` and `kamaji artifact` print which phases come next, with
  their skills and approvals, up to and with the next phase that has a folder. The daemon answers
  with the role and the kind of the active work, and the client makes the text from the config
  (`src/next_phase.rs`). `kamaji artifact --new` prints it only at the first record of the file. The
  mod uses `--new` after a `Write` or an `Edit`, and adds the text to the result of the tool in the
  main session.
- Phase round: after each local round, the daemon computes the phase of each work from facts
  (`src/core/phase.rs`): the PRs of its branches, the watch of those PRs, its newest file of a
  workflow phase, its own commits, and the phases of its kind or of `workflow.theirs`. The first
  matching rule gives the phase (see W19.33 in `REQUIREMENTS.md`). A work with branches, no PR, and
  no local branch of its branches gets no phase. Only the active work gets all rules. An older work
  gets `done`, `stopped`, or `watching` from its PRs, else it keeps its phase. A local branch with
  no ended PR keeps its work open, also outside the stack. Only the watch of a live session gives
  `watching`. A watch with no `--pr` list counts for each work with an open PR. A hub has no phase.
  The sidebar gets the kind and the phase of the newest open work, and `done` only when all works
  ended. The daemon counts the lines of the newest file with a task counter that match `task` and
  `done_task`, and stores the counts as `progress` in the phase with `starts_on`. The view shows
  them after the phase, for example `implement 3/7`.
- Managed loop: one forge round is the fetch of origin, the fast-forward of the main worktree, the
  PR lookup of new branches, and one check for each target, in parallel. A blocked fast-forward is
  one open `pull-blocked` item. With no `origin/HEAD`, or with no watch of the repo, the fetch and
  the fast-forward are off: a fetch over SSH can ask to unlock the SSH agent. Then the loop pauses
  for the interval: 120 seconds with a live agent of the repo, 900 seconds with none. After each
  quiet round (no event, no move of trunk, no failed check), the interval doubles, up to the
  smallest `--max-interval` of the live agents (default: 2 minutes). With a cap of 120 seconds or
  less, the interval is the cap and does not double. A running watch keeps its stored cap. A `wait`
  of a session sets the interval back to 120 seconds, or to the shorter cap. A poke sets the
  interval back too, and ends it early. After a network error or a system sleep, the loop waits for
  the network.
- Summary fetch: a forge round with a target starts with one `glab api graphql` call for each 50
  watched PRs (`src/forge/summary.rs`). It gives the PR summary of each watched PR and, with a hub
  target, the open-PR list for the hub check. Each call stays under the GitLab complexity limit
  of 250. A round with no target makes no summary fetch. A failed summary fetch fails each check of
  the round with its error. A network error takes the network path. The next round tries again.
- Realtime socket (`src/cable.rs`): while a repo has a watched MR (a PR of the round targets), the
  daemon keeps one GitLab Action Cable socket for its host, `wss://<host>/-/cable`. The summary
  fetch gives the database ids of the MRs and the project. After each forge round, the socket
  subscribes `mergeRequestMergeStatusUpdated` and `Noteable::NotesChannel` for the new watched MRs,
  and unsubscribes the others. Each event pokes the managed loop of the repo. Each `welcome` pokes
  too, because GitLab sends no events of the time with no socket. With no message for 6 s, after a
  drop, or after a failed connect, the socket connects again: 1 s later, doubled after each failed
  connect, up to 5 minutes. An auth failure waits 5 minutes. Each forge round reads the `glab` token
  again, and a new token gives a new connection: GitLab drops the subscriptions of an expired token
  with no message. The socket only pokes: the intervals do not change, and a failed socket leaves
  the forge rounds as they are. The log has the socket state, with the prefix `cable <host>:`.
- PR detail and detail cache: the PR summary is fresh in each round. The PR detail is the REST PR,
  the discussions, and the emoji. It is in one file for each PR, `details/PROJECT-NUMBER.json`
  (`src/forge/prs.rs`, `summary_pr`), with the `updatedAt` and `userNotesCount` of the PR summary.
  If both are the same as in the file, the check uses the file and makes no REST detail call. The
  daemon deletes the file of a PR that is in no target of the round.
- Full round: the first round after a daemon start or after a failed summary fetch, then every 5th
  round. It fetches the PR detail of every PR again, because a reaction or a resolved thread does
  not change `updatedAt`.
- Hub queries: the hub check makes GraphQL calls with the operation names `HubTodos`, `HubMrs`,
  `HubNotes`, and `HubEmoji`. Each query stays under the GitLab complexity limit of 250. Thus a call
  takes at most 100 MRs (`HubMrs`, `HubNotes`) or 30 notes (`HubEmoji`). More MRs or notes take more
  calls. The hub fetches the notes of an MR again when its `userNotesCount` or its
  `resolvedDiscussionsCount` changes. A resolve does not change `updatedAt`. A hub state with no
  counts fetches the notes once, with no new events for old notes.
- Notes guard: if an MR has `userNotesCount > 0` and the notes call gives no notes, the token cannot
  read them. The check goes on with no notes for that MR and writes one `notice` event:
  `GraphQL gives no notes on !<iid>. The token needs the Work Item Read permission.` The MR keeps
  its saved state. Thus the next check fetches the notes again, and the first readable fetch gives
  no events for old notes.
- Targets: each review link, and the PRs of each worktree and of each live `mine` agent. A repo with
  a hub agent also has the project target and the own open PRs with no worktree (key `<slug>-own`).
  An away hub session counts until its watch ends. A PR is in one worktree or own target only. If
  the stacks of several worktrees have it, it goes to the worktree whose checked-out branch is the
  branch of the PR, or is below or above it, else to one with a live watch.
- PR lookup: for a branch with no git-spice PR, the loop asks GitLab for the open PR of the branch
  one time. A result is a review link.
- Check: the forge gives one event set for each PR, with no role. Then the check does these steps:
  - Local pushes: if the local branch or its reflog has the `new_head` of a `pushed` event, the
    event gets `local: true`. The reflog keeps a push that a later amend or restack took out of the
    branch.
  - Other pushes: the check fetches the PR head (`refs/merge-requests/<number>/head`), with no local
    ref, so that the agent has the commits. A failed fetch is one log line, and the event goes out.
  - Review branch: after the fetch, the daemon moves the local branch of a review worktree to the PR
    head and sets `origin/<branch>` to it. It fast-forwards the branch. If a force push replaced the
    branch and it has no commit outside `old_head` and the reflog of `origin/<branch>`, the daemon
    resets it. Changes in tracked files, an untracked file in the way, local commits, or another
    branch keep the branch, with one log line.
  - Filter: `src/core/filter.rs` keeps the event kinds of the role of the key, and drops the events
    that fail a condition of the role. With an `events` list in the watch (`kamaji watch --events`),
    it keeps only these kinds, plus `merged` and `closed`.
  - Status: the worktree state and the sidebar get the status list of the role, in priority order.
    `STATUS_ORDER` in `src/core/filter.rs` is the priority for all roles: `todo`, `unaddressed`,
    `unaddressed-to-you`, `changes-requested`, `conflict`, `pipeline-failed`, `new-commits`,
    `mergeable`, and `draft`. The sidebar line has it as `status_order`, and `sidebar.jq` sorts the
    values of all watches of a worktree by it. A failed trunk pipeline of the hub is also
    `pipeline-failed`. All roles write `unaddressed` for a thread that waits for the user.
  - Errors: after a permanent error, or after 5 other errors in a row, the check ends the watch of
    its key. A network error does not count. Two cases make a network error: the text matches a
    pattern in `src/interval.rs`, or `nc` cannot reach port 443 of the GitLab host. For example,
    `glab auth status` fails with no network text during an outage.
  - Auth check: each check runs `glab auth status` before its API calls, and the checks of one forge
    round share one success. A failed auth check is an other error with the text of glab, not a
    permanent error: parallel calls can fail for a moment while glab is logged in.
- Events: the events of a key with a watch go to its inbox, also while its session is away. The
  events of a key with no watch go to the hub as pending items.
- Ended PRs: the hub check gets the PRs of the items of the hub (`--item-pr`), and it saves the
  merge or close time of each ended PR from GitLab. The items of an ended PR, also the agent items,
  stay for 24 hours after the end, then the hub prune removes them. An ended PR with no items loses
  its rows at the next hub check.
- Errors: the error text of an ended watch is `kamaji: ROLE watch KEY: TEXT`, because a session can
  have more than one watch. The next `wait` of the session gets it.
- Router: for the events that go to a live hub, `src/router/` selects an action for each event, and
  starts the route agents. The hub check holds a review request for one check, and longer while the
  PR is a draft. The router decides before the daemon writes the event lines: the first event line
  of a row with an agent start has a `route` field with the action and the `notify` value of its
  route. The lock is free during the agent starts. An agent start runs `skills/work/work-start.sh`
  of the kamaji folder. A `review` or `bump` start runs
  `work-start.sh <title> --branch <branch> --no-track --role <role>` on the PR branch. Each other
  route start makes a new branch in the new mode of `work-start.sh` with
  `--placeholder <ticket.placeholder>`. A route with `skill` adds `--skill <skill> <args>`, and a
  route with `prompt` gives the prompt on stdin. The values come from `routes.<name>` of the config
  (see "Config"). The integration gives the harness and the prompt that runs a skill. Exit code 5 is
  a branch that is open in a workspace already. A failed or busy start writes a `start-failed` line
  to the event log, after the route line. Its `action` is the route name, and its `number` is null
  for a start with no PR. A failed start with another exit code is an ask with `failed` (see "Ask").
  A failed trunk job with a runner failure gets 2 retries at most, in a task of its own. A handled
  event does not go to the hub inbox. If a forge round has only handled events, the daemon writes
  the rows of the hub report, and the view shows them. Else all events go to the inbox, and the
  client gets only the events that the router did not handle. The next hub report also shows the
  handled rows. In the manual mode of `/hub` (`kamaji watch --manual`), the router starts no agent
  and retries no job: see the table below.
- Submit after turn (`src/submit.rs`): an agent cannot type a slash command in its own session
  during its turn. `kamaji submit-after-turn <pane> [--clear <title>] [<action>...]` gives the
  actions and the prompt on stdin to the daemon and exits. An action is one argument: its name, then
  optionally a space and one argument, for example `"rename [AB-17] Add f"`. The daemon calls
  `bin/mux.sh` with the multiplexer variables of the client, and `agent.sh` of the integration
  translates each action. An unknown action is an error of the call. Then the daemon waits for the
  end of the turn, at most 10 minutes, and submits each action and the prompt. After `clear`, it
  waits until the multiplexer reports a new session, at most 30 s. After each other action, and in a
  multiplexer that reports no sessions, it waits 2 s. The request is in `submits/ID.json` of the
  state folder until its end, so a new daemon continues it. A second request for the same pane
  starts after the end of the first one. An error writes a `submit-failed` line to the event log,
  with the error and the file of the prompt. For tests, `KAMAJI_TURN_SECONDS`,
  `KAMAJI_SESSION_SECONDS`, and `KAMAJI_SUBMIT_PAUSE` set the times.
- Ask: a failed trunk job gives a `RetryJob` for a runner failure, else a start of the `debug`
  route. With `ticket.placeholder` in the config, `debug` always asks. With no placeholder id, the
  row is a handled row with the cell `No placeholder id in the kamaji config, no debug agent`, and
  the hub agent gets no event. The event goes to the hub inbox as a `trunk-failed` event with `ask`:
  `route`, `text`, `workspaces` (the branches of the open `*/debug-*` workspaces), and `error` only
  if the list of workspaces failed. The row is pending. The agent answers with
  `kamaji route --row <row> --action start|skip [--note <text>] [--reset-local] [--repo PATH]`:
  - `start`: the daemon starts the agent of the route with the note as `{note}`. On success, it
    prints the cell (`Route debug: agent started`) and exits 0. On failure, it writes a
    `start-failed` line, prints the cell on stderr, and exits 1. The ask stays for a retry. A start
    with no `ticket.placeholder` (or another config error) writes no `start-failed` line. The
    command prints the cell `No placeholder id in the kamaji config, no debug agent` on stderr and
    exits 1. The ask stays, and the agent can answer again after a fix of the config. This occurs
    only if the config changes between the ask and the answer.
  - `skip`: removes the ask, and prints nothing. `--note` is ignored.
  - An unknown row, a resolved row, or a row with an answer exits 1, and the error text has the row
    number. `--pr` and `--row` exclude each other.
  - Pending asks are in `asks/KEY.json` of the state folder. They survive a restart. A new hub
    session gets the ask again with its pending event.
  - A failed agent start of any route (exit code 1, not 5) is also an ask. Its event goes to the hub
    inbox, and `ask` has `route`, `text`, and `failed`, the stderr text of the start. The error is
    the cell of the row, and the row stays in Needs you until the answer. The hub agent fixes the
    cause or asks the user, then answers. `start --reset-local` gives `work-start.sh` the flag
    `--reset-local` for a start on the PR branch. A start on the PR branch (`review`, `bump`, or a
    route with the role `bot`) needs no `ticket.placeholder`.
  - A custom route with `ask` gives the same flow, but it asks only if a workspace of the route is
    open, or if the list of workspaces failed. Else it starts at once. With no `ticket.placeholder`
    there is no ask. Its event has `ask` with the `route`, the `text`, and `workspaces`, the
    branches of the open workspaces of the route (empty if `error` is set). The daemon saves an
    asked row that has no hub item as the daemon item `ask:<route>:<number>` of the hub items. With
    it, `kamaji route --row` finds the row, and a new hub session gets it again. `skip` and a
    successful `start` remove the item.

- Custom routes (see "Config" for `match`): `src/router/` matches an event against the custom routes
  before the built-in actions.
  - Order: with two matching custom routes, the first name in alphabetical order wins. A failed
    trunk pipeline starts one agent. After the runner retries, it goes to a custom route only if the
    `trunk-job` glob of that route matches each failed job. Else it goes to `debug` with all failed
    jobs, because jobs of two routes can have one cause.
  - Labels: the hub check reads the labels of the newest 100 open MRs, also MRs with a review watch.
    A route label that appears gives a `labels` event (`+<label>`). A label that stays gives none.
    The first check only saves the labels. A label that joins the route labels of the config also
    only saves: a new route starts no agent for the MRs that have its label already. The hub state
    saves the route labels of the last check.
  - Comments: the hub check reads the notes of the MRs that the user commented on in the last 14
    days. The own notes of the user are no hub events. Thus a comment of another person matches only
    on those MRs and on watched MRs, and an own comment matches only on an MR that a session
    watches. A comment route with no `author` matches the comments of each user: each person who can
    comment on the MR can start the agent.
  - One start per MR and route: the daemon saves each pair in `routes/KEY.json` of the state folder.
    The pairs survive a restart. It reserves a pair before the start, and frees it only after a
    start on a branch with an agent (exit code 5). A failed start is an ask and keeps its pair. A
    label that is removed and added again does not start a second agent for the same MR. An ask also
    reserves its pair: after `skip`, no later match starts that route for the MR.
  - Watched MRs: with a live hub in `auto` mode, a matched event of a watch starts the route from
    the main repo of the hub, on a new branch from the trunk, and does not wake the watch agent. An
    ask goes to the hub inbox. With no live hub, a matched event of a watch is an ask: the hub items
    keep it as `ask:<route>:<number>`, and the next hub session gets it. Its text is the `ask` of
    the route, else `No hub session ran when route <name> matched. Start it?`. It does not wake the
    watch agent. In `manual` mode, a comment event goes to the watch, and a `labels` event is an
    Info row of the watch. A failed start on a watch row is an ask in the hub inbox.
  - Start: the title is `route <name> mr <number>` or `route <name> pipeline <id>`. The branch has
    the pattern `*/route-<name>-mr-*` or `*/route-<name>-pipeline-*`. These patterns find the
    workspaces of the route.
  - `manual` mode: no start and no ask. The row cell is `Route <name> matched`.

  Automatic actions of the hub:

  | Event                                                                                               | `auto`                                                                                                        | `manual`                                                                   |
  | --------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- |
  | Review request from a person                                                                        | Review agent, at the first check after the request, while the PR is not a draft                               | Pending row with the cell `Review requested`, at the first check. No agent |
  | Bump PR that requests the review of the user                                                        | Bump agent (role `bot`)                                                                                       | The same row as a review request                                           |
  | Bump PR with no review request                                                                      | Bump agent                                                                                                    | No row                                                                     |
  | Failed trunk job, runner failure                                                                    | Retry, 2 times at most                                                                                        | No row, no retry                                                           |
  | Failed trunk job, other failure                                                                     | The hub agent runs a triage, then answers the ask of the `debug` route, and the daemon starts the debug agent | No row, and the hub agent gets no event                                    |
  | Event that matches a custom route                                                                   | The route starts its agent, or asks the hub agent first if its `ask` applies                                  | Pending row with the cell `Route <name> matched`. No agent                 |
  | To-dos, mentions, comments on PRs of other people, `pull-blocked`, `notice`, items of own worktrees | Rows                                                                                                          | Rows                                                                       |

  A built-in route with no `skill` and no `prompt` starts no agent in `auto` mode either (see
  "Config").

- Wake sets: for the events that go to a live agent of a worktree, `src/core/filter.rs` gives the
  wake set of the role (`mine`, `theirs`, or `bot`). The set of `bot` is the set of `mine` and a
  passed pipeline. The rows with no waking event are handled rows, with the same rules as the hub:
  they become Info rows of the view, and the agent does not see them.

Each task takes the `memory` lock before it reads or changes the state in memory or the state files:
the `Store` of the state files is in the locked `Memory`. After each change, the task sends the
`changed` signal, and the waiting connections read the files again.

## Source layout

| Path                                                                            | Content                                                                                                                                                                                                                                                                                                                             |
| ------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/main.rs`                                                                   | The subcommands                                                                                                                                                                                                                                                                                                                     |
| `src/config.rs`                                                                 | The config files: the merge, the checks, the cache of the daemon, and the template fill                                                                                                                                                                                                                                             |
| `src/client/`                                                                   | The client commands: flags, key, connection, start of the daemon, output, exit code                                                                                                                                                                                                                                                 |
| `src/protocol.rs`                                                               | The requests and responses on the socket                                                                                                                                                                                                                                                                                            |
| `src/server.rs`                                                                 | The socket server, the waiting `wait`, the `follow` stream                                                                                                                                                                                                                                                                          |
| `src/daemon/`                                                                   | The main loop, the local round, the managed loops, the checks, the lock, the restart. `store.rs` writes the state files.                                                                                                                                                                                                            |
| `src/local/`                                                                    | The `git` and `git-spice` calls: worktree list, shared refs, stack, conflict test, fetch, fast-forward                                                                                                                                                                                                                              |
| `src/report.rs`                                                                 | The Markdown text of `kamaji report`                                                                                                                                                                                                                                                                                                |
| `src/view.rs`                                                                   | The view of a watch key for `kamaji follow` and `kamaji rows`: the ticket, the stack count, and the works with their phase, artifacts, and branches in stack order with their PR status, rows, and artifacts                                                                                                                        |
| `src/core/`                                                                     | Logic with no input or output: watches, pending items, event log lines, worktree state and targets, the event kinds, status values, and wake sets of each role (`filter.rs`)                                                                                                                                                        |
| `src/forge/`                                                                    | The GitLab checks. `hub.rs` watches the project. `prs.rs` watches the PRs of a worktree or a review. `summary.rs` makes the summary fetch. `lookup.rs` finds the open PR of a branch. `commands.rs` has `kamaji pr` and `kamaji pipeline`. The module doc of `mod.rs` has the table of events.                                      |
| `src/router/`                                                                   | Selects the action of each hub event                                                                                                                                                                                                                                                                                                |
| `src/workspaces.rs`                                                             | The skill scripts of the agent starts and the agent list                                                                                                                                                                                                                                                                            |
| `src/submit.rs`                                                                 | `submit-after-turn`: waits for the end of a turn, then submits the actions and the prompt                                                                                                                                                                                                                                           |
| `src/next_phase.rs`                                                             | The text of `kamaji kind` and `kamaji artifact` for the next phases                                                                                                                                                                                                                                                                 |
| `src/cable.rs`                                                                  | The GitLab Action Cable socket of each host, which pokes the managed loops                                                                                                                                                                                                                                                          |
| `src/glab.rs`, `interval.rs`, `key.rs`, `paths.rs`, `persist.rs`, `platform.rs` | Helpers: `glab` calls, the interval between forge rounds, keys, paths, JSON files, macOS calls                                                                                                                                                                                                                                      |
| `integrations/claude-code/`                                                     | The Claude Code plugin: command hooks, the band module, `wait.sh`, `context.sh`, and the harness file. Also `install.sh`, `agent.sh` (the actions of an agent as text or commands), and `start-claude` (the start of Claude Code in a nono sandbox).                                                                                |
| `integrations/herdr/`                                                           | The herdr plugin `local.kamaji`: `watch.sh` follows the daemon, sends the notifications, and writes the sidebar values (`sidebar.jq`, `order.jq`). `herdr plugin link` installs it.                                                                                                                                                 |
| `integrations/rex/`                                                             | The Rex watch pane `kamaji.sh`: follows the daemon and prints an OSC 9 notification for each event, `stopped`, `start-failed`, and `submit-failed` line. Run it in a Rex pane.                                                                                                                                                      |
| `skills/`                                                                       | The `kamaji` skill, and the `hub` and `work` skills, whose scripts the daemon runs (see "Inside the daemon"). `integrations/claude-code/install.sh` links them into `~/.claude/skills/`.                                                                                                                                            |
| `lib/notify/`                                                                   | `notify.jq`, the notification of a group of event log lines. The herdr plugin and the Rex watch pane use it.                                                                                                                                                                                                                        |
| `bin/`                                                                          | The shared scripts: the multiplexer (`mux.sh`), the harness (`agent-lib.sh`), and helpers (`git-lib.sh`, `watch-lib.sh`). Each script has a header comment about its use.                                                                                                                                                           |
| `references/`                                                                   | The watch rules of the agent: `common.md` has the shared rules, the forge file `gitlab.md` has the commands of a forge, and each role has one role file with its events and actions. `watch-started` gives the path of the role file. `workflow.md` tells the agent of a work how to follow the kinds and the phases of the config. |
| `tests/`                                                                        | The forge against a fake `glab`, and real test daemons with the fake forge (`src/forge/fake.rs`), real git repos, a fake `git-spice`, and a fake Action Cable server (`KAMAJI_FAKE_CABLE`). A test daemon with no `KAMAJI_FAKE_CABLE` opens no socket.                                                                              |

## State files

The base folder is `$XDG_STATE_HOME`, or `~/.local/state`. A client in a repo with
`kamaji.stateHome` uses the value of that key. Each watch and each target has a key. A hub key is
the repo slug (the short name of the repo). An author key (the key of a `mine` watch) also has a
hash of the worktree. A review key also has `-review-NUMBER` at the end.

| Path                                              | Content                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| ------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `kamaji/daemon.sock`, `daemon.lock`, `daemon.pid` | The socket, the lock for one daemon, the PID                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `kamaji/kamaji.log`                               | The text log, also the stdout and stderr of the daemon                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `kamaji/format`                                   | The format version of the state (see "Migration")                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `kamaji/events.jsonl`                             | The event log, which `follow` reads                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `kamaji/repos.json`                               | The managed set                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `kamaji/worktrees/HASH.json`                      | The state of one worktree: branch, key, stack and the branch below each stack branch (`parents`), PRs and the PR of each stack branch, conflict and the branches whose test found it (`conflict_tips`), role, the works with their branches, ticket title, kind, phase, stop mark (`stop_mark`), and `watched` (a watch of the work started), the work branches with no local branch, stage (`done` or `stopped`), progress, the artifacts with their work, the ended PRs of the stack, and the hub session (`hub`: the session and the mode of `kamaji role hub --session`). `HASH` is the first 12 characters of the SHA-1 of the path. |
| `kamaji/reviews.json`                             | The review links: a worktree and the PR that it reviews                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `kamaji/watches/KEY.json`                         | One watch, with the ID of its session                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `kamaji/sessions/ID.json`                         | One session: the harness PID and `harness_gone_at`. `replaced` has the keys that a different session took. `ended` has the keys whose watch ended while the session had them. `delivered` has the ended keys of the last delivery: their results stay for `kamaji report` until the next wait. `upgraded` is true from a format change that deleted a watch of the session to the next wait. `worktree` is the link to the managed worktree of the last `wait --dir`. `started` has the keys that the daemon started since the last delivery.                                                                                             |
| `kamaji/inbox/KEY.jsonl`                          | Events that no waiter took yet                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `kamaji/inbox/KEY.routing`                        | The report fields of the handled rows in the inbox, for the next hub report                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `kamaji/items/KEY.json`                           | The pending items of the key                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `kamaji/rounds/SLUG-TIME/`                        | The scratch folder of one forge round. The round deletes it at its end, and the daemon deletes `rounds/` at its start.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `kamaji/asks/KEY.json`                            | The pending asks of the key, by row                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `kamaji/submits/ID.json`                          | A `submit-after-turn` request that did not end. `ID.md` is the prompt of a failed one, kept for 7 days                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `kamaji/routes/KEY.json`                          | The started pairs of custom route and MR of the key                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `kamaji/items/KEY.rows`                           | The rows of the newest report of the key as JSON, for each role. After each check, the daemon removes the Needs you rows with no pending item, and the rows of an ended PR with no pending item. The view of the key reads them, with the PR state of `kamaji/forge/KEY.json`, or of `kamaji/forge/SLUG-own.json` for the hub.                                                                                                                                                                                                                                                                                                            |
| `kamaji/items/KEY.retries`                        | The retry count of each failed job of the hub, as `<pipeline id>:<job name>`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `kamaji/forge/KEY.json`                           | The forge state: what GitLab showed at the last check                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `kamaji/details/PROJECT-NUMBER.json`              | The detail cache: the PR detail of one PR (see "Inside the daemon"). `PROJECT` is the project ref of the PR.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |

## Single instance and restart

- One daemon: the daemon holds a `flock` on `daemon.lock`. The operating system frees the lock when
  the process ends, also after `kill -9`.
- Restart: `build.sh` renames a new file over the binary. The daemon sees the new file, stops its
  managed loops and its retry tasks, and sends the started deliveries. A stopped retry writes a row.
  Then it calls `exec` on the new binary. The lock and the socket stay open. The clients connect
  again.

## Claude Code plugin

The folder `integrations/claude-code/` is a Claude Code plugin. It has all Claude Code knowledge.
`kamaji` has none.

| File                                | Content                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| ----------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `.claude-plugin/plugin.json`        | The name `kamaji`, and the type contract `types/index.d.ts`. The plugin has no `version`, so Claude Code never pins it.                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `hooks/hooks.json`                  | The hooks module `band.tsx` in `modules`. The `SessionStart`, `Stop`, and `StopFailure` hooks run the live `wait.sh` in the folder that `kamaji root` prints, with `asyncRewake` and a timeout of one week. `StopFailure` starts the next waiter after a turn that ends with an API error. The `SessionStart` hook with the matcher `compact` also runs the live `context.sh`, with no `asyncRewake`.                                                                                                                                                   |
| `wait.sh`                           | Runs `kamaji wait` with `CLAUDE_CODE_SESSION_ID` and `CLAUDE_PID`. For the `SessionStart` source `clear`, it adds `--inherit-watches`. With a `cwd` in the hook input, it adds `--dir <cwd>`. Exit 2 wakes Claude with the events or `kamaji error: <text>` on stderr.                                                                                                                                                                                                                                                                                  |
| `wait.test.sh`                      | The test of `wait.sh`, with a fake `kamaji` in `KAMAJI`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `context.sh`                        | Runs `kamaji watches` with `CLAUDE_CODE_SESSION_ID`. If the session has watches, it prints the `SessionStart` JSON with `additionalContext`: the watches, the path of `watch-harness.md`, and the rule for `kamaji error:`. Else it prints nothing.                                                                                                                                                                                                                                                                                                     |
| `context.test.sh`                   | The test of `context.sh`, with a fake `kamaji` in `KAMAJI`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `hooks/band.tsx`                    | The hooks module. At session start, or at the first draw of the band when no view is in `$.state`, it runs `kamaji follow` one time and keeps the view of the session folder, and starts the stream again 2 seconds after an end. In the main worktree, it keeps only the view whose watch has the session ID. After a failure, it draws nothing until a new stream sends lines. It draws the view in the band above the prompt. After a `Write` or an `Edit` in an artifact folder of the config, or a `Read` of a handoff, it runs `kamaji artifact`. |
| `hooks/band.test.tsx`               | The tests of `band.tsx`, for `claude plugin test`                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `types/index.d.ts`, `tsconfig.json` | The `View` type of the view lines and the `$.state` contract, and the type check configuration. When the harness loads the plugin, it writes `.claude-plugin/types/`.                                                                                                                                                                                                                                                                                                                                                                                   |
| `watch-harness.md`                  | The harness file: how the agent reads the results, the `watch-started` line, and the manual watch command                                                                                                                                                                                                                                                                                                                                                                                                                                               |

Claude Code installs this local plugin from the marketplace `agents` in `integrations/`
(`integrations/.claude-plugin/marketplace.json`). A symlink to the plugin folder does not work:
Claude Code does not load a hooks module whose real path is outside the marketplace folder. The
installed plugin can be a copy in the plugin cache, for example
`~/.claude/plugins/cache/agents/kamaji/unknown/`. The copy keeps the old version of a changed file.
The hooks run the live `wait.sh` and `context.sh`. A change of these scripts needs no step. After a
change of `hooks.json` or of a different plugin file, run `integrations/claude-code/install.sh`. It
installs a copy that differs from the folder again. The change takes effect at the next session
start or after `/reload-plugins`.

## Development

`build.sh` builds the binary and installs it to `~/.local/bin/kamaji`. Run `make check` before
`build.sh`. It runs three targets, and each target also runs alone:

- `make fmt`: `cargo fmt --check`
- `make lint`: `cargo clippy` with `-D warnings`. The lint `unwrap_used` stops `unwrap` outside of
  tests.
- `make test`: `test.sh`, which starts all test binaries at the same time and takes about 2 minutes.
  The unit tests are in `src/`, the forge and daemon tests in `tests/`. A test binary starts one
  test daemon at a time. It runs its own hard link to the `kamaji` build, so a cargo build during
  the tests does not restart the test daemons.

The test of a shell script is `<script>.test.sh` next to it: run `bash <file>`. The plugin tests run
from their folders: `bash tests/test.sh` in `integrations/herdr/`, and
`claude plugin test integrations/claude-code` for the band.

`standalone.test.sh` proves that the repo depends on no file outside it. It copies the repo to a
temporary folder, sets an empty home folder, and runs all shell tests there. kamaji contains no
workflow, so the script also fails if a file has a path of the personal configuration that uses
kamaji, or uses one of these names outside the tests:

- A phase or a kind of `tests/support/workflow.toml`, in `src/`, `integrations/`, or
  `defaults.toml`. `review` is an exception, because it is also a route.
- A skill of that file or of the list in the script, in these places, `references/`, or `skills/`.

Exit codes: 0 ok, 1 error. Exceptions:

- `kamaji check`: 4 network, 5 permanent error.
- `kamaji pr` and `kamaji pipeline`: 2 no open PR, 3 more than one open PR, 4 no `glab` or no
  permission, 5 network.
- `integrations/claude-code/wait.sh`: 2 wake Claude (the `asyncRewake` code).

## Migration

Clients that are older than an upgrade stay in use: agent sessions keep the old skill text, and a
waiting client keeps its old process. An upgrade has no migrations, and it keeps no second code path
for the old format.

- CLI and socket protocol: a change of the client API keeps no old path. The daemon answers an old
  client with an error, for example a `subscribe` request. The user starts the watch again one time.
- State files: `FORMAT_VERSION` in `src/persist.rs`. If you change the format, increase the version.
  The file `format` of the state folder has the version of the state. If it has a different version,
  or if a folder with state has no `format` file, the daemon deletes all state at its start. It
  keeps only `daemon.lock`, `daemon.pid`, `daemon.sock`, `kamaji.log`, `forge/`, and the watches
  that the new format can read. These watches continue with no client action. The next `wait` of
  each session with a deleted watch gets an error that tells the agent to run `kamaji watch` again.
  A forge state file of a different version goes away at its next read, and the next check is a
  first check.
