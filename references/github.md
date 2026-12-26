# Watch: GitHub

The forge file for GitHub. Run each command in the repo of the watched PRs. `kamaji` is the client
of the daemon, on PATH. Paths that start with `../` are relative to the folder of this file.

| Function                              | Command                                                                                    |
| ------------------------------------- | ------------------------------------------------------------------------------------------ |
| Watch command, hub                    | `kamaji watch --session <id>`                                                              |
| Watch command, hub manual             | `kamaji watch --session <id> --manual`                                                     |
| Watch command, `mine`                 | `kamaji watch --session <id>` in the worktree of the PRs                                   |
| Watch command, `theirs` or review key | `kamaji watch --session <id> --review --pr <number>`                                       |
| Watch command, chosen kinds           | `--events <kind>,<kind>` after the flags of the watch command                              |
| Watch command, longest interval       | `--max-interval <minutes>` after the flags of the watch command. Default: 2                |
| Unwatch                               | `kamaji unwatch --session <id>`, with the `--review` and `--pr` flags of the watch command |
| Daemon status                         | `kamaji status`                                                                            |
| Config value                          | `kamaji config get <key>`, for example `branch.format` or `ticket.url`                     |
| Ticket of the work                    | `kamaji ticket`. Save it: `kamaji ticket <id> [--title <title>]`                           |
| Route action                          | `kamaji route --pr <number> --action <bump\|review\|none>`                                 |
| Answer an ask                         | `kamaji route --row <row> --action <start\|skip> [--note <text>] [--reset-local]`          |
| Report                                | `printf '%s' '<json>' \| kamaji report <flags of the watch command>`                       |
| Rows                                  | `kamaji rows <flags of the watch command>`                                                 |
| PR details: branches, author, labels  | `kamaji pr show <url>`                                                                     |
| Author of a PR                        | `kamaji pr show <url> \| jq -r .author`                                                    |
| Assignees of a PR                     | `kamaji pr show <url> \| jq -r '.assignees[]'`                                             |
| User of the session                   | `gh api user --jq .login`                                                                  |
| URL of a commit                       | `kamaji pr show <url> \| jq -r '(.web_url \| sub("/pull/.*"; "")) + "/commit/<sha>"'`      |
| Logs of the failed jobs of a CI run   | `kamaji ci failed-logs <commit SHA or run id>`                                             |
| Retry a job                           | `gh run rerun --job <job id>`                                                              |
| Start the CI of a PR                  | None: see "Missing CI"                                                                     |
| Retry a job and wait for the new job  | `kamaji job retry <job id>`                                                                |

- `<id>` is the session ID. The harness file tells how to get it.
- The watch and unwatch commands are for the user's "watch" and "stop watch", and for the "Run
  `kamaji watch` again" error (see `common.md`). The daemon starts and ends the watches.
- The daemon deletes the state of an earlier `theirs` watch of the PR at the first start, as
  `--reset` does. A watch command of the user has no `--reset`.
- The `mine` watch gets the events of all PRs of the worktree. With one `--pr <number>` for each PR,
  it gets only the events of these PRs.
- Report: the JSON goes in single quotes. Replace each `'` in the JSON text with a space. The
  command prints nothing on success. `--print` prints the Markdown report, for debugging.
- The id of a PR is `#<number>`.
- `--events` is optional. With no flag, the watch gets all kinds of its role. The flag can only
  remove kinds: a kind outside the list of the role exits `1`, and the stderr text has the list.
  `merged` and `closed` always come, because they end the watch. They wake you only if the role file
  has them.
- The events are in the doc comment of `../src/forge/mod.rs`.

## CI

A commit has more than one CI run: one for each workflow, plus the checks of other apps and the
commit statuses. An event has their combined result, and its CI id is the full commit SHA.

- `failed-logs` prints the logs of the failed steps. For a check of another app, it prints the URL.
- `failed` of a `ci` event has only the jobs of GitHub Actions. A check of another app has no retry.
- GitHub refuses a retry while the CI run of the job is active. `kamaji job retry` waits for the end
  of the run. `gh run rerun` fails.
- A retry gives each job of the CI run a new id. `kamaji job retry` also accepts an old id.
- A scheduled or manual run on the trunk gives its own `trunk-failed` event. Its CI id is the run
  id.

## To-dos

GitHub has no list of to-dos, so kamaji makes them from the open PRs of other people. A to-do ends
with the PR, or earlier:

| `detail` of the `todo` event | Ends when                                                                         |
| ---------------------------- | --------------------------------------------------------------------------------- |
| `review_requested`           | The request, also of a team of the user, is gone, for example after a review      |
| `assigned`                   | The user comments, reviews, or reacts later, or is not an assignee any more       |
| `mentioned`                  | The user comments, reviews, or reacts later, or the mention is older than 14 days |

## Missing CI

No call starts the CI of a PR. Do not close and reopen the PR, and do not push an empty commit.

A CI run can wait for approval: the `detail` of the `no-ci` event tells it, and its `url` is the CI
run. Never approve a run, because the approval runs code of another person. Put the event under
Needs you with the URL.

## Access

The command `gh auth login` gives a token with all the permissions that kamaji needs. If an error
text has `gh auth login`, `Resource not accessible`, or `no access`, tell the user.
