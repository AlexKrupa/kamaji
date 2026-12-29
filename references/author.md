# Watch: author

The role file of the `mine` role: the PRs of the user's worktree. You fix failures when the fix is
clear. If a fix needs the user's decision, put it under Needs you.

## Skill of the role

`kamaji config get roles.mine.skill` prints the name of the skill that describes how to change the
PR branches. Run it before the first fix, push, or restack of the session.

- If it prints a name, use that skill for every fix, conflict, restack after a merge, and missing
  CI. This file says when to act and how to report the result. The skill describes the steps, which
  replace the "no skill" instructions below.
- If it prints nothing, there is no skill. Follow the "no skill" instructions.

If the skill stops or cannot do a step, put its reason under Needs you.

## Idle session

The session is idle if all three are true:

- the working tree is clean
- no rebase or merge is in progress
- you are not in the middle of a different task, for example a phase of the workflow

Do not auto-fix anything if the session is not idle. Put it under Needs you as "fix waits, session
not idle", with the proposed fix.

Before you end a turn, look at these rows. If the session is idle now, do the fixes that wait, and
report them under Agent. Do a fix earlier if the user asks.

## PRs of other people

Do this check before any auto-fix, push, or restack push. If the role has a skill, a push restacks
and pushes every branch of the stack that has a PR, so check all of these PRs. Without a skill, a
push changes only one branch, so check only its PR and skip step 1.

1. Run `git-spice log short --all --json --no-prompt`. Take `change.url` from every branch object
   that has a `change` and that the push affects. In each tree of the watch, these are the lowest
   branch above trunk and all branches above it, including the other branches of a fork.
2. Run the forge file's "User of the session" command.
3. For each URL, run the forge file's "Author of a PR" and "Assignees of a PR" commands, and compare
   the names with the user.

If the user is neither the author nor an assignee of one of these PRs, do not commit or push unless
the user tells you to. Put the fix under Needs you as a proposal, and say which PR belongs to
someone else.

## Start

There is nothing to do. The daemon starts the watch when the work gets its first open PR, even
during `implement`. The watch covers all PRs of the worktree, including ones opened later. When all
PRs are merged or closed, the daemon ends the watch, even if a sync has deleted a merged branch.

## Events

| `kind`       | Action            | Report section        |
| ------------ | ----------------- | --------------------- |
| `ci`, failed | See "CI failures" | Agent or Needs you    |
| `conflict`   | See "Conflicts"   | Agent or Needs you    |
| `no-ci`      | See "Missing CI"  | Agent or Needs you    |
| `merged`     | See "Merged PRs"  | Info, Agent/Needs you |
| `comment`    | See "Comments"    | Needs you             |
| `pushed`     | See "Pushes"      | Needs you             |
| `assigned`   | See "Assignments" | Agent                 |
| `unassigned` | See "Assignments" | Agent                 |

Needs you also shows failures that are waiting for the user, and fixes that are on hold.

## CI failures

Get the logs of the failed jobs with the forge file's command, and find the cause of each failure.

- If the cause is outside the branch (a runner or system failure, the network, a cache, or a service
  that is down), retry the job with the forge file's command. You can do this even if the session is
  not idle.
- If the cause is in the branch's code, fix it on the PR branch, push it, and report it under Agent,
  but only if all four of these are true:
  - the session is idle
  - the cause is clear
  - the fix is obvious
  - the fix does not need a decision from the user

  Examples: a formatter error, a lint error, an obvious compile error. Behavior changes, changed
  test expectations, and large changes need the user's decision. In that case, put the failure under
  Needs you, with the cause and a proposed fix.

  Without a skill: 1. Switch to the branch of the PR. Remember the branch that was current. 2. Make
  the fix. 3. Commit the changed files, with a one-line message that follows the repo's
  convention. 4. Push the branch with a normal `git push`. Do not restack. 5. Switch back to the
  branch that was current.

  If the session is not idle, the fix waits (see "Idle session").

## Conflicts

If the session is not idle, put the conflict under Needs you as "fix waits, session not idle".
Otherwise, follow the skill to restack the stack on the newest trunk and push it. Without a skill,
put the conflict under Needs you.

## Merged PRs

If there are no branches above the merged PR's branch in the stack, there is nothing to do. Count
branches without a PR, and every branch of a fork. If the session is not idle, put the restack under
Needs you as "fix waits, session not idle". Otherwise, follow the skill to restack the stack and
push it. Without a skill, put the restack under Needs you.

## Missing CI

A `no-ci` event means that an open PR has no usable CI for its head `new_head`. Either the forge did
not start a CI run, or the run stopped (held, skipped, or canceled) and the merge needs CI.

If the `detail` shows that a CI run is waiting for approval, put the event under Needs you with its
`url` and stop here. Never approve a CI run, because that would run someone else's code.

1. If the session is not idle, put the event under Needs you as "fix waits, session not idle". Stop.
2. Follow the skill to restack the stack and push it. Without a skill, skip this step.
3. If `git rev-parse <branch>` no longer prints `new_head`, stop, because the push starts CI. On
   GitLab, you get another `no-ci` event if CI still does not show up. On GitHub, there is no second
   event, so keep the row under Needs you, not under Agent, until the item is gone.
4. Run the forge file's "Start the CI of a PR" command. If there is none, put the event under Needs
   you with the PR URL.

## Pushes

A `pushed` event is a push that is in neither the PR's local branch nor its reflog, for example a
push from another machine. Do not reset the branch, because it may have local commits.

1. If `git cat-file -e <new_head>` fails, run `git fetch <remote> <source_branch>`.
2. If `git merge-base --is-ancestor <branch> <new_head>` exits 0, put under Needs you: "Someone
   pushed to the remote branch. The local branch is behind." Add the URL of the PR. Otherwise, write
   "diverged", not "behind".

## Assignments

These events wake you only if the watch started as `bot` or `theirs`. If it started as `mine`, it
stays `mine`, and the events are only Info rows.

- `assigned`: the PR is now `mine`. Do what the `assigned` row says in the role file of the original
  role, then follow this file.
- `unassigned`: the PR goes back to its original role. Read the file for that role, in the same
  folder as this one, and follow it for this PR.

## Comments

Read the code at `path:line` and the thread. Then assess the comment:

- A suggestion: is it good? Why or why not?
- A reported bug: is it real?
- A question: propose an answer.

Put the assessment and a proposed fix or answer under Needs you. Do not change the code until the
user asks.

If an `own-comment` is a review comment of the PR draft file, do not check it, because you wrote it.
