---
name: work
description: >-
  Starts work in a new worktree with its own agent. Use it only in these cases: the user runs /work,
  the user accepts or picks a split into a new work that you proposed, the user asks in their own
  words to split something into separate work, a new worktree, or a new agent, or a later part of a
  split that the user approved can start now. Do not use it for a request to fix, build, or continue
  something: do that in this session. Do not use it because a task is large or unrelated: propose
  the split and wait for the answer.
argument-hint: "[--here | --split | --child] [--from <ref>] [--model <model>] [--effort <level>] [ticket | branch | pr] [/skill ...] [prompt]"
allowed-tools:
  - Bash(${CLAUDE_SKILL_DIR}/work-start.sh *)
  - Bash(kamaji root)
---

# work

Starts work, with or without a ticket. One message can start several works. Each work's agent gets
its own task. If there is a ticket, the agent reads it itself.

`<kamaji>` below is the kamaji folder, as printed by `kamaji root`.

Input: the skill arguments are the user's message. It has two parts:

- Launch instructions: how `/work` should start the works. The flags are: `--here`, `--split`,
  `--child`, `--from <ref>`, `--model <model>`, and `--effort <level>`. If there are no flags, infer
  the same instructions from the text, for example "split", "as a child work", "from
  `origin/release-1.2`", "opus high", or "in parallel".
- Task text: what each work does, for example "fix the flaky FooTest". Ticket ids, tracker URLs,
  branch names, and PR URLs are also task text, because the new agent reads them.

A new agent gets only its task, never the launch instructions (step 7). If you are not sure which
part a word belongs to, or how many works the message asks for, ask the user and end the turn. Do
not start anything until they answer. Examples:

```text
/work --split /debug the flaky FooTest on main
/work --split --model opus --effort high
let's analyze the case from this conversation
/work ABC-1 ABC-2 in parallel, add the retry logic
/work --split the 3 issues above, each in its own work
```

## Calls that the user did not type

This section applies only if you called this skill yourself with a tool call. If the user started it
with `/work`, skip this section, even when you continue after the user has answered a question from
a later step.

Continue only in these cases. Otherwise, do not start anything, and continue in this session.

- The user's reply accepts or picks a split that you proposed, or asks for a split, a new worktree,
  or a new agent.
- The user approved a split with several parts and an order, and everything that a later part waits
  for is done. The approval covers all its parts: start that part without asking again. A part that
  was not in the approved split needs a new approval: propose it and wait for the answer.

For such a call, these rules take priority over the later sections:

- Always use split mode: skip step 1, and add `--split` or `--child` to the command, as described in
  "Split or child". Never use here, new, existing, or stack mode. Stack mode clears this session,
  which only the user may decide.
- If the user wants to open an existing branch or PR, do not start anything. Tell them to type
  `/work <branch or PR>`.
- Outside a git repo, do not start anything. Tell the user that a split needs a repo.
- Take the task text from your proposal and this session. Write the prompt as step 7 describes for a
  message without task text, and include the paths of the related report and spec, and the POC
  commit.
- If your proposal included a ticket id for the new work, use it as the ticket id in step 2.
- The launch instructions come from the user's reply, for example "ok, opus high".
- Each accepted split is one work. In a split with several parts, each part is one work.

## Several works

Start several works only if the message says so, for example "in parallel" with two ticket ids, or
"the 3 issues above, each in its own work". Several ticket ids alone are not enough (see step 2).
For each work, find its item: a ticket id, a branch, or an issue from the message or this session.
Then do steps 1 to 7 once for each work, and report all of them in step 8. In a linked worktree, use
split mode instead of stack mode, because stack mode replaces this session. "Split or child" says
which flag each work gets.

## Here mode

The work runs in this session, without a new worktree or agent. Use it in two cases:

- The message has `--here`, or its launch instructions ask for it, for example "here" or "in this
  session".
- The folder is outside a git repo: `work-start.sh mode` in the skill folder prints `here`. If the
  message asks for a split or names a branch or a PR to open, tell the user that this needs a repo,
  and stop.

Do these steps instead of the sections below:

1. The task is the task text of the message, or the item from this session that it refers to. If it
   has a ticket id, read the ticket.
2. Run `kamaji config get kinds`. If it prints nothing, there is no workflow, so do the task and
   skip steps 3 and 4. Otherwise, outside a git repo, first run `kamaji work`. It starts a new work
   for this session, without the kind and the files of an earlier one. Then, in a git repo too, read
   `<kamaji>/references/workflow.md` and run `classify`, then record the kind with
   `kamaji kind <kind>`. In a git repo, here mode does not start a new kamaji work, so the kind is
   recorded for the worktree's active work.
3. Start the entry phase of the kind.
4. Outside a git repo, nothing is merged, so kamaji cannot see the end of the work. After the user
   accepts the result, run `kamaji done "<result>"`. The result says what changed.

If the current branch is trunk, create a branch with `git-spice branch create <name> --no-prompt`
before the first commit. `kamaji branch-name [--ticket <id>] <slug>` prints the name. If the message
has no ticket id, use the placeholder id (`kamaji config get ticket.placeholder`) if the repo has
one, without asking. If the user's instructions have a different rule for the repo, follow that.

In a git repo, if the message gives a ticket id, save it with
`kamaji ticket '<id>' [--title '<title>']` after the branch exists, with each `'` in the title
replaced by a space. The placeholder id does not count as a ticket.

You cannot set the model or effort in here mode. If the user specified one, tell them to set it in
this session. Only one work can run here, so if there are several, ask the user which one to start.

## Prerequisites

- The session runs in a herdr pane or a Rex pane.
- The current folder is in the repo: the main worktree or one of its linked worktrees.

## Modes

- `existing`: the message refers to an existing branch (step 1). The work opens that branch in its
  own worktree, with a new agent. This works from the main worktree or a linked one.
- `split`: the message has `--split` or `--child`, or its launch instructions ask for a split or a
  child work. The work starts as in `new` mode, even from a linked worktree. This session continues
  and sends a handoff to the new agent.
- Otherwise, `work-start.sh mode` in the skill folder prints the mode:
  - `new` (main worktree): the work starts in a new worktree from trunk, with a new agent.
  - `stack` (linked worktree): the old work is done. The work starts on a new branch in this
    worktree, stacked on the current branch or on a top branch of its stack. This session is cleared
    after the turn and gets the new prompt, with a handoff from the old one.

## Split or child

In split mode, the command has exactly one of these flags:

- `--split`: an independent work. The current work can end before it.
- `--child`: a child of the active work of this worktree. The current work coordinates the child and
  stays open until the child ends.

Pick the flag for each work. Do not ask the user:

1. The message has `--split` or `--child`, or asks for a child work in words: use that flag, also if
   there is no shared spec. The script refuses `--child` in the main worktree. Report that error, and
   do not run the script again with `--split`.
2. The work is a part of one design that the user approved as a split into parts, and the parts have
   a shared spec: run `work-start.sh mode` in the skill folder. If it prints `stack` (linked
   worktree), use `--child`. If it prints `new` (main worktree), use `--split`.
3. Everything else: use `--split`. Examples: a separate issue found in this session, such as a flaky
   test on trunk, several works from one message, and code that follows from a report.

## Steps

1. Existing branch. In split mode, skip this step, because a URL or a branch name in the message is
   task text for the new work. Otherwise, find the branch in the message:
   - A PR URL or a PR reference, `!<number>` on GitLab or `#<number>` on GitHub: run
     `kamaji pr show '<URL or number>'`. The branch is `source_branch` in the JSON, and the PR title
     is `title`. If the command fails, report its stderr and stop. On GitHub, `#<number>` can also
     be an issue. If the message calls it an issue, or the command prints `not found, or no access`,
     treat it as task text.
   - The URL of a CI run or a job, `/-/pipelines/<id>` or `/-/jobs/<id>` on GitLab and
     `/actions/runs/<id>` on GitHub: run the same command. If it prints JSON, use it the same way as
     for a PR. If it exits with `2` and `no open MR for branch '<ref>'` (`PR` on GitHub), the run
     has no PR, and the branch is `<ref>`. If it fails in any other way, report its stderr and stop.
   - A branch name, for example `feature/foo`: the branch exists if
     `git show-ref --verify refs/heads/<name>` or `git ls-remote --exit-code --heads origin <name>`
     finds it.
   - Otherwise, there is no existing branch.
   - If the branch is the current branch (`git branch --show-current`) or the trunk
     (`git symbolic-ref --short refs/remotes/origin/HEAD` without `origin/`), treat it as if there
     were no existing branch. The URL or name in the message is then task text for the new work.
2. Ticket id. In the repo, run `kamaji config get ticket.placeholder`,
   `kamaji config get ticket.url`, and `kamaji config get branch.format`. The first prints the
   placeholder id, for example `ABC-0`. The second prints the URL template of a ticket, with `{id}`
   in place of the ticket id, for example `https://<site>.atlassian.net/browse/{id}`. Each of these
   prints nothing if the repo has no value for it. The third prints the format of branch names, for
   example `{ticket-id}/{slug}`.
   - A ticket id of the repo's tracker in the message, as an id or in a tracker URL, for example
     `ABC-123` or `https://<site>.atlassian.net/browse/ABC-123`. The URL template shows the tracker
     site. If there are several works, each work's ticket id is its item. If there is one work but
     the message has several ticket ids, ask the user which one is the ticket.
   - Otherwise, in existing mode: if the format has `{ticket-id}` and the full branch name matches
     it, the text at that place is the ticket id. It must have the form `[A-Z][A-Z0-9]+-[0-9]+`. For
     example, `{slug}-{ticket-id}` gives `ABC-123` for `login-ABC-123`. The placeholder id does not
     count as a ticket id here.
   - Otherwise, in the other modes: use the placeholder id.
   - Otherwise, there is no ticket id. Do not ask the user for one.

   If `ticket.url` printed nothing, and the message has a ticket id or the name of the existing
   branch has text of the form `[A-Z][A-Z0-9]+-[0-9]+`, the repo has a tracker but no ticket config.
   Step 8 then adds this line to the report:
   `No ticket config for this repo: add [ticket] url and placeholder, and [branch] format, to .kamaji.toml in the main checkout.`

3. Mode: if the message has `--split` or `--child`, or asks for a split or a child work, it is split
   mode. "Split or child" says which flag to use. If step 1 found a branch, it is existing mode.
   Otherwise, run `work-start.sh mode` in the skill folder.

   Stack mode: first run `work-start.sh children`. Each output line is the id and the title of a
   child work that is still open. This session coordinates these works, and stack mode replaces it.
   If it prints anything, tell the user this with the titles, and ask where to start the new work.
   Then end the turn and continue after they answer:
   - In its own worktree. Recommend this. Use new mode, and run the script of step 7 in the main
     worktree (the first line of `git worktree list`), because in a linked worktree it stacks.
   - In this worktree, in stack mode. The summary of step 6 then hands over the child works.

   In stack mode, then run `work-start.sh tops`. Each output line is a top branch of the stack above
   the current branch. If it prints anything, ask the user whether to stack on the current branch or
   on a top branch, and on which one if there are several. Then end the turn and continue after they
   answer.

4. Slug text, always in English. Translate it if the source is in another language, but keep code
   identifiers and product names as they are. The script also uses it for the session name.
   - A PR from step 1: the slug text is the PR title, in English.
   - Real ticket id: read only the ticket title, with the tracker tool from the project
     instructions. The slug text is the title, in English. If you have no tool that can read the
     tracker, use the placeholder rule below.
   - Placeholder id or no ticket id: 3 to 6 English words that describe what the message asks for.
     Do not read the tracker. In existing mode without a PR, there is no slug text.
   - If the tracker read fails or the ticket does not exist, stop and report it. Do not run the
     script.
5. New, split, and existing mode:
   - Base, new and split mode only: `--from <remote ref>`, or "from <remote ref>" in the text, for
     example "from `origin/release-1.2`". Use the ref exactly as the user wrote it. If the user
     gives a local branch as the base, tell them to run `/work` in that branch's worktree, and stop.
   - Model and effort: `--model` and `--effort`, or words in the text, for example "opus high" gives
     `--model opus --effort high`. The user may specify only one of them.
   - Effort: if the user did not specify it, pick it for each work based on the task text and, in
     new mode, the ticket title. Start at `medium`, and use a different level only if the task
     clearly matches it. If unsure, use the lower level.
     - `low`, less common: a trivial change. The task says what to change and where, for example a
       typo, a text change, or a version bump.
     - `medium`, the default for most changes: features and bug fixes where the answer is in the
       area the task refers to. Reading library docs, searching the code base, or making a small
       design choice is still `medium`.
     - `high`, less common: a harder change. The answer is outside that area, for example in other
       repos or in many modules, or the task has several separate unknowns.
     - `xhigh`, rare: a very hard change with unknowns, where no test can show that an answer is
       correct, so the agent has to compare possible answers. Examples:
       - a bug that cannot be reproduced
       - a performance or concurrency problem with many possible causes
       - an architecture choice across modules that the task does not settle

       Investigation alone, or a design choice in one module, is `high` at most.

     - Never `max`, unless the user asks for it.
   - If the user gave no model, do not add `--model`.
   - In a `nono` sandbox (`printenv NONO_CAP_FILE` prints a path), `--effort` is the only agent
     flag. Do not add `--model`. If the user specified a model, tell them to set it in the new
     agent.
6. Stack mode:
   - Do not pass a base or agent flags. If the user specified a model or an effort, tell them to set
     it in the agent after the session is cleared.
   - Handoff: always write a summary of this session for the new agent. If the multiplexer provides
     the session ID, the script adds it. Rex does not, so there the handoff contains only the
     summary. If this session has the PR URL of the current branch, add `--pr <URL>`. Otherwise, the
     script looks it up. Include in the summary:
     - the status of the current branch: done, pushed, or what is still pending
     - decisions, with their reasons
     - facts that this session found and the next work needs
     - the related spec and plan files that are important, and why
     - the open child works, if step 3 found any: their ids and titles, the path of the shared spec,
       and the parts of the split that have not started. Say that the new session now coordinates
       them, and that it writes to them with `kamaji message <id>`, because
       `kamaji message children` does not reach them.
   - If the user selected a top branch in step 3, add `--onto <branch>`.

   Split mode: add `--split` or `--child`, but not `--pr`. The handoff has a summary, as in
   stack mode, but with only what the new work needs:
   - the issue: for example the test name, the failure text, a CI job URL
   - what this session found out about the cause, and what is still unknown
   - the files and the commands that are important
   - the path of the shared spec, if this work is a part of a larger one that has a spec. Tell the
     new agent to read this spec first. With `--child`, the script also tells it that it is a child
     of this work.

7. Run the script. Pass the prompt on stdin in a quoted heredoc. The prompt contains only the task
   of that work:
   - The user's task text for this work, verbatim. Do not summarize or fix it.
   - If the message has no task text for this work, write a short prompt from the message and this
     session: the item of the work and what the user wants done with it.
   - If the first line starts with a `/skill` prefix, keep it first.
   - Do not add a `classify` line. The script adds it if the config has kinds.
   - Leave out the flags and the launch instructions, for example "split", "opus high", "from
     `origin/release-1.2`", or "in parallel". If there are several works, leave out the items of the
     others.

   Put the slug text and the branch name in single quotes, and replace each `'` in the slug text
   with a space. Do not use double quotes, because a ticket title can contain `` ` `` or `$`, which
   the shell would expand.

   New mode:

   ```sh
   <skill folder>/work-start.sh ABC-123 'Implement foo' -- --effort low <<'PROMPT'
   <the prompt>
   PROMPT
   ```

   If the user named a base, add `--base <ref>` before `--`. In new, split, and stack mode, if step
   2 found a placeholder id, add `--placeholder <id>` before `--`. If the placeholder id is the
   ticket id, it is also the first argument. The script makes the branch name from the ticket id and
   the slug text, with the branch format:

   ```sh
   <skill folder>/work-start.sh ABC-0 'Fix flaky test' --placeholder ABC-0 -- --effort low <<'PROMPT'
   <the prompt>
   PROMPT
   ```

   If step 4 read the ticket title from the tracker, add `--ticket-title '<title>'` before `--`,
   using the title from the tracker with each `'` replaced by a space. Do not add `--ticket-title`
   for a PR title, a placeholder id, or your own wording.

   If there is no ticket id, the slug text is the first argument. Split mode: the new mode command
   with `--split` or `--child` before `--`, and the summary on fd 3 as in stack mode. Stack
   mode: the same command with the ticket id, the slug text, and the options from step 6, and no
   `--base` and no `--` part. Pass the summary on fd 3 in a second quoted heredoc:

   ```sh
   <skill folder>/work-start.sh ABC-123 'Implement foo' \
     --placeholder ABC-0 <<'PROMPT' 3<<'SUMMARY'
   <the prompt>
   PROMPT
   <the summary>
   SUMMARY
   ```

   Stack mode in a `nono` sandbox: first run `printenv NONO_CAP_FILE`. If it prints a path, run the
   script as a background task. Then read the output file of the task once. If the file is empty,
   read it again. JSON output means exit `0`. A line that starts with `work-start:` is an error:
   exit `4` if it contains `agent not ready`, otherwise exit `1`.

   Existing mode: if the slug text is a PR title or a ticket title, add it. Then add
   `--branch <name>`. Do not add `--base`. The script determines the worktree role from the PR
   author:

   ```sh
   <skill folder>/work-start.sh ABC-123 'Implement foo' --branch 'ABC-123/foo' \
     -- --effort low <<'PROMPT'
   <the prompt>
   PROMPT
   ```

8. Report the result of each work, then end the turn without further tool calls. The user fixes any
   errors, except for the stale branch case below. If step 2 said to add its config line, include
   it.
   - Exit `1`, existing mode, the stderr has `diverged`, and this turn loaded a skill for a bot PR:
     the local branch may be from an older PR with the same branch name. Follow "Stale branch" in
     `<kamaji>/references/hub.md`, but instead of answering with `--reset-local`, run this script
     again with `--reset-local` after `--branch <name>`, and report its result. If "Stale branch"
     says to ask the user, report the error and what you found.
   - Exit `0`, new, split, or existing mode: one line from the JSON:
     `<branch> - <worktree> - <model or "default model"> - <effort> (<picked or given>)`.
   - Exit `0`, stack mode: "`<branch>` on `<base>`. This session clears after this turn and starts
     the new prompt. Do not type in this pane until the prompt shows."
   - Exit `1` or `5`: the stderr text, verbatim. Exit `5` means that, in existing mode, the branch
     is already open in a workspace. Report the error to the user, but do not try to fix it. Leave
     the repo and the worktree as they are. The user fixes the cause, then runs `/work` again.
   - Exit `1` and the stderr text ends with `(branch <branch> stays)`, stack mode: also tell the
     user that the branch in the message still exists, so running `/work` again needs a new branch
     name.
   - Exit `1` and the stderr text ends with `(branch <branch> stays)`, new, split, or existing mode:
     also tell the user that `/work` with the same ticket and slug text, or the same branch,
     continues this start in the same branch and workspace. In a `nono` sandbox, `/work`
     cannot continue a start. There, tell the user to use a new branch name, or in existing mode to
     close the workspace, before they run `/work` again.
   - Exit `4`: the stderr text contains the pane id. Run
     `<kamaji>/bin/mux.sh pane-read <pane-id> 40` and report what blocks the agent. The prompt was
     not sent. Tell the user to unblock the agent, then send the message in that pane, or run
     `/work` again with the same ticket and slug text, or the same branch, to send it.

If the new prompt does not appear in stack mode, kamaji sends a notification with the error and the
path of the prompt file. The error is also in `kamaji.log` in the state folder, by default
`~/.local/state/kamaji`. The user can clear the session and send the message by hand.
