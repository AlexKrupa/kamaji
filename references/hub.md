# Watch: hub

The role file of `hub`: the hub role for the project of the repo. The watch finds to-do items, new
PRs of other people, comments on PRs of other people, reactions on your comments in these PRs, and
failed pipelines of the trunk. The hub has its own report. Thus the "PR events" part of `common.md`
does not apply.

## Start

No steps. `watchd role hub --session <id>` of the `hub` skill starts the watch, with `--manual` in
manual mode. Only the session of that command gets the hub watch.

## Events

A PR can have a live watch with a review key, for example of a `theirs` agent or a bump agent. For
that PR, the watch gives only the review request, the `opened` event, and the `labels` event. That
agent reports the other events.

The watch gives only the events that need the agent. The daemon handles the other events, and the
watch view shows them: `pull-blocked`, `notice`, `note`, `reaction`, and the items of own worktrees.
The next report also has their rows.

A `trunk-failed` event is a failed pipeline of the trunk. Its `number` and `title` are null. Its
`previous` is the status of the earlier trunk pipeline. All other events are PR events. The `actor`
of an `opened` event is the PR author.

Each event has `row`: the id of its row. The user does not see it. An event that waits for the user
is a pending item, for example a to-do item or a failed pipeline. The watch keeps the pending items
and removes them when GitLab shows that their cause is gone.

For each result with exit `0`, do these steps:

1. For each event whose `ask` has `failed`, do "Failed agent start". For each other `trunk-failed`
   event, do "Auto-debug". For each other event with `ask`, do "Ask of a custom route". Start no
   agent for an `opened` or `todo` event with no `ask`. The daemon starts the review and bump agents
   (see "Review and bump agents"). Such an event comes if the daemon cannot read the PR author. A
   new hub session also gets the pending items of the hub. Each action gives a cell: the Proposal or
   result text of a row.
2. Run the command "Report" of the forge file with the JSON of your actions. It prints nothing on
   success. The watch view shows the rows. Then write one short line in the chat, or nothing. If a
   row needs a decision or a conversation, add it to Needs you, and write to the user. The JSON
   fields:
   - `cells`: the text for each row, for example `{"2": "Review agent started"}`.
   - `agent`: the rows of the events that an agent handles now. A pending item in it goes away.
   - `dismiss`: the rows that need nothing more.
   - `add`: a row with no event, as
     `{"section": "agent", "number": <number or null>, "what": "<text>", "result": "<text>"}`. The
     section `needs` opens an item that waits for the user.

The watch continues: do not start it again.

A result of an action that comes after the report, for example of a background task, is an `add` row
of the section `agent`. Run the report command with it.

## Items of own worktrees

The daemon checks the PRs of each own worktree, also when no agent runs in the worktree, and the
open PRs of the user that have no worktree. If no agent waits for an event of these PRs, its pending
item comes to the hub. The view shows it as one row, for example `!12: @anna commented`. The user
starts work on it with `/work`.

## Review and bump agents

The daemon starts the review and bump agents, and the view shows the result. A bump agent starts for
each new PR or to-do item of a bot: a PR author whose username has `renovate` or `dependabot`. A
review agent starts for each review request of a person, unless the `reviews/` folder of the
artifacts (`artifacts.root` of the config) has a file `*-pr-<number>-*.md`. A PR that a custom
`author` or `branch` route takes gets neither agent. The review agent starts at the next check after
the review request. A draft PR waits until it is ready. Each agent works in its own herdr workspace.
After a bump agent starts, the view shows `The bump agent of <old branch> is stale` for each older
bump agent of the same dependency. Its workspace stays, because it can contain changes. The `opened`
event of a PR of a person goes away with no row. If the start fails, the event comes to you with
`ask` (see "Failed agent start"), and the row stays a pending item.

## Failed agent start

An event whose `ask` has `failed` is a failed agent start of the daemon, of any route. `failed` is
the stderr text of the start, and `route` is the route. The row stays a pending item in Needs you
until you answer the ask, and `failed` is its cell. Run the command "Answer an ask" of the forge
file, in the repo, as in "Answer the ask":

- `failed` has `diverged`, and the event has a `number`: do "Stale branch".
- Else, write the error to the user. The user fixes the cause. If the user asks for the start,
  answer with `--action start`. If the user starts the work in another way, or does not want it,
  answer with `--action skip`.

After `start` with exit `0`, use the printed cell and put the row in `agent`. After exit `1`, the
stderr text is the cell, and the ask stays.

### Stale branch

The local branch `<branch>` (the `branch` of the event) and `origin/<branch>` diverged. A bot can
use the branch name of an older PR again, and the local branch can be from that older PR.

1. Run `git fetch origin <default>` in the repo. `<default>` is the trunk.
2. Get the author email of each commit of the old branch that is not on the trunk:
   `git log --format=%ae origin/<default>..<branch>`. Get the user's email: `git config user.email`.
3. Find the worktree of the branch: the `worktree` line before `branch refs/heads/<branch>` in
   `git worktree list --porcelain`. If it exists, `git -C <worktree> status --porcelain` shows its
   local changes.
4. If no commit has the user's email, and the branch has no worktree or a worktree with no local
   changes, the branch is stale:
   1. Keep the old commits: `git branch <branch>-stale-<YYYY-MM-DD> <branch>`, with today's date.
   2. Answer with `--action start --reset-local`. The start moves `<branch>` and its worktree to
      `origin/<branch>`.
   3. Add `, old commits in <branch>-stale-<YYYY-MM-DD>` to the cell.
5. Else, ask the user, and tell what you found: the user's commits, or the local changes. Then
   answer as the user decides.

## Manual mode

In manual mode, the daemon starts no agent and retries no job.

- A review request is a pending row with the cell `Review requested`, also for a bot PR. The user
  starts the review with `/work <PR URL>`.
- A bump PR with no review request gives no row.
- The hub agent gets no `trunk-failed` event. Thus "Auto-debug" does not apply.

## Auto-debug

The daemon retries each failed job of a trunk pipeline with a runner failure, 2 times at most, and
the view shows the results. The runner reasons are `runner_system_failure`,
`stuck_or_timeout_failure`, `scheduler_failure`, and `api_failure`. A `trunk-failed` event has only
the other jobs, in `jobs` and `failed`. A retried job that fails for another reason comes as a new
`trunk-failed` event with only that job. With a placeholder id in the config (`ticket.placeholder`),
the event has `ask`. The daemon starts the debug agent in its own herdr workspace when you answer
with `watchd route`. With no placeholder id, the daemon gives the row the cell
`No placeholder id in the watchd config, no debug agent`, and the watch gives no event. Do these
steps for each `trunk-failed` event. The pipeline id is the last part of `url`. The row is the row
of the event. Do not put it in `agent` before the answer, because the answer needs the pending item
of the row. Each result below is its cell, or an `agent` row with `number` null if it comes after
the report.

`ask` has `route` (the route name), `text` (the question), and `workspaces` (the branches of the
open workspaces of the route: `*/route-<name>-mr-*` and `*/route-<name>-pipeline-*`, or `*/debug-*`
for `debug`). If the branch list failed, it has `error` in its place. Then treat the incident as
new.

1. Triage. Start one Agent call in the background with this prompt. `<logs command>` is the host
   command for the logs of the failed jobs, with its absolute path. `<jobs>` is the `jobs` list of
   the event.

   ```text
   Run `<logs command> <pipeline id>` in <main worktree>. Look only at the jobs <jobs>.
   Return one line for each job, with a tab between the fields:
   <job id>  <name>  <error lines>  <suspect cause>
   Join the error lines (3 at most) with " | ". Read only: retry no job and change no file.
   ```

   Do not wait for the result. When it comes, do step 2.

2. One debug workspace covers all jobs of one incident. `workspaces` of `ask` has the branches of
   the open debug workspaces (`*/debug-*`).
   - No debug workspace is open: this is a new incident. Answer with "Answer the ask".
   - A debug workspace is open, and its branch ends with `-pipeline-<pipeline id>`, or `previous` of
     the event is not `success`: this is the same incident. Answer with `--action skip`. The result
     is `A debug agent has this incident`. The user tells that agent about the new jobs.
   - A debug workspace is open, and `previous` is `success`: this is a new incident. Answer with
     "Answer the ask". The result is also `The debug agent of <old branch> is stale`. Do not close
     the old workspace, because it can contain changes.

### Ask of a custom route

An event with `ask` of another route (a custom route) has no triage. A match while no hub session
ran also comes as an ask, with the `text` `No hub session ran when route <name> matched. Start it?`
if the route has no `ask`. Follow the `text` of the ask with its `workspaces`, then answer with
"Answer the ask". A `--note` fills `{note}` in the `args` or `prompt` of the route. A custom route
also asks if one of its workspaces is open, or if `error` is set (then `workspaces` is empty).

### Answer the ask

Run the command "Answer an ask" of the forge file, in the repo:

- A new incident: `watchd route --row <row> --action start --note "<triage lines>"`. The note is the
  triage lines of all jobs. The daemon starts the debug agent and gives it the note. Exit `0`: the
  command prints the cell, for example `Route debug: agent started`. Use it as the cell. An error:
  exit `1`, and the cell is the stderr text, word for word. The ask stays, and you can answer it
  again.
- The same incident: `watchd route --row <row> --action skip`. It prints nothing. The cell is
  `A debug agent has this incident`.

If the config loses the placeholder id before the answer, the daemon starts no agent. The command
exits `1` and prints `No placeholder id in the watchd config, no debug agent` on stderr, with no
`start-failed` line. That text is the cell. The ask stays.
