# Glossary

The terms of `kamaji`, its skills, and its integrations. Each concept has one name. The code, the
docs, the skills, and the integrations use only these names. The code name is in backticks where it
differs from the term.

Core terms do not use the words of one forge. Only the code and the files of a forge use its words.

## Program

| Term     | Definition                                                                                                                                 |
| -------- | ------------------------------------------------------------------------------------------------------------------------------------------ |
| `kamaji` | The program. One binary with the daemon, the forge checks, and the client commands.                                                        |
| daemon   | The one long-running `kamaji daemon` process for each user. It does all the work.                                                          |
| client   | A process of any other `kamaji` command. It sends one request to the daemon. Code-only term.                                               |
| forge    | The server that hosts the repo, its pull requests, and its CI. GitLab or GitHub (`github.com`). A repo on another one uses only git.      |

## Agents and sessions

| Term            | Definition                                                                                                                                                  |
| --------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| harness         | The program that runs sessions, for example Claude Code                                                                                                     |
| integration     | The folder that connects one harness to kamaji (`integrations/<harness>/`)                                                                                  |
| harness process | One running harness in a pane                                                                                                                               |
| attach          | An integration keeps a `kamaji attach` connection for its harness process. The daemon gives it the texts of `submit-after-turn`, and it tells the daemon when a dialog blocks the agent. |
| session         | One conversation of a harness, with a session ID. `/clear` makes a new session in the same harness process. `/resume` continues a session in a new process. |
| agent           | A session with a role: `hub`, `mine`, `theirs`, or `bot`                                                                                                    |
| role            | What an agent does: `hub`, `mine`, `theirs`, or `bot`. A worktree keeps its role also with no agent.                                                        |
| session states  | live (the harness process runs), away (it is gone), back (a wait of the session came again), ended (away for the grace period)                              |

## Places

| Term                 | Definition                                                                                                                                                           |
| -------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| repo                 | A git repository: one main worktree and its linked worktrees                                                                                                         |
| main worktree        | The first worktree of a repo (git term). It stays on trunk. The hub runs there.                                                                                      |
| linked worktree      | A worktree that `git worktree add` made. When the context excludes the main worktree, the short form is "worktree".                                                  |
| trunk                | The branch that `origin/HEAD` of the repo points to                                                                                                                  |
| multiplexer          | herdr or Rex                                                                                                                                                         |
| workspace, tab, pane | Multiplexer parts. The hub has the workspace of the main worktree. `/work` opens one workspace for each linked worktree. A pane runs one harness process or a shell. |
| work                 | A task in a worktree: 0 to N stack branches. Outside git, a folder work. It has a kind, a phase, and maybe a ticket.                                                 |
| folder work          | The one work of a session outside git, in the folder where it started. It has no branch, no work id, and no ticket, and is open until `kamaji done` (`FolderWork`).                                   |
| open work            | A work that has not ended and is the active work of its worktree, has an open branch, or waits for its child works after all its branches ended. A hub has none.                                         |
| work id              | The id of a work in its repo, for example `w12.1`. The part before the last dot is the id of the parent work (`WorkId`).                                             |
| parent work          | The work that coordinates its child works. It ends only after they have ended.                                                                                       |
| child work           | A work that is a part of its parent work. The agent of the parent starts it with `/work --child`. A work from `/work --split` has no parent.                         |
| follow-up            | A new work in a worktree that has a work. It has no parent work. On the only branch of the open work that it replaces, it keeps the work id, and so the parent work. |
| ended work           | A work with an end state: `done`, `closed`, or `removed` (`WorkEnd`). `kamaji done` also ends a work.                                                                |
| active work          | The newest work of a worktree                                                                                                                                        |
| merged branch        | A local branch of a work with an own commit after the start of the work, whose head is on `origin/<trunk>`. It has no PR.                                            |
| tree                 | The lowest git-spice branch above the trunk and all branches above it, also the other branches of a fork                                                             |
| stack                | The tree of the checked-out branch, then the trees of the open work branches of the worktree                                                                         |

## Forge

| Term              | Definition                                                                                         |
| ----------------- | -------------------------------------------------------------------------------------------------- |
| project           | The repo on the forge                                                                              |
| pull request (PR) | A request to merge a branch. `number` is its number in the project.                                |
| CI                | The combined result of all CI of one commit                                                        |
| CI run            | One run of the CI config: a GitLab pipeline, or a GitHub Actions workflow run                      |
| job               | One part of a CI run. Also a check of another app.                                                 |
| held              | CI that waits for a person                                                                         |
| to-do             | A request of the forge for the user to act: a review request, an assignment, or a mention          |
| review request    | A to-do that asks the user to review a PR                                                          |
| bot PR            | A PR from a bot author (`bots.authors`)                                                            |
| bump PR           | A bot PR that no custom `author` or `branch` route takes. The `bump` route starts an agent for it. |

## Watch

| Term            | Definition                                                                                                                 |
| --------------- | -------------------------------------------------------------------------------------------------------------------------- |
| target          | One thing that the daemon checks on the forge in each forge round                                                          |
| project target  | The project as a whole: to-dos, new PRs, CI runs of the trunk                                                              |
| worktree target | The PRs of one linked worktree                                                                                             |
| review target   | One PR that a worktree reviews                                                                                             |
| own target      | The open PRs of the user with no worktree                                                                                  |
| key             | The ID of a target and of its watch                                                                                        |
| watch           | A session that gets the events of one key. The daemon starts and ends it from the state of the work (`Watch`, `watches/`). |
| waiter          | The `kamaji wait` client of a session. It blocks until the session has events.                                             |
| agent waits     | A dialog blocks the agent until the user answers. A waiter is something else: it waits for events. |
| follower        | A `kamaji follow` client: the herdr plugin, the band, the Rex pane                                                         |
| replace         | A second session takes the watch of a key from the first session                                                           |
| inherit         | After `/clear`, the new session gets the watches of the old session of the same harness process                            |
| end             | A watch stops for good, for example after the end of its PRs or its session                                                |
| stop mark       | The user stopped the watch of a work. The daemon starts no watch for the work until the user says "watch".                 |
| grace period    | The time that a session can be away before its watches end                                                                 |
| review link     | A worktree and the PR that it reviews                                                                                      |
| PR lookup       | The daemon asks the forge for the open PR of a branch                                                                      |

## Timing

| Term          | Definition                                                                                                                        |
| ------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| tick          | One step of the main loop of the daemon                                                                                           |
| local round   | One git pass over all managed repos at each tick. No network.                                                                     |
| forge round   | One pass of the daemon over one repo on the forge                                                                                 |
| check         | One forge call for one target. It gives events.                                                                                   |
| summary fetch | The one call of a forge round that gets the PR summaries of the repo                                                              |
| PR summary    | The fields of a PR that the summary fetch gives: CI, approvals, merge status, and mergeability checks. Fresh in each round.       |
| PR detail     | The data of a PR that the summary fetch does not give, for example the description and the discussions                            |
| detail cache  | The saved PR details. A check reuses them while the PR summary shows no change.                                                   |
| full round    | A forge round that fetches every PR detail again, not from the detail cache                                                       |
| interval      | The pause between two forge rounds of a repo. It grows after quiet rounds.                                                        |
| quiet round   | A forge round with no event, no move of trunk, and no failed check                                                                |
| poke          | A request that starts a forge round now                                                                                           |
| stream        | A `gh event listen` process that pokes a repo after an event of one PR. Only for GitHub.                                          |
| managed repo  | A repo that the daemon checks                                                                                                     |

## Events and display

| Term            | Definition                                                                                                                                             |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------ |
| event           | One change on the forge that a check finds, or a notice of kamaji. Its kind is an event kind.                                                          |
| notice          | An event with a free-text detail for the hub, from kamaji and not from the forge. It tells the user about an unusual case.                             |
| inbox           | The events of a key that no waiter took yet                                                                                                            |
| delivery        | The daemon gives the inbox and the work lines to the waiter. Then the harness gives them to the agent, during a turn or with a new turn.               |
| work line       | A line of a delivery for the agent of a work, for example a message or the end of a child work. It is not an event: it has no row and needs no report. |
| message         | A text that the agent of one work sends to another work                                                                                                |
| wake set        | The event kinds that wake the agent of a role                                                                                                          |
| handled event   | An event that the daemon or the router acted on with no agent. It becomes an Info row.                                                                 |
| pending item    | An open point that waits for an action. The daemon or the agent must act on it.                                                                        |
| row             | One line of a report or a view, in one section: Needs you, Agent, or Info                                                                              |
| report          | What an agent tells kamaji about its actions. It gives the rows.                                                                                       |
| view            | The display data of one key, for the sidebar and the band                                                                                              |
| worktree status | The status values of a worktree for the sidebar (`WorktreeStatus`)                                                                                     |
| PR status       | The display text of one PR in the view (`pr_status`)                                                                                                   |
| sidebar         | The herdr sidebar                                                                                                                                      |
| band            | The Claude Code strip above the prompt that draws the view                                                                                             |
| artifact        | A file of a work in a folder below `artifacts.root`. A phase, an `[artifacts]` entry, or `handoff` has the folder.                                     |
| link            | A URL that kamaji derives for a branch: PR, CI, and ticket                                                                                             |
| stage           | The end state of the last agent of a worktree: `done` or `stopped`. It is an input of the phase, not the phase.                                        |
| event log       | The file of the events and the router actions (`events.jsonl`)                                                                                         |

## Hub

| Term         | Definition                                                                                                                                                                                     |
| ------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| hub          | The role of the agent in the main worktree. It watches the project target and the own target, and starts other agents.                                                                         |
| hub mode     | `auto`: the router starts agents and retries jobs. `manual`: rows only.                                                                                                                        |
| router       | The daemon part that selects an action for each hub event                                                                                                                                      |
| route        | A rule of the hub: an event match or a schedule, and the agent that it starts. Built-in: `review`, `bump`, `debug`. Others are custom routes. The agent of a route has its name, for example the debug agent. |
| scheduled route | A custom route with a `cron` match |
| due | A scheduled route is due if one of its times has passed and the daemon has not used it yet |
| route action | The route of an `opened` PR: `review`, `bump`, or `none`                                                                                                                                       |
| triage       | The first analysis of a failed trunk job by the hub agent, before it starts a debug agent                                                                                                      |

## Workflow model

`kamaji` computes the phase from facts. The agent classifies the work and sets the kind. Each term
answers one question. The config defines the kinds and the workflow phases, so their names are not
here.

| Term                          | Definition                                                                                                                                                                            |
| ----------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| ownership                     | Whose code the work is: `mine` (I push) or `theirs` (I give feedback). It is also the role of a work agent. `mine` work ends with a PR or a report. `theirs` work ends with feedback. |
| kind                          | What sort of work it is: a list of workflow phases in the config. `kamaji kind` sets it. `theirs` work has none.                                                                      |
| `classify`                    | The step where the agent picks the kind of a new work. If the kind is not obvious, it asks the user.                                                                                  |
| entry phase                   | The first phase of a kind                                                                                                                                                             |
| phase                         | Where the work is now: a workflow phase or a PR phase. The agent never reports it. A hub has no phase.                                                                                |
| workflow phase                | A phase that the config defines, in `[phases.<name>]`                                                                                                                                 |
| PR phase                      | `watching`, `stopped`, or `done`. kamaji defines it.                                                                                                                                  |
| `watching`, `stopped`, `done` | A watch runs, the watch ended while PRs are open, and each branch of the work ended (its PR ended, or it is a merged branch) or its agent ran `kamaji done`                           |
| task counter                  | The patterns `task` and `done_task` of a phase. They count the tasks of its newest file.                                                                                              |
| progress                      | The result of a task counter: the done and total tasks (`N/M`)                                                                                                                        |
| method                        | How the agent does the work. It is not in this folder: `workflow.instructions` of the config has the path of its file. The agent reads it first, see `references/workflow.md`.        |

## Tickets

| Term           | Definition                                                                                                                  |
| -------------- | --------------------------------------------------------------------------------------------------------------------------- |
| tracker        | The system that keeps the tickets of a repo, for example Jira or Linear                                                     |
| ticket         | One work item in the tracker. A work has the ticket that `kamaji ticket` or `/work` saved, else the one in its branch name. |
| ticket id      | The id of a ticket, for example `ABC-123`                                                                                   |
| branch format  | The template of the names of new branches (`branch.format`), for example `{ticket-id}/{slug}`                               |
| placeholder id | The id in a new branch name of work with no ticket (`ticket.placeholder`). It is never a ticket.                            |

## `/work` and handoff

| Term          | Definition                                                                                                                                               |
| ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| mode          | Where the new work goes: `new`, `existing`, `stack`, `split`, `here`. Each mode except `here` in a git repo starts a new work.                           |
| `new`         | From the main worktree: a new branch from trunk, in a new linked worktree, workspace, and agent                                                          |
| `existing`    | Opens a branch that exists, in its own worktree, workspace, and agent                                                                                    |
| `stack`       | From a linked worktree: a new branch on top of the current one, in the same worktree and pane. This agent clears, and a new agent starts with a handoff. |
| `split`       | From any worktree: as `new`, and this agent stays. The new agent gets a handoff. With `--child`, from a linked worktree, the new work is a child of this one. |
| `here`        | In this session: no new worktree or agent. In a git repo, the active work continues. Outside git, it is the only mode, and it starts a folder work.      |
| handoff       | The context that one agent gives the next agent. It has two forms: the handoff file of `/handoff`, and the handoff prompt of `/work`.                    |
| refresh, park | `/handoff` refresh: a new agent continues the same work from the file. Park: write the file and stop.                                                    |

## Watch files

| Term         | Definition                                                                                                                 |
| ------------ | -------------------------------------------------------------------------------------------------------------------------- |
| role file    | `references/author.md` (`mine`), `review.md` (`theirs`), or `bot.md` (`bot`): the events of a role and the action for each |
| forge file   | `references/gitlab.md` or `references/github.md`: the commands of one forge                                                |
| harness file | `integrations/<harness>/watch-harness.md`: how the harness runs a watch and gets the events to the agent                   |

## Harness and forge words

External tools have their own words. Use these words only when you quote the tool or write its
specific code. Elsewhere, use the term.

| External word      | Tool   | Term                                                       |
| ------------------ | ------ | ---------------------------------------------------------- |
| merge request (MR) | GitLab | pull request (PR). Only the GitLab code and files keep MR. |
| `iid`              | GitLab | `number`. Only the GitLab code and files keep `iid`.       |
| pipeline           | GitLab | CI run. Only the GitLab code and files keep pipeline.      |
| workflow run       | GitHub | CI run                                                     |
| check run          | GitHub | job                                                        |
| re-run             | GitHub | retry                                                      |
| session            | Rex    | workspace                                                  |
| block              | Rex    | pane                                                       |
