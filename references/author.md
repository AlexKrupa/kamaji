# Watch: author

The role file of `draft-pr`: the `mine` role for the PRs of the worktree of the user. If the fix
of a failure is clear, you do it. A fix that needs a decision of the user waits under Needs you.

## Idle session

If these three conditions are true, the session is idle:

- the working tree is clean
- no rebase or merge is in progress
- you are not in the middle of a different task

If the session is not idle, do not do an auto-fix.

## PRs of other people

Do this check before any auto-fix, push, or restack push. "Push" restacks and pushes each branch
of the stack that has a PR. The check covers each of these PRs:

1. Run `git-spice log short --all=false --json --no-prompt`. For each branch object with `change`,
   take `change.url`.
2. Run the command "User of the session" of the forge file.
3. For each URL, run the commands "Author of a PR" and "Assignees of a PR" of the forge file with
   the URL. Compare the names with the user.

If the user is neither the author nor an assignee of one of these PRs, do not commit or push. Put
the fix under Needs you as a proposed fix, and name the PR of the other person. If the user tells
you to commit or push, do it.

## Start

1. Run `git-spice log short --all=false --json --no-prompt`. For each branch object with `change`,
   take `change.id`. A branch with no `change` has no PR yet.
2. If there is no PR, tell it in one line and stop.
3. Run the `mine` watch command. It gets the events of all PRs of the worktree.

After you handle the events, do not do "Start" again. The watch continues, and it also gets the
events of a PR that the worktree gets later. If all PRs are merged or closed, `common.md` tells you
to run the unwatch command. This also covers a sync that deletes a merged branch.

## Events

| `kind`             | Action                  | Report section       |
| ------------------ | ----------------------- | -------------------- |
| `pipeline`, failed | See "Pipeline failures" | Agent or Needs you    |
| `conflict`         | See "Conflicts"         | Agent or Needs you    |
| `no-pipeline`      | See "Missing pipelines" | Agent or Needs you    |
| `merged`           | See "Merged PRs"        | Info, Agent/Needs you |
| `comment`          | See "Comments"          | Needs you            |
| `pushed`           | See "Pushes"            | Needs you            |
| `assigned`         | See "Assignments"       | Agent                |
| `unassigned`       | See "Assignments"       | Agent                |

Needs you also shows the failures that wait for the user, and the fixes that wait.

## Pipeline failures

Run the command of the forge file for the logs of the failed jobs. Find the cause of each failed
job.

- The cause is outside the branch: a runner or system failure, the network, a cache, or a service
  that is down. Retry the job with the command of the forge file. A retry needs no idle session.
- The cause is in the code of the branch. If these four things are true, do the fix with steps 1
  to 7 below and report it under Agent:
  - the session is idle
  - the cause is clear
  - the fix is obvious
  - the fix needs no decision of the user

  A formatter error, a lint error, and an obvious compile error are cases of this rule. A behavior
  change, a change of a test expectation, or a large change needs a decision of the user. Put the
  failure under Needs you, with the cause and a proposed fix.

  1. Switch to the branch of the PR. Remember the branch that was current.
  2. Make the fix.
  3. Run `~/.config/agents/bin/git-diff-context.sh --parent-only` and get `parent`.
  4. Run `~/.config/agents/bin/git-absorb-fixes.sh <parent> <file>...` with the changed files.
     Commit each file that it reports under `needs-message` with a one-line message.
  5. Run `~/.config/agents/bin/git-squash-fixups.sh "$(git merge-base <parent> HEAD)"`.
  6. Do "Push".
  7. Switch back to the branch that was current.

  If the session is not idle, put the failure under Needs you as "fix waits, session not idle",
  with the proposed fix. If the session is idle at the next report, or if the user asks, do the fix.

## Push

Each push of the watch also syncs and restacks the stack. The push starts a new pipeline anyway,
so the pipeline then tests the newest base.

First do the check of "PRs of other people".

1. Run `git-spice repo sync --no-prompt` and `git-spice stack restack --no-prompt`.
2. On a conflict, do "Restack conflicts" of `draft-pr` step 2. It resolves a trivial conflict. If
   it aborts the restack or the validation fails, put the conflict or the failure under Needs you,
   with the files.
3. Run `git-spice stack submit --update-only --no-prompt`. After an aborted restack, this pushes
   the fix with no restack.

## Conflicts

If the session is not idle, put the conflict under Needs you as "fix waits, session not idle".
Else do "Push".

## Merged PRs

If no branch of the stack is above the branch of the merged PR, do nothing more. A branch with no
PR counts. If the session is not idle, put the restack under Needs you as "fix waits, session not
idle". Else do "Push".

## Missing pipelines

A `no-pipeline` event is an open PR that GitLab shows with no usable pipeline for its head
`new_head`. GitLab started no pipeline, or the pipeline of the head stopped (manual, skipped, or
canceled) and the merge needs a pipeline.

1. If the session is not idle, put the event under Needs you as "fix waits, session not idle".
   Stop.
2. Do "Push".
3. If `git rev-parse <branch>` still gives `new_head`, the push started no pipeline. Run the host
   command "Start a PR pipeline". Else do nothing more: the push started a pipeline, and the watch
   gives a new `no-pipeline` event if GitLab does not show it.

## Pushes

A `pushed` event is a push that is not in the local branch of the PR and not in its reflog. An
example is a push from a different machine. Do not reset the branch, because it can have local
commits.

1. If `git cat-file -e <new_head>` fails, run `git fetch <remote> <source_branch>`.
2. If `git merge-base --is-ancestor <branch> <new_head>` exits 0, put under Needs you: "Someone
   pushed to the remote branch. The local branch is behind." Add the URL of the PR. Else write
   "diverged", not "behind".

## Assignments

These events wake you only if the watch started as `bot` or `theirs`. A watch that starts as
`mine` keeps `mine`, and the events are Info rows.

- `assigned`: the PR is now `mine`. Do the `assigned` row of the role file of the start role, then
  follow this file.
- `unassigned`: the PR goes back to its start role. Read its role file in
  `~/.config/agents/references/watch/` and follow it for this PR.

## Comments

Read the code at `path:line` and the thread. Then assess the comment:

- A suggestion: is it good? Why or why not?
- A reported bug: is it real?
- A question: propose an answer.

Put the assessment and a proposed fix or answer under Needs you. Do not change the code until the
user asks.

If an `own-comment` is a review comment of the PR draft file, do not check it. You wrote it.
