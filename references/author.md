# Watch: author

The role file of the `mine` role: the PRs of the user's worktree. You do clear fixes of failures. A
fix that needs the user's decision waits under Needs you.

Paths that start with `../` are relative to the folder of this file. Run a script with its absolute
path.

## Idle session

The session is idle if all three are true:

- the working tree is clean
- no rebase or merge is in progress
- you are not in the middle of a different task, for example a phase of the workflow

If the session is not idle, do not do an auto-fix.

## PRs of other people

Do this check before any auto-fix, push, or restack push. "Push" restacks and pushes each branch of
the stack that has a PR. The check covers each of these PRs:

1. Run `git-spice log short --all --json --no-prompt`. Take `change.url` of each branch object with
   `change` that "Push" covers: in each tree of the watch, the lowest branch above trunk and all
   branches above it, also the other branches of a fork.
2. Run the command "User of the session" of the forge file.
3. For each URL, run the commands "Author of a PR" and "Assignees of a PR" of the forge file with
   the URL. Compare the names with the user.

If the user is neither the author nor an assignee of one of these PRs, do not commit or push unless
the user tells you to. Put the fix under Needs you as a proposed fix, and name the other person's
PR.

## Start

No steps. The daemon starts the watch when the work gets its first open PR, also during `implement`.
The watch gets the events of all PRs of the worktree, also of a PR that the worktree gets later.
When all PRs are merged or closed, the daemon ends the watch. This also covers a sync that deletes a
merged branch.

## Events

| `kind`             | Action                  | Report section        |
| ------------------ | ----------------------- | --------------------- |
| `pipeline`, failed | See "Pipeline failures" | Agent or Needs you    |
| `conflict`         | See "Conflicts"         | Agent or Needs you    |
| `no-pipeline`      | See "Missing pipelines" | Agent or Needs you    |
| `merged`           | See "Merged PRs"        | Info, Agent/Needs you |
| `comment`          | See "Comments"          | Needs you             |
| `pushed`           | See "Pushes"            | Needs you             |
| `assigned`         | See "Assignments"       | Agent                 |
| `unassigned`       | See "Assignments"       | Agent                 |

Needs you also shows the failures that wait for the user, and the fixes that wait.

## Pipeline failures

Get the logs of the failed jobs with the command of the forge file. Find the cause of each.

- The cause is outside the branch: a runner or system failure, the network, a cache, or a service
  that is down. Retry the job with the command of the forge file. A retry needs no idle session.
- The cause is in the code of the branch. If all four are true, do the fix with steps 1 to 7 below
  and report it under Agent:
  - the session is idle
  - the cause is clear
  - the fix is obvious
  - the fix needs no decision of the user

  Examples: a formatter error, a lint error, an obvious compile error. A behavior change, a change
  of a test expectation, or a large change needs the user's decision. Put the failure under Needs
  you, with the cause and a proposed fix.

  1. Switch to the branch of the PR. Remember the branch that was current.
  2. Make the fix.
  3. Run `../bin/git-diff-context.sh --parent-only` and get `parent`.
  4. Run `../bin/git-absorb-fixes.sh <parent> <file>...` with the changed files. It makes no commit
     for the files in `needs-message` of its output. For each of them, write a one-line commit
     message in the convention of the repo and run `git commit -m "<msg>" -- <file>`.
  5. Run `../bin/git-squash-fixups.sh "$(git merge-base <parent> HEAD)"`.
  6. Do "Push".
  7. Switch back to the branch that was current.

  If the session is not idle, put the failure under Needs you as "fix waits, session not idle", with
  the proposed fix. If the session is idle at the next report, or if the user asks, do the fix.

## Push

Each watch push also syncs and restacks the stack. The push starts a new pipeline in any case, and
that pipeline tests the newest base.

First do the check of "PRs of other people".

A tree is the lowest branch above trunk and all branches above it. After the merge of its lower
branches, a fork is two trees. The script works on the tree of the checked-out branch. If the watch
has open PRs in more than one tree, remember the branch that is checked out. For each tree, check
out one of its branches and do the steps below. Then check out the first branch again. If HEAD is
detached and the script exits `1` with a list of stacks, do the same for the trees of the watch.

1. Run `../bin/git-stack-sync.sh restack`. It syncs the repo and restacks the full tree, also the
   other branches of a fork.
2. Handle its exit code:
   - `0`: continue.
   - `1`: with a list of stacks, see above. Else put the error under Needs you and stop.
   - `2`: do "Stack in several worktrees" and stop.
   - `3`: follow `restack-conflicts.md` in the folder of this file. It resolves a trivial conflict.
     If it aborts the restack or the validation fails, put the conflict or the failure under Needs
     you, with the files.
3. Run `../bin/git-stack-sync.sh submit`. After an aborted restack, this pushes the fix with no
   restack. The exit codes are the same.

## Stack in several worktrees

The script exits `2` if a branch of the stack is checked out in another worktree. It restacks and
pushes nothing, and prints `<branch> <path>` for each of these branches. Do not push in a different
way, and do not change the other worktree.

Put each branch and its path under Needs you, with this suggestion: finish the work there, detach
its HEAD or remove the worktree, then continue the branch in this worktree.

## Conflicts

If the session is not idle, put the conflict under Needs you as "fix waits, session not idle". Else
do "Push".

## Merged PRs

If no branch of the stack is above the branch of the merged PR, do nothing more. A branch with no PR
counts, and so does each branch of a fork. If the session is not idle, put the restack under Needs
you as "fix waits, session not idle". Else do "Push".

## Missing pipelines

A `no-pipeline` event is an open PR that GitLab shows with no usable pipeline for its head
`new_head`. GitLab started no pipeline, or the pipeline of the head stopped (manual, skipped, or
canceled) and the merge needs a pipeline.

1. If the session is not idle, put the event under Needs you as "fix waits, session not idle". Stop.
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

These events wake you only if the watch started as `bot` or `theirs`. A watch that starts as `mine`
keeps `mine`, and the events are Info rows.

- `assigned`: the PR is now `mine`. Do the `assigned` row of the role file of the start role, then
  follow this file.
- `unassigned`: the PR goes back to its start role. Read its role file in the folder of this file
  and follow it for this PR.

## Comments

Read the code at `path:line` and the thread. Then assess the comment:

- A suggestion: is it good? Why or why not?
- A reported bug: is it real?
- A question: propose an answer.

Put the assessment and a proposed fix or answer under Needs you. Do not change the code until the
user asks.

If an `own-comment` is a review comment of the PR draft file, do not check it. You wrote it.
