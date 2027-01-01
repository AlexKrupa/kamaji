# Watches

A watch connects a session to the events of its PRs. The daemon starts and ends it: you do not run a
command. For the terms, see the [glossary](../GLOSSARY.md).

## Start

A session gets its watch when the rule of its worktree role applies:

| Role     | Set by                                                         | The watch starts when          |
| -------- | -------------------------------------------------------------- | ------------------------------ |
| `mine`   | `/work` on your branch or a new one, or a route with this role | A PR of the worktree is open   |
| `theirs` | `/work` on the PR of another person, or the `review` route     | The PR is open                 |
| `bot`    | `/work` on a bot PR, or the `bump` route                       | The PR is open                 |
| `hub`    | `/hub` in the main worktree                                    | At once, only for that session |

The daemon finds a PR through git-spice. For a branch with no git-spice PR, it asks the forge one
time.

If you become an assignee of a `theirs` or `bot` PR, its role changes to `mine`, until you are no
longer one.

## Why did my watch not start?

`kamaji status` prints one line for each watch: key, role, PRs, `live` or `away`, and the count of
waiting events. If your watch is not there, look for the cause:

| Cause                                                                  | Fix                                                                   |
| ---------------------------------------------------------------------- | --------------------------------------------------------------------- |
| The work has no open PR                                                | Open one.                                                             |
| git-spice does not know the PR, and you opened it after the one lookup | Say "watch !12" or "watch #12", with the number of the PR.            |
| You stopped the watch, or an error ended it                            | Say "watch". It removes the stop mark.                                |
| The worktree has no role, because `/work` did not make it              | Say "watch". The worktree gets its role from the watch.               |
| The repo has no [supported forge](../README.md#supported-tools)        | None: only the hub watch works there, with git events and schedules.  |
| The repo is on GitHub, and `gh` is not installed or has no login       | Install it, and run `gh auth login`.                                  |
| The daemon does not know the repo                                      | Run `kamaji rows` in the repo, then start a new turn.                 |
| Another live session has a watch in the worktree                       | Use that session, or say "watch" here to take the watch.              |
| The session is in a different folder                                   | Start the session in the worktree.                                    |
| The integration of your harness is not installed                       | [Install it](../README.md#supported-tools), then start a new session. |

The daemon log is `kamaji.log` in the [state folder](architecture.md#state-files), by default
`~/.local/state/kamaji`.

## Delivery

```mermaid
sequenceDiagram
  participant Session
  participant Hook as Harness hook
  participant Daemon
  Session->>Hook: a turn starts or ends
  Hook->>Daemon: kamaji wait
  Daemon->>Daemon: a forge round finds events
  Daemon-->>Hook: the events
  Hook-->>Session: gives them, and wakes it if it is idle
```

- Only events with an action for the role wake the agent. The others are Info rows in the view.
- Events that come during a turn reach the agent between two tool calls. The agent finishes its
  current step first, unless an event makes that step wrong.
- After you press Esc, new events wait for your next prompt.
- Messages from other works, ended works, and conflicts between works come in the same way. They
  need no watch and no PR.
- If you close the session, its events wait for its return. After 30 minutes, the watch ends, and
  its open points go to the hub.
- After `/clear`, the new session takes the watches of the old one.

A repo with a live agent gets a forge round every 2 minutes. It also gets one within seconds after a
realtime event of a watched PR. With no live agent, the pause is 15 minutes.
`--max-interval <minutes>` of `kamaji watch` lets the pause of a quiet repo grow.

## GitHub

The events are the same as on GitLab, with these differences:

- All CI of a commit has one result: the newest run of each workflow and event, the checks of other
  apps, and the commit statuses. A manual or scheduled run does not count for the commit. An allowed
  failure does not count.
- Realtime events are for comments, reviews, pushes, merge conflicts, the end of CI, and the end of a
  PR. They are for at most 10 PRs, first those with a live agent.
- With a live agent, each other event comes at most 2 minutes late, or later with a longer
  `--max-interval`. A reaction can come about 10 minutes late.
- Only a thread on the diff can be unaddressed. A comment on the PR and a review text cannot.
- A blocked merge has no reason, except for a review that requests changes.
- No call starts the CI of a PR. A PR with missing CI waits under Needs you.
- When less than 20 % of the API points of the hour are left, the pause is 15 minutes until the
  reset.
- GitHub has no list of to-dos. The hub makes them from the review requests of you or of a team of
  yours, and the assignments and mentions of you, on open PRs of other people. Comment, review, or
  react to end an assignment or a mention. A mention of a team and a mention that is older than 14
  days give no to-do.
- All CI of a trunk commit gives one failure. Each scheduled or manual run on the trunk gives its
  own.

## End

A watch ends in these cases:

- All its PRs are merged or closed.
- The session does not come back, or the worktree is gone.
- You say "stop watch". This sets a stop mark on the work: the daemon starts no watch for it until
  you say "watch".
- The forge gives a permanent error, or 5 other errors in a row. This also sets the stop mark.
  Network errors and a rate limit do not count.
- Another session takes the watch. The first session gets a `replaced` event.

## Automatic actions of the hub

`/hub` runs in `auto` mode, and `/hub manual` in `manual` mode.

| Event                                 | `auto`                                                       | `manual`                   |
| ------------------------------------- | ------------------------------------------------------------ | -------------------------- |
| A person requests your review         | `review` agent at the next check, when the PR is not a draft | Row `Review requested`     |
| A bot opens a PR                      | `bump` agent                                                 | Nothing                    |
| A bot requests your review            | `bump` agent                                                 | Row `Review requested`     |
| A trunk job fails because of a runner | Retry, 2 times at most                                       | Nothing                    |
| A trunk job fails for another reason  | `debug` agent, after an ask                                  | Nothing                    |
| A custom route matches                | Its agent, maybe after an ask                                | Row `Route <name> matched` |
| A scheduled route is due              | Its agent, maybe after an ask                                | Nothing. It stays due.     |
| To-dos, comments, a blocked pull      | Row                                                          | Row                        |

A route that is off starts no agent (see [Routes](config.md#routes)). In `manual` mode, a comment on
a watched PR goes to its watch and not to the route. A [scheduled route](config.md#scheduled-routes)
that is due waits for a hub in `auto` mode, and `kamaji status` shows it as `due`.

## Asks

An ask is a question to the hub agent before a start. The agent answers with
`kamaji route --row <row> --action start|skip`. The row stays in Needs you until then. The ask of a
scheduled route also ends if the next time of the route starts or skips an agent. The daemon asks in
these cases:

- `debug`: always. The hub agent finds the cause of the failure first and gives it as `{note}`.
- A custom route with an `ask` text: only if an agent of the route is already open.
- A custom route that matches on a watched PR while no hub runs: the next hub session gets the ask.
- A failed start of any agent: the agent can fix the cause and start again.

If `branch.format` has `{ticket-id}` and there is no `ticket.placeholder`, `debug` and the custom
routes that need a new branch start no agent, and the row shows this.
