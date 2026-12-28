# Watch: review

The role file of the `theirs` role: one PR of a different person, for its reviewer. The daemon
starts the watch when the work has an open PR, also before or during the review.

The last reviewed head is the PR head of the review of this session (see the session's skill), or
the `new_head` of the last push that you reviewed.

## Constraints

The constraints of the session's skill also apply during the watch.

- No writes to the forge: no comment, reply, reaction, approval, update, merge, close, or job retry,
  with a CLI or the API.
- No commits, amends, rebases, or pushes.
- `git fetch` changes only the remote-tracking refs. The daemon moves the local branch to the PR
  head after a push.

## Start

If a review is in progress, finish it and write the review file first. Then do the steps of this
section, and handle the events that came during the review. If there is no review and the user did
not ask for one, skip this section, and handle the events with no review file.

Run `git fetch <remote> <source_branch> <target_branch>`. If
`git rev-parse <remote>/<source_branch>` is not the last reviewed head, the author pushed during the
review. Handle it as a `pushed` event with these values:

- `old_base`: `git merge-base <target_ref> <last reviewed head>`
- `old_head`: the last reviewed head
- `new_base`: `git merge-base <target_ref> <remote>/<source_branch>`
- `new_head`: `<remote>/<source_branch>`

This check includes all pushes that came during the review. Put the rows of their `pushed` events in
`agent`, and do not handle these events again.

## Events

Handle a `pushed` event first. Then the other events read the new code.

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
   Do not use `kamaji pr fetch`. After a force push, it stops. Do not move the local branch: the
   daemon moves it.
2. If `new_head` is the last reviewed head, you reviewed this push already. Put its row in `agent`.
   Stop here.
3. Follow the session's skill to compare the old version of the PR (`old_base`, `old_head`) with the
   new version (`new_base`, `new_head`). If no skill has steps for this, run
   `git range-diff <old_base>..<old_head> <new_base>..<new_head>`. A commit pair with `=` did not
   change.
   - If the old version is not in the local repo, put it under Needs you, and propose a full review
     of the PR. Stop here.
   - If the content did not change, put "Rebased, no content change." under Info. Stop here.
4. Review only the lines of the comparison. Read the files at `new_head` with
   `git show <new_head>:<path>`, because the working tree can have the old version. Follow the
   session's skill to grade the findings. Do not review the full PR again.
5. Follow the session's skill to update the review file in place, in the format for a next round.
   The commit of the round is `new_head`. If a finding of a selected thread changes, also update the
   thread in Discussions.
6. Under Needs you: one item for each new finding, with its id. Under Agent: "Reviewed the push,
   review file updated." Under Info: the findings that the push fixed, with their ids.
7. If the local branch is not at `new_head`, add under Info: "The local branch stays behind the PR.
   The review read the files at the PR head."

## Assigned

The user joined the assignees: the PR is now `mine`.

1. Run `git-spice branch track --no-prompt`.
2. The constraints of this file and of the session's review skill end. Follow `author.md` for this
   PR.

## Comments

Read the code at `path:line` at the PR head, and the thread.

- A reply in a thread that the user started or replied in: assess the reply. Does it answer the
  user's point? Propose a response. Put it under Needs you.
- A different comment about the code of a finding, or against the review: give your assessment and
  the id of the finding. Put it under Needs you.
- All other comments: one line under Info.

## Resolved threads

Run `git diff <first reviewed head> <remote>/<source_branch> -- <path>`. Then compare the change
with the thread's point. The first reviewed head is the PR head of the review of this session, not
of a later push: the fix can be in a push that you reviewed. With no review, read the code of the
thread at the PR head instead.

- The change fixes the point: one line under Info.
- There is no change, or the change does not fix the point: put "resolved with no fix" under Needs
  you, with the thread's point.
