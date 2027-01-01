# Watch: hub

The role file of `hub`: the hub role for the project of the repo. The watch finds to-do items, other
people's new PRs, comments on their PRs, reactions to the user's comments there, and failed CI runs
on the trunk. The hub has its own report, so the "PR events" part of `common.md` does not apply.

## Start

There is nothing to do. The `hub` skill starts the watch with `kamaji role hub --session <id>`, plus
`--manual` in manual mode. Only the session that ran that command gets the hub watch.

## Events

A PR may already be watched with a review key, for example by a `theirs` agent or a bump agent. For
such a PR, the hub watch reports only the review request, the `opened` event, and the `labels`
event. The other agent reports the rest.

The watch only gives you events that need you. The daemon handles the others and shows them in the
watch view: `pull-blocked`, `notice`, `comment`, `reaction`, and the items of the user's own
worktrees. Their rows are also in the next report.

A `trunk-failed` event is a failed CI run on the trunk. Its `number` and `title` are null, and
`previous` is the status of the previous trunk CI run. A `scheduled` event is a due scheduled route:
`route` is its name, `detail` is the due time, and its `number` is null. You only get it with an
`ask`. All other events are PR events. The `actor` of an `opened` event is the PR author.

Each event has a `row`, the id of its row, which the user does not see. An event that is waiting for
the user, for example a to-do item or a failed CI run, is a pending item. The watch keeps pending
items until the forge shows that they are resolved.

For each result with exit `0`, do these steps:

1. For each event whose `ask` has `failed`, follow "Failed agent start". For any other
   `trunk-failed` event, follow "Auto-debug". For any other event with `ask`, follow "Ask of a
   custom route". Do not start an agent for an `opened` or `todo` event without an `ask`, because
   the daemon starts the review and bump agents (see "Review and bump agents"). You get such an
   event if the daemon cannot read the PR author. A new hub session also gets the hub's pending
   items. Each action produces a cell, which is the Proposal or result text of a row.
2. Run the forge file's "Report" command with a JSON description of your actions. It prints nothing
   on success. The rows appear in the watch view. Then write one short line in the chat, or nothing.
   If a row needs a decision or a conversation, add it to Needs you, and write to the user. The JSON
   fields:
   - `cells`: the text for each row, for example `{"2": "Review agent started"}`.
   - `agent`: the rows of the events that an agent is now handling. Pending items listed here are
     removed.
   - `dismiss`: the rows that need no further action.
   - `add`: a row without an event, as
     `{"section": "agent", "number": <number or null>, "what": "<text>", "result": "<text>"}`. The
     section `needs` creates an item that waits for the user.

The watch continues, so do not start it again.

If the result of an action arrives after the report, for example from a background task, report it
with an `add` row in the `agent` section.

## Items of own worktrees

The daemon checks the PRs of each of the user's worktrees, even if no agent is running there, and
the user's open PRs that have no worktree. If no agent is waiting for events from a PR, its pending
items go to the hub. The view shows each as one row, for example `!12: @anna commented`. The user
starts work on it with `/work`.

## Review and bump agents

The daemon starts the review and bump agents, and the view shows the result. It starts a bump agent
for each new PR or to-do item from a bot, meaning a PR author whose username contains `renovate` or
`dependabot`. It starts a review agent for each review request from a person, unless there is
already a file that matches the `pr_file` of a phase in the config's `workflow.theirs`. If a custom
`author` or `branch` route handles the PR, it starts neither. The review agent starts at the next
check after the review request. For a draft PR, it waits until the PR is ready. Each agent works in
its own herdr workspace. After a bump agent starts, the view shows
`The bump agent of <old branch> is stale` for each older bump agent of the same dependency. The
older workspace is kept, because it may contain changes. An `opened` event for a person's PR is
dropped without a row. If an agent fails to start, you get the event with an `ask` (see "Failed
agent start"), and the row stays a pending item.

## Failed agent start

An event whose `ask` has `failed` means that the daemon could not start an agent. This can happen
for any route. `failed` is the stderr text, and `route` is the route. The row stays a pending item
in Needs you, with `failed` as its cell, until you answer the ask. Run the forge file's "Answer an
ask" command in the repo, as described in "Answer the ask":

- If `failed` contains `diverged` and the event has a `number`, follow "Stale branch".
- Otherwise, tell the user about the error so that they can fix the cause. If they ask you to start
  the agent, answer with `--action start`. If they start the work some other way, or do not want it,
  answer with `--action skip`.

`start` continues the failed start: it uses the branch, the worktree, and the workspace that exist.
Do not delete them. If `failed` contains `agent not ready`, the agent is open in that pane and waits
for input. Tell the user to unblock it first. `start` then sends it the prompt. If the user sent the
prompt by hand, answer with `--action skip`.

If `start` exits `0`, use the printed cell and put the row in `agent`. If it exits `1`, use the
stderr text as the cell. The ask stays open.

### Stale branch

The local branch `<branch>` (the `branch` of the event) and `origin/<branch>` diverged. A bot can
reuse the branch name of an older PR, and the local branch may be from that older PR.

1. Run `git fetch origin <default>` in the repo. `<default>` is the trunk. 2. Get the author email
   of each commit on the old branch that is not on the trunk:
   `git log --format=%ae origin/<default>..<branch>`. Get the user's email: `git config user.email`.
2. Find the worktree of the branch: the `worktree` line before `branch refs/heads/<branch>` in
   `git worktree list --porcelain`. If it exists, `git -C <worktree> status --porcelain` shows its
   local changes.
3. If no commit has the user's email, and the branch has no worktree or a worktree with no local
   changes, the branch is stale:
   1. Keep the old commits: `git branch <branch>-stale-<YYYY-MM-DD> <branch>`, with today's date.
   2. Answer with `--action start --reset-local`. This moves `<branch>` and its worktree to
      `origin/<branch>`.
   3. Add `, old commits in <branch>-stale-<YYYY-MM-DD>` to the cell.
4. Otherwise, tell the user what you found (their commits, or the local changes) and ask what to do.
   Then answer the ask accordingly.

## Manual mode

In manual mode, the daemon does not start agents or retry jobs.

- A review request, even for a bot PR, is a pending row with the cell `Review requested`. The user
  starts the review with `/work <PR URL>`.
- A bump PR without a review request has no row.
- The hub agent does not get `trunk-failed` events, so "Auto-debug" does not apply.

## Auto-debug

When a job in a trunk CI run fails because of the runner (`failure_class` is `runner`), the daemon
retries it at most 2 times and shows the results in the view. A `trunk-failed` event lists only the
other jobs, in `jobs` and `failed`. If a retried job fails for another reason, you get a new
`trunk-failed` event with only that job. The event has an `ask`. When you answer it with
`kamaji route`, the daemon starts the debug agent in its own herdr workspace. If `branch.format` of
the config has `{ticket-id}`, but the config has no placeholder id (`ticket.placeholder`), the
daemon sets the row's cell to `No placeholder id in the kamaji config, no debug agent`, and you do
not get an event. Do these steps for each `trunk-failed` event. The CI id is in `ci`. Do not put the
event's row in `agent` before you have answered the ask, because answering needs the pending item.
Use each result below as the row's cell, or as an `agent` row with `number` null if the report has
already been sent.

`ask` has `route` (the route name), `text` (the question), and `workspaces` (the branches of the
open workspaces of the route: the slug in `branch.format` is `route-<name>-mr-*`,
`route-<name>-ci-*`, or `route-<name>-at-*`, or `debug-*` for `debug`). If listing the branches failed, there is an `error`
instead of `workspaces`. In that case, treat the incident as new.

1. Triage. Start one Agent call in the background with this prompt. `<logs command>` is the forge
   file's command for the logs of the failed jobs, with its absolute path. `<jobs>` is the event's
   `jobs` list.

   ```text
   Run `<logs command> <CI id>` in <main worktree>. Look only at the jobs <jobs>.
   Return one line for each job, with a tab between the fields:
   <job id>  <name>  <error lines>  <suspect cause>
   Join the error lines (3 at most) with " | ". Read only: retry no job and change no file.
   ```

   Do not wait for the result. Do step 2 when it arrives.

2. One debug workspace covers all jobs of an incident. `workspaces` in the `ask` lists the branches
   of the open debug workspaces.
   - No debug workspace is open: this is a new incident. Follow "Answer the ask".
   - A debug workspace is open, and the slug of its branch ends with `-ci-<CI id>` (for a commit
     SHA, its first 8 characters), or `previous` of the event is not `passed`: this is the same
     incident. Answer with `--action skip`. The result is `A debug agent has this incident`. It is
     up to the user to tell that agent about the new jobs.
   - A debug workspace is open, and `previous` is `passed`: this is a new incident. Follow "Answer
     the ask". Add `The debug agent of <old branch> is stale` to the result. Do not close the old
     workspace, because it may contain changes.

### Ask of a custom route

An event with an `ask` from another route (a custom route) does not need triage. If a route matched
while no hub session was running, you also get an ask. If the route itself has no `ask`, the `text`
is `No hub session ran when route <name> matched. Start it?`. Do what the ask's `text` says, taking
its `workspaces` into account, then follow "Answer the ask". A `--note` fills `{note}` in the `args`
or `prompt` of the route. A custom route also asks if one of its workspaces is already open, or if
`error` is set, in which case `workspaces` is empty. The ask of a scheduled route is open until your
answer or the next time of the route.

### Answer the ask

Run the forge file's "Answer an ask" command in the repo:

- A new incident: `kamaji route --row <row> --action start --note "<triage lines>"`. The note
  contains the triage lines of all jobs. The daemon starts the debug agent and passes it the note.
  On exit `0`, the command prints the cell to use, for example `Route debug: agent started`. On exit
  `1`, use the stderr text as the cell, verbatim. The ask stays open, and you can answer it again.
  Exception: `no pending ask for row <row>` means that the ask has ended, for example because the
  next time of a scheduled route started an agent. Do not answer it again.
- The same incident: `kamaji route --row <row> --action skip`. It prints nothing. Set the cell to
  `A debug agent has this incident`.

If `branch.format` has `{ticket-id}` and the config loses the placeholder id before the answer, the
daemon does not start an agent. The command exits `1` and prints
`No placeholder id in the kamaji config, no debug agent` on stderr, without a `start-failed` line.
Use that text as the cell. The ask stays open.
