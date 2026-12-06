//! The hub router: `decide` is a pure fixed rule for each event, and `execute` runs the side effects.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::items::RowEvent;
use crate::core::watches::HubMode;
use crate::forge::event::{Event, EventKind, FailedJob};
use crate::report::ReportInput;

pub mod execute;
pub mod retry;

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    StartReview {
        number: u64,
        title: String,
        branch: String,
        url: String,
    },
    StartBump {
        number: u64,
        title: String,
        branch: String,
        url: String,
    },
    RetryJob {
        job: FailedJob,
        branch: String,
        pipeline: u64,
        url: String,
    },
    ReportOnly {
        cell: Option<String>,
    },
    Dismiss,
    AskAgent,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Decision {
    pub row: u64,
    pub action: Action,
}

#[derive(Clone, Debug, Default)]
pub struct Facts {
    pub reviewed: BTreeMap<u64, PathBuf>,
    /// The events are items of an own worktree with no agent.
    pub worktree: bool,
    pub hub_mode: HubMode,
}

/// The report fields of the rows that the agent does not get.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Routing {
    pub input: ReportInput,
    pub handled: Vec<u64>,
}

/// The review report of each PR of the events: the first `*-pr-<number>-*.md` file of the folder.
pub fn read_facts(reviews: &Path, events: &[RowEvent]) -> Facts {
    let mut names: Vec<String> = std::fs::read_dir(reviews)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                .filter(|name| name.ends_with(".md"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    let mut reviewed = BTreeMap::new();
    for number in events.iter().filter_map(|routed| routed.event.number) {
        let part = format!("-pr-{number}-");
        if let Some(name) = names.iter().find(|name| name.contains(&part)) {
            reviewed.insert(number, reviews.join(name));
        }
    }
    Facts {
        reviewed,
        ..Facts::default()
    }
}

impl Routing {
    pub fn add(&mut self, other: Routing) {
        self.input.cells.extend(other.input.cells);
        self.input.agent.extend(other.input.agent);
        self.input.dismiss.extend(other.input.dismiss);
        self.input.add.extend(other.input.add);
        self.handled.extend(other.handled);
    }

    /// Takes the fields of the rows out of `self`, and all added rows.
    pub fn take(&mut self, rows: &[u64]) -> Routing {
        let of_rows = |value: &serde_json::Value| value.as_u64().is_some_and(|row| rows.contains(&row));
        let (cells, kept) = std::mem::take(&mut self.input.cells)
            .into_iter()
            .partition(|(row, _)| row.parse().is_ok_and(|row| rows.contains(&row)));
        self.input.cells = kept;
        let (agent, kept) = std::mem::take(&mut self.input.agent).into_iter().partition(of_rows);
        self.input.agent = kept;
        let (dismiss, kept) = std::mem::take(&mut self.input.dismiss).into_iter().partition(of_rows);
        self.input.dismiss = kept;
        let (handled, kept) = std::mem::take(&mut self.handled)
            .into_iter()
            .partition(|row| rows.contains(row));
        self.handled = kept;
        Routing {
            input: ReportInput {
                cells,
                agent,
                dismiss,
                add: std::mem::take(&mut self.input.add),
            },
            handled,
        }
    }
}

pub fn decide(events: &[RowEvent], facts: &Facts) -> Vec<Decision> {
    let mut prs: BTreeMap<u64, PrRound> = BTreeMap::new();
    for number in events.iter().filter_map(|routed| routed.event.number) {
        prs.entry(number).or_insert_with(|| {
            let of_pr: Vec<&RowEvent> = events
                .iter()
                .filter(|routed| routed.event.number == Some(number))
                .collect();
            pr_round(&of_pr, facts)
        });
    }
    let no_pr = PrRound::default();
    events
        .iter()
        .flat_map(|routed| {
            let pr = routed
                .event
                .number
                .and_then(|number| prs.get(&number))
                .unwrap_or(&no_pr);
            actions_of(routed, pr, facts).into_iter().map(|action| Decision {
                row: routed.row,
                action,
            })
        })
        .collect()
}

/// One agent at most for each PR in a forge round.
#[derive(Default)]
struct PrRound {
    author: Option<String>,
    start: Option<Decision>,
}

/// The branch name does not count, because a branch rule also matches the PRs of the bot
/// configuration.
fn is_bot(author: &str) -> bool {
    let author = author.to_lowercase();
    author.contains("renovate") || author.contains("dependabot")
}

pub const REQUESTED_CELL: &str = "Review requested";

const WAIT_CELL: &str = "Review waits: starts at the next check if the PR is not a draft";

fn is_review_request(event: &Event) -> bool {
    event.kind == EventKind::Todo && event.detail == "review_requested"
}

/// The hub gives a review request a second event, its release, after the wait.
fn is_released(event: &Event) -> bool {
    event.waited == Some(true)
}

fn pr_round(events: &[&RowEvent], facts: &Facts) -> PrRound {
    let author = events.iter().find_map(|routed| routed.event.author.clone());
    let start = match author.as_deref() {
        None => None,
        Some(author) if is_bot(author) => events
            .iter()
            .find(|routed| routed.event.kind == EventKind::Opened)
            .or(events.iter().find(|routed| !is_released(&routed.event)))
            .map(|routed| start_of(routed, StartKind::Bump)),
        Some(_) => events
            .iter()
            .find(|routed| is_review_request(&routed.event) && is_released(&routed.event))
            .filter(|routed| {
                routed
                    .event
                    .number
                    .is_some_and(|number| !facts.reviewed.contains_key(&number))
            })
            .map(|routed| start_of(routed, StartKind::Review)),
    };
    PrRound { author, start }
}

enum StartKind {
    Review,
    Bump,
}

fn start_of(routed: &RowEvent, kind: StartKind) -> Decision {
    let event = &routed.event;
    let (number, title, branch, url) = (
        event.number.unwrap_or_default(),
        event.title.clone().unwrap_or_default(),
        event.branch.clone(),
        event.url.clone(),
    );
    let action = match kind {
        StartKind::Review => Action::StartReview {
            number,
            title,
            branch,
            url,
        },
        StartKind::Bump => Action::StartBump {
            number,
            title,
            branch,
            url,
        },
    };
    Decision {
        row: routed.row,
        action,
    }
}

fn actions_of(routed: &RowEvent, pr: &PrRound, facts: &Facts) -> Vec<Action> {
    let action = match (routed.event.kind, facts.hub_mode) {
        (EventKind::Todo, HubMode::Auto) => todo_action(routed, pr, facts),
        (EventKind::Todo, HubMode::Manual) => manual_todo_action(routed, facts),
        (EventKind::Opened, HubMode::Auto) => opened_action(routed, pr),
        (EventKind::TrunkFailed, HubMode::Auto) => return trunk_failed_actions(&routed.event),
        (EventKind::Opened | EventKind::TrunkFailed, HubMode::Manual) => Action::Dismiss,
        (EventKind::PullBlocked, HubMode::Auto | HubMode::Manual) => pull_blocked_action(),
        (EventKind::Note, HubMode::Auto | HubMode::Manual) => note_action(),
        (EventKind::Reaction, HubMode::Auto | HubMode::Manual) => reaction_action(),
        (
            EventKind::Pipeline
            | EventKind::Comment
            | EventKind::OwnComment
            | EventKind::Approved
            | EventKind::Unapproved
            | EventKind::Draft
            | EventKind::Ready
            | EventKind::Title
            | EventKind::Description
            | EventKind::Labels
            | EventKind::Conflict
            | EventKind::Mergeable
            | EventKind::Merged
            | EventKind::Closed
            | EventKind::Unaddressed
            | EventKind::Pushed
            | EventKind::NoPipeline
            | EventKind::Resolved,
            HubMode::Auto | HubMode::Manual,
        ) => worktree_item_action(facts),
    };
    vec![action]
}

fn start_on(routed: &RowEvent, pr: &PrRound) -> Option<Action> {
    pr.start
        .as_ref()
        .filter(|start| start.row == routed.row)
        .map(|start| start.action.clone())
}

fn todo_action(routed: &RowEvent, pr: &PrRound, facts: &Facts) -> Action {
    if let Some(start) = start_on(routed, pr) {
        return start;
    }
    let event = &routed.event;
    let Some(author) = &pr.author else {
        // The agent got the first event of a released request.
        return match is_released(event) {
            true => Action::ReportOnly { cell: None },
            false => Action::AskAgent,
        };
    };
    if pr.start.is_some() {
        return Action::Dismiss;
    }
    if !is_review_request(event) {
        return Action::ReportOnly { cell: None };
    }
    let reviewed = event.number.and_then(|number| facts.reviewed.get(&number));
    match (reviewed, is_released(event) || is_bot(author)) {
        (Some(path), _) => Action::ReportOnly {
            cell: Some(format!("Already reviewed: {}", path.display())),
        },
        (None, false) => Action::ReportOnly {
            cell: Some(WAIT_CELL.to_string()),
        },
        (None, true) => Action::ReportOnly { cell: None },
    }
}

/// The user starts each agent: a review request is a row, also for a bot PR.
fn manual_todo_action(routed: &RowEvent, facts: &Facts) -> Action {
    let event = &routed.event;
    if !is_review_request(event) {
        return Action::ReportOnly { cell: None };
    }
    // A release also gives the cell, because a request held in auto mode has the wait cell.
    let cell = match event.number.and_then(|number| facts.reviewed.get(&number)) {
        Some(path) => format!("Already reviewed: {}", path.display()),
        None => REQUESTED_CELL.to_string(),
    };
    Action::ReportOnly { cell: Some(cell) }
}

fn opened_action(routed: &RowEvent, pr: &PrRound) -> Action {
    if let Some(start) = start_on(routed, pr) {
        return start;
    }
    match pr.author {
        Some(_) => Action::Dismiss,
        None => Action::AskAgent,
    }
}

const RUNNER_REASONS: [&str; 4] = [
    "runner_system_failure",
    "stuck_or_timeout_failure",
    "scheduler_failure",
    "api_failure",
];

fn is_runner_failure(job: &FailedJob) -> bool {
    job.failure_reason
        .as_deref()
        .is_some_and(|reason| RUNNER_REASONS.contains(&reason))
}

fn pipeline_id(event: &Event) -> Option<u64> {
    event
        .detail
        .strip_prefix("pipeline ")?
        .strip_suffix(" failed")?
        .parse()
        .ok()
}

fn trunk_failed_actions(event: &Event) -> Vec<Action> {
    let (Some(failed), Some(pipeline)) = (event.failed.as_deref(), pipeline_id(event)) else {
        return vec![Action::AskAgent];
    };
    let mut actions: Vec<Action> = failed
        .iter()
        .filter(|job| is_runner_failure(job))
        .map(|job| Action::RetryJob {
            job: job.clone(),
            branch: event.branch.clone(),
            pipeline,
            url: event.url.clone(),
        })
        .collect();
    if actions.is_empty() || !failed.iter().all(is_runner_failure) {
        actions.push(Action::AskAgent);
    }
    actions
}

fn pull_blocked_action() -> Action {
    Action::ReportOnly { cell: None }
}

fn note_action() -> Action {
    Action::ReportOnly { cell: None }
}

fn reaction_action() -> Action {
    Action::ReportOnly { cell: None }
}

/// These kinds come to the hub only as items of an own worktree.
fn worktree_item_action(facts: &Facts) -> Action {
    match facts.worktree {
        true => Action::ReportOnly { cell: None },
        false => Action::AskAgent,
    }
}

/// A handled row keeps all jobs, for the view.
pub fn narrow(events: &mut [RowEvent], handled: &[u64]) {
    let to_agent =
        |routed: &&mut RowEvent| routed.event.kind == EventKind::TrunkFailed && !handled.contains(&routed.row);
    for routed in events.iter_mut().filter(to_agent) {
        let Some(failed) = routed.event.failed.as_mut() else {
            continue;
        };
        failed.retain(|job| !is_runner_failure(job));
        let names: Vec<String> = failed.iter().map(|job| job.name.clone()).collect();
        if let Some(jobs) = routed.event.jobs.as_mut() {
            jobs.retain(|name| names.contains(name));
        }
    }
}

pub fn routing(decisions: &[Decision]) -> Routing {
    let mut routing = Routing::default();
    let mut asked = Vec::new();
    for decision in decisions {
        let row = decision.row;
        match &decision.action {
            Action::RetryJob { .. } => {
                if !routing.handled.contains(&row) {
                    routing.input.agent.push(row.into());
                    routing.handled.push(row);
                }
            }
            Action::ReportOnly { cell } => {
                if let Some(cell) = cell {
                    routing.input.cells.insert(row.to_string(), cell.clone().into());
                }
                routing.handled.push(row);
            }
            Action::Dismiss => {
                routing.input.dismiss.push(row.into());
                routing.handled.push(row);
            }
            Action::AskAgent => asked.push(row),
            Action::StartReview { .. } | Action::StartBump { .. } => {}
        }
    }
    // A row with a question for the agent is not handled, also with a retry.
    routing.handled.retain(|row| !asked.contains(row));
    routing
        .input
        .agent
        .retain(|row| row.as_u64().is_none_or(|row| !asked.contains(&row)));
    routing
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routed(kind: EventKind, row: u64) -> RowEvent {
        RowEvent {
            event: Event::new(kind, Some(5), Some("Add foo"), "u", "anna", "d", "foo"),
            row,
        }
    }

    fn action_of(event: RowEvent) -> Vec<Action> {
        decide(&[event], &Facts::default())
            .into_iter()
            .map(|decision| decision.action)
            .collect()
    }

    fn pr_event(kind: EventKind, detail: &str, author: Option<&str>, row: u64) -> RowEvent {
        RowEvent {
            event: Event {
                author: author.map(str::to_string),
                ..Event::new(
                    kind,
                    Some(5),
                    Some("Add foo"),
                    "https://g/pr/5",
                    "anna",
                    detail,
                    "ABC-1/foo",
                )
            },
            row,
        }
    }

    fn released(routed: RowEvent) -> RowEvent {
        RowEvent {
            event: Event {
                waited: Some(true),
                ..routed.event
            },
            ..routed
        }
    }

    fn wait_cell() -> Action {
        Action::ReportOnly {
            cell: Some(WAIT_CELL.to_string()),
        }
    }

    fn actions(events: &[RowEvent], facts: &Facts) -> Vec<(u64, Action)> {
        decide(events, facts)
            .into_iter()
            .map(|decision| (decision.row, decision.action))
            .collect()
    }

    fn start_review() -> Action {
        Action::StartReview {
            number: 5,
            title: "Add foo".to_string(),
            branch: "ABC-1/foo".to_string(),
            url: "https://g/pr/5".to_string(),
        }
    }

    fn start_bump() -> Action {
        Action::StartBump {
            number: 5,
            title: "Add foo".to_string(),
            branch: "ABC-1/foo".to_string(),
            url: "https://g/pr/5".to_string(),
        }
    }

    #[test]
    fn review_request_of_a_reviewed_pr_is_report_only_with_the_report() {
        let facts = Facts {
            reviewed: BTreeMap::from([(5, PathBuf::from("/r/2026-10-01-pr-5-x.md"))]),
            ..Facts::default()
        };
        let events = [pr_event(EventKind::Todo, "review_requested", Some("bob"), 1)];

        assert_eq!(
            actions(&events, &facts),
            [(
                1,
                Action::ReportOnly {
                    cell: Some("Already reviewed: /r/2026-10-01-pr-5-x.md".to_string())
                }
            )]
        );
    }

    #[test]
    fn review_request_of_a_person_waits() {
        let events = [pr_event(EventKind::Todo, "review_requested", Some("bob"), 1)];

        assert_eq!(actions(&events, &Facts::default()), [(1, wait_cell())]);
    }

    #[test]
    fn released_review_request_of_a_person_starts_a_review() {
        let events = [released(pr_event(EventKind::Todo, "review_requested", Some("bob"), 1))];

        assert_eq!(actions(&events, &Facts::default()), [(1, start_review())]);
    }

    #[test]
    fn released_review_request_of_a_reviewed_pr_is_report_only_with_the_report() {
        let facts = Facts {
            reviewed: BTreeMap::from([(5, PathBuf::from("/r/2026-10-01-pr-5-x.md"))]),
            ..Facts::default()
        };
        let events = [released(pr_event(EventKind::Todo, "review_requested", Some("bob"), 1))];

        assert_eq!(
            actions(&events, &facts),
            [(
                1,
                Action::ReportOnly {
                    cell: Some("Already reviewed: /r/2026-10-01-pr-5-x.md".to_string())
                }
            )]
        );
    }

    #[test]
    fn released_review_request_of_a_bot_pr_starts_no_bump() {
        let events = [released(pr_event(
            EventKind::Todo,
            "review_requested",
            Some("renovate"),
            1,
        ))];

        assert_eq!(
            actions(&events, &Facts::default()),
            [(1, Action::ReportOnly { cell: None })]
        );
    }

    #[test]
    fn released_review_request_with_no_author_is_report_only() {
        let events = [released(pr_event(EventKind::Todo, "review_requested", None, 1))];

        assert_eq!(
            actions(&events, &Facts::default()),
            [(1, Action::ReportOnly { cell: None })]
        );
    }

    #[test]
    fn opened_pr_of_a_bot_starts_a_bump() {
        let events = [pr_event(EventKind::Opened, "opened", Some("renovate-bot"), 1)];

        assert_eq!(actions(&events, &Facts::default()), [(1, start_bump())]);
    }

    #[test]
    fn todo_of_a_bot_pr_starts_a_bump() {
        let events = [pr_event(EventKind::Todo, "mentioned", Some("dependabot[bot]"), 1)];

        assert_eq!(actions(&events, &Facts::default()), [(1, start_bump())]);
    }

    #[test]
    fn opened_pr_of_a_person_is_dismissed() {
        let events = [pr_event(EventKind::Opened, "opened", Some("bob"), 1)];

        assert_eq!(actions(&events, &Facts::default()), [(1, Action::Dismiss)]);
    }

    #[test]
    fn other_todo_is_report_only() {
        let events = [pr_event(EventKind::Todo, "mentioned", Some("bob"), 1)];

        assert_eq!(
            actions(&events, &Facts::default()),
            [(1, Action::ReportOnly { cell: None })]
        );
    }

    #[test]
    fn pr_event_with_no_author_asks_the_agent() {
        let events = [
            pr_event(EventKind::Todo, "review_requested", None, 1),
            pr_event(EventKind::Opened, "opened", None, 2),
        ];

        assert_eq!(
            actions(&events, &Facts::default()),
            [(1, Action::AskAgent), (2, Action::AskAgent)]
        );
    }

    #[test]
    fn bot_pr_with_review_request_starts_a_bump() {
        let events = [pr_event(EventKind::Todo, "review_requested", Some("renovate"), 1)];

        assert_eq!(actions(&events, &Facts::default()), [(1, start_bump())]);
    }

    #[test]
    fn opened_and_todo_of_one_pr_give_one_action() {
        let review = [
            pr_event(EventKind::Opened, "opened", Some("bob"), 1),
            pr_event(EventKind::Todo, "review_requested", Some("bob"), 2),
        ];
        let bump = [
            pr_event(EventKind::Todo, "review_requested", None, 1),
            pr_event(EventKind::Opened, "opened", Some("renovate-bot"), 2),
        ];

        assert_eq!(
            actions(&review, &Facts::default()),
            [(1, Action::Dismiss), (2, wait_cell())]
        );
        assert_eq!(
            actions(&bump, &Facts::default()),
            [(1, Action::Dismiss), (2, start_bump())]
        );
    }

    #[test]
    fn read_facts_finds_the_first_review_report_of_each_pr() {
        let reviews = std::env::temp_dir().join(format!("watchd-router-{}-reviews", std::process::id()));
        let _ = std::fs::remove_dir_all(&reviews);
        std::fs::create_dir_all(&reviews).unwrap();
        for name in [
            "2026-10-02-pr-5-b.md",
            "2026-10-01-pr-5-a.md",
            "2026-10-01-pr-55-c.md",
            "x-pr-6-y.txt",
        ] {
            std::fs::write(reviews.join(name), "").unwrap();
        }
        let events = [
            pr_event(EventKind::Todo, "review_requested", Some("bob"), 1),
            RowEvent {
                event: Event::new(EventKind::Opened, Some(6), None, "u", "bob", "opened", "b"),
                row: 2,
            },
        ];

        let facts = read_facts(&reviews, &events);

        assert_eq!(
            facts.reviewed,
            BTreeMap::from([(5, reviews.join("2026-10-01-pr-5-a.md"))])
        );
    }

    fn failed_job(id: u64, name: &str, reason: &str) -> FailedJob {
        FailedJob {
            id,
            name: name.to_string(),
            failure_reason: Some(reason.to_string()),
        }
    }

    fn trunk_failed(jobs: Vec<FailedJob>) -> RowEvent {
        RowEvent {
            event: Event {
                jobs: Some(jobs.iter().map(|job| job.name.clone()).collect()),
                failed: Some(jobs),
                item: Some("trunk-failed:main".to_string()),
                ..Event::new(
                    EventKind::TrunkFailed,
                    None,
                    None,
                    "https://g/-/pipelines/7",
                    "",
                    "pipeline 7 failed",
                    "main",
                )
            },
            row: 3,
        }
    }

    fn retry(job: FailedJob) -> Action {
        Action::RetryJob {
            job,
            branch: "main".to_string(),
            pipeline: 7,
            url: "https://g/-/pipelines/7".to_string(),
        }
    }

    #[test]
    fn trunk_failed_retries_runner_jobs_and_asks_for_the_rest() {
        let build = failed_job(11, "build", "runner_system_failure");
        let lint = failed_job(12, "lint", "script_failure");
        let test = failed_job(13, "test", "stuck_or_timeout_failure");
        let events = [trunk_failed(vec![build.clone(), lint.clone(), test.clone()])];

        let decisions = decide(&events, &Facts::default());

        let actions: Vec<(u64, Action)> = decisions.iter().map(|d| (d.row, d.action.clone())).collect();
        assert_eq!(actions, [(3, retry(build)), (3, retry(test)), (3, Action::AskAgent)]);
        assert!(routing(&decisions).handled.is_empty());
        let mut agent = events.to_vec();
        narrow(&mut agent, &[]);
        assert_eq!(agent[0].event.jobs, Some(vec!["lint".to_string()]));
        assert_eq!(agent[0].event.failed, Some(vec![lint]));
    }

    #[test]
    fn trunk_failed_with_only_runner_jobs_is_an_agent_row() {
        let events = [trunk_failed(vec![failed_job(11, "build", "api_failure")])];

        let routing = routing(&decide(&events, &Facts::default()));

        assert_eq!(routing.handled, [3]);
        assert_eq!(routing.input.agent, [serde_json::json!(3)]);
    }

    #[test]
    fn pull_blocked_is_report_only() {
        assert_eq!(
            action_of(routed(EventKind::PullBlocked, 1)),
            [Action::ReportOnly { cell: None }]
        );
    }

    #[test]
    fn note_and_reaction_are_report_only() {
        assert_eq!(
            action_of(routed(EventKind::Note, 1)),
            [Action::ReportOnly { cell: None }]
        );
        assert_eq!(
            action_of(routed(EventKind::Reaction, 1)),
            [Action::ReportOnly { cell: None }]
        );
    }

    #[test]
    fn trunk_failed_asks_the_agent() {
        assert_eq!(action_of(routed(EventKind::TrunkFailed, 1)), [Action::AskAgent]);
    }

    #[test]
    fn todo_asks_the_agent() {
        assert_eq!(action_of(routed(EventKind::Todo, 1)), [Action::AskAgent]);
    }

    fn manual() -> Facts {
        Facts {
            hub_mode: HubMode::Manual,
            ..Facts::default()
        }
    }

    fn requested_cell() -> Action {
        Action::ReportOnly {
            cell: Some(REQUESTED_CELL.to_string()),
        }
    }

    #[test]
    fn manual_review_request_of_a_person_is_a_requested_row() {
        let events = [pr_event(EventKind::Todo, "review_requested", Some("anna"), 1)];

        assert_eq!(actions(&events, &manual()), [(1, requested_cell())]);
    }

    #[test]
    fn manual_review_request_of_a_bot_is_a_requested_row() {
        let events = [pr_event(EventKind::Todo, "review_requested", Some("renovate-bot"), 1)];

        assert_eq!(actions(&events, &manual()), [(1, requested_cell())]);
    }

    #[test]
    fn manual_released_request_is_a_requested_row() {
        let events = [released(pr_event(EventKind::Todo, "review_requested", Some("anna"), 1))];

        assert_eq!(actions(&events, &manual()), [(1, requested_cell())]);
    }

    #[test]
    fn manual_review_request_with_a_report_keeps_already_reviewed() {
        let facts = Facts {
            reviewed: BTreeMap::from([(5, PathBuf::from("/r/2026-10-01-pr-5-x.md"))]),
            ..manual()
        };
        let events = [pr_event(EventKind::Todo, "review_requested", Some("anna"), 1)];

        assert_eq!(
            actions(&events, &facts),
            [(
                1,
                Action::ReportOnly {
                    cell: Some("Already reviewed: /r/2026-10-01-pr-5-x.md".to_string())
                }
            )]
        );
    }

    #[test]
    fn manual_opened_bump_pr_is_dismissed() {
        let events = [pr_event(EventKind::Opened, "opened", Some("renovate-bot"), 1)];

        assert_eq!(actions(&events, &manual()), [(1, Action::Dismiss)]);
    }

    #[test]
    fn manual_trunk_failed_is_dismissed() {
        let runner = [trunk_failed(vec![failed_job(11, "build", "api_failure")])];
        let script = [trunk_failed(vec![failed_job(12, "test", "script_failure")])];

        assert_eq!(actions(&runner, &manual()), [(3, Action::Dismiss)]);
        assert_eq!(actions(&script, &manual()), [(3, Action::Dismiss)]);
    }

    #[test]
    fn manual_todo_with_no_review_request_is_a_row() {
        let events = [pr_event(EventKind::Todo, "mentioned", Some("anna"), 1)];

        assert_eq!(actions(&events, &manual()), [(1, Action::ReportOnly { cell: None })]);
    }
}
