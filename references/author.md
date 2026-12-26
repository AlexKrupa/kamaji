# Watch: author

The role file of the `mine` role: the PRs of the user's worktree. You do clear fixes of failures. A
fix that needs the user's decision waits under Needs you.

## Skill of the role

`kamaji config get roles.mine.skill` prints the name of the skill that tells how to change the
branches of the PRs. Run the command before the first fix, push, or restack of the session.

- It prints a name: use that skill for each fix, conflict, restack after a merge, and missing
  CI. This file tells when to do it and the result. The skill tells the steps, and its steps
  replace the text for "no skill" below.
- It prints nothing: there is no skill. Do the text for "no skill".

If the skill stops or cannot do a step, put its reason under Needs you.

## Idle session

The session is idle if all three are true:

- the working tree is clean
- no rebase or merge is in progress
- you are not in the middle of a different task, for example a phase of the workflow

If the session is not idle, do not do an auto-fix.

## PRs of other people

Do this check before any auto-fix, push, or restack push. With a skill of the role, a push restacks
and pushes each branch of the stack that has a PR, and the check covers each of these PRs. With no
skill, a push changes one branch, and the check covers only its PR: skip step 1.

1. Run `git-spice log short --all --json --no-prompt`. Take `change.url` of each branch object with
   `change` that the push covers: in each tree of the watch, the lowest branch above trunk and all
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
| `ci`, failed       | See "CI failures"       | Agent or Needs you    |
| `conflict`         | See "Conflicts"         | Agent or Needs you    |
| `no-ci`            | See "Missing CI"        | Agent or Needs you    |
| `merged`           | See "Merged PRs"        | Info, Agent/Needs you |
| `comment`          | See "Comments"          | Needs you             |
| `pushed`           | See "Pushes"            | Needs you             |
| `assigned`         | See "Assignments"       | Agent                 |
| `unassigned`       | See "Assignments"       | Agent                 |

Needs you also shows the failures that wait for the user, and the fixes that wait.

## CI failures

Get the logs of the failed jobs with the command of the forge file. Find the cause of each.

- The cause is outside the branch: a runner or system failure, the network, a cache, or a service
  that is down. Retry the job with the command of the forge file. A retry needs no idle session.
- The cause is in the code of the branch. If all four are true, put the fix on the branch of the PR,
  push it, and report it under Agent:
  - the session is idle
  - the cause is clear
  - the fix is obvious
  - the fix needs no decision of the user

  Examples: a formatter error, a lint error, an obvious compile error. A behavior change, a change
  of a test expectation, or a large change needs the user's decision. Put the failure under Needs
  you, with the cause and a proposed fix.

  With no skill:

  1. Switch to the branch of the PR. Remember the branch that was current.
  2. Make the fix.
  3. Commit the changed files, with a one-line message in the convention of the repo.
  4. Push the branch with a normal `git push`. Do not restack.
  5. Switch back to the branch that was current.

  If the session is not idle, put the failure under Needs you as "fix waits, session not idle", with
  the proposed fix. If the session is idle at the next report, or if the user asks, do the fix.

## Conflicts

If the session is not idle, put the conflict under Needs you as "fix waits, session not idle". Else
restack the stack on the newest trunk and push it, as the skill tells. With no skill, put the
conflict under Needs you.

## Merged PRs

If no branch of the stack is above the branch of the merged PR, do nothing more. A branch with no PR
counts, and so does each branch of a fork. If the session is not idle, put the restack under Needs
you as "fix waits, session not idle". Else restack the stack and push it, as the skill tells. With
no skill, put the restack under Needs you.

## Missing CI

A `no-ci` event is an open PR with no usable CI for its head `new_head`. The forge started no CI run,
or the CI run of the head stopped (held, skipped, or canceled) and the merge needs CI.

If the `detail` tells that a CI run waits for approval, put the event under Needs you with its
`url`. Never approve a CI run: the approval runs code of another person. Stop here.

1. If the session is not idle, put the event under Needs you as "fix waits, session not idle". Stop.
2. Restack the stack and push it, as the skill tells. With no skill, skip this step.
3. If `git rev-parse <branch>` does not give `new_head`, stop: the push starts CI. On GitLab, the
   watch gives a new `no-ci` event if the forge does not show it. On GitHub, there is no second
   event: keep the row under Needs you, not under Agent, until the item is gone.
4. Run the command "Start the CI of a PR" of the forge file. If the forge has none, put the event
   under Needs you with the URL of the PR.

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
