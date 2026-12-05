# watchd

`watchd` keeps the local git state and the GitLab state of each managed repo and worktree, with or
without an agent session. `watchd watch` saves the watch of an agent session. `watchd wait` waits,
then prints the new GitLab events (comments, failed pipelines, approvals) as JSON lines. The build,
the tests, and the exit codes are in the [main README](../README.md). The behaviors that the user
asked for are in [REQUIREMENTS.md](REQUIREMENTS.md).

## Overview

```mermaid
flowchart LR
  agent["Agent session<br/>(Claude Code + skill)"] -->|"runs"| watch["watchd watch<br/>(saves the watch)"]
  plugin["Plugin hooks<br/>(wait.sh)"] -->|"runs"| wait["watchd wait<br/>(blocks for events)"]
  plugin -->|"wakes with the events"| agent
  watch <-->|"Unix socket<br/>JSON lines"| daemon["watchd daemon<br/>(one process)"]
  wait <-->|"Unix socket<br/>JSON lines"| daemon
  daemon -->|"runs"| git["git, git-spice<br/>(child processes)"]
  git --> repos[("Repos and<br/>worktrees")]
  daemon -->|"runs, max 8 at a time"| glab["glab api<br/>(child processes)"]
  glab -->|"HTTPS"| gitlab[("GitLab")]
  daemon -->|"only writer"| files[("State files<br/>~/.local/state/watchd")]
  herdr["herdr plugin<br/>watch.sh"] -->|"runs"| follow["watchd follow<br/>(follower)"]
  band["Claude Code band<br/>(band.tsx)"] -->|"runs"| follow
  band -->|"runs"| artifact["watchd artifact"]
  follow <-->|"Unix socket"| daemon
  artifact <-->|"Unix socket"| daemon
```

One binary has three roles:

- Client: each `watchd watch`, `wait`, `status`, `kind`, `route`, `report`, `rows`, `artifact`, or
  `follow` call is a process that sends one JSON line to the daemon on `daemon.sock` and prints the
  answer (`src/protocol.rs`). `watchd watches` reads the state files and does not connect.
- Daemon: `watchd daemon` is one process for each user. It reads git and git-spice, polls GitLab,
  creates its state folder and log, writes all state files, and answers the clients. If no daemon
  runs, the first client starts it.
  A repo with `watchd.stateHome` has its own daemon (see "Managed repos").
- Engine: the daemon calls the engine through the `Engine` trait for each check. The engine runs
  `glab api` child processes. `watchd engine` runs one check, for debugging. It checks a copy of
  the engine state and does not save the state.

Two types of client stay connected:

- Waiter: `watchd wait` gets the events of all watches of one session. A `watchd watch` call is
  short: it writes an agent record for the key of its folder and mode, with the session ID, and
  exits. An agent record selects events. The polling of the MRs of a managed repo continues with
  no agent. The project-wide check needs a hub agent (see "Targets").
- Follower: `watchd follow` gets the sidebar state, then each new event log line, each sidebar
  change, and each new, changed, or removed view (`src/view.rs`). The herdr plugin `watch.sh` and
  the band of the Claude Code plugin are followers.

Callers:

- The skills run `watchd watch`, `unsubscribe`, `status`, `route`, `report`, and `rows`, as
  `references/watch/gitlab.md` tells them.
- The Claude Code plugin (`integrations/claude-code/`) runs `watchd wait` and `watchd watches` in
  its command hooks, and `watchd follow` and `watchd artifact` in its hooks module (see "Claude Code
  plugin").
- `bump`, `hub`, `review-pr`, `debug-gitlab`, and `skills/work/work-start.sh` run `watchd kind`. It
  sets the kind of work of the worktree of the current folder.
- The herdr plugin `watch.sh` reads the stdout of `watchd follow`. It does not read the state files.

## Managed repos

The managed set (`repos.json`) has the repos that the daemon watches:

- A client request from a folder in a git repo adds the repo. A `follow` or `wait` request adds no
  repo.
  `watchd watch --repo PATH` adds the repo of `PATH`.
- At start, the daemon adds the repo of each agent record.
- If the folder of a repo is gone, the main loop removes the repo.

A repo with the git configuration key `watchd.stateHome` has its own daemon. Its clients use the
value as the base folder of the state files, and they start no daemon. The
[sample](sample/README.md) uses it for its test daemon. A `wait` selects the daemon from its
working folder, not from the watched repo: an agent in a different folder waits on the default
daemon and gets no event of a `watchd.stateHome` watch.

The daemon makes no herdr calls.

## One watch

A `watch` call saves the watch and exits at once. A `wait` call keeps its socket connection open
until a watch of the session has events.

```mermaid
sequenceDiagram
  participant A as Agent
  participant C as watchd watch
  participant H as Plugin hook
  participant W as watchd wait
  participant S as Server task
  participant R as Managed loop task
  participant E as Engine + glab
  participant F as State files
  A->>C: watchd watch --session ID
  C->>S: connect (start the daemon if needed), send watch
  S->>F: write subs/KEY.json
  S->>R: poke: start a round now
  S-->>C: ok
  C-->>A: exit 0
  H->>W: watchd wait --session ID --owner-pid PID
  W->>S: connect (start the daemon if sessions/ID.json exists), send wait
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
- `watchd wait` checks the owner PID each 3 seconds, only that PID. In three cases it exits 0 with
  no output: the owner ends, the session has no watch, or a newer waiter replaces it.
- If the daemon closes the socket, for example at a restart, `watchd wait` connects again. If the
  send of the events fails, the server puts the events back in the inbox.
- Replace: a `watch` of a second session for a key with a record takes the record. The next `wait`
  of the first session gets one `replaced` event for the key.
- Rename: a `wait` with `--rename-owner-session` and a new session ID takes the watches of the live
  session with the same owner PID. An away session keeps its watches. The Claude Code plugin sets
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

- Main loop: each tick (`WATCHD_TICK`, default 5 s), the loop checks the owner process of each
  session. It ends the agent records of a session that is away for the grace period, and the
  agent records with a gone worktree folder. It removes the gone repos, starts a managed loop for
  each managed repo, and runs the local round. It restarts on a new binary. It stops after 10
  minutes with no agent record and no follower. The session rules:
  - Live: the owner process is alive.
  - Away: the owner process is gone. The loop sets `owner_gone_at`. The agent records and the
    inbox stay. The events wait for the return of the session. A `wait` of a different session
    with the same owner PID also makes a live session away, for example after `/resume`.
  - Back: a `wait` of the session ID clears `owner_gone_at`, also with a new owner PID.
  - Ended: the session is away for the grace period (`WATCHD_GRACE_SECONDS`, default 1800 s). The
    loop ends each agent record of the session, and the pending items go to the hub. Then it
    removes the session record.
  - Worktree gone: the loop ends the record with the error `the worktree is gone: PATH`. The next
    `wait` of the session gets the error.
- Local round: for each managed repo, one `git worktree list` and one read of the shared refs
  (`refs/spice/data` and `origin/HEAD`). The key of a worktree is its HEAD, its branch, and the
  shared refs. When the key changes, the round reads the git-spice stack
  (`git-spice log short --json`). Then it runs the conflict test: `git merge-tree` of the top
  branch and `origin/<default>`. The test does not use the default branch or the branches of
  merged or closed MRs. If a branch below the top has an ended MR, only the commits above that
  branch count. When an MR ends, the next local round runs the test again.
- Managed loop: one round is the fetch of origin, the fast-forward of the main checkout, the MR
  lookup of new branches, and one check for each target, in parallel. A blocked fast-forward is one
  open `pull-blocked` item. With no `origin/HEAD`, or with no agent record of the repo, the fetch
  and the fast-forward are off: a fetch over SSH can ask to unlock the SSH agent. Then the loop
  waits: 120 seconds with a live agent of the repo, 900 seconds with none. After each quiet round
  (no event, no move of the default branch, no failed check), the wait doubles, up to the smallest
  `--max-interval` of the live agents (default: 10 minutes). A cap below 120 seconds is the whole
  wait. An agent record from before `--max-interval` gets the default cap, and the client ignores
  the old `--interval` flag. A `wait` of a session sets the wait back to 120 seconds, or to the
  shorter cap. A poke sets the wait back too, and ends the wait early. After a network error or a
  system sleep, the loop waits for the network.
- Targets: each review link, and the MRs of each worktree and of each live author agent. A repo
  with a hub agent also has the hub (the project) and the own open MRs with no worktree (key
  `<slug>-own`). An away hub session counts until its record ends. An MR is in one author or own
  target only.
- MR lookup: for a branch with no git-spice MR, the loop asks GitLab for the open MR of the branch
  one time. A result is a review link.
- Check: the engine gives one event set for each MR, with no mode. Then the check does these
  steps:
  - Local pushes: if the local branch or its reflog has the `new_head` of a `pushed` event, the
    event gets `local: true`. The reflog keeps a push that a later amend or restack took out of
    the branch.
  - Other pushes: the check fetches the MR head (`refs/merge-requests/<iid>/head`), with no local
    ref, so that the agent has the commits. A failed fetch is one log line, and the event goes out.
  - Review branch: after the fetch, the daemon moves the local branch of a review worktree to the
    MR head and sets `origin/<branch>` to it. It fast-forwards the branch. If a force push replaced
    the branch and it has no commit after `old_head`, the daemon resets it. Changes in tracked
    files, an untracked file in the way, local commits, or another branch keep the branch, with
    one log line.
  - Filter: `src/core/filter.rs` keeps the event kinds of the mode of the key, and drops the events
    that fail a condition of the mode. With an `events` list in the agent record
    (`watchd watch --events`), it keeps only these kinds, plus `merged` and `closed`.
  - Needs: the worktree state and the sidebar get the needs list of the mode, in its order. Both
    modes write `reply` for a thread that waits for the user.
  - Errors: after a permanent error, or after 5 other errors in a row, the check ends the agent
    record of its key. A network error does not count. Two cases make a network error: the
    text matches a pattern in `src/nap.rs`, or `nc` cannot reach port 443 of the GitLab host. For
    example, `glab auth status` fails with no network text during an outage.
- Events: the events of a key with an agent record go to its inbox, also while its session is
  away. The events of a key with no agent record go to the hub as pending items.
- Ended MRs: the hub check gets the MRs of the items of the hub (`--item-mr`), and it saves the
  merge or close time of each ended MR from GitLab. The items of an ended MR, also the model items,
  stay for 24 hours after the end, then the hub prune removes them. An ended MR with no items loses
  its rows at the next hub check.
- Errors: the error text of an ended agent record is `watchd: MODE watch KEY: TEXT`, because a
  session can have more than one watch. The next `wait` of the session gets it.
- Router: for the events that go to a live hub, `src/engine/router/` selects an action for each
  event, and starts the review and bump agents. The hub check holds a review request for one
  check, and longer while the MR is a draft. The lock is free during the agent starts. An agent
  start runs `work/work-start.sh <title> --branch <branch> --no-track --skill <skill> <MR URL>` in
  the skill folder `$WATCHD_SCRIPTS`, else `~/.config/agents/skills/`. The agent integration gives
  the kind and the prompt that runs the skill. Exit code 5 is a branch that is open in a workspace
  already. A failed default-branch job with a runner failure gets 2 retries at most, in a task of
  its own. A handled event does not go to the hub inbox. If a round has only handled events, the
  daemon writes the rows of the hub report, and the view shows them. Else all events go to the
  inbox, and the client gets only the events that the router did not handle. The next hub report
  also shows the handled rows. In the manual mode of `/hub` (`watchd watch --manual`), the router
  starts no agent and retries no job: see the table below.

  Automatic actions of the hub:

  | Event | `auto` | `manual` |
  | --- | --- | --- |
  | Review request from a person | Review agent, at the first check after the request, while the MR is not a draft | Pending row with the cell `Review requested`, at the first check. No agent |
  | Bump MR that requests the review of the user | Bump agent | The same row as a review request |
  | Bump MR with no review request | Bump agent | No row |
  | Failed default-branch job, runner failure | Retry, 2 times at most | No row, no retry |
  | Failed default-branch job, other failure | The hub model runs a triage, then starts a debug agent | No row, and the hub model gets no event |
  | To-dos, mentions, comments on MRs of other people, `pull-blocked`, items of own worktrees | Rows | Rows |

- Wake sets: for the events that go to a live author or review agent, `src/core/filter.rs` gives the
  wake set of the role (author, review, or bump). The rows with no waking event are handled rows,
  with the same rules as the hub: they become Info rows of the view, and the agent does not see
  them.

Each task takes the `memory` lock before it reads or changes the state in memory or the state
files: the `Store` of the state files is in the locked `Memory`. After each change, the task sends
the `changed` signal, and the waiting connections read the files again.

## Source layout

| Path | Content |
| --- | --- |
| `src/main.rs` | The subcommands |
| `src/client/` | The client commands: flags, key, connection, start of the daemon, output, exit code |
| `src/protocol.rs` | The requests and responses on the socket |
| `src/server.rs` | The socket server, the waiting `wait`, the `follow` stream |
| `src/daemon/` | The main loop, the local round, the managed loops, the checks, the lock, the restart. `store.rs` writes the state files. |
| `src/local/` | The `git` and `git-spice` calls: worktree list, shared refs, stack, conflict test, fetch, fast-forward |
| `src/report.rs` | The Markdown text of `watchd report` |
| `src/view.rs` | The view of a watch key for `watchd follow` and `watchd rows`: the branches in stack order, their status, rows, and artifacts, and the common artifacts |
| `src/core/` | Logic with no input or output: agent records, pending items, event log lines, worktree state and targets, the event kinds, needs, and wake sets of each mode (`filter.rs`) |
| `src/engine/` | The GitLab checks. `hub.rs` watches the project. `mrs.rs` watches the MRs of a worktree or a review. `lookup.rs` finds the open MR of a branch. The module doc of `mod.rs` has the table of events. `router/` selects the action of each hub event. |
| `src/workspaces.rs` | The skill scripts of the agent starts and the agent list |
| `src/glab.rs`, `nap.rs`, `key.rs`, `paths.rs`, `persist.rs`, `platform.rs` | Helpers: `glab` calls, the wait between rounds, keys, paths, JSON files, macOS calls |
| `integrations/claude-code/` | The Claude Code plugin: command hooks, the band module, `wait.sh`, `context.sh`, and the runner file |
| `tests/` | The engine against a fake `glab`, and real test daemons with the fake engine (`src/engine/fake.rs`), real git repos, and a fake `git-spice` |

## State files

The base folder is `$XDG_STATE_HOME`, or `~/.local/state`. A client in a repo with
`watchd.stateHome` uses the value of that key. Each agent record and each target has a
key. A hub key is the repo slug (the short name of the repo). An author key also has a hash of
the worktree. A review key also has `-review-IID` at the end.

| Path | Content |
| --- | --- |
| `watchd/daemon.sock`, `daemon.lock`, `daemon.pid` | The socket, the lock for one daemon, the PID |
| `watchd/watchd.log` | The text log, also the stdout and stderr of the daemon |
| `watchd/format` | The format version of the state (see "Migration") |
| `watchd/events.jsonl` | The event log, which `follow` reads |
| `watchd/repos.json` | The managed set |
| `watchd/worktrees/HASH.json` | The state of one worktree: branch, key, stack, MRs and the MR of each stack branch, conflict, kind, stage, artifacts with the time of their last record, and the ended MRs of the stack. `HASH` is the first 12 characters of the SHA-1 of the path. |
| `watchd/reviews.json` | The review links: a worktree and the MR that it reviews |
| `watchd/subs/KEY.json` | One agent record, with the ID of its session |
| `watchd/sessions/ID.json` | One session: the owner PID and `owner_gone_at`. `replaced` has the keys that a different session took. `ended` has the keys whose record ended while the session had them. `upgraded` is true from a format change that deleted a record of the session to the next wait. |
| `watchd/inbox/KEY.jsonl` | Events that no waiter took yet |
| `watchd/inbox/KEY.routing` | The report fields of the handled rows in the inbox, for the next hub report |
| `watchd/items/KEY.json` | The pending items of the key |
| `watchd/items/KEY.rows` | The rows of the newest report of the key as JSON, for each mode. After each check, the daemon removes the Needs you rows with no pending item, and the rows of an ended MR with no pending item. The view of the key reads them, with the MR state of `watch-gitlab/KEY.json`, or of `watch-gitlab/SLUG-own.json` for the hub. |
| `watchd/items/KEY.retries` | The retry count of each failed job of the hub, as `<pipeline id>:<job name>` |
| `watch-gitlab/KEY.json` | The engine state: what GitLab showed at the last check |

## Single instance and restart

- One daemon: the daemon holds a `flock` on `daemon.lock`. The operating system frees the lock when
  the process ends, also after `kill -9`.
- Restart: `build.sh` renames a new file over the binary. The daemon sees the new file, stops its
  managed loops and its retry tasks, and sends the started deliveries. A stopped retry writes a
  row. Then it calls `exec` on the new binary. The lock
  and the socket stay open. The clients connect again.

## Claude Code plugin

The folder `integrations/claude-code/` is a Claude Code plugin. It has all Claude Code knowledge.
`watchd` has none.

| File | Content |
| --- | --- |
| `.claude-plugin/plugin.json` | The name `watchd`, and the type contract `types/index.d.ts`. The plugin has no `version`, so Claude Code never pins it. |
| `hooks/hooks.json` | The hooks module `band.tsx` in `modules`. The `SessionStart`, `Stop`, and `StopFailure` hooks run the live `~/.config/agents/daemon/integrations/claude-code/wait.sh` with `asyncRewake` and a timeout of one week. `StopFailure` starts the next waiter after a turn that ends with an API error. The `SessionStart` hook with the matcher `compact` also runs the live `context.sh`, with no `asyncRewake`. |
| `wait.sh` | Runs `watchd wait` with `CLAUDE_CODE_SESSION_ID` and `CLAUDE_PID`. For the `SessionStart` source `clear`, it adds `--rename-owner-session`. Exit 2 wakes Claude with the events or `watchd error: <text>` on stderr. |
| `wait.test.sh` | The test of `wait.sh`, with a fake `watchd` in `WATCHD` |
| `context.sh` | Runs `watchd watches` with `CLAUDE_CODE_SESSION_ID`. If the session has watches, it prints the `SessionStart` JSON with `additionalContext`: the watches, the path of `watch-runner.md`, and the rule for `watchd error:`. Else it prints nothing. |
| `context.test.sh` | The test of `context.sh`, with a fake `watchd` in `WATCHD` |
| `hooks/band.tsx` | The hooks module. At session start, or at the first draw of the band when no view is in `$.state`, it runs `watchd follow` one time and keeps the view of the session folder, and starts the stream again 2 seconds after an end. In the main checkout, it keeps only the view whose agent record has the session ID. After a failure, it draws nothing until a new stream sends lines. It draws the view in the band above the prompt. After a `Write` under `~/.ai/<repo>/<folder>/`, or a `Read` of a handoff, it runs `watchd artifact`. |
| `hooks/band.test.tsx` | The tests of `band.tsx`, for `claude plugin test` |
| `types/index.d.ts`, `tsconfig.json` | The `View` type of the view lines and the `$.state` contract, and the type check configuration. When the engine loads the plugin, it writes `.claude-plugin/types/`. |
| `watch-runner.md` | The runner file: how the agent starts the watch and reads the results |

Claude Code installs this local plugin from the marketplace `agents` in `integrations/`
(`integrations/.claude-plugin/marketplace.json`). A symlink to the plugin folder does not work: Claude
Code does not load a hooks module whose real path is outside the marketplace folder. The installed
plugin can be a copy in the plugin cache, for example `~/.claude/plugins/cache/agents/watchd/unknown/`. The copy
keeps the old version of a changed file. The hooks run the live `wait.sh` and `context.sh`. A
change of these scripts needs no step. After a change of `hooks.json` or of a different plugin
file, run `~/.config/agents/integrations/claude-code/install.sh`. It installs a copy that differs from the
folder again. The change takes effect at the next session start or after `/reload-plugins`.

## Development

Run `make check` before `build.sh`. It runs three targets, and each target also runs alone:

- `make fmt`: `cargo fmt --check`
- `make lint`: `cargo clippy` with `-D warnings`. The lint `unwrap_used` stops `unwrap` outside of
  tests.
- `make test`: `test.sh`, which starts all test binaries at the same time

## Migration

Clients that are older than an upgrade stay in use: agent sessions keep the old skill text, and a
waiting client keeps its old process. An upgrade has no migrations, and it keeps no second code
path for the old format.

- CLI and socket protocol: a change of the client API keeps no old path. The daemon answers an old
  client with an error, for example a `subscribe` request. The user starts the watch again one
  time.
- State files: `FORMAT_VERSION` in `src/persist.rs`. If you change the format, increase the version.
  The file `format` of the state folder has the version of the state. If it has a different
  version, or if a folder with state has no `format` file, the daemon deletes all state at its
  start. It keeps only `daemon.lock`, `daemon.pid`, `daemon.sock`, `watchd.log`, and the watch
  records that the new format can read. The watches of these records continue with no client
  action. The next `wait` of each session with a deleted record gets an error that tells the agent
  to run the watch command again. An engine state file of a different version goes away at its next read, and the
  next check is a first check.
