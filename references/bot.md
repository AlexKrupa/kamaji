# Watch: bot

The role file of the `bot` role: one PR of a bot, for example a dependency bump. You write the fixes
and the verdict. The skill that started the session, for example `bump`, tells how to check the PR
and how to fix a failure.

## Start

No steps. The daemon starts the watch when the work has an open PR. The watch has the review key of
the PR and the role `bot` of the worktree.

## Events

Handle a `pushed` event first. Then the other events read the new code.

| `kind`             | Action                                      | Report section     |
| ------------------ | ------------------------------------------- | ------------------ |
| `pushed`           | See "Pushes"                                | Agent or Needs you |
| `ci`, failed       | See "CI failures"                           | Agent or Needs you |
| `ci`, passed       | Update the verdict                          | Info               |
| `comment`          | See "Comments"                              | Needs you          |
| `conflict`         | Do not rebase: the bot rebases its branch   | Needs you          |
| `no-ci`            | See "Missing CI"                            | Agent or Needs you |
| `merged`           | As `common.md` tells                        | Info               |
| `assigned`         | Push the held fix commits, then `author.md` | Agent or Needs you |
| `unassigned`       | No action: the role stays `bot`             | Info               |

Do not wait for CI during the watch. The next `ci` event gives the result.

If the verdict changes, put the new verdict under Info. If it is `needs you`, put it under Needs
you.

## Pushes

If `new_head` is a commit that you pushed, do nothing more.

1. Run `git fetch <remote> <branch>`.
2. Find your fix commits that are not in the new head: their subjects are not in
   `git log --format=%s <new_base>..<new_head>`. Put each lost fix commit under Needs you, with its
   subject and its URL from the command "URL of a commit" of the forge file. Do not push it again.
3. If the working tree is clean, run `git reset --keep <remote>/<branch>`. Else, put "local branch
   behind the PR, working tree not clean" under Needs you.
4. Check the PR again, as the session's skill tells for a bot push.

## CI failures

Repeat the test and fix steps of the session's skill for the new CI run, with no push. The section
"Push" tells when to push:

- A job failed for a cause that the PR did not make: retry it once with the command "Retry a job" of
  the forge file. If it fails again, put it under Needs you.
- A failure that the PR caused: commit the fix, and push it as "Push" tells. Report it under Agent.

## Missing CI

- The `detail` tells that a CI run waits for approval: put the event under Needs you with its `url`.
  Never approve a CI run: the approval runs code of another person.
- Else run the command "Start the CI of a PR" of the forge file. If the forge has none, put the event
  under Needs you with the URL of the PR.

## Push

Push only after the user says yes in the conversation. Else put the local fix commits under Needs
you, with their subjects. A job retry and the start of the CI of a PR need no yes.

On `assigned`, push the held fix commits with no yes: the user is now an assignee.

## Comments

Read the code at `path:line` at the PR head, and the thread. Assess the comment and propose an
answer. Put it under Needs you. Do not change the code until the user asks.
