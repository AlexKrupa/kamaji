# Watch: common rules

A watch is a background task that checks the forge. The daemon starts and ends it from the state of
the work. Each check with events gives a result. You handle the events and report. For how a result
arrives, see the harness file. Between events, the user can use the session for other work.

For the words of the forge, see the forge file.

Name a PR by its title. Put its id, `!<number>` on GitLab or `#<number>` on GitHub, only after the
title, never alone.

A report row and a reply show no bare id. Each id is a URL or a name.

## Files

Read this file, the forge file, and the role file of the watch role. They are in the folder of this
file. Paths that start with `../` are relative to that folder.

- Forge file: the commands of the forge. Select it from the host of the `origin` remote. Resolve an
  SSH alias with `ssh -G <host>`. If the prompt or a wrapper skill names a different forge file, use
  that file.
  - `github.com` or `ssh.github.com`: `github.md`
  - Another host with `github` in its name: kamaji does not support it. Tell it in one line.
  - Each other host: `gitlab.md`
- Role file: the events of the role, and the action for each event.
- Harness file: how the agent gets the results of the watch. For Claude Code, it is
  `../integrations/claude-code/watch-harness.md`.

The role of a watch is the role of its worktree. The daemon starts the watch of a session when the
start rule of the role applies:

| Role     | Role file   | Watches                                            | Start rule                                                     |
| -------- | ----------- | -------------------------------------------------- | -------------------------------------------------------------- |
| `hub`    | `hub.md`    | The project: to-do items, new PRs, comments, trunk | The session ran `kamaji role hub --session <id>` (`hub` skill) |
| `mine`   | `author.md` | The PRs of the user's worktree                     | The active work has an open PR                                 |
| `theirs` | `review.md` | One PR of a different person, for its reviewer     | The active work has an open PR                                 |
| `bot`    | `bot.md`    | One PR of a bot, for example a dependency bump     | The active work has an open PR                                 |

## Task

- The daemon starts and ends the watches. Do not start or end a watch, unless a rule of this file
  requires it.
- The first result after a start has a `watch-started` line with `key`, `role`, and `role_file`.
  Read this file, the forge file, and the role file. Then do the "Start" steps of the role file.
- If the user says "stop watch", run the unwatch command of the forge file. It ends the watch and
  sets the stop mark of the work: the daemon starts no watch for the work.
- If the user says "watch", run the watch command of the forge file for the role. It starts the
  watch and removes the stop mark. With no open PR, the checks begin when the work gets one.
- The watch pauses during system sleep. During a network outage, it waits for the network with no
  report.
- The `kamaji` herdr plugin sends all watch notifications. Do not send any.

## Result

| Exit | Action                                                                                            |
| ---- | ------------------------------------------------------------------------------------------------- |
| `0`  | Follow the role file to handle the events and report. The watch continues: do not start it again. |
| `1`  | Report the stderr text. Do not start again, except in the case below. See the forge file.         |

On exit `1`, if the stderr text has "Run `kamaji watch` again", run the watch command of the role
again, with no question.

On exit `0`, the output has one JSON line for each event: `kind`, `number`, `title`, `url`, `actor`,
`detail`, `branch`, `key`, and `role`. For the other fields of an event, see the role file.

If all watched PRs are merged or closed, the result has their `merged` or `closed` events. Write the
report as usual. The daemon ends the watch. Do not run the unwatch command, because it sets the stop
mark.

## PR events

This part is for the roles that watch PRs: `author.md`, `review.md`, and `bot.md`.

- A comment, an own comment, a reaction, a resolved thread, or an `unaddressed` thread on a diff
  line also has `path` and `line`.
- A `ci` event has the CI id in `ci`. The `ci` event of failed CI also has `jobs`, the names of the
  failed jobs.
- A `merged` or `closed` event that the user did has `own: true`.
- The watch gives no events for the other actions of the user, except `own-comment`.
- Each event has `row`: the id of its row. The report JSON takes it. The user does not see it. A
  `comment` and an `unaddressed` line of one thread have the same `row`: they are one item.
- A `pushed` event is a change of the head, with `old_base`, `old_head`, `new_base`, and `new_head`.
  Before the event, the daemon tries to fetch the commits of `new_head` into the local repo. If the
  fetch fails, the commits can be missing.
- A `resolved` event is a thread that the user started and a different user resolved.
- An `assigned` event comes when the user joins the assignees of the PR. An `unassigned` event comes
  when the user leaves them. A `bot` or `theirs` watch becomes `mine` on `assigned`, and goes back
  on `unassigned`. For a watch that starts as `mine`, both events are Info rows. For the action, see
  the role file.

Each role gets only the kinds of its list. The lists are in `../src/core/filter.rs`.

| Role     | Event kinds                       | Condition                                                                     |
| -------- | --------------------------------- | ----------------------------------------------------------------------------- |
| `mine`   | All PR kinds except `resolved`    | `pushed` only if the local branch of the PR and its reflog have no `new_head` |
| `theirs` | All PR kinds except `no-ci`       | `unaddressed` only for the threads with a comment of the user                 |
| `bot`    | All PR kinds except `resolved`    | `pushed` as `mine`, `unaddressed` as `theirs`                                 |

The watch wakes you only for the kinds of the event table of the role file, and in the `mine`,
`theirs`, and `bot` roles also for `own-comment` (see "Own comments"). The daemon handles the other
events. They are Info rows of the watch view, and you do not see them. The full event list with the
exceptions is in the doc comment of `../src/forge/mod.rs`.

The user does these actions, never you: reply to a comment, resolve a thread, react, approve, merge,
close, mark a PR ready, or change its title, description, or labels.

### Own comments

An `own-comment` event is a comment or a reply of the user. Make sure that it is correct:

1. Read the full comment and its thread. The `detail` has only the first 100 characters.
2. If the comment has a `path`, read the code at `path:line` at the PR head.
3. Compare the statements of the comment with the code, the diff, and the thread.

Result:

- The comment is correct and clear: the cell of its row is `OK`.
- A statement is wrong, or the comment refers to the wrong code: put its row in `dismiss`, and add a
  `needs` row with the error and a short proposed change.
- Small points only, for example an unclear word: the cell of its row has the points.
- Do not report what the PR author knows without help, for example that a rename also changes the
  callers, or that a fix also updates its tests. Report only an error of the comment.
- A code suggestion shows only the lines of the comment. Do not report changes that it needs outside
  these lines, for example an import, a dependency, or other call sites. Check only the idea and the
  lines that it shows.

Do not rewrite the full comment. The user edits it on the forge.

### Report

Run the command "Report" of the forge file with the JSON of your actions. It prints nothing on
success. The watch view shows the rows to the user. The JSON fields, all optional:

- `cells`: your text for each row id, for example `{"2": "Valid. Fix: replace the field"}`. A
  pending item keeps its text for the next reports.
- `agent`: the rows of the events that you handled. A pending item in it goes away.
- `dismiss`: the rows that need nothing more. A pending item in it goes away. A thread that is still
  in `unaddressed` opens again at the next forge round with events.
- `add`: a row with no event, as
  `{"section": "needs", "number": <number>, "what": "<text>", "result": "<text>"}`. The section
  `needs` opens an item that stays until you dismiss it. Examples: a lost fix commit, "fix waits,
  session not idle", a new review finding.

The sections:

- Needs you shows all pending items, also the items from earlier reports. The watch removes an item
  when the forge shows that its cause is gone. Examples: the thread is not in `unaddressed`, or a new
  CI run passed. An item keeps its id for its life.
- Agent shows the actions that you did for the events of this result.
- Info shows the other events of this result, also the events that did not wake you.

After the report, write one short line in the chat, or nothing. For example:
`Fixed lint in !412, pushed.` If a row needs a decision or a conversation, add it to Needs you, and
write to the user.

If the user names a row in a prompt with no id, for example "fix the lint one", run the host command
"Rows" and match the text. It prints each row with its id.

A watch reply has no next action, except for an item under Needs you.
