# Watch: review

The role file of the `theirs` role: someone else's PR, which the user reviews. The daemon starts the
watch when the work has an open PR, even before or during the review.

The last reviewed head is the PR head that this session reviewed (see the session's skill), or the
`new_head` of the last push you reviewed.

## Constraints

The constraints of the session's skill also apply during the watch.

- Do not write to the forge, whether with a CLI or the API: no comments, replies, reactions,
  approvals, updates, merges, closing, or job retries.
- No commits, amends, rebases, or pushes.
- `git fetch` only updates the remote-tracking refs. After a push, the daemon moves the local branch
  to the PR head.

## Start

If a review is in progress, finish it and write the review file first. Then do the steps in this
section, and handle the events that arrived during the review. If there is no review and the user
did not ask for one, skip this section, and handle the events without a review file.

Run `git fetch <remote> <source_branch> <target_branch>`. If
`git rev-parse <remote>/<source_branch>` is not the last reviewed head, the author pushed during the
review. Handle it as a `pushed` event with these values:

- `old_base`: `git merge-base <target_ref> <last reviewed head>`
- `old_head`: the last reviewed head
- `new_base`: `git merge-base <target_ref> <remote>/<source_branch>`
- `new_head`: `<remote>/<source_branch>`

This covers all pushes made during the review. Put the rows of their `pushed` events in `agent`, and
do not handle those events again.

## Events

Handle a `pushed` event first, so that you handle the other events against the new code.

| `kind`        | Action                                                                           | Report section         |
| ------------- | -------------------------------------------------------------------------------- | ---------------------- |
| `pushed`      | See "Pushes"                                                                     | Needs you, Agent, Info |
| `comment`     | See "Comments"                                                                   | Needs you or Info      |
| `resolved`    | See "Resolved threads"                                                           | Info or Needs you      |
| `description` | Read the new description. If the purpose of the PR changed, propose a new review | Needs you or Info      |
| `assigned`    | See "Assigned"                                                                   | Agent                  |
| `unassigned`  | No action: the role stays `theirs`                                               | Info                   |

## Pushes

1. If `git cat-file -e <new_head>` fails, run `git fetch <remote> <source_branch> <target_branch>`.
   Do not use `kamaji pr fetch`, because it stops after a force push. Do not move the local branch,
   because the daemon does that.
2. If `new_head` is the last reviewed head, you have already reviewed this push. Put its row in
   `agent`. Stop here.
3. Follow the session's skill to compare the old version of the PR (`old_base`, `old_head`) with the
   new version (`new_base`, `new_head`). If no skill has steps for this, run
   `git range-diff <old_base>..<old_head> <new_base>..<new_head>`. Commit pairs marked with `=` did
   not change.
   - If the old version is not in the local repo, put it under Needs you, and propose a full review
     of the PR. Stop here.
   - If the content did not change, put "Rebased, no content change." under Info. Stop here.
4. Review only the lines in the comparison. Read the files at `new_head` with
   `git show <new_head>:<path>`, because the working tree may still have the old version. Follow the
   session's skill to grade the findings. Do not review the whole PR again.
5. Follow the session's skill to update the review file in place, in the format for later rounds.
   The reviewed commit of the round is `new_head`. If a finding linked to a thread in Discussions
   changes, update that thread too.
6. Under Needs you: one item for each new finding, with its id. Under Agent: "Reviewed the push,
   review file updated." Under Info: the findings fixed by the push, with their ids.
7. If the local branch is not at `new_head`, add under Info: "The local branch stays behind the PR.
   The review read the files at the PR head."

## Assigned

The user was added as an assignee, so the PR is now `mine`.

1. Run `git-spice branch track --no-prompt`.
2. The constraints in this file and in the session's review skill no longer apply. Follow
   `author.md` for this PR.

## Comments

Read the code at `path:line` at the PR head, and the thread.

- A reply in a thread that the user started or replied in: assess whether it addresses the user's
  point, and propose a response. Put it under Needs you.
- Any other comment about the code of a finding, or one that disagrees with the review: give your
  assessment and the finding's id. Put it under Needs you.
- All other comments: one line under Info.

## Resolved threads

Run `git diff <first reviewed head> <remote>/<source_branch> -- <path>`. Then check whether the
change addresses the point of the thread. The first reviewed head is the PR head from this session's
review, not from a later push, because the fix may be in a push you already reviewed. If there was
no review, read the thread's code at the PR head instead.

- The change fixes the point: one line under Info.
- There is no change, or the change does not fix the point: put "resolved with no fix" under Needs
  you, and say what the thread was about.
