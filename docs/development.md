# Development

Read [REQUIREMENTS.md](../REQUIREMENTS.md) for the behaviors, and use the terms of
[GLOSSARY.md](../GLOSSARY.md).

## Build

`build.sh` installs the release binary to `~/.local/bin/kamaji`, and your running daemon restarts
with it. The binary contains the path of the clone and `defaults.toml`. `KAMAJI_ROOT` overrides the
path. To try a change with no effect on your real daemon, use the [sample](../sample/README.md).

`build.sh` fails in a linked worktree, because the installed program would stop working when you
delete the worktree. Use the sample there, and run `build.sh` in the main clone after the merge. The
worktrees share one sample. To run several at the same time, set `SAMPLE_ROOT` and `SAMPLE_STATE` to
different folders in each worktree.

## Tests

| Command                                       | Runs                                          |
| --------------------------------------------- | --------------------------------------------- |
| `make check`                                  | Format, clippy, and all tests                 |
| `./test.sh <filter>`                          | The Rust tests with a matching name           |
| `bash <script>.test.sh`                       | The test of one shell script                  |
| `cd integrations/herdr && bash tests/test.sh` | The tests of the herdr plugin                 |
| `claude plugin test integrations/claude-code` | The tests of the Claude Code mod              |
| `./standalone.test.sh`                        | All shell tests, in a copy with an empty home |
| `skills/work/trigger-eval.sh`                 | When an agent calls the `work` skill itself   |
| `skills/work/works-eval.sh`                   | What agents do with lines about other works   |

The daemon tests in `tests/` start real daemons with a fake forge and real git repos. The tests of
the forge code run the real binary with a fake `glab` or `gh`. The answers in
`tests/fixtures/github/` are real, with the data of other people removed.

`standalone.test.sh` also fails if a file depends on one personal setup. Outside the tests, do not
write a path, a phase, a kind, or a skill of a setup: these come from the config. The phases `pr` and
`merge` are an exception, because kamaji tells agents how code ends (W19.36). The script has the list
of names.

`works-eval.sh` runs real agents in temporary repos, each with its own daemon. It calls a model, so
`make check` does not run it. Run it after a change to `references/works.md` or to the lines about other
works. `--instructions FILE` adds the rules of your workflow to the agents.

`trigger-eval.sh` calls a model, so `make check` does not run it. Run it after a change to the
description of the `work` skill or to its rules for calls that the user did not type. The cases are
in `skills/work/evals/trigger.json`.

## Exit codes

0 is success and 1 is an error. The header of a script has its other codes. The exceptions of the
commands, and the code that wakes an agent:

| Command                            | Codes                                                                                           |
| ---------------------------------- | ----------------------------------------------------------------------------------------------- |
| `kamaji check`                     | 4 network or rate limit, 5 permanent error                                                      |
| `kamaji pr`, `kamaji ci`           | 2 no such PR, 3 more than one open PR, 4 no forge CLI or no permission, 5 network or rate limit |
| `kamaji job retry`                 | 4 no forge CLI or no permission, 5 network error or rate limit of the retry call, 6 timeout     |
| `integrations/claude-code/wait.sh` | 2 wakes the agent                                                                               |

## Format changes

There are no migrations and no second code path for an old format.

- State files: if you change their format, increase `FORMAT_VERSION` in `src/persist.rs`. The new
  daemon then deletes the state at its start. It keeps the forge state, and the watches, the review
  links, the works of each repo, and the facts of each worktree and of each work outside git that it
  can still read. If you add a worktree field that the daemon cannot compute again, add it to `WorktreeState::from_facts`. A session with a deleted watch
  gets an error that tells it to run `kamaji watch` again.
- Socket and commands: the daemon answers an old client with an error.
