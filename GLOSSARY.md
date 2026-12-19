# Glossary

The terms of `watchd`, its skills, and its integrations. Each concept has one name. The code, the
docs, the skills, and the integrations use only these names. The code name is in backticks where it
differs from the term.

Core terms do not use GitLab words. GitLab is the only forge now. Only the GitLab forge code and
the GitLab-specific files use GitLab words.

## Program

| Term | Definition |
| --- | --- |
| `watchd` | The program. One binary with the daemon, the forge checks, and the client commands. |
| daemon | The one long-running `watchd daemon` process for each user, or for each `watchd.stateHome`. It does all the work. |
| client | A process of any other `watchd` command. It sends one request to the daemon. Code-only term. |
| forge | The server that hosts the repo, its pull requests, and its CI. GitLab now. The daemon reads it through the `Forge` interface. |

## Agents and sessions

| Term | Definition |
| --- | --- |
| harness | The program that runs sessions, for example Claude Code |
| integration | The folder that connects one harness to this setup (`integrations/<harness>/`) |
| harness process | One running harness in a pane |
| session | One conversation of a harness, with a session ID. `/clear` makes a new session in the same harness process. `/resume` continues a session in a new process. |
| agent | A session with a role: `hub`, `mine`, `theirs`, or `bot` |
| role | What an agent does: `hub`, `mine`, `theirs`, or `bot`. A worktree keeps its role also with no agent. Old state files have `author`, `review`, and `debug`. They read as `mine`, `theirs`, and `mine`. |
| session states | live (the harness process runs), away (it is gone), back (a wait of the session came again), ended (away for the grace period) |

## Places

| Term | Definition |
| --- | --- |
| repo | A git repository: one main worktree and its linked worktrees |
| main worktree | The first worktree of a repo (git term). It stays on trunk. The hub runs there. |
| linked worktree | A worktree that `git worktree add` made. When the context excludes the main worktree, the short form is "worktree". |
| trunk | The branch that `origin/HEAD` of the repo points to |
| multiplexer | herdr or Rex. `bin/mux.sh` is its interface. |
| workspace, tab, pane | Multiplexer parts. `/work` opens one workspace for each linked worktree. A pane runs one harness process or a shell. |
| work | A task in a worktree: 0 to N stack branches, or one session outside a git repo. A branch is in one work and stays in it. A new work takes only its first branch. It has a ticket or no ticket, a kind, a phase, and a size. `/work` starts it with `watchd work`. A work with 0 branches is a probe or a report on trunk. |
| active work | The newest work of a worktree |

## Forge

| Term | Definition |
| --- | --- |
| project | The repo on the forge |
| pull request (PR) | A request to merge a branch. `number` is its number in the project. |
| pipeline, job | A CI run and one step of it |
| to-do | A forge notification that asks the user to act, for example a mention or a review request |
| review request | A to-do that asks the user to review a PR |
| bot PR | A PR whose author name contains one of the substrings of `bots.authors` (W8.13) |
| bump PR | A bot PR that no custom `author` route takes. The `bump` route starts an agent for it. |

## Watch

| Term | Definition |
| --- | --- |
| target | One thing that the daemon checks on the forge in each forge round |
| project target | The project as a whole: to-dos, new PRs, trunk pipelines. Key: the repo slug. |
| worktree target | The PRs of one linked worktree |
| review target | One PR that a worktree reviews |
| own target | The open PRs of the user with no worktree. Key: `<slug>-own`. |
| key | The ID of a target and of its watch |
| watch | A session that gets the events of one key (`Watch`, `watches/`). `watchd watch` starts it, `watchd unwatch` stops it. |
| waiter | The `watchd wait` client of a session. It blocks until the session has events. |
| follower | A `watchd follow` client: the herdr plugin, the band, the Rex pane |
| replace | A watch of a second session for the same key takes the key. The first session gets a `replaced` event. |
| inherit | After `/clear`, the new session gets the watches of the old session of the same harness process (`--inherit-watches`) |
| end | A watch stops: all its PRs ended, its session ended, 5 errors, or its worktree is gone |
| grace period | The time that a session can be away before its watches end |
| review link | A worktree and the PR that it reviews |
| PR lookup | The daemon asks the forge for the open PR of a branch that git-spice does not know |

## Timing

| Term | Definition |
| --- | --- |
| tick | One step of the main loop of the daemon (5 s) |
| local round | One git pass over all managed repos at each tick. No network. |
| forge round | One pass of one repo: fetch, fast-forward of the main worktree, PR lookup, one check for each target |
| check | One forge call for one target. It gives events. |
| summary fetch | One `glab api graphql` call for the repo in a forge round. It gives the PR summaries and, with a hub target, the open-PR list. Only with `[forge] graphql = true`, the default. |
| PR summary | The fields of a PR that the summary fetch gives: pipeline, approvals, merge status, and mergeability checks. Fresh in each round. |
| PR detail | The data of a PR that the summary fetch does not give: the REST PR (description, labels, diff refs, note count), the discussions, the PR emoji, and the note emoji. |
| detail cache | One file for each PR in `watchd/details/`, with its PR detail and the `updatedAt` and `userNotesCount` of its PR summary. A check reuses it while both are the same. |
| full round | A forge round that fetches the PR detail of every PR again: the first round in GraphQL mode after a daemon start or after a round in REST mode, then every 5th round. |
| interval | The pause between two forge rounds of a repo. It doubles after a quiet round, up to the cap (default 2 minutes) |
| quiet round | A forge round with no event, no move of trunk, and no failed check |
| poke | A request that starts a forge round now |
| managed repo | A repo that the daemon checks (`repos.json`) |

## Events and display

| Term | Definition |
| --- | --- |
| event | One change on the forge that a check finds, or a notice of watchd. Its kind is an event kind. |
| notice | An event with a free-text detail for the hub, from watchd and not from the forge. It tells the user about an unusual case. |
| inbox | The events of a key that no waiter took yet |
| delivery | The daemon gives the inbox to the waiter. Then the harness wakes the agent. |
| wake set | The event kinds that wake the agent of a role |
| handled event | An event that the daemon or the router acted on with no agent. It becomes an Info row. |
| pending item | An open point that waits for an action. The daemon or the agent must act on it. |
| row | One line of a report or a view, in one section: Needs you, Agent, or Info |
| report | The JSON of the actions of an agent, sent with `watchd report`. It gives the rows. |
| view | The display data of one key: the ticket, the stack count, and the works with their phase, artifacts, and branches with rows |
| worktree status | The status values of a worktree for the sidebar (`WorktreeStatus`) |
| PR status | The display text of one PR in the view (`pr_status`) |
| sidebar | The herdr sidebar |
| band | The Claude Code strip above the prompt that draws the view |
| artifact | A file of a work under `~/.ai/<repo>/<folder>/`: spec, plan, handoff, report, ticket draft, review, or PR draft. A PR draft is of its branch, the other kinds of the work. |
| link | A URL that watchd derives for a branch: PR, pipeline, and ticket. A client never sends one. |
| stage | The end state of the last agent of a worktree: `done` or `stopped`. It is an input of the phase, not the phase. |
| event log | `events.jsonl`, with the line types `event`, `stopped`, `route`, and `start-failed` |

## Hub

| Term | Definition |
| --- | --- |
| hub | The role of the agent in the main worktree. It watches the project target and the own target, and starts other agents. |
| hub mode | `auto`: the router starts agents and retries jobs. `manual`: rows only. |
| router | The daemon part that selects an action for each hub event |
| route | A rule of the hub: an event match and the agent that it starts. Built-in: `review`, `bump`, `debug`. Others are custom routes. The agent of a route has its name, for example the debug agent. |
| route action | The route of an `opened` PR: `review`, `bump`, or `none` |
| retry | The router starts a failed trunk job again after a runner failure, 2 times at most |
| triage | The first analysis of a failed trunk job by the hub agent, before it starts a debug agent |

## Workflow model

The workflow has two parts. `watchd` computes the phase from facts. The agent classifies the work
and sets the kind. Each term answers one question.

| Term | Definition |
| --- | --- |
| workspace (use) | What a workspace is for: `hub` (the main worktree) or `work` (one linked worktree) |
| ownership | Whose code the work is. `mine`: I push. `theirs`: I give feedback. It is the role of a work agent. |
| `mine`, `theirs` | The values of ownership. They are also roles. `mine` work ends with a PR or a report. `theirs` work ends with feedback. |
| kind | What sort of work it is (`WorkKind`, `work_kind`). `watchd kind` sets it. |
| `change` | A kind: a feature or a refactor. Entry phase: `design`. |
| `problem` | A kind: a bug, a flaky test, or a failed trunk pipeline. Entry phase: `diagnose`. The diagnosis is the spec. |
| `question` | A kind: a spike. Entry phase: `probe`. It ends with a report. |
| `classify` | The step where the agent picks the kind from the first prompt of the work. It asks the user if the kind is not obvious. A route prompt can give the kind: then it asks no question. `work-start.sh` adds the `classify` line to each first prompt of role `mine` or `bot`. Role `theirs` has no `classify`: its kind is `change`. |
| entry phase | The first phase of a kind: `design`, `diagnose`, or `probe`. It ends with a decision of the size. |
| phase | Where the work is now. `watchd` computes it from facts on disk and from the forge, and the agent never reports it. Values: `design`, `diagnose`, `probe`, `spec`, `plan`, `implement`, `review`, `pr-draft`, `report`, `watching`, `stopped`, `done`. A hub has no phase. |
| `design`, `diagnose`, `probe` | The entry phases of `change`, `problem`, and `question`: design the change, find the cause, answer the question |
| `spec`, `plan` | The phases after a spec file or a plan file is the newest artifact |
| `implement` | The phase while the code is written. With plan progress, the band shows `implement N/M`. |
| `review`, `pr-draft`, `report` | The phases of the newest artifact: a review, a PR draft, or a report. `review` also shows for `theirs` work with no review artifact. |
| `watching`, `stopped`, `done` | The phases of a PR: a watch runs, the watch ended while PRs are open, all PRs ended |
| size | How much process the work gets: `trivial`, `bounded`, or `architectural`. The entry phase decides it. |
| `trivial` | A size with no spec. The review runs only after the user approves it. |
| `bounded` | A size with a spec and no plan |
| `architectural` | A size with a spec and a plan |
| main session | The session of a work that talks to the user. It runs the pipeline from the entry phase to the PR draft, and starts the subagents of the implementation and the review. |
| subagent | A session that the main session starts with a fresh context for one part of the work. It reports to the main session. |
| chain | A sequence of plan tasks that depend on each other. One subagent implements one chain. A bounded spec is one chain. |
| adapter | The folder `workflow/<adapter>/` that connects one set of workflow skills, from a plugin or own. `workflow.adapter` of the config has its name. |
| `phases.toml` | An adapter file: the skill of each phase |
| `rules.md` | An adapter file: the rules that override other skills and hooks, from the entry phase on |
| `progress.sh` | An adapter file: `<plan>` prints `N M`, the done and total tasks, or nothing. `watchd` runs it. |
| `execution.md` | An adapter file: the plan handoff, the execution skill of a chain subagent, the end of execution, the plan workspace, and the open findings |
| `open-findings.sh` | An adapter file: it lists the open findings for the review subagent |
| progress | The done and total tasks of a plan (`N/M`) |

## Tickets

| Term | Definition |
| --- | --- |
| tracker | The system that keeps the tickets of a repo, for example Jira or Linear |
| ticket | One work item in the tracker |
| ticket id | The id of a ticket, for example `ABC-123` |

## `/work` and handoff

| Term | Definition |
| --- | --- |
| mode | Where the new work goes: `new`, `existing`, `stack`, `split`, `here` |
| `new` | From the main worktree: a new branch from trunk, in a new linked worktree, workspace, and agent. It starts a new work. |
| `existing` | Opens a branch that exists, in its own worktree, workspace, and agent. It starts a new work. |
| `stack` | From a linked worktree: a new branch on top of the current one, in the same worktree and pane. This agent clears, and a new agent starts with a handoff. It starts a new work. |
| `split` | From any worktree: as `new`, and this agent stays. The new agent gets a handoff. It starts a new work. |
| `here` | In this session: no new worktree or agent, and no new work: the active work continues. On trunk, the work gets a branch before the first commit. The only mode outside a git repo. |
| handoff | The context that one agent gives the next agent. It has two forms: the handoff file of `/handoff`, and the handoff prompt of `/work`. Every handoff prompt has a summary. |
| refresh, park | `/handoff` refresh: a new agent continues the same work from the file. Park: write the file and stop. |

## Watch files

| Term | Definition |
| --- | --- |
| role file | `references/watch/author.md` (`mine`), `review.md` (`theirs`), or `bot.md` (`bot`): the events of a role and the action for each |
| forge file | `references/watch/gitlab.md`: the commands of one forge |
| harness file | `watchd/integrations/<harness>/watch-harness.md`: how the harness runs a watch and gets the events to the agent |

## Harness and forge words

External tools have their own words. Use these words only when you quote the tool or write its
specific code. Elsewhere, use the term.

| External word | Tool | Term |
| --- | --- | --- |
| merge request (MR) | GitLab | pull request (PR). Only the GitLab code and files keep MR. |
| `iid` | GitLab | `number`. Only the GitLab code and files keep `iid`. |
| session | Rex | workspace |
| block | Rex | pane |
