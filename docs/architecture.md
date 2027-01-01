# Architecture

kamaji is one binary with three parts:

- Client: each command except `daemon` is a short process. Most send one JSON line to the daemon on
  a Unix socket and print the answer. The first client starts the daemon.
- Daemon: one process for each user. It is the only writer of the state files.
- Forge: the checks of the forge, behind the `Forge` trait. Each forge has its own implementation,
  which runs the CLI of the forge: `glab` or `gh`. The host of the remote selects the forge of each
  repo, so one daemon serves both.

```mermaid
flowchart LR
  hooks["Harness hooks"] -->|"run"| wait["kamaji wait"]
  followers["Band, sidebar, notifications"] -->|"run"| follow["kamaji follow"]
  mod["Harness mod"] -->|"runs"| attach["kamaji attach"]
  wait <-->|"socket"| daemon["kamaji daemon"]
  follow <-->|"socket"| daemon
  attach <-->|"socket"| daemon
  daemon -->|"runs"| git["git, git-spice"]
  daemon -->|"runs"| cli["Forge CLI"]
  daemon -->|"writes"| files[("State files")]
  daemon -->|"runs"| scripts["work-start.sh, mux.sh"]
```

`kamaji wait`, `kamaji follow`, and `kamaji attach` stay connected. A waiter blocks until its session
has events or work lines. A follower gets each event, sidebar change, and view. An attached
integration gets the texts of `submit-after-turn` for its harness process, one at a time, and answers
after each one ran. The daemon types a text only if no integration can run it. The integration also
tells the daemon when a dialog blocks the agent, and the notifications show it. The daemon starts
agents and calls the multiplexer only through scripts in `skills/`, `bin/`, and `integrations/`, so
it knows no harness and no multiplexer.

## Rounds

- Main loop, every 5 seconds: ends the watches of gone sessions and worktrees, restarts on a new
  binary, updates the works outside git from their files, starts the agents of the due scheduled routes in a
  task, and runs the local round. It stops the daemon after 10 minutes with no live session in a
  managed worktree, no live watch, no follower, no attached integration, and no waiting
  `submit-after-turn` request.
- Local round: git only, no network. It reads the worktrees and stacks of all managed repos, tests
  for conflicts with the trunk, computes the phases, finds the works that ended, tests the open works
  against each other for conflicts, and starts watches. It reads the worktrees and refs of a repo with
  git only after a change of the inode, size, or modification time of their files in the git folder.
- Forge round, one loop for each repo: fetches origin, fast-forwards the main worktree, finds the
  PRs of new branches, and checks each target in parallel. The fetch and the fast-forward need a
  live agent, because a fetch can ask to unlock the SSH key. For a repo with no supported forge, the
  round does only the git part. At a rate limit of GitHub, the next round waits for its reset.
- Realtime events: an event of a watched PR only starts a forge round. The rounds are the one source
  of events. GitLab has one socket for each host. GitHub has one `gh event listen` process for each
  PR, at most 10, and the PRs with a live agent come first.

A check gives events. The filter keeps those of the role. The router then selects an action for each
event of the hub: start an agent, retry a job, ask, or show a row. The rest goes to the inbox of the
watch.

All tasks share one lock on the state. No task holds it during a network call or an agent start.

## Managed repos

The daemon watches each repo that a client command ran in. `wait`, `follow`, and `attach` add no
repo. A repo goes away when its folder is gone. Outside git, a session has its own work with a kind, a
phase, and files, but the daemon runs no round there.

If a repo sets the git config key `kamaji.stateHome`, its clients use the daemon with that state
folder, and never start one. The [sample](../sample/README.md) uses it for its test daemon.
`kamaji wait` and `kamaji attach` select the daemon from their working folder, not from the watched
repo.

## State files

They are in `$XDG_STATE_HOME/kamaji`, by default `~/.local/state/kamaji`. A key is the repo name for
the hub, plus a hash of the worktree for other watches, plus `-review-<number>` for a review.

| Path                                       | Content                                                           |
| ------------------------------------------ | ----------------------------------------------------------------- |
| `daemon.sock`, `daemon.lock`, `daemon.pid` | The socket, the lock, and the PID of the daemon                   |
| `kamaji.log`                               | The text log                                                      |
| `events.jsonl`                             | The event log of the last 7 days                                  |
| `format`                                   | The format version of the state                                   |
| `repos.json`                               | The managed repos                                                 |
| `reviews.json`                             | The PR that each review worktree reviews                          |
| `worktrees/HASH.json`                      | One worktree: branches, PRs, role, works, artifacts, work lines   |
| `folder-works/ID.json`                     | The work of one session outside git, and when the session went away |
| `works/HASH.json`                          | One repo: the last work ids, gone works, and conflicts of works   |
| `schedules/HASH.json`                      | One repo: for each scheduled route, its expression and the time up to which it is done |
| `watches/KEY.json`                         | One watch                                                         |
| `sessions/ID.json`                         | One session: its harness process, worktree, and ended watches     |
| `inbox/KEY.*`                              | The new, the unreported, and the last reported events, the error  |
| `items/KEY.*`                              | The open points, the rows, and the retry counts                   |
| `asks/KEY.json`                            | The asks with no answer                                           |
| `routes/KEY.json`                          | The custom routes that started, with their PRs                    |
| `submits/ID.*`                             | The `submit-after-turn` requests that wait, and failed prompts    |
| `forge/KEY.json`                           | What the forge showed at the last check                           |
| `details/PROJECT-NUMBER.json`              | The cached description and discussions of one PR                  |
| `rounds/`                                  | Scratch files of the running forge rounds                         |

`kamaji debug state` prints the state as JSON.

## One daemon, and its restart

The daemon holds a `flock` on `daemon.lock`, so a second one exits at once. When `build.sh` installs
a new binary, the daemon ends its running tasks and calls `exec` on the new file. The lock and the
socket stay open, and the waiting clients connect again.
