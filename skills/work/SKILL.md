---
name: work
description: >-
  Starts work in a new worktree with its own agent. Use it only in these cases: the user runs /work,
  the user accepts or picks a split into a new work that you proposed, or the user asks in their own
  words to split something into separate work, a new worktree, or a new agent. Do not use it for a
  request to fix, build, or continue something: do that in this session. Do not use it because a
  task is large or unrelated: propose the split and wait for the answer.
argument-hint: "[--here | --split] [--from <ref>] [--model <model>] [--effort <level>] [ticket | branch | pr] [/skill ...] [prompt]"
allowed-tools:
  - Bash(${CLAUDE_SKILL_DIR}/work-start.sh *)
  - Bash(kamaji root)
---

# work

Starts work on a ticket, or work with no ticket. It can start several works from one message. Each
work's agent gets its task. If the work has a ticket, the agent reads it itself.

`<kamaji>` below is the kamaji folder, the output of `kamaji root`.

Input: the skill arguments are the user's message. It has two parts:

- Launch instructions: how `/work` starts the works. Flags are exact: `--here`, `--split`,
  `--from <ref>`, `--model <model>`, and `--effort <level>`. Without a flag, infer the same
  instructions from the text, for example "split", "from `origin/release-1.2`", "opus high", or "in
  parallel".
- Task text: what each work does, for example "fix the flaky FooTest". Ticket ids, tracker URLs,
  branch names, and PR URLs are also task text: the new agent reads them.

A new agent gets only its task, never the launch instructions (step 7). If you are not sure which
part a word is, or how many works the message asks for, ask the user and end the turn. Start nothing
before the answer. Examples:

```text
/work --split /debug the flaky FooTest on main
/work --split --model opus --effort high
let's analyze the case from this conversation
/work ABC-1 ABC-2 in parallel, add the retry logic
/work --split the 3 issues above, each in its own work
```

## Calls that the user did not type

Use this section only if you called this skill yourself, with a tool call. If the user started it
with `/work`, skip this section, also when you continue after the user answers a question of a later
step.

Continue only if the user's reply accepts or picks a split that you proposed, or asks for a split, a
new worktree, or a new agent. Else, start nothing, and continue in this session. These rules apply
to such a call, also where a later section tells something else:

- Always use split mode: skip step 1, and add `--split` to the command. Never use here, new,
  existing, or stack mode. Stack mode clears this session, and only the user decides that.
- If the user wants to open an existing branch or PR, start nothing. Tell the user to type
  `/work <branch or PR>`.
- Outside a git repo, start nothing. Tell the user that a split needs a repo.
- The task text comes from your proposal and this session. Write the prompt as in step 7 for a
  message with no task text, with the paths of the related report, spec, and POC commit.
- If the proposal gives the new work a ticket id, it is the ticket id of step 2.
- The launch instructions come from the user's reply, for example "ok, opus high".
- Each accepted split is one work.

## Several works

Only the text of the message asks for several works. Examples: "in parallel" with two ticket ids, or
"the 3 issues above, each in its own work". Several ticket ids alone do not ask for it (step 2). For
each work, find its item: a ticket id, a branch, or an issue of the message or of this session. Then
do steps 1 to 7 once for each work, and report all works in step 8. In a linked worktree, a work
that gets stack mode uses split mode, because stack mode replaces this session.

## Here mode

The work runs in this session: no new worktree or agent. Use it in two cases:

- The message has `--here`, or its launch instructions ask for it, for example "here" or "in this
  session".
- The folder is outside a git repo: `work-start.sh mode` in the skill folder prints `here`. If the
  message asks for a split or names a branch or a PR to open, tell the user that this needs a repo,
  and stop.

Do these steps in place of the sections below:

1. The task is the task text of the message, or the item of this session that it names. If it has a
   ticket id, read the ticket.
2. Run `kamaji config get kinds`. If it prints nothing, there is no workflow: do the task and skip
   step 3. Else, read `<kamaji>/references/workflow.md` and run `classify`, then record the kind
   with `kamaji kind <kind>`. Here mode starts no new kamaji work: the kind goes to the active work
   of the worktree.
3. Start the entry phase of the kind.

If the current branch is trunk, create a branch with `git-spice branch create <name> --no-prompt`
before the first commit. `kamaji branch-name [--ticket <id>] <slug>` prints the name. With no
ticket id in the message, use the placeholder id (`kamaji config get ticket.placeholder`), if the
repo has one. Do not ask. If the user's instructions tell another rule for the repo, follow that
rule.

In a git repo, if the message gives a ticket id, save it with
`kamaji ticket '<id>' [--title '<title>']` after the branch exists, with each `'` in the title
replaced by a space. The placeholder id is no ticket.

Here mode has no model or effort setting. If the user gave one, tell the user to set it in this
session. Several works cannot run here: ask the user which one to start.

## Prerequisites

- The session runs in a herdr pane or a Rex pane.
- The current folder is in the repo: the main worktree or one of its linked worktrees.

## Modes

- `existing`: the message names a branch that exists (step 1). The work opens that branch in its own
  worktree, with a new agent, from the main worktree or a linked worktree.
- `split`: the message has `--split`, or its launch instructions ask for a split. The work starts as
  in `new` mode, also from a linked worktree. This session stays as it is and sends a handoff to the
  new agent. Use it for a different issue that this session found, for example a flaky test on
  trunk.
- Else, `work-start.sh mode` in the skill folder prints the mode:
  - `new` (main worktree): the work starts in a new worktree from trunk, with a new agent.
  - `stack` (linked worktree): the old work is done. The work starts on a new branch in this
    worktree, stacked on the current branch or on a top branch of its stack. This session clears
    after the turn and gets the new prompt with a handoff from this session.

## Steps

1. Existing branch. In split mode, skip this step: a URL or a branch name in the message is task
   text for the new work. Else, find the branch in the message:
   - A PR URL or a PR reference, `!<number>` on GitLab or `#<number>` on GitHub: run
     `kamaji pr show '<URL or number>'`. The branch is `source_branch` in the JSON, and the PR title
     is `title`. If the command fails, report its stderr and stop. On GitHub, `#<number>` can also be
     an issue. If the message calls it an issue, or the command prints `not found, or no access` for
     it, it is task text.
   - The URL of a CI run or a job, `/-/pipelines/<id>` or `/-/jobs/<id>` on GitLab and
     `/actions/runs/<id>` on GitHub: run the same command. If it prints JSON, use it as for a PR. If
     it exits with `2` and `no open MR for branch '<ref>'` (`PR` on GitHub), the run has no PR, and
     the branch is `<ref>`. On another failure, report its stderr and stop.
   - A branch name, for example `feature/foo`: the branch exists if
     `git show-ref --verify refs/heads/<name>` or `git ls-remote --exit-code --heads origin <name>`
     finds it.
   - Else, there is no existing branch.
   - If the branch is the current branch (`git branch --show-current`) or the trunk
     (`git symbolic-ref --short refs/remotes/origin/HEAD` without `origin/`), there is no existing
     branch. The URL or name in the message is task text for the new work.
2. Ticket id. In the repo, run `kamaji config get ticket.placeholder`,
   `kamaji config get ticket.url`, and `kamaji config get branch.format`. The first prints the
   placeholder id, for example `ABC-0`. The second prints the URL template of a ticket, with `{id}`
   in place of the ticket id, for example `https://<site>.atlassian.net/browse/{id}`. If the repo
   has no value, each of these two prints nothing. The third prints the format of the branch names,
   for example `{ticket-id}/{slug}`.
   - A ticket id of the repo's tracker in the message, as an id or in a tracker URL, for example
     `ABC-123` or `https://<site>.atlassian.net/browse/ABC-123`. The URL template gives the tracker
     site, and a tracker URL in the message also gives the ticket and its site. With several works,
     the ticket id of a work is its item. With one work and more than one ticket id in the message,
     ask the user which id is the ticket.
   - Else, in existing mode: if the format has `{ticket-id}` and the full branch name matches it,
     the text at that place is the ticket id. It must have the form `[A-Z][A-Z0-9]+-[0-9]+`. For
     example, `{slug}-{ticket-id}` gives `ABC-123` for `login-ABC-123`. The placeholder id is no
     ticket id here.
   - Else, in the other modes: use the placeholder id.
   - Else, there is no ticket id. Do not ask the user for one.

   If `ticket.url` printed nothing, and the message has a ticket id or the name of the existing
   branch has text of the form `[A-Z][A-Z0-9]+-[0-9]+`, the repo has a tracker but no ticket config.
   Step 8 then adds this line to the report:
   `No ticket config for this repo: add [ticket] url and placeholder, and [branch] format, to .kamaji.toml in the main checkout.`

3. Mode: if the message has `--split` or asks for a split, it is split mode. If step 1 found a
   branch, it is existing mode. Else, run `work-start.sh mode` in the skill folder. Stack mode: run
   `work-start.sh tops`. Each output line is a top branch of the stack above the current branch. If
   there is output, ask the user: stack on the current branch, or on a top branch? If there is more
   than one top branch, ask which. Then end the turn and continue after the answer.
4. Slug text, always in English: translate a source in another language. Keep code identifiers and
   product names as they are. The script also makes the session name from it.
   - A PR from step 1: the slug text is the PR title, in English.
   - Real ticket id: read only the ticket title, with the tracker tool from the project
     instructions. The slug text is the title, in English. If the context has no tool that reads the
     tracker, use the placeholder rule below.
   - Placeholder id or no ticket id: 3 to 6 English words that tell what the message asks for. Do
     not read the tracker. Existing mode with no PR has no slug text.
   - If the tracker read fails or the ticket does not exist, stop and report it. Do not run the
     script.
5. New, split, and existing mode:
   - Base, new and split mode only: `--from <remote ref>`, or "from <remote ref>" in the text, for
     example "from `origin/release-1.2`". Use the ref as the user wrote it. If the user names a
     local branch as the base, tell the user to run `/work` in the worktree of that branch, and
     stop.
   - Model and effort: `--model` and `--effort`, or words in the text, for example "opus high" gives
     `--model opus --effort high`. The user can give only one of the two.
   - Effort: if the user gave none, pick it for each work from its task: the task text, and the
     ticket title in new mode. Start at `medium`. Use a different level only if the task clearly
     matches it. If unsure, use the lower level.
     - `low`, less common: a trivial change. The task names the change and its location, for example
       a typo, a text change, or a version bump.
     - `medium`, the default for most changes: features and bug fixes where the answer is in the
       area that the task points to. Library docs, a code base search, and a small design choice are
       still `medium`.
     - `high`, less common: a harder change. The answer is outside that area, for example in other
       repos or in many modules, or the task has several separate unknowns.
     - `xhigh`, rare: a very hard change with unknowns. No test shows that an answer is correct, so
       the agent must compare possible answers. Examples:
       - a bug with no reproduction
       - a performance or concurrency problem with many possible causes
       - an architecture choice across modules that the task does not settle

       Investigation alone, or a design choice in one module, is `high` at most.

     - Never `max`, unless the user asks for it.
   - If the user gave no model, do not add `--model`.
   - In a `nono` sandbox (`printenv NONO_CAP_FILE` prints a path), `--effort` is the only agent
     flag. Do not add `--model`. If the user gave a model, tell the user to set the model in the new
     agent.
6. Stack mode:
   - No base and no agent flags. If the user gave a model or an effort, tell the user to set it in
     the agent after the clear.
   - Handoff: always write a summary of this session for the new agent. When the multiplexer gives
     the session ID, the script adds it. Rex gives none, and the handoff has the summary only. If
     the PR URL of the current branch is in this session, add `--pr <URL>`. Else the script finds
     it. The summary tells:
     - the status of the current branch: done, pushed, or with pending items
     - decisions, with their reasons
     - facts that this session found and the next work needs
     - the related spec and plan files that are important, and why
   - If the user selected a top branch in step 3, add `--onto <branch>`.

   Split mode: add `--split` and no `--pr`. The handoff has a summary, as in stack mode, that tells
   only what the new work needs:
   - the issue: for example the test name, the failure text, a CI job URL
   - what this session found about the cause, and what it did not find
   - the files and the commands that are important

7. Run the script. The prompt goes on stdin in a quoted heredoc. A work's prompt has only its task:
   - The user's task text for this work, word for word. Do not summarize or fix it.
   - If the message has no task text for this work, write a short prompt from the message and this
     session: the item of the work and what the user wants done with it.
   - If a `/skill` prefix is on the first line, the prefix stays first.
   - Do not add a `classify` line. If the config has kinds, the script adds it.
   - Leave out the flags and the launch instructions, for example "split", "opus high", "from
     `origin/release-1.2`", or "in parallel". With several works, leave out the items of the other
     works.

   The slug text and the branch name go in single quotes, with each `'` in the slug text replaced by
   a space. A ticket title can contain `` ` `` or `$`, and the shell runs these in double quotes.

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
   with the title as the tracker gives it and each `'` replaced by a space. A PR title, a
   placeholder id, or words of your own give no `--ticket-title`.

   With no ticket id, leave out the ticket id: the slug text is the first argument. Split mode: the
   new mode command with `--split` before `--`, and the summary on fd 3 as in stack mode. Stack
   mode: the same command with the ticket id, the slug text, and the options from step 6, and no
   `--base` and no `--` part. The summary goes on fd 3 in a second quoted heredoc:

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
   read it again. JSON is exit `0`. A line that starts with `work-start:` is an error. If the line
   has `agent not ready`, it is exit `4`. Else, it is exit `1`.

   Existing mode: if the slug text is a PR title or a ticket title, add it. Then add
   `--branch <name>`. Do not add `--base`. The script gets the worktree role from the PR author:

   ```sh
   <skill folder>/work-start.sh ABC-123 'Implement foo' --branch 'ABC-123/foo' \
     -- --effort low <<'PROMPT'
   <the prompt>
   PROMPT
   ```

8. Report the result of each work, then end the turn. The user fixes each error: the turn has no
   more tool calls after the report. The stale branch below is the only exception. If step 2 asks
   for its config line, add it.
   - Exit `1`, existing mode, the stderr has `diverged`, and this turn loaded a skill for a bot PR:
     the local branch can be from an older PR with the same branch name. Follow "Stale branch" of
     `<kamaji>/references/hub.md`. In place of the answer with `--reset-local`, run the script again
     with `--reset-local` after `--branch <name>`, and report its result. If the rule asks the user,
     report the error and what you found.
   - Exit `0`, new, split, or existing mode: one line from the JSON:
     `<branch> - <worktree> - <model or "default model"> - <effort> (<picked or given>)`.
   - Exit `0`, stack mode: "`<branch>` on `<base>`. This session clears after this turn and starts
     the new prompt. Do not type in this pane until the prompt shows."
   - Exit `1` or `5`: the stderr text, word for word. Exit `5` is existing mode with a branch that
     is open in a workspace. The error is a report for the user, not a task. The repo and the
     worktree stay as they are: the user fixes the cause, then runs `/work` again.
   - Exit `1` and the stderr text ends with `(branch <branch> stays)`, new, split, or stack mode:
     also tell the user that `/work` again needs a new branch name. The branch in the message stays.
     If the message names `agent-start` or `agent-submit`, its workspace stays too. The user can
     continue there or remove them.
   - Exit `1` and the stderr text ends with `(branch <branch> stays)`, existing mode: also tell the
     user that the workspace stays. The user can continue there, or close it and run `/work` again.
   - Exit `4`: the stderr text names the pane id. Run `<kamaji>/bin/mux.sh pane-read <pane-id> 40`
     and report what blocks the agent. The prompt was not sent. Tell the user to send the message in
     that pane after the block is gone.

If the new prompt does not show in stack mode, kamaji sends a notification with the error and the
file of the prompt, and its log has the error (`~/.local/state/kamaji/kamaji.log`). The user can
clear the session, then send the message by hand.
