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

- `<id>` is the session ID. To get it, see the harness file.
- Use the watch and unwatch commands only when the user says "watch" or "stop watch", or on the "Run
  `kamaji watch` again" error (see `common.md`). Otherwise, the daemon starts and ends the watches.
- When a `theirs` watch starts for the first time, the daemon deletes the state of any earlier watch
  of that PR, like `--reset` does. Do not use `--reset` for a watch command that the user asked for.
- The `mine` watch gets events for all PRs of the worktree. To limit it to certain PRs, add
  `--pr <number>` for each.
- Report: the JSON goes in single quotes. Replace each `'` in the JSON text with a space. The
  command prints nothing on success. `--print` prints the Markdown report, for debugging.
- The id of a PR is `#<number>`.
- `--events` is optional. Without it, the watch gets all kinds for its role. The flag can only
  narrow this down: if you pass a kind that the role does not have, the command exits `1` and prints
  the list on stderr. You always get `merged` and `closed`, because they end the watch, but they
  wake you only if they are in the role file.
- The events are described in the doc comment in `../src/forge/mod.rs`.

## CI

A commit can have several CI runs: one for each workflow, plus checks from other apps and commit
statuses. An event contains the combined result, and its CI id is the full commit SHA.

- `failed-logs` prints the logs of the failed steps. For a check of another app, it prints the URL.
- `failed` in a `ci` event lists only GitHub Actions jobs. Checks from other apps cannot be retried.
- GitHub refuses to retry a job while its CI run is still active. `kamaji job retry` waits for the
  run to end, while `gh run rerun` fails.
- After a retry, every job in the CI run has a new id. `kamaji job retry` also accepts the old ones.
- A scheduled or manual run on the trunk has its own `trunk-failed` event, with the run id as its CI
  id.

## To-dos

GitHub has no to-do list, so kamaji derives to-dos from other people's open PRs. A to-do ends when
the PR does, or earlier:

| `detail` of the `todo` event | Ends when                                                                         |
| ---------------------------- | --------------------------------------------------------------------------------- |
| `review_requested`           | The request to the user or their team is gone, for example after a review         |
| `assigned`                   | The user comments, reviews, or reacts later, or is not an assignee any more       |
| `mentioned`                  | The user comments, reviews, or reacts later, or the mention is older than 14 days |

## Missing CI

There is no API call that starts the CI of a PR. Do not close and reopen the PR or push an empty
commit to trigger it.

A CI run may be waiting for approval. In that case, the `detail` of the `no-ci` event says so, and
its `url` points to the run. Never approve a run, because that would run someone else's code. Put
the event under Needs you with the URL.

## Access

The command `gh auth login` gives a token with all the permissions that kamaji needs. If an error
text has `gh auth login`, `Resource not accessible`, or `no access`, tell the user.
