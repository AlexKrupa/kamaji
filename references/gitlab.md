# Watch: GitLab

The forge file for GitLab. Run each command in the repo of the watched MRs. `watchd` is the client
of the daemon, on PATH.

| Function                              | Command                                                                                                                              |
| ------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| Watch command, hub                    | `watchd watch --session <id>`                                                                                                        |
| Watch command, hub manual             | `watchd watch --session <id> --manual`                                                                                               |
| Watch command, `mine`                 | `watchd watch --session <id>` in the worktree of the MRs                                                                             |
| Watch command, `theirs` or review key | `watchd watch --session <id> --review --pr <number>`                                                                                 |
| Watch command, chosen kinds           | `--events <kind>,<kind>` after the flags of the watch command                                                                        |
| Watch command, longest interval       | `--max-interval <minutes>` after the flags of the watch command. Default: 2                                                          |
| Unwatch                               | `watchd unwatch --session <id>`, with the `--review` and `--pr` flags of the watch command                                           |
| Daemon status                         | `watchd status`                                                                                                                      |
| Config value                          | `watchd config get <key>`, for example `ticket.placeholder` or `ticket.url`                                                          |
| Route action                          | `watchd route --pr <number> --action <bump\|review\|none>`                                                                           |
| Answer an ask                         | `watchd route --row <row> --action <start\|skip> [--note <text>] [--reset-local]`                                                    |
| Report                                | `printf '%s' '<json>' \| watchd report <flags of the watch command>`                                                                 |
| Rows                                  | `watchd rows <flags of the watch command>`                                                                                           |
| PR details: branches, author, labels  | `~/.config/agents/bin/fetch-gitlab-mr.sh resolve <url>`                                                                              |
| Author of a PR                        | `~/.config/agents/bin/fetch-gitlab-mr.sh resolve <url> \| jq -r .author`                                                             |
| Assignees of a PR                     | `~/.config/agents/bin/fetch-gitlab-mr.sh resolve <url> \| jq -r '.assignees[]'`                                                       |
| User of the session                   | `glab api user \| jq -r .username`                                                                                                   |
| URL of a commit                       | `~/.config/agents/bin/fetch-gitlab-mr.sh resolve <url> \| jq -r '(.web_url \| sub("/-/merge_requests/.*"; "")) + "/-/commit/<sha>"'` |
| Logs of the failed jobs of a pipeline | `~/.config/agents/bin/gitlab-pipeline.sh failed-logs <pipeline id>`                                                                  |
| Retry a job                           | `glab ci retry <job id>`                                                                                                             |
| Start a PR pipeline                   | `glab api --method POST projects/:fullpath/merge_requests/<iid>/pipelines`                                                           |
| Retry a job and wait for the new job  | `~/.config/agents/watchd/skills/hub/hub-retry.sh <job id>`                                                                           |

- `<id>` is the session ID. The harness file tells how to get it.
- The watch and unwatch commands are for the user's "watch" and "stop watch", and for the
  "Run `watchd watch` again" error (see `common.md`). The daemon starts and ends the watches.
- The daemon deletes the state of an earlier `theirs` watch of the MR at the first start, as
  `--reset` does. A watch command of the user has no `--reset`.
- The `mine` watch gets the events of all MRs of the worktree. With one `--pr <number>` for each
  MR, it gets only the events of these MRs.
- Report: the JSON goes in single quotes. Replace each `'` in the JSON text with a space. The
  command prints nothing on success. `--print` prints the Markdown report, for debugging.
- The id of an MR is `!<iid>`. `<number>` of the watchd flags is the `iid` of the MR.
- If the stderr text of exit `1` names a token permission, tell the user to add that permission to
  the fine-grained token of `glab`.
- `--events` is optional. With no flag, the watch gets all kinds of its role. The flag can only
  remove kinds: a kind outside the list of the role exits `1`, and the stderr text has the list.
  `merged` and `closed` always come, because they end the watch. They wake you only if the role
  file has them.
- The events are in the doc comment of `~/.config/agents/watchd/src/forge/mod.rs`.
