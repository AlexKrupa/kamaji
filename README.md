# kamaji

kamaji is a macOS daemon that watches your git repos and their pull requests, and wakes your Claude
Code sessions when something happens: a comment, a failed pipeline, an approval, a conflict.
In a hub session, it also starts agents, for example for a review request or a failed trunk job.

```mermaid
flowchart LR
  daemon["kamaji daemon"] -->|"reads"| forge[("Forge")]
  daemon -->|"reads"| repos[("Repos and worktrees")]
  daemon -->|"wakes"| sessions["Claude Code sessions"]
  daemon -->|"starts"| agents["Agents in herdr or Rex"]
  daemon -->|"notifies"| you["You"]
```

## Install

You need cargo, bash 5, jq, git, git-spice, herdr or Rex, and the CLI of your forge. `~/.local/bin`
must be on `PATH`.

| Forge  | CLI    | Status    |
| ------ | ------ | --------- |
| GitLab | `glab` | Supported |
| GitHub |        | Planned   |

```sh
git clone https://github.com/AlexKrupa/kamaji.git
cd kamaji
./build.sh                                   # Installs ~/.local/bin/kamaji
integrations/claude-code/install.sh          # Installs the skills and the Claude Code plugin
herdr plugin link "$PWD/integrations/herdr"  # Only with herdr
```

Keep the clone: the program uses its scripts and skills. If you move it, do all the steps again.

To update, run `git pull`, `./build.sh`, and `integrations/claude-code/install.sh`. A running daemon
restarts with the new program.

## Configure

With no config, kamaji watches your PRs and wakes your sessions, but starts no agents. To start
them, set a skill for each route in `~/.config/kamaji/config.toml`:

```toml
[routes.review]           # A person requests your review
skill = "my-review"
args = "{url}"

[routes.bump]             # A bot opens a dependency PR
skill = "my-bump"
args = "{url}"

[routes.debug]            # A trunk job fails
prompt = "Find why the pipeline {url} fails. Triage: {note}"

[ticket]
placeholder = "ABC-0"     # The ticket id of work with no ticket. The debug agent needs it.
```

[docs/config.md](docs/config.md) has all keys and the permissions of the forge token.

## Use

In Claude Code:

- `/work <ticket, branch, or PR>` starts work in its own worktree with its own agent.
- `/hub` in the main worktree shows the forge events of the repo and starts agents. `/hub manual`
  starts none.
- Say "stop watch" or "watch" to stop or start the watch of a session.

In a shell:

```sh
kamaji status            # The daemon, the last check of each repo, and the watches
kamaji rows              # What the watch of this worktree shows
kamaji config get <key>  # One config value
kamaji --help            # All commands
```

## Integrations

- [Claude Code](integrations/claude-code/README.md): wakes sessions and draws the watch above the
  prompt.
- [herdr](integrations/herdr/README.md): notifications, and the state of each workspace in the
  sidebar.
- [Rex](integrations/rex/README.md): notifications.

## Docs

- [Config](docs/config.md): keys, routes, kinds and phases, forge token
- [Watches](docs/watches.md): why a watch started, stopped, or did not start, and what the hub does
- [Architecture](docs/architecture.md): the daemon, its rounds, and its state files
- [Development](docs/development.md): build, tests, exit codes
- [Glossary](GLOSSARY.md) and [requirements](REQUIREMENTS.md)
- [Sample](sample/README.md): a test daemon with a fake forge
