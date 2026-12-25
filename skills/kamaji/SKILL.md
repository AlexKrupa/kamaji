---
name: kamaji
description: >-
  Gives the first commands and the doc map for kamaji, the daemon that watches git and GitLab and
  wakes agent sessions. Use it whenever the user asks about kamaji itself: a missed or late
  wake-up, a watch that stopped or did not start, the daemon state or a restart, the event log, the
  band or the sidebar, or a config value. Also use it for a "kamaji error:" text. The hub and
  work flows do not need it: they get the kamaji context from their own skills.
---

# kamaji

`kamaji root` prints the kamaji folder. The paths below are relative to it.

## First commands

- `kamaji --help`: the commands and their flags
- `kamaji root`: the kamaji folder
- `kamaji status`: the daemon, the last forge round of each repo, and the watches
- `kamaji watches --session <id>`: the watches of one session
- `kamaji debug state`: all state as JSON, also the parts in memory only
- `kamaji config get <key>`: one value of the merged config of the current repo

## Where to read

Read only the section of `README.md` for the question. The README has more than 700 lines, and one
section answers most questions.

| Section                       | Answers                                                                |
| ----------------------------- | ---------------------------------------------------------------------- |
| "Config"                      | The config files, the keys, and their defaults                         |
| "Start and end of watches"    | Why a watch started, ended, or did not start                           |
| "One watch"                   | How `watch` and `wait` deliver the events of a session                 |
| "State files"                 | The files of each watch and session, the event log, and the daemon log |
| "Single instance and restart" | The daemon lock, and the restart after a new build                     |
| "Claude Code plugin"          | The hooks that run `kamaji wait`, and the watch band                   |

`GLOSSARY.md` has the terms. The watch rules are in `references/common.md` and the role files in
`references/`. During a watch, the `watch-started` event gives them.

To change the kamaji source, read `README.md` and `REQUIREMENTS.md` first. Then run `build.sh`.
