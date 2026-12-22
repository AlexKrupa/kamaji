# Glossary

The terms of `watchd`, its skills, and its integrations. Each concept has one name. The code, the
docs, the skills, and the integrations use only these names. The code name is in backticks where it
differs from the term.

Core terms do not use GitLab words. GitLab is the only forge now. Only the GitLab forge code and the
GitLab-specific files use GitLab words.

## Program

| Term     | Definition                                                                                   |
| -------- | -------------------------------------------------------------------------------------------- |
| `watchd` | The program. One binary with the daemon, the forge checks, and the client commands.          |
| daemon   | The one long-running `watchd daemon` process for each user. It does all the work.            |
| client   | A process of any other `watchd` command. It sends one request to the daemon. Code-only term. |
| forge    | The server that hosts the repo, its pull requests, and its CI. GitLab now.                   |

## Agents and sessions

| Term            | Definition                                                                                                                                                  |
| --------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| harness         | The program that runs sessions, for example Claude Code                                                                                                     |
| integration     | The folder that connects one harness to this setup (`integrations/<harness>/`)                                                                              |
| harness process | One running harness in a pane                                                                                                                               |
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
| work                 | A task in a worktree: 0 to N stack branches, or one session outside a git repo. It has a kind, a phase, a size, and maybe a ticket.                                  |
| active work          | The newest work of a worktree                                                                                                                                        |
| tree                 | The lowest git-spice branch above the trunk and all branches above it, also the other branches of a fork                                                             |
| stack                | The tree of the checked-out branch, then the trees of the open work branches of the worktree                                                                         |

## Forge

| Term              | Definition                                                                                         |
| ----------------- | -------------------------------------------------------------------------------------------------- |
| project           | The repo on the forge                                                                              |
| pull request (PR) | A request to merge a branch. `number` is its number in the project.                                |
| pipeline, job     | A CI run and one step of it                                                                        |
| to-do             | A forge notification that asks the user to act, for example a mention or a review request          |
| review request    | A to-do that asks the user to review a PR                                                          |
| bot PR            | A PR from a bot author (`bots.authors`)                                                            |
| bump PR           | A bot PR that no custom `author` or `branch` route takes. The `bump` route starts an agent for it. |

## Watch

| Term            | Definition                                                                                                                 |
| --------------- | -------------------------------------------------------------------------------------------------------------------------- |
| target          | One thing that the daemon checks on the forge in each forge round                                                          |
| project target  | The project as a whole: to-dos, new PRs, trunk pipelines                                                                   |
| worktree target | The PRs of one linked worktree                                                                                             |
| review target   | One PR that a worktree reviews                                                                                             |
| own target      | The open PRs of the user with no worktree                                                                                  |
| key             | The ID of a target and of its watch                                                                                        |
| watch           | A session that gets the events of one key. The daemon starts and ends it from the state of the work (`Watch`, `watches/`). |
| waiter          | The `watchd wait` client of a session. It blocks until the session has events.                                             |
| follower        | A `watchd follow` client: the herdr plugin, the band, the Rex pane                                                         |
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
| PR summary    | The fields of a PR that the summary fetch gives: pipeline, approvals, merge status, and mergeability checks. Fresh in each round. |
| PR detail     | The data of a PR that the summary fetch does not give, for example the description and the discussions                            |
| detail cache  | The saved PR details. A check reuses them while the PR summary shows no change.                                                   |
| full round    | A forge round that fetches every PR detail again, not from the detail cache                                                       |
| interval      | The pause between two forge rounds of a repo. It grows after quiet rounds.                                                        |
| quiet round   | A forge round with no event, no move of trunk, and no failed check                                                                |
| poke          | A request that starts a forge round now                                                                                           |
| managed repo  | A repo that the daemon checks                                                                                                     |

## Events and display

| Term            | Definition                                                                                                                 |
| --------------- | -------------------------------------------------------------------------------------------------------------------------- |
| event           | One change on the forge that a check finds, or a notice of watchd. Its kind is an event kind.                              |
| notice          | An event with a free-text detail for the hub, from watchd and not from the forge. It tells the user about an unusual case. |
| inbox           | The events of a key that no waiter took yet                                                                                |
| delivery        | The daemon gives the inbox to the waiter. Then the harness wakes the agent.                                                |
| wake set        | The event kinds that wake the agent of a role                                                                              |
| handled event   | An event that the daemon or the router acted on with no agent. It becomes an Info row.                                     |
| pending item    | An open point that waits for an action. The daemon or the agent must act on it.                                            |
| row             | One line of a report or a view, in one section: Needs you, Agent, or Info                                                  |
| report          | What an agent tells watchd about its actions. It gives the rows.                                                           |
| view            | The display data of one key, for the sidebar and the band                                                                  |
| worktree status | The status values of a worktree for the sidebar (`WorktreeStatus`)                                                         |
| PR status       | The display text of one PR in the view (`pr_status`)                                                                       |
| sidebar         | The herdr sidebar                                                                                                          |
| band            | The Claude Code strip above the prompt that draws the view                                                                 |
| artifact        | A file of a work under `~/.ai/<repo>/<folder>/`: spec, plan, handoff, report, ticket draft, review, or PR draft            |
| link            | A URL that watchd derives for a branch: PR, pipeline, and ticket                                                           |
| stage           | The end state of the last agent of a worktree: `done` or `stopped`. It is an input of the phase, not the phase.            |
| event log       | The file of the events and the router actions (`events.jsonl`)                                                             |

## Hub

| Term         | Definition                                                                                                                                                                                     |
| ------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| hub          | The role of the agent in the main worktree. It watches the project target and the own target, and starts other agents.                                                                         |
| hub mode     | `auto`: the router starts agents and retries jobs. `manual`: rows only.                                                                                                                        |
| router       | The daemon part that selects an action for each hub event                                                                                                                                      |
| route        | A rule of the hub: an event match and the agent that it starts. Built-in: `review`, `bump`, `debug`. Others are custom routes. The agent of a route has its name, for example the debug agent. |
| route action | The route of an `opened` PR: `review`, `bump`, or `none`                                                                                                                                       |
| retry        | The router starts a failed trunk job again after a runner failure                                                                                                                              |
| triage       | The first analysis of a failed trunk job by the hub agent, before it starts a debug agent                                                                                                      |

## Workflow model

The workflow has two parts. `watchd` computes the phase from facts. The agent classifies the work
and sets the kind. Each term answers one question.

| Term                           | Definition                                                                                                                                                                            |
| ------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| ownership                      | Whose code the work is: `mine` (I push) or `theirs` (I give feedback). It is also the role of a work agent. `mine` work ends with a PR or a report. `theirs` work ends with feedback. |
| kind                           | What sort of work it is (`WorkKind`). `watchd kind` sets it.                                                                                                                          |
| `change`                       | A kind: a feature or a refactor. Entry phase: `design`.                                                                                                                               |
| `problem`                      | A kind: a bug, a flaky test, or a failed trunk pipeline. Entry phase: `diagnose`. The diagnosis is the spec.                                                                          |
| `question`                     | A kind: a spike. Entry phase: `probe`. It ends with a report.                                                                                                                         |
| `classify`                     | The step where the agent picks the kind of a new work. If the kind is not obvious, it asks the user.                                                                                  |
| entry phase                    | The first phase of a kind: `design`, `diagnose`, or `probe`. It ends with a decision of the size.                                                                                     |
| phase                          | Where the work is now. The agent never reports it. A hub has no phase.                                                                                                                |
| `design`, `diagnose`, `probe`  | The entry phases of `change`, `problem`, and `question`: design the change, find the cause, answer the question                                                                       |
| interview round                | One agent message of `refine`, `diagnose`, or `probe` with decision statements                                                                                                        |
| decision statement             | One numbered item of an interview round: what the agent will do, a short reason, and alternatives with letters                                                                        |
| `spec`, `plan`                 | The phases after a spec file or a plan file is the newest artifact                                                                                                                    |
| `implement`                    | The phase while the code is written                                                                                                                                                   |
| `review`, `pr-draft`, `report` | The phases of the newest artifact: a review, a PR draft, or a report                                                                                                                  |
| `watching`, `stopped`, `done`  | The phases of a PR: a watch runs, the watch ended while PRs are open, all PRs ended                                                                                                   |
| size                           | How much process the work gets: `trivial`, `bounded`, or `architectural`. The entry phase decides it.                                                                                 |
| `trivial`                      | A size with no spec                                                                                                                                                                   |
| `bounded`                      | A size with a spec and no plan                                                                                                                                                        |
| `architectural`                | A size with a spec and a plan                                                                                                                                                         |
| main session                   | The session of a work that talks to the user and starts the subagents                                                                                                                 |
| subagent                       | A session that the main session starts with a fresh context for one part of the work. It reports to the main session.                                                                 |
| chain                          | A sequence of plan tasks that depend on each other. One subagent implements one chain. A bounded spec is one chain.                                                                   |
| adapter                        | The folder `workflow/<adapter>/` that connects one set of workflow skills, from a plugin or own. `workflow.adapter` of the config has its name. `workflow/README.md` lists its files. |
| progress                       | The done and total tasks of a plan (`N/M`)                                                                                                                                            |

## Tickets

| Term      | Definition                                                              |
| --------- | ----------------------------------------------------------------------- |
| tracker   | The system that keeps the tickets of a repo, for example Jira or Linear |
| ticket    | One work item in the tracker                                            |
| ticket id | The id of a ticket, for example `ABC-123`                               |

## `/work` and handoff

| Term          | Definition                                                                                                                                               |
| ------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| mode          | Where the new work goes: `new`, `existing`, `stack`, `split`, `here`. Each mode except `here` starts a new work.                                         |
| `new`         | From the main worktree: a new branch from trunk, in a new linked worktree, workspace, and agent                                                          |
| `existing`    | Opens a branch that exists, in its own worktree, workspace, and agent                                                                                    |
| `stack`       | From a linked worktree: a new branch on top of the current one, in the same worktree and pane. This agent clears, and a new agent starts with a handoff. |
| `split`       | From any worktree: as `new`, and this agent stays. The new agent gets a handoff.                                                                         |
| `here`        | In this session: no new worktree or agent, and no new work: the active work continues. The only mode outside a git repo.                                 |
| handoff       | The context that one agent gives the next agent. It has two forms: the handoff file of `/handoff`, and the handoff prompt of `/work`.                    |
| refresh, park | `/handoff` refresh: a new agent continues the same work from the file. Park: write the file and stop.                                                    |

## Watch files

| Term         | Definition                                                                                                                        |
| ------------ | --------------------------------------------------------------------------------------------------------------------------------- |
| role file    | `watchd/references/author.md` (`mine`), `review.md` (`theirs`), or `bot.md` (`bot`): the events of a role and the action for each |
| forge file   | `watchd/references/gitlab.md`: the commands of one forge                                                                          |
| harness file | `watchd/integrations/<harness>/watch-harness.md`: how the harness runs a watch and gets the events to the agent                   |

## Harness and forge words

External tools have their own words. Use these words only when you quote the tool or write its
specific code. Elsewhere, use the term.

| External word      | Tool   | Term                                                       |
| ------------------ | ------ | ---------------------------------------------------------- |
| merge request (MR) | GitLab | pull request (PR). Only the GitLab code and files keep MR. |
| `iid`              | GitLab | `number`. Only the GitLab code and files keep `iid`.       |
| session            | Rex    | workspace                                                  |
| block              | Rex    | pane                                                       |
