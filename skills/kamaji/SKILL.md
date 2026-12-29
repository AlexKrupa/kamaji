---
name: kamaji
description: >-
  Lists the basic commands and the docs for kamaji, the daemon that watches git and the forge and
  wakes agent sessions. Use it whenever the user asks about kamaji itself: a missed or late wake-up,
  a watch that stopped or did not start, a missed message or end of another work, the daemon state
  or a restart, the event log, the band or the sidebar, or a config value. Also use it for a "kamaji
  error:" text. The hub and work flows do not need it, because their own skills cover kamaji.
---

# kamaji

`kamaji root` prints the kamaji folder. The paths below are relative to it.

## First commands

- `kamaji --help`: the commands and their flags
- `kamaji root`: the kamaji folder
- `kamaji status`: the daemon, the last forge round of each repo, and the watches
- `kamaji watches --session <id>`: the watches of one session
- `kamaji rows`: what the watch of the current worktree shows
- `kamaji works`: the open works of the current repo and their ended children
- `kamaji debug state`: all state as JSON, including what is only in memory
- `kamaji config get <key>`: one value of the merged config of the current repo

The daemon log is `~/.local/state/kamaji/kamaji.log`.

## Where to start

- A watch did not start or is gone: run `kamaji status`, then go through the causes in "Why did my
  watch not start?" in `docs/watches.md`.
- A wake-up is late or missing: run `kamaji status` and `kamaji rows`, then read "Delivery" in
  `docs/watches.md` and the daemon log.
- A message or the end of another work did not arrive: run `kamaji works`, then read
  `references/works.md`.
- A "kamaji error:" text: do not start the watch again, unless the text tells you to run
  `kamaji watch` again. Find the cause in the daemon log.

## Where to read

Read only the file that answers the question.

| File                                 | Answers                                                                    |
| ------------------------------------ | -------------------------------------------------------------------------- |
| `docs/config.md`                     | The config files, the keys and their defaults, the forge token             |
| `docs/watches.md`                    | Why a watch started, ended, or did not start, and what the hub does itself |
| `references/works.md`                | The messages, ends, and conflicts between works, and their commands        |
| `docs/architecture.md`               | The rounds, the state files, the logs, and the restart of the daemon       |
| `docs/development.md`                | The build, the tests, the exit codes, and a change of the state format     |
| `integrations/claude-code/README.md` | The hooks that run `kamaji wait`, the band, and the install of the plugin  |
| `integrations/herdr/README.md`       | The sidebar and the notifications of herdr                                 |
| `integrations/rex/README.md`         | The notifications of Rex                                                   |

Terms are defined in `GLOSSARY.md`. The watch rules are in `references/common.md` and in the role
files in `references/`. During a watch, the `watch-started` event points to them.

To change the kamaji source, read `docs/development.md` and `REQUIREMENTS.md` first. Then run
`build.sh`.
