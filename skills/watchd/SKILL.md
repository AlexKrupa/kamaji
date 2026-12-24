---
name: watchd
description: >-
  Gives the first commands and the doc map for watchd, the daemon that watches git and GitLab and
  wakes agent sessions. Use it whenever the user asks about watchd itself: a missed or late
  wake-up, a watch that stopped or did not start, the daemon state or a restart, the event log, the
  band or the sidebar, or a config value. Also use it for a "watchd error:" text. The hub and
  work flows do not need it: they get the watchd context from their own skills.
---

# watchd

`watchd root` prints the watchd folder. The paths below are relative to it.

## First commands

- `watchd --help`: the commands and their flags
- `watchd root`: the watchd folder
- `watchd status`: the daemon, the last forge round of each repo, and the watches
- `watchd watches --session <id>`: the watches of one session
- `watchd debug state`: all state as JSON, also the parts in memory only
- `watchd config get <key>`: one value of the merged config of the current repo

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
| "Claude Code plugin"          | The hooks that run `watchd wait`, and the watch band                   |

`GLOSSARY.md` has the terms. The watch rules are in `references/common.md` and the role files in
`references/`. During a watch, the `watch-started` event gives them.

To change the watchd source, read `README.md` and `REQUIREMENTS.md` first. Then run `build.sh`.
