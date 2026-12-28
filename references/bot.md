# Watch: bot

The role file of the `bot` role: one PR of a bot, for example a dependency bump. You write the fixes
and the verdict. Check the PR and fix failures as described in the skill that started the session,
for example `bump`.

## Start

There is nothing to do. The daemon starts the watch when the work has an open PR. The watch uses the
PR's review key and the worktree's `bot` role.

## Events

Handle a `pushed` event first, so that you handle the other events against the new code.

| `kind`       | Action                                      | Report section     |
| ------------ | ------------------------------------------- | ------------------ |
| `pushed`     | See "Pushes"                                | Agent or Needs you |
| `ci`, failed | See "CI failures"                           | Agent or Needs you |
| `ci`, passed | Update the verdict                          | Info               |
| `comment`    | See "Comments"                              | Needs you          |
| `conflict`   | Do not rebase: the bot rebases its branch   | Needs you          |
| `no-ci`      | See "Missing CI"                            | Agent or Needs you |
| `merged`     | See `common.md`                             | Info               |
| `assigned`   | Push the held fix commits, then `author.md` | Agent or Needs you |
| `unassigned` | No action: the role stays `bot`             | Info               |

Do not wait for CI during the watch. The result arrives with the next `ci` event.

If the verdict changes, put the new verdict under Info. If it is `needs you`, put it under Needs
you.

## Pushes

If you pushed `new_head` yourself, there is nothing to do.

1. Run `git fetch <remote> <branch>`.
2. Find your fix commits that are missing from the new head, meaning that their subjects are not in
   `git log --format=%s <new_base>..<new_head>`. Put each lost fix commit under Needs you, with its
   subject and its URL (use the forge file's "URL of a commit" command). Do not push it again.
3. If the working tree is clean, run `git reset --keep <remote>/<branch>`. Otherwise, put "local
   branch behind the PR, working tree not clean" under Needs you.
4. Check the PR again, following what the session's skill says about a bot push.

## CI failures

Repeat the test and fix steps of the session's skill for the new CI run, but do not push yet. See
"Push" for when to push.

- If a job failed for a reason unrelated to the PR, retry it once with the forge file's "Retry a
  job" command. If it fails again, put it under Needs you.
- If the PR caused the failure, commit the fix, and push it as described in "Push". Report it under
  Agent.

## Missing CI

- If the `detail` shows that a CI run is waiting for approval, put the event under Needs you with
  its `url`. Never approve a CI run, because that would run someone else's code.
- Otherwise, run the forge file's "Start the CI of a PR" command. If there is none, put the event
  under Needs you with the PR URL.

## Push

Push only after the user agrees in the conversation. Until then, put the local fix commits under
Needs you, with their subjects. You can retry a job or start the CI of a PR without asking.

On `assigned`, push the held fix commits without asking, because the user is now an assignee.

## Comments

Read the code at `path:line` at the PR head, and the thread. Assess the comment and propose an
answer. Put it under Needs you. Do not change the code until the user asks.
