---
name: hub
description: >-
  Use when the user runs /hub in a repo's main worktree to manage the worktree agents of that repo,
  watch its GitLab review requests, mentions, dependency bump PRs, and trunk pipelines, start review
  agents, bump agents, and debug agents, or asks the hub for the status of its agents. In manual
  mode, the hub shows the rows and notifications but starts no agent.
argument-hint: "[auto (default) | manual]"
disable-model-invocation: true
allowed-tools:
  - Bash(${CLAUDE_SKILL_DIR}/hub-status.sh *)
  - Bash(${CLAUDE_SKILL_DIR}/../work/work-start.sh *)
  - Bash(watchd *)
  - Bash(git for-each-ref *)
  - Bash(*/bin/mux.sh pane-read *)
---

# hub

This session is the repo's hub: it manages the agents in the repo's workspaces. It tells the user
about GitLab events for other people's PRs and the trunk. The `mine` watch of each own worktree
reports the user's own PRs. The hub reports the pending items of own worktrees with no agent. The
session runs in the main worktree, which stays on the trunk. The daemon `watchd` keeps the main
worktree on the newest commit of the trunk. If it cannot fast-forward it, the watch gives a
`pull-blocked` item with the reason, for example changes in tracked files. The user fixes the cause.

At the start, run `watchd root`. It prints the watchd folder, `<watchd>` below. Then run
`watchd role hub --session <id>`, with the session ID that the harness file of
`<watchd>/references/common.md` tells, and with `--manual` in manual mode (see "Mode"). It sets the
role of the main worktree and starts the hub watch of this session. Outside a git repo, it does
nothing.

Then check the ticket config. If `watchd config get ticket.url` prints nothing, and a branch name in
`git for-each-ref --format='%(refname:short)' refs/heads refs/remotes` has a ticket id
(`[A-Z][A-Z0-9]+-[0-9]+`), the repo has a tracker but no ticket config. Add this line to the first
status report:
`No ticket config for this repo: add [ticket] url and placeholder to .watchd.toml in the main checkout.`

## Mode

The first word of the argument is the mode. With no argument, the mode is `auto`.

- `auto`: the daemon starts the review, bump, and debug agents, and retries failed runner jobs.
- `manual`: the daemon starts no agent and retries no job. The user starts each agent with `/work`.

For any other word, tell the user the two modes and stop.

## Role

- Do no code work in this session, unless the user asks for it.
- If a hub task needs edits, for example a test, tell the user to start it with `/work` and the
  placeholder id (`watchd config get ticket.placeholder`). The work then happens in a short-lived
  worktree.
- Do not send prompts or keys to the worktree agents. The user talks to each agent in its pane.

## Status

Give the status when `/hub` starts, and each time the user asks for it.

1. Run `hub-status.sh` in the skill folder. Each output line is TSV: pane id, status, branch, cwd,
   title. If the script exits `1`, report its stderr text.
2. For each agent, find what it does:
   - If the title tells it, use the title.
   - Else, run `<watchd>/bin/mux.sh pane-read <pane-id> 60`. Find the agent's last message on the
     screen and use one short sentence from it.
3. Output one line for each agent:

   ```text
   <status> <branch> - <what the agent does or last said>
   ```

   If the script gave no lines, output "No worktree agents."

## Watch

The hub watch finds new PRs, review requests, comments, and failed trunk pipelines, and starts the
review, bump, and debug agents. The watch gives only the events that need the agent. The view of the
watch shows the others. Its first result has a `watch-started` line. Then read
`<watchd>/references/common.md` and follow it, with the role file `hub.md`.
