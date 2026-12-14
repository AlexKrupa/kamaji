# Watch: bot

The role file of the `bot` role: one PR of a bot, for example a dependency bump. The branch is the
branch of a bot. You write the fixes and the verdict. The skill that started the session, for
example `bump`, tells how to check the PR and how to fix a failure.

## Start

In the worktree of the PR, run the watch command with the review key for the PR. The watch gets
the role `bot` from the worktree.

## Events

Handle a `pushed` event first. Then the other events read the new code.

| `kind`             | Action                                              | Report section     |
| ------------------ | --------------------------------------------------- | ------------------ |
| `pushed`           | See "Pushes"                                        | Agent or Needs you |
| `pipeline`, failed | See "Pipeline failures"                             | Agent or Needs you |
| `pipeline`, passed | Update the verdict                                  | Info               |
| `comment`          | See "Comments"                                      | Needs you          |
| `conflict`         | Do not rebase: the bot rebases its branch           | Needs you          |
| `no-pipeline`      | Run the host command "Start a PR pipeline"          | Agent              |
| `merged`           | As `common.md` tells                                | Info               |
| `assigned`         | Push the held fix commits, then `author.md`         | Agent or Needs you |
| `unassigned`       | No action: the role stays `bot`                     | Info               |

Do not wait for CI during the watch. The next `pipeline` event gives the result.

If the verdict changes, put the new verdict under Info. If it is `needs you`, put it under Needs
you.

## Pushes

If `new_head` is a commit that you pushed, do nothing more.

1. Run `git fetch <remote> <branch>`.
2. Find your fix commits that are not in the new head: their subjects are not in
   `git log --format=%s <new_base>..<new_head>`. Put each lost fix commit under Needs you, with
   its subject and the URL of the commit. The command "URL of a commit" of the forge file gives
   the URL. Do not push it again.
3. If the working tree is clean, run `git reset --keep <remote>/<branch>`. Else, put "local branch
   behind the PR, working tree not clean" under Needs you.
4. Check the PR again, as the skill of the session tells for a bot push.

## Pipeline failures

Do the test and fix steps of the skill of the session again for the new pipeline, with no push.
The section "Push" tells when to push:

- A job failed for a cause that the PR did not make: retry it once with the command "Retry a job"
  of the forge file. If the same job fails again after a retry, put it under Needs you.
- A failure that the PR caused: commit the fix, and push it as "Push" tells. Report it under Agent.

## Push

Push only after the user says yes in the conversation. Else put the local fix commits under Needs
you, with their subjects. A job retry and the start of a PR pipeline need no yes.

On `assigned`, push the held fix commits with no yes: the user is now an assignee.

## Comments

Read the code at `path:line` at the PR head, and the thread. Assess the comment and propose an
answer. Put it under Needs you. Do not change the code until the user asks.
