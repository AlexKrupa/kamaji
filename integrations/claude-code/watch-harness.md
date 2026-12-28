# Watch: Claude Code

The harness file for Claude Code: how the session gets the results of the watch. The `kamaji` plugin
runs `kamaji wait` in the `SessionStart` and `Stop` hooks, with the folder of the session. The
daemon links the session to the worktree of that folder, and starts and ends the watch based on the
state of the work (see `../../references/common.md`). Because the daemon runs the watch, it
continues after a restart or `/clear`. Events arrive as a system reminder.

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
`--session "$CLAUDE_CODE_SESSION_ID"` added. Do not change anything else in the command. It exits
immediately, and the `Stop` hook at the end of the turn starts waiting for events.

## Results

- Events arrive as a system reminder from the `Stop` hook ("Stop hook feedback"), one JSON line per
  event. Do what `common.md` says for exit `0`. The watch continues, so do not start it again.
- A line with a `guide` field is about another work, for example a message of its agent. It also comes
  with no watch. Do what the file in `guide` says.
- The band above the prompt shows the watch view, with the rows of the report and the artifacts of
  the work. Do not repeat the rows in the chat.
- A `replaced` event: another session is now watching the key. Do not start the watch again.
- A text with the prefix `kamaji error:`: do what `common.md` says for exit `1`.
- All watched PRs are merged or closed: the daemon ends the watch. Do not run the unwatch command.
- "stop watch": run the unwatch command. It also sets the stop mark of the work.
- "watch": run the watch command of the role. It also removes the stop mark of the work.
