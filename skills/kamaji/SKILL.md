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
- `kamaji status`: the daemon, the last forge round of each repo, the next time of each
  scheduled route, and the watches
- `kamaji watches --session <id>`: the watches of one session
- `kamaji rows`: what the watch of the current worktree shows. If the key of the watch ends with
  `-review-<number>`, add `--review --pr <number>`.
- `kamaji works`: the open works of the current repo and their ended children
- `kamaji debug state`: all state as JSON, including what is only in memory
- `kamaji context`: the kinds of the current repo, how code ends there, and the current work, as the
  agent gets them
- `kamaji config get <key>`: one value of the merged config of the current repo

The daemon log is `kamaji.log` in the state folder, by default `~/.local/state/kamaji`.
`XDG_STATE_HOME` or the git config key `kamaji.stateHome` of the repo replaces `~/.local/state`.

## Where to start

- A watch did not start: run `kamaji status`, then go through the causes in "Why did my watch not
  start?" in `docs/watches.md`.
- A watch is gone: run `kamaji status`, then read "End" in `docs/watches.md`. The daemon log has a
  `watch removed` line with the reason, or an `unwatched` line after "stop watch".
- A wake-up is late or missing: run `kamaji status` and `kamaji rows`, then read "Delivery" in
  `docs/watches.md` and the daemon log. For a GitHub repo, also read "GitHub" in `docs/watches.md`.
- A message or the end of another work did not arrive: run `kamaji works` to see if the work ended.
  In `kamaji debug state`, the `lines` of a worktree are those that still wait for its agent. The
  delivery rules are in W32 of `REQUIREMENTS.md`.
- A "kamaji error:" text: the text has the cause, and the daemon log has the errors before it. Do
  not start the watch again, unless the text tells you to run `kamaji watch` again.

## Where to read

Read only the file that answers the question.

| File                                 | Answers                                                                                                       |
| ------------------------------------ | ------------------------------------------------------------------------------------------------------------- |
| `docs/config.md`                     | The config files, the keys and their defaults, the forge token                                                |
| `docs/watches.md`                    | Why a watch started, ended, or did not start, and what the hub does itself                                    |
| `references/works.md`                | The messages, ends, and conflicts between works, and their commands                                           |
| `docs/architecture.md`               | The rounds, the state files, the logs, and the restart of the daemon                                          |
| `docs/development.md`                | The build, the tests, the exit codes, and a change of the state format                                        |
| `integrations/claude-code/README.md` | The hooks that run `kamaji wait`, the prompts of `submit-after-turn`, the band, and the install of the plugin |
| `integrations/herdr/README.md`       | The sidebar and the notifications of herdr                                                                    |
| `integrations/rex/README.md`         | The notifications of Rex                                                                                      |

Terms are defined in `GLOSSARY.md`. The watch rules are in `references/common.md` and in the role
files in `references/`. During a watch, the `watch-started` event points to them.

To change the kamaji source, read `docs/development.md` and `REQUIREMENTS.md` first. Then run
`build.sh`.
