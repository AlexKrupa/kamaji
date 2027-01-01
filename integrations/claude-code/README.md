# Claude Code integration

A Claude Code plugin and the skills of kamaji. The plugin has these parts:

- Its hooks run `kamaji wait` after each turn, and wake the session when events come.
- During a turn, its mod runs `wait.sh` and gives the agent the events between two tool calls.
- The mod also draws the band above the prompt: the ticket, the phase, the PRs, and the open points.
  Outside git, it shows the work of the session.
- The mod records the Markdown files that the agent writes in an artifact folder, also with a shell command.
- The mod puts the workflow of the repo and the current work into the context of the agent, at the
  start, after `/clear`, and after a compaction. After a commit, it tells the agent the phases that
  finish the code.
- The mod runs the commands and prompts of `kamaji submit-after-turn` in the session.
- The mod tells kamaji when a dialog blocks the session, and the notifications of new events show it.

## Install

```sh
integrations/claude-code/install.sh
```

It links `skills/*/` into `~/.claude/skills/` and installs the plugin. It prints one status for each
entry. These need your attention:

- `local`: you have your own file with this name. The script does not change it.
- `STALE`: Claude Code still has an old copy of the plugin.
- `FAILED`: the `claude` command failed.

`STALE` and `FAILED` give exit code 1.

## Maintenance

- Claude Code can install a copy of this folder. The hooks run `wait.sh` and `context.sh` from the
  clone, so a change of these needs no step. After a change of another file, run `install.sh`, then
  `/reload-plugins`.
- A symlink to this folder does not work as a plugin: Claude Code does not load a hooks module from
  outside the marketplace folder.
- The hooks and the `wait.sh` of the mod run `~/.local/bin/kamaji`. For its other commands, the mod
  runs the `kamaji` on `PATH`.
- `wait.sh` wakes Claude one time for the same error text.
- The mod finds a file of a shell command by its name in the command. It does not see a name that the
  shell builds, for example with `$(date)`, or a file that a background command writes later.
- After you press Esc, Claude Code takes no text from a mod until your next prompt. The mod keeps a
  text that did not reach the agent and gives it with that prompt. If you close the session, run
  `/resume`, or reload the plugin first, the text is lost.
- After you press Esc, a text of `submit-after-turn` fails, and you get the notification
  `Prompt not submitted` with the file of the prompt.
- In a prompt that the mod submits, Claude Code does not expand `@file` mentions.
- If the mod does not load, the hooks still give the events after each turn, and kamaji types the
  texts of `submit-after-turn` into the pane.
- `start-claude` is the only way to start an agent from a nono sandbox. It runs outside the sandbox,
  so it checks its arguments.
- For the agent instructions about events, see [watch-harness.md](watch-harness.md).
- Tests: `bash <script>.test.sh`, and `claude plugin test integrations/claude-code` for the mod.
