# Watch: Claude Code

The harness file for Claude Code: how the session gets the results of the watch. The `kamaji` plugin
runs `kamaji wait` in the `SessionStart` and `Stop` hooks, with the folder of the session. The
daemon links the session to the worktree of that folder, and starts and ends the watch from the
state of the work (see `../../references/common.md`). The daemon keeps the watch. It continues after
a restart or `/clear`. The events come back as a system reminder.

Paths that start with `../` are relative to the folder of this file.

## Start

The first result after a start has a `watch-started` line, for example:

```json
{
  "kind": "watch-started",
  "key": "<key>",
  "role": "mine",
  "role_file": "<kamaji folder>/references/author.md"
}
```

Read `common.md` in the folder of `role_file`, the forge file, and the role file. Then do the
"Start" steps of the role file.

## Commands

Run a watch or unwatch command of the forge file in the Bash tool, with
`--session "$CLAUDE_CODE_SESSION_ID"` added. Do not change the other parts of the command. The
command exits at once. The `Stop` hook of the turn starts the wait.

## Results

- The events come as a system reminder from the `Stop` hook ("Stop hook feedback"): one JSON line
  for each event. Do the exit `0` action of `common.md`. The watch continues. Do not start it again.
- The band above the prompt shows the view of the watch: the rows of the report and the artifacts of
  the work. Do not repeat the rows in the chat.
- A `replaced` event: a different session watches the key now. Do not start the watch again.
- A text with the prefix `kamaji error:`: do the exit `1` action of `common.md`.
- All watched PRs are merged or closed: the daemon ends the watch. Do not run the unwatch command.
- "stop watch": run the unwatch command. It also sets the stop mark of the work.
- "watch": run the watch command of the role. It also removes the stop mark of the work.
