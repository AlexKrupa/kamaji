# Watch: hub

The role file of `hub`: the hub role for the project of the repo. The watch finds to-do items, new
PRs of other people, comments on PRs of other people, reactions on your comments in these PRs, and
failed pipelines of the trunk. The hub has its own report. Thus the "PR events" part of `common.md`
does not apply.

## Start

After the first status report of `hub`, run the hub watch command. In manual mode, run the hub
manual watch command.

## Events

A PR can have a live review watch, for example of a review agent or a bump agent. For that PR, the
watch gives only the review request and the `opened` event. That agent reports the other events.

The watch gives only the events that need the agent. The daemon handles the other events, and the
view of the watch shows them: `pull-blocked`, `note`, `reaction`, and the items of own worktrees.
The next report also has their rows.

A `trunk-failed` event is a failed pipeline of the trunk. Its `number` and `title` are null. Its
`previous` is the status of the earlier trunk pipeline. All other events are PR events. The `actor`
of an `opened` event is the PR author.

Each event has `row`: the id of its row. The user does not see it. An event that waits for the user
is a pending item, for example a to-do item or a failed pipeline. The watch keeps the pending
items and removes them when GitLab shows that their cause is gone.

For each result with exit `0`, do these steps:

1. For each `trunk-failed` event, do "Auto-debug". Start no agent for an `opened` or `todo`
   event. The daemon starts the review and bump agents (see "Review and bump agents"). Such an
   event comes if the daemon cannot read the PR author. A new hub session also gets the pending
   items of the hub. Each action gives a cell: the Proposal or result text of a row.
2. Run the command "Report" of the forge file with the JSON of your actions. It prints nothing on
   success. The view of the watch shows the rows. Then write one short line in the chat, or
   nothing. If a row needs a decision or a conversation, add it to Needs you, and write to the
   user. The JSON fields:
   - `cells`: the text for each row, for example `{"2": "Review agent started"}`.
   - `agent`: the rows of the events that an agent handles now. A pending item in it goes away.
   - `dismiss`: the rows that need nothing more.
   - `add`: a row with no event, as
     `{"section": "agent", "number": <number or null>, "what": "<text>", "result": "<text>"}`.
     The section `needs` opens an item that waits for the user.

The watch continues: do not start it again.

A result of an action that comes after the report, for example of a background task, is an `add`
row of the section `agent`. Run the report command with it.

## Items of own worktrees

The daemon checks the PRs of each own worktree, also when no agent runs in the worktree, and the
open PRs of the user that have no worktree. If no agent waits for an event of these PRs, its
pending item comes to the hub. The view shows it as one row, for example `!12: @anna commented`.
The user starts work on it with `/work`.

## Review and bump agents

The daemon starts the review and bump agents, and the view shows the result. A bump agent starts
for each new PR or to-do item of a bot: a PR author whose username has `renovate` or
`dependabot`. A review agent starts for each review request of a person, unless a review report
`~/.ai/<repo>/reviews/*-pr-<number>-*.md` exists. The review agent starts at the next check after
the review request, while the PR is not a draft. A draft PR waits until it is ready. Each agent
works in its own herdr workspace. After a bump agent starts, the view shows
`The bump agent of <old branch> is stale` for each older bump agent of the same dependency. Its
workspace stays, because it can contain changes. The `opened` event of a PR of a person goes away
with no row. If the start fails, the view shows the error text, and the row stays a pending item.
The user fixes the cause.

## Manual mode

In manual mode, the daemon starts no agent and retries no job.

- A review request is a pending row with the cell `Review requested`, also for a bot PR. The user
  starts the review with `/work <PR URL>`.
- A bump PR with no review request gives no row.
- The hub agent gets no `trunk-failed` event. Thus "Auto-debug" does not apply.

## Auto-debug

The daemon retries each failed job of a trunk pipeline with a runner failure, 2 times at most, and
the view shows the results. The runner reasons are `runner_system_failure`,
`stuck_or_timeout_failure`, `scheduler_failure`, and `api_failure`. A `trunk-failed` event has
only the other jobs, in `jobs` and `failed`. A retried job that fails for another reason comes as
a new `trunk-failed` event with only that job. For the jobs of the event, the hub starts a debug
agent in its own herdr workspace. Do these steps for each `trunk-failed` event. The pipeline id is
the last part of `url`. The row is the row of the event. Put it in `agent`. Each
result below is its cell, or an `agent` row with `number` null if it comes after the report.

1. Triage. Start one Agent call in the background with this prompt. `<logs command>` is the host
   command for the logs of the failed jobs. `<jobs>` is the `jobs` list of the event.

   ```text
   Run `<logs command> <pipeline id>` in <main worktree>. Look only at the jobs <jobs>.
   Return one line for each job, with a tab between the fields:
   <job id>  <name>  <error lines>  <suspect cause>
   Join the error lines (3 at most) with " | ". Read only: retry no job and change no file.
   ```

   Do not wait for the result. When it comes, do step 2.
2. One debug workspace covers all jobs of one incident. Find the open debug workspace: a line of
   `hub-status.sh` in the hub skill folder with a branch that matches
   `*/debug-<branch>-pipeline-*`.
   - No debug workspace is open: start one (see "Debug workspace").
   - A debug workspace is open, and its branch ends with `-pipeline-<pipeline id>`, or `previous`
     of the event is not `success`: this is the same incident. Start no workspace. The result is
     `A debug agent has this incident`. The user tells that agent about the new jobs.
   - A debug workspace is open, and `previous` is `success`: this is a new incident. Start a new
     workspace. The result is also `The debug agent of <old branch> is stale`. Do not close the
     old workspace, because it can contain changes.

### Debug workspace

1. Find the placeholder id in the repo's agent instruction file (`CLAUDE.md` or `AGENTS.md`). If
   there is none, start no agent. The result is `No placeholder id in the agent instructions, no
   debug agent`.
2. Run this command, with the triage lines of all jobs:

   ```sh
   <skill folder>/../work/work-start.sh <placeholder> 'debug <branch> pipeline <id>' \
     --placeholder <placeholder> <<'PROMPT'
   Find why the trunk pipeline <url> fails, and fix it.

   Findings of a first triage. Use them as a start, and make sure that they are correct:
   <triage lines>

   You have approval to commit the fix. Then finish the branch as the global instructions
   tell: `review-me` in auto mode, then `draft-pr`.
   PROMPT
   ```

3. Exit `0`: the result is `Debug agent started`. Other errors: the result is the stderr text,
   word for word.
