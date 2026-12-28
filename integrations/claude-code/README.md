# Claude Code integration

A Claude Code plugin and the skills of kamaji. The plugin does two things:

- Its hooks run `kamaji wait` after each turn, and wake the session when events come.
- Its mod draws the band above the prompt: the ticket, the phase, the PRs, and the open points. It
  also records the files that the agent writes in an artifact folder.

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
- The hooks run `~/.local/bin/kamaji`. The band runs the `kamaji` on `PATH`.
- `wait.sh` wakes Claude one time for the same error text.
- `start-claude` is the only way to start an agent from a nono sandbox. It runs outside the sandbox,
  so it checks its arguments.
- For the agent instructions about events, see [watch-harness.md](watch-harness.md).
- Tests: `bash <script>.test.sh`, and `claude plugin test integrations/claude-code` for the band.
