# kamaji

kamaji is a macOS daemon that watches your git repos and their pull requests, and wakes your agent
sessions when something happens: a comment, failed CI, an approval, a conflict.
In a hub session, it also starts agents, for example for a review request or a failed trunk job.

```mermaid
flowchart LR
  forge[("Forge")] --- kamaji["kamaji"]
  repos[("Git repos")] --- kamaji
  kamaji --- harness["Harness"]
  kamaji --- mux["Multiplexer"]
  harness --- you["You"]
  mux --- you
```

## Install

You need cargo, bash 5, jq, git, git-spice, and a forge, a harness, and a multiplexer of the table
below. `~/.local/bin` must be on `PATH`.

```sh
git clone https://github.com/AlexKrupa/kamaji.git
cd kamaji
./build.sh  # Installs ~/.local/bin/kamaji
```

Then install the integrations of your harness and your multiplexer. Their READMEs have the steps.

Keep the clone: the program uses its scripts and skills. If you move it, do all the steps again.

To update, run `git pull`, `./build.sh`, and the install step of your harness. A running daemon
restarts with the new program.

## Supported tools

| Type        | Tool                                              | Use                                                  |
| ----------- | ------------------------------------------------- | ---------------------------------------------------- |
| Forge       | GitLab                                            | PRs and CI, through `glab`                           |
| Forge       | GitHub (`github.com`)                             | PRs and CI, through `gh`                             |
| Harness     | [Claude Code](integrations/claude-code/README.md) | Wakes sessions, and shows the watch above the prompt |
| Multiplexer | [herdr](integrations/herdr/README.md)             | Workspaces of agents, notifications, sidebar         |
| Multiplexer | [Rex](integrations/rex/README.md)                 | Workspaces of agents, notifications                  |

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
prompt = "Find why the CI run {url} fails. Triage: {note}"

[branch]
format = "{ticket-id}/{slug}"   # The names of new branches. Default: "{slug}"

[ticket]
placeholder = "ABC-0"           # The id in the branch name of work with no ticket
```

For all keys and the permissions of the forge token, see [Config](docs/config.md).

## Use

In an agent session:

- `/work <ticket, branch, or PR>` starts work in its own worktree with its own agent. An agent can
  also start it, but only to split a new work off after you agree. If you approve a split with
  several parts, it also starts the later parts.
- `/work --split <task>` starts an independent work and keeps the current session.
- `/work --child <task>` in a linked worktree does the same, but starts a child work: the current
  work stays open until the child ends.
- `/hub` in the main worktree shows the forge events of the repo and starts agents. `/hub manual`
  starts none.
- `/work <task>` outside a git repo, for example in a folder of dotfiles, runs in the current session.
  The sidebar and the band show its phase until the session ends.
- Say "stop watch" or "watch" to stop or start the watch of a session.

In a shell:

```sh
kamaji status            # The daemon, the last check of each repo, scheduled routes, and watches
kamaji rows              # What the watch of this worktree shows
kamaji works             # The open works of this repo, with their ids and files
kamaji message <id> <text>
                         # Write to another work, or to `parent` or `children`
kamaji after <id>        # Get a line when another work ends
kamaji done <result>     # End a work with nothing to merge, for example a report
kamaji ticket <id>       # Save the ticket of the work of this branch, also after the PR is open
kamaji config get <key>  # One config value
kamaji --help            # All commands
```

## Docs

- [Config](docs/config.md): keys, routes, kinds and phases, forge token
- [Watches](docs/watches.md): why a watch started, stopped, or did not start, and what the hub does
- [Architecture](docs/architecture.md): the daemon, its rounds, and its state files
- [Development](docs/development.md): build, tests, exit codes
- [Glossary](GLOSSARY.md) and [requirements](REQUIREMENTS.md)
- [Sample](sample/README.md): a test daemon with a fake forge
