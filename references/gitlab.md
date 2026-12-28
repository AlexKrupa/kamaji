# Watch: GitLab

The forge file for GitLab. Run each command in the repo of the watched MRs. `kamaji` is the client
of the daemon, on PATH. Paths that start with `../` are relative to the folder of this file.

| Function                              | Command                                                                                             |
| ------------------------------------- | --------------------------------------------------------------------------------------------------- |
| Watch command, hub                    | `kamaji watch --session <id>`                                                                       |
| Watch command, hub manual             | `kamaji watch --session <id> --manual`                                                              |
| Watch command, `mine`                 | `kamaji watch --session <id>` in the worktree of the MRs                                            |
| Watch command, `theirs` or review key | `kamaji watch --session <id> --review --pr <number>`                                                |
| Watch command, chosen kinds           | `--events <kind>,<kind>` after the flags of the watch command                                       |
| Watch command, longest interval       | `--max-interval <minutes>` after the flags of the watch command. Default: 2                         |
| Unwatch                               | `kamaji unwatch --session <id>`, with the `--review` and `--pr` flags of the watch command          |
| Daemon status                         | `kamaji status`                                                                                     |
| Config value                          | `kamaji config get <key>`, for example `branch.format` or `ticket.url`                              |
| Ticket of the work                    | `kamaji ticket`. Save it: `kamaji ticket <id> [--title <title>]`                                    |
| Route action                          | `kamaji route --pr <number> --action <bump\|review\|none>`                                          |
| Answer an ask                         | `kamaji route --row <row> --action <start\|skip> [--note <text>] [--reset-local]`                   |
| Report                                | `printf '%s' '<json>' \| kamaji report <flags of the watch command>`                                |
| Rows                                  | `kamaji rows <flags of the watch command>`                                                          |
| PR details: branches, author, labels  | `kamaji pr show <url>`                                                                              |
| Author of a PR                        | `kamaji pr show <url> \| jq -r .author`                                                             |
| Assignees of a PR                     | `kamaji pr show <url> \| jq -r '.assignees[]'`                                                      |
| User of the session                   | `glab api user \| jq -r .username`                                                                  |
| URL of a commit                       | `kamaji pr show <url> \| jq -r '(.web_url \| sub("/-/merge_requests/.*"; "")) + "/-/commit/<sha>"'` |
| Logs of the failed jobs of a CI run   | `kamaji ci failed-logs <pipeline id>`                                                               |
| Retry a job                           | `glab ci retry <job id>`                                                                            |
| Start the CI of a PR                  | `glab api --method POST projects/:fullpath/merge_requests/<iid>/pipelines`                          |
| Retry a job and wait for the new job  | `kamaji job retry <job id>`                                                                         |

- `<id>` is the session ID. To get it, see the harness file.
- Use the watch and unwatch commands only when the user says "watch" or "stop watch", or on the "Run
  `kamaji watch` again" error (see `common.md`). Otherwise, the daemon starts and ends the watches.
- When a `theirs` watch starts for the first time, the daemon deletes the state of any earlier watch
  of that MR, like `--reset` does. Do not use `--reset` for a watch command that the user asked for.
- The `mine` watch gets events for all MRs of the worktree. To limit it to certain MRs, add
  `--pr <number>` for each.
- Report: the JSON goes in single quotes. Replace each `'` in the JSON text with a space. The
  command prints nothing on success. `--print` prints the Markdown report, for debugging.
- A CI run is a pipeline, and its CI id is the pipeline id.
- The id of an MR is `!<iid>`. `<number>` of the kamaji flags is the `iid` of the MR.
- If a command reports a missing token permission on stderr, tell the user to add it to the
  fine-grained token used by `glab`.
- `--events` is optional. Without it, the watch gets all kinds for its role. The flag can only
  narrow this down: if you pass a kind that the role does not have, the command exits `1` and prints
  the list on stderr. You always get `merged` and `closed`, because they end the watch, but they
  wake you only if they are in the role file.
- The events are described in the doc comment in `../src/forge/mod.rs`.
