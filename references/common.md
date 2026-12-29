# Watch: common rules

A watch is a background task that checks the forge. The daemon starts and ends it based on the state
of the work. When a check finds events, you get a result, handle the events, and report. The harness
file explains how results arrive. Between events, the user can use the session for other work.

Forge-specific terms are explained in the forge file.

Refer to a PR by its title. You can add its id (`!<number>` on GitLab, `#<number>` on GitHub) after
the title, but never use the id alone.

Do not show bare ids in report rows or replies. Use a URL or a name instead.

## Files

Read this file, the forge file, and the role file of the watch role. They are in the folder of this
file. Paths that start with `../` are relative to that folder.

- Forge file: the commands of the forge. Choose it based on the host of the `origin` remote. Resolve
  an SSH alias with `ssh -G <host>`. If the prompt or a wrapper skill specifies a different forge
  file, use that one.
  - `github.com` or `ssh.github.com`: `github.md`
  - Another host with `github` in its name: kamaji does not support it. Say so in one line.
  - Any other host: `gitlab.md`
- Role file: the events of the role, and the action for each event.
- Harness file: how the agent receives results from the watch. For Claude Code, it is
  `../integrations/claude-code/watch-harness.md`.

The role of a watch is the role of its worktree. The daemon starts the watch of a session when the
start rule of the role applies:

| Role     | Role file   | Watches                                            | Start rule                                                     |
| -------- | ----------- | -------------------------------------------------- | -------------------------------------------------------------- |
| `hub`    | `hub.md`    | The project: to-do items, new PRs, comments, trunk | The session ran `kamaji role hub --session <id>` (`hub` skill) |
| `mine`   | `author.md` | The PRs of the user's worktree                     | The active work has an open PR                                 |
| `theirs` | `review.md` | Someone else's PR, which the user reviews          | The active work has an open PR                                 |
| `bot`    | `bot.md`    | One PR of a bot, for example a dependency bump     | The active work has an open PR                                 |

## Task

- The daemon starts and ends the watches. Do not start or end a watch unless a rule in this file
  says so.
- The first result after a start has a `watch-started` line with `key`, `role`, and `role_file`.
  Read this file, the forge file, and the role file. Then do the "Start" steps of the role file.
- If the user says "stop watch", run the unwatch command of the forge file. This ends the watch and
  sets the stop mark of the work, so the daemon does not start another watch for it.
- If the user says "watch", run the watch command of the forge file for the role. This starts the
  watch and removes the stop mark. If there is no open PR, the checks begin once there is one.
- The watch pauses during system sleep. During a network outage, it waits for the network without
  reporting anything.
- The `kamaji` herdr plugin sends all watch notifications. Do not send any.

## Result

| Exit | Action                                                                                               |
| ---- | ---------------------------------------------------------------------------------------------------- |
| `0`  | Follow the role file to handle the events and report. The watch continues, so do not start it again. |
| `1`  | Report the stderr text. Do not start the watch again, except in the case below. See the forge file.  |

On exit `1`, if the stderr text has "Run `kamaji watch` again", run the role's watch command again,
without asking.

On exit `0`, the output has one JSON line for each event: `kind`, `number`, `title`, `url`, `actor`,
`detail`, `branch`, `key`, and `role`. Any other fields are described in the role file.

Results can also arrive during your turn, between two tool calls. Finish and commit your current step
first, then handle them, so that a fix for an event does not get into unfinished changes. If a line
makes the current step wrong, handle it at once. One report covers all results since your last
report.

A line with a `guide` field is not an event. It is about another work of the repo: read the file in
`guide` and follow it.

When all watched PRs are merged or closed, the result contains their `merged` or `closed` events.
Write the report as usual. The daemon ends the watch. Do not run the unwatch command, because it
would also set the stop mark.

## PR events

This part applies to the roles that watch PRs: `author.md`, `review.md`, and `bot.md`.

- A comment, an own comment, a reaction, a resolved thread, or an `unaddressed` thread on a diff
  line also has `path` and `line`.
- A `ci` event has the CI id in `ci`. The `ci` event of failed CI also has `jobs`, the names of the
  failed jobs.
- If the user merged or closed the PR, the `merged` or `closed` event has `own: true`.
- Apart from `own-comment`, the watch does not report the user's other actions.
- Each event has a `row`, the id of its row, which you use in the report JSON. The user does not see
  it. If a thread has both a `comment` and an `unaddressed` line, they share the same `row`, because
  they are one item.
- A `pushed` event means that the head changed. It has `old_base`, `old_head`, `new_base`, and
  `new_head`. Before the event, the daemon tries to fetch the commits of `new_head` into the local
  repo. If the fetch fails, the commits may be missing.
- A `resolved` event means that someone else resolved a thread that the user started.
- An `assigned` event means that the user was added as an assignee of the PR, and `unassigned` that
  they were removed. A `bot` or `theirs` watch becomes `mine` on `assigned`, and changes back on
  `unassigned`. If the watch started as `mine`, both events are only Info rows. The role file says
  what to do.

Each role gets only certain kinds of events. The lists are in `../src/core/filter.rs`.

| Role     | Event kinds                    | Condition                                                                     |
| -------- | ------------------------------ | ----------------------------------------------------------------------------- |
| `mine`   | All PR kinds except `resolved` | `pushed` only if the local branch of the PR and its reflog have no `new_head` |
| `theirs` | All PR kinds except `no-ci`    | `unaddressed` only for the threads with a comment of the user                 |
| `bot`    | All PR kinds except `resolved` | `pushed` as `mine`, `unaddressed` as `theirs`                                 |

The watch wakes you only for the kinds in the role file's event table. In the `mine`, `theirs`, and
`bot` roles, it also wakes you for `own-comment` (see "Own comments"). The daemon handles the other
events and shows them as Info rows in the watch view. You do not see those. The full event list,
with the exceptions, is in the doc comment in `../src/forge/mod.rs`.

Only the user may do these things: reply to a comment, resolve a thread, react, approve, merge,
close, mark a PR ready, or change its title, description, or labels.

### Own comments

An `own-comment` event is a comment or reply written by the user. Check that it is correct:

1. Read the full comment and its thread. The `detail` has only the first 100 characters.
2. If the comment has a `path`, read the code at `path:line` at the PR head.
3. Check what the comment says against the code, the diff, and the thread.

Result:

- The comment is correct and clear: set the cell of its row to `OK`.
- A statement is wrong, or the comment refers to the wrong code: put its row in `dismiss`, and add a
  `needs` row with the error and a short proposed change.
- There are only minor points, for example an unclear word: list them in the cell of its row.
- Do not report things the PR author already knows, for example that a rename also affects the
  callers, or that a fix needs updated tests. Report only mistakes in the comment.
- A code suggestion covers only the lines the comment is on. Do not report changes it would need
  elsewhere, for example an import, a dependency, or other call sites. Check only the idea and the
  lines shown.

Do not rewrite the whole comment. The user edits it on the forge.

### Report

Run the forge file's "Report" command with a JSON description of your actions. It prints nothing on
success. The user sees the rows in the watch view. All JSON fields are optional:

- `cells`: your text for each row id, for example `{"2": "Valid. Fix: replace the field"}`. A
  pending item keeps its text in later reports.
- `agent`: the rows of the events you handled. Pending items listed here are removed.
- `dismiss`: the rows that need no further action. Pending items listed here are removed. A thread
  that is still in `unaddressed` comes back at the next forge round with events.
- `add`: a row without an event, as
  `{"section": "needs", "number": <number>, "what": "<text>", "result": "<text>"}`. The section
  `needs` opens an item that stays until you dismiss it. Examples: a lost fix commit, "fix waits,
  session not idle", a new review finding.

The sections:

- Needs you shows all pending items, including those from earlier reports. The watch removes an item
  once the forge shows that it is resolved, for example when the thread is no longer in
  `unaddressed` or a new CI run passed. The id of an item never changes.
- Agent shows what you did about the events since your last report.
- Info shows the other events since your last report, including those that did not wake you.

After the report, write one short line in the chat, or nothing. For example:
`Fixed lint in !412, pushed.` If a row needs a decision or a conversation, add it to Needs you, and
write to the user.

If the user refers to a row without an id, for example "fix the lint one", run the forge file's
"Rows" command, which prints each row with its id, and find the matching text.

Do not suggest a next action in a watch reply, except for an item under Needs you.
