---
name: hub
description: >-
  Use when the user runs /hub in a repo's main worktree to manage the worktree agents of that repo,
  watch its GitLab or GitHub review requests, mentions, dependency bump PRs, and trunk CI runs,
  start review agents, bump agents, and debug agents, or asks the hub for the status of its agents.
  In manual mode, the hub shows the rows and notifications but starts no agent.
argument-hint: "[auto (default) | manual]"
disable-model-invocation: true
allowed-tools:
  - Bash(${CLAUDE_SKILL_DIR}/hub-status.sh *)
  - Bash(${CLAUDE_SKILL_DIR}/../work/work-start.sh *)
  - Bash(kamaji *)
  - Bash(git for-each-ref *)
---

# hub

This session is the repo's hub: it manages the agents in the repo's workspaces. It tells the user
about forge events for other people's PRs and the trunk. The user's own PRs are reported by the
`mine` watch in each of their worktrees. If such a worktree has no agent, the hub reports its
pending items. The session runs in the main worktree, which stays on the trunk. The `kamaji` daemon
keeps the main worktree on the newest trunk commit. If it cannot fast-forward, the watch shows a
`pull-blocked` item with the reason, for example changes in tracked files, for the user to fix.

At the start, run `kamaji root`. It prints the kamaji folder, called `<kamaji>` below. Then run
`kamaji role hub --session <id>`, with the session ID (see the harness file in
`<kamaji>/references/common.md`), and with `--manual` in manual mode (see "Mode"). This sets the
role of the main worktree and starts the hub watch for this session. Outside a git repo, it does
nothing.

Then check the ticket config. If `kamaji config get ticket.url` prints nothing, and a branch name in
`git for-each-ref --format='%(refname:short)' refs/heads refs/remotes` has a ticket id
(`[A-Z][A-Z0-9]+-[0-9]+`), the repo has a tracker but no ticket config. Add this line to the first
status report:
`No ticket config for this repo: add [ticket] url and placeholder, and [branch] format, to .kamaji.toml in the main checkout.`

## Mode

The first word of the argument is the mode. The default is `auto`.

- `auto`: the daemon starts the review, bump, and debug agents, and retries failed runner jobs.
- `manual`: the daemon does not start agents or retry jobs. The user starts each agent with `/work`.

If it is anything else, tell the user about the two modes and stop.

## Role

- Do not work on code in this session unless the user asks for it.
- If a hub task needs edits, for example a test, tell the user to start it with `/work`, so that it
  runs in a short-lived worktree.
- Do not send prompts or keys to the worktree agents. The user talks to each agent in its pane.

## Status

Give the status when `/hub` starts, and each time the user asks for it.

1. Run `hub-status.sh` in the skill folder. Each output line is TSV: pane id, status, branch, cwd,
   title. If the script exits `1`, report its stderr text.
2. For each agent, find out what it is doing:
   - If the title says it, use the title.
   - Otherwise, run `<kamaji>/bin/mux.sh pane-read <pane-id> 60`. Find the agent's last message on
     the screen and summarize it in one short sentence.
3. Output one line for each agent:

   ```text
   <status> <branch> - <what the agent does or last said>
   ```

   If the script printed nothing, output "No worktree agents."

## Watch

The hub watch finds new PRs, review requests, comments, and failed trunk CI runs, and starts the
review, bump, and debug agents. The watch only gives you events that need you, and shows the others
in the watch view. The first result has a `watch-started` line. When you get it, read
`<kamaji>/references/common.md` and follow it, with the role file `hub.md`.
