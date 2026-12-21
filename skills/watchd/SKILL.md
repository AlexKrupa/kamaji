---
name: watchd
description: >-
  Use for a direct question about watchd: the daemon state, a watch of a session, the event log, a
  missed or late wake-up, a config value, or a restart of the daemon. The hub and work flows do not
  need it: they get the watchd context from their own skills and the watch-started event.
---

# watchd

The watchd folder is `~/.config/agents/watchd/`. The paths below are relative to it.

## First commands

- `watchd --help`: the commands and their flags
- `watchd status`: the daemon, the last forge round of each repo, and the watches
- `watchd watches --session <id>`: the watches of one session
- `watchd debug state`: all state as JSON, also the parts in memory only
- `watchd config get <key>`: one value of the merged config of the current repo

## Where to read

Read only the section of `README.md` for the question:

| Section | Answers |
| --- | --- |
| "Config" | The config files, the keys, and their defaults |
| "Start and end of watches" | Why a watch started, ended, or did not start |
| "One watch" | How `watch` and `wait` deliver the events of a session |
| "State files" | The files of each watch and session, the event log, and the daemon log |
| "Single instance and restart" | The daemon lock, and the restart after a new build |
| "Claude Code plugin" | The hooks that run `watchd wait`, and the watch band |

`GLOSSARY.md` has the terms. The watch rules are in `references/common.md` and the role files in
`references/`. During a watch, the `watch-started` event gives them.

To change the watchd source, read `README.md` and `REQUIREMENTS.md` first. Then run `build.sh`.
