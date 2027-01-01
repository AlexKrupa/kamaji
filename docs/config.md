# Config

kamaji merges three layers. A later layer replaces single keys of an earlier one:

1. The built-in defaults: [defaults.toml](../defaults.toml)
2. The user file: `~/.config/kamaji/config.toml`
3. The project file: `.kamaji.toml` in the main checkout of the repo. Keep it out of git. A bare
   repo has none.

A custom route is the exception: the project file replaces the whole route.

`kamaji config get <key> [--repo PATH]` prints one merged value, for example
`kamaji config get routes.review.skill`. The daemon uses a changed file with no restart. If a file
has an error, the daemon writes it to its log and keeps the last valid config.

## Example

```toml
[routes.review]
skill = "my-review"
args = "{url}"

[routes.debug]
prompt = "Find why the trunk CI run {url} fails. Triage: {note}"

[routes.flaky]
skill = "fix-flaky"
args = "{url}"
match = { label = "flaky" }

[branch]
format = "{ticket-id}/{slug}"

[ticket]
url = "https://acme.atlassian.net/browse/{id}"
placeholder = "ABC-0"

[workflow]
instructions = "~/my-workflow/rules.md"
theirs = ["review"]

[kinds]
change = ["design", "implement", "review"]
problem = ["diagnose", "implement", "review"]

[phases.design]
skill = "my-design"
approval = true
folder = "specs"
keep_after_end = true

[phases.diagnose]
approval = true

[phases.implement]
starts_on = "commit"

[phases.review]
skill = "my-review"
folder = "reviews"
newest_only = true
pr_file = "*-pr-{number}-*.md"

[artifacts.ticket-draft]
folder = "tickets"
```

## General keys

| Key                  | Default                      | Effect                                                                                                      |
| -------------------- | ---------------------------- | ----------------------------------------------------------------------------------------------------------- |
| `artifacts.root`     | `~/.ai/{repo}`               | The folder of specs, reviews, and other files. `kamaji repo-name` prints `{repo}`.                          |
| `bots.authors`       | `["renovate", "dependabot"]` | A PR is a bot PR if its author name contains one of these texts, in any case.                               |
| `branch.format`      | `{slug}`                     | The name of a new branch (see [Branch names](#branch-names))                                                |
| `ticket.url`         | none                         | The link of a ticket. Variable: `{id}`.                                                                     |
| `ticket.placeholder` | none                         | The id in a new branch name of work with no ticket. It is never a ticket.                                   |
| `roles.mine.skill`   | none                         | The skill that fixes, restacks, and pushes your PRs. With none, the agent makes a normal commit and pushes. |
| `skills.<name>`      | `<name>`                     | The skill that runs in place of the skill of a phase, for example a wrapper.                                |

### Branch names

`branch.format` has the variable `{slug}` exactly one time, and `{ticket-id}` at most one time.

| Format               | New branch for `ABC-123` | New branch with no ticket id |
| -------------------- | ------------------------ | ---------------------------- |
| `{slug}`             | `add-login`              | `add-login`                  |
| `{ticket-id}/{slug}` | `ABC-123/add-login`      | `add-login`                  |
| `{slug}-{ticket-id}` | `add-login-ABC-123`      | `add-login`                  |

- With `{ticket-id}`, kamaji also finds the ticket of a branch in its name. The full name must match
  the format, and the id must look like `ABC-123`. Save an id of another form, for example `123`,
  with `kamaji ticket`.
- With `{ticket-id}`, `/work` with no ticket uses `ticket.placeholder` as the id, for example
  `ABC-0/add-login`. An agent of a route that starts on a new branch needs a placeholder.
- `kamaji branch-name [--ticket <id>] <slug>` prints the name of a new branch.

### Ticket of a work

`kamaji ticket <id> [--title <title>]` saves the ticket of the work of the checked-out branch, at
any time: also for a branch with no id in its name, and after the PR is open. A new id replaces the
old one. The saved ticket comes before an id in a branch name. `kamaji ticket` prints the id.
`/work` saves the ticket of a new work.

## Routes

A route is a rule of the hub: an event or a schedule, and the agent that it starts.

| Route    | Starts when                                | Role     | Branch    |
| -------- | ------------------------------------------ | -------- | --------- |
| `review` | A person requests your review              | `theirs` | The PR    |
| `bump`   | A bot opens a PR or requests your review   | `bot`    | The PR    |
| `debug`  | A trunk job fails, not because of a runner | `mine`   | A new one |
| Other    | Its `match` applies                        | `mine`   | A new one |

A built-in route with no `skill` and no `prompt` is off.

| Key      | Default                        | Effect                                                                                                      |
| -------- | ------------------------------ | ----------------------------------------------------------------------------------------------------------- |
| `skill`  | none                           | The skill that the agent runs                                                                               |
| `args`   | empty                          | The arguments of the skill                                                                                  |
| `prompt` | none                           | The first prompt of the agent, in place of `skill` and `args`                                               |
| `role`   | see above                      | `mine` or `bot`. A custom route with `bot` and a PR starts on the PR branch. Not allowed on `review`.       |
| `ask`    | only for `debug`               | A question for the hub agent before the start (see [Asks](watches.md#asks)). `review` and `bump` ignore it. |
| `notify` | `true` for `review` and `bump` | Shows "agent started" in place of the notification of the event                                             |
| `match`  | none                           | The event or the schedule of a custom route. Not allowed on a built-in route.                               |

Variables of `args` and `prompt`: `{url}`, `{number}`, `{title}`, `{branch}`, and `{note}`, the note
of the answer to an ask. For a trunk job, `{url}` is the CI run, `{branch}` is the trunk, and
`{number}` and `{title}` are empty. A route with a `cron` match can use only `{note}`.

### Match

Use exactly one form:

| Form                                               | Matches                                                                           |
| -------------------------------------------------- | --------------------------------------------------------------------------------- |
| `{ label = "flaky" }`                              | An open PR gets the label                                                         |
| `{ comment = "^/fix", author = "anna" }`           | A regex in a comment. `author` is optional and exact.                             |
| `{ trunk-job = "detekt*" }`                        | A failed trunk job. All failed jobs must match, else the `debug` route gets them. |
| `{ branch = "renovate/major-*", author = "ren*" }` | A new PR of another person. One of the two is enough.                             |
| `{ cron = "0 9 * * 1" }`                           | A time, with no event (see [Scheduled routes](#scheduled-routes))                 |

- In a glob, `*` matches any text, also `/`. Case counts.
- Custom routes come before the built-in ones. If two match, the first name in the alphabet wins.
- A route starts one time for each PR. A new route starts nothing for labels and PRs that the hub
  already knows.
- A `branch` or `author` route takes the whole PR: no `review` or `bump` agent starts for it.
- With no `author`, each person who can comment can start the agent. A branch name also does not
  prove who opened the PR.
- The hub sees comments only on watched PRs and on PRs that you commented on in the last 14 days.

### Scheduled routes

A route with a `cron` match starts its agent at the times of a cron expression, on a new branch from
the trunk. This route starts each Monday at 9:00:

```toml
[routes.weekly-report]
skill = "my-report"
match = { cron = "0 9 * * 1" }
```

- The expression has 5 fields: minute, hour, day of the month, month, and day of the week. A name such
  as `@weekly` also works. The times are in local time.
- The agent starts only while a hub runs in `auto` mode and the remote answers. A repo with no remote
  does not wait for one.
- If times pass without this, also during a sleep of the computer, the route starts one time as soon
  as both are true.
- If an agent of the route is still open at the next time, no second agent starts, and a row shows
  this. With an `ask`, the hub agent gets the question.
- An agent whose work ended, for example with `kamaji done`, does not count as open.
- `kamaji status` shows the next time of each scheduled route, or `due`.
- A new route, or a route with a new expression, does not start for earlier times.
- A route in the user file starts an agent in each repo that has a hub in `auto` mode. To run it in
  one repo, put it in the `.kamaji.toml` of that repo.

## Kinds and phases

A kind is a type of work with its phases in order. kamaji shows the current phase and tells the
agent the kinds of the repo, the current work, and the next phases. It does not enforce them. With no
kinds, it shows only its own phases: `watching`, `stopped`, and `done`.

A work is `done` when its PRs ended or its branches are merged into the trunk of `origin`, and all
its child works ended. Thus a work with no PR also ends. A work with nothing to merge is `done` after
`kamaji done`. In a repo with no PRs, leave the phases for PRs out of the lists in its
`.kamaji.toml`:

```toml
# ~/.config/kamaji/config.toml
[kinds]
change = ["design", "implement", "review", "pr", "merge"]

[phases.pr]

[phases.merge]
```

```toml
# .kamaji.toml of a repo with no PRs
[kinds]
change = ["design", "implement", "review", "merge"]
```

The names `pr` and `merge` have a meaning. From them, kamaji tells the agent how to
finish code in this repo:

| Phases of the kind    | The agent                                              |
| --------------------- | ------------------------------------------------------ |
| `pr`                  | Puts the code into a PR, and does not merge it         |
| `merge`, with no `pr` | Merges the code into the trunk and pushes it           |
| Neither               | Ends code from this work in the way of the other kinds |

If no kind has `pr`, the agent does not offer or open a PR. The other names are examples.
`kamaji context` prints what the agent gets.

| Key                     | Effect                                                                 |
| ----------------------- | ---------------------------------------------------------------------- |
| `kinds.<kind>`          | The list of phases. The agent sets the kind with `kamaji kind <kind>`. |
| `workflow.instructions` | The file with your method. The agent reads it before the first phase.  |
| `workflow.theirs`       | The phases of a review of another person's PR, which has no kind       |

Keys of `[phases.<name>]`, all optional:

| Key                 | Effect                                                                                                                                    |
| ------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- |
| `skill`             | The skill of the phase                                                                                                                    |
| `approval`          | `true`: the agent stops after the phase and waits for you                                                                                 |
| `starts_on`         | `"commit"`: your first commit starts the phase. One phase at most in each list.                                                           |
| `folder`            | The folder below `artifacts.root`. The newest `.md` file gives the current phase.                                                         |
| `scope`             | `"work"` (default) or `"branch"`: what a file belongs to                                                                                  |
| `newest_only`       | `true`: only the newest file shows                                                                                                        |
| `keep_after_end`    | `true`: the files still show after the work ends                                                                                          |
| `task`, `done_task` | Regexes for the lines of tasks and done tasks. They give the progress, for example `3/7`.                                                 |
| `pr_file`           | The file name of a review of PR `{number}`, a glob. Only for the phases of `workflow.theirs`. If the file exists, no review agent starts. |

`[artifacts.<name>]` is a folder that belongs to no phase. It has `folder` (required), `scope`,
`newest_only`, and `keep_after_end`.

In all these folders, only `.md` files count, also in subfolders. kamaji ignores other files, for
example the pictures of a report.

## Errors

Most errors include the file and the key. These need an explanation:

- `needs exactly one of label, comment, ...`: a `match` has no form or two forms. Make two routes.
- `kamaji has a built-in entry with this name`: `watching`, `stopped`, `done`, and `handoff` are
  names of kamaji.
- `<folder> is also the folder of <name>`: kamaji finds the phase of a file from its folder, so two
  entries cannot share one. The folder `handoffs` is built in.
- `unknown variable: {...}`: only the listed variables work, also in a `prompt`. A route with a `cron`
  match has only `{note}`.
- `... never matches a time`: the date of the `cron` expression does not exist, for example
  February 31.

## Forge token

kamaji uses the token of the forge CLI.

### GitLab

The CLI is `glab`. A fine-grained token needs these Read permissions:

| Permission    | Used for                          |
| ------------- | --------------------------------- |
| User          | Current user, to-dos, user events |
| Project       | Project id, default branch        |
| Merge Request | PR lists, summaries, counts       |
| Work Item     | Comments, discussions, reactions  |
| Todo          | To-dos                            |
| Event         | User events                       |
| Pipeline      | Pipelines and jobs                |
| Label         | Labels                            |

The realtime socket needs the scope `api` or `read_api`. Without it, kamaji still works, but events
come only with the forge rounds.

### GitHub

The CLI is `gh` 2.97 or newer, with a login for `github.com`. Use the login of `gh auth login`: its
default scopes are enough. kamaji does not use `GH_TOKEN` or `GITHUB_TOKEN`.

The realtime events need `gh` 2.105 or newer and a GitHub account that has event subscriptions.
Without them, kamaji still works, but events come only with the forge rounds. The log then has a line
with `streams refused`. After an update of `gh`, restart the daemon.

A fine-grained token cannot read the checks of a private repo, so a watch of such a repo fails with
it.
