//! `decide` is a pure fixed rule for each event, and `execute` runs the side effects.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::config::{Bots, Matcher, PrFiles, Route, Routes, fill, glob_matches};
use crate::core::items::RowEvent;
use crate::core::watches::HubMode;
use crate::forge::ci::FailureClass;
use crate::forge::commands::is_commit;
use crate::forge::event::{Ask, Event, EventKind, FailedJob};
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
        ci: String,
        url: String,
    },
    StartRoute(RouteStart),
    ReportOnly {
        cell: Option<String>,
    },
    Dismiss,
    AskAgent,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RouteStart {
    pub route: String,
    pub number: Option<u64>,
    /// The title of the workspace. It also gives the name of a new branch.
    pub title: String,
    /// The value of `{title}`: empty for a CI run.
    pub pr_title: String,
    pub branch: String,
    pub url: String,
}

impl Action {
    pub fn route_start(&self) -> Option<RouteStart> {
        let (route, number, title, branch, url) = match self {
            Action::StartReview {
                number,
                title,
                branch,
                url,
            } => ("review", number, title, branch, url),
            Action::StartBump {
                number,
                title,
                branch,
                url,
            } => ("bump", number, title, branch, url),
            Action::StartRoute(start) => return Some(start.clone()),
            Action::RetryJob { .. } | Action::ReportOnly { .. } | Action::Dismiss | Action::AskAgent => return None,
        };
        Some(RouteStart {
            route: route.to_string(),
            number: Some(*number),
            title: title.clone(),
            pr_title: title.clone(),
            branch: branch.clone(),
            url: url.clone(),
        })
    }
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
    pub routes: Routes,
    pub bots: Bots,
    /// The route and PR of each route start or ask of the hub.
    pub started: BTreeSet<(String, u64)>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Routing {
    pub input: ReportInput,
    pub handled: Vec<u64>,
    /// Not in the file of the handled rows, because the inbox event of the row has the ask.
    #[serde(skip)]
    pub asks: BTreeMap<u64, Ask>,
    #[serde(skip)]
    pub started: Vec<(String, u64)>,
}

/// The first file of `files` for the number of a PR wins.
pub fn read_facts(files: &[PrFiles], events: &[RowEvent]) -> Facts {
    let folders: Vec<(&PrFiles, Vec<String>)> = files
        .iter()
        .map(|files| {
            let mut names: Vec<String> = std::fs::read_dir(&files.folder)
                .map(|entries| {
                    entries
                        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
                        .collect()
                })
                .unwrap_or_default();
            names.sort();
            (files, names)
        })
        .collect();
    let review = |number: u64| {
        folders.iter().find_map(|(files, names)| {
            let pattern = fill(&files.name, &[("number", &number.to_string())]).ok()?;
            let name = names.iter().find(|name| glob_matches(&pattern, name))?;
            Some(files.folder.join(name))
        })
    };
    Facts {
        reviewed: events
            .iter()
            .filter_map(|routed| routed.event.number)
            .filter_map(|number| Some((number, review(number)?)))
            .collect(),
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

    /// A row with a question for the agent is not handled, also with a retry.
    fn leave_to_agent(&mut self, asked: &[u64]) {
        self.handled.retain(|row| !asked.contains(row));
        let is_asked = |row: &serde_json::Value| row.as_u64().is_some_and(|row| asked.contains(&row));
        self.input.agent.retain(|row| !is_asked(row));
    }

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
            ..Routing::default()
        }
    }
}

/// A custom route matches before the built-in actions, so its events do not count for them.
pub fn decide(events: &[RowEvent], facts: &Facts) -> Vec<Decision> {
    let matched: Vec<Option<(&str, u64)>> = events
        .iter()
        .map(|routed| Some((match_route(&routed.event, &facts.routes)?, routed.event.number?)))
        .collect();
    // A route with a PR match takes the whole PR, also after the round of its start: the other
    // events of the PR start no built-in agent.
    let pr_taken: BTreeSet<u64> = matched
        .iter()
        .flatten()
        .copied()
        .chain(facts.started.iter().map(|(name, number)| (name.as_str(), *number)))
        .filter(|(name, _)| match facts.routes.get(name).and_then(Route::matcher) {
            Some(Matcher::Pr { .. }) => true,
            Some(Matcher::Label(_) | Matcher::Comment { .. } | Matcher::TrunkJob(_) | Matcher::Cron(_)) | None => false,
        })
        .map(|(_, number)| number)
        .collect();
    let taken = |routed: &RowEvent| routed.event.number.is_some_and(|number| pr_taken.contains(&number));
    let built_in: Vec<&RowEvent> = events
        .iter()
        .zip(&matched)
        .filter(|(routed, route)| route.is_none() && !taken(routed))
        .map(|(routed, _)| routed)
        .collect();
    let mut prs: BTreeMap<u64, PrRound> = BTreeMap::new();
    for number in built_in.iter().filter_map(|routed| routed.event.number) {
        prs.entry(number).or_insert_with(|| {
            let of_pr: Vec<&RowEvent> = built_in
                .iter()
                .filter(|routed| routed.event.number == Some(number))
                .copied()
                .collect();
            pr_round(&of_pr, facts)
        });
    }
    let no_pr = PrRound::default();
    let mut started = facts.started.clone();
    let mut decisions = Vec::new();
    for (routed, route) in events.iter().zip(matched) {
        let actions = match route {
            Some((route, number)) => vec![route_action(&routed.event, route, number, facts.hub_mode, &mut started)],
            None if taken(routed) => vec![Action::Dismiss],
            None => {
                let pr = routed
                    .event
                    .number
                    .and_then(|number| prs.get(&number))
                    .unwrap_or(&no_pr);
                actions_of(routed, pr, facts)
            }
        };
        decisions.extend(actions.into_iter().map(|action| Decision {
            row: routed.row,
            action,
        }));
    }
    decisions
}

/// The first custom route by name with a match of the event. A label event has the detail
/// `+<label>`, or a list such as `+a, -b` for a watched MR. `author` with a comment is the author
/// of the comment. `branch` and `author` with no comment are those of the PR, at the `opened`
/// event.
pub fn match_route<'a>(event: &Event, routes: &'a Routes) -> Option<&'a str> {
    routes.custom().find_map(|(name, route)| {
        let matches = match route.matcher()? {
            Matcher::Label(label) => {
                event.kind == EventKind::Labels
                    && event
                        .detail
                        .split(", ")
                        .any(|change| change.strip_prefix('+') == Some(label.as_str()))
            }
            Matcher::Comment { regex, author } => {
                event.body.as_deref().is_some_and(|body| regex.is_match(body))
                    && author.is_none_or(|author| author == event.actor)
            }
            Matcher::Pr { author, branch } => {
                event.kind == EventKind::Opened
                    && branch.is_none_or(|glob| glob_matches(&glob, &event.branch))
                    && author.is_none_or(|glob| {
                        event
                            .author
                            .as_deref()
                            .is_some_and(|author| glob_matches(&glob, author))
                    })
            }
            Matcher::TrunkJob(_) | Matcher::Cron(_) => false,
        };
        matches.then_some(name)
    })
}

/// Each PR starts each route one time: `started` has the pairs of the hub state and of the round.
fn route_action(
    event: &Event,
    route: &str,
    number: u64,
    hub_mode: HubMode,
    started: &mut BTreeSet<(String, u64)>,
) -> Action {
    if !started.insert((route.to_string(), number)) {
        return Action::ReportOnly { cell: None };
    }
    match hub_mode {
        HubMode::Auto => Action::StartRoute(RouteStart {
            route: route.to_string(),
            number: Some(number),
            title: format!("route {route} mr {number}"),
            pr_title: event.title.clone().unwrap_or_default(),
            branch: event.branch.clone(),
            url: event.url.clone(),
        }),
        HubMode::Manual => matched_cell(route),
    }
}

fn matched_cell(route: &str) -> Action {
    Action::ReportOnly {
        cell: Some(format!("Route {route} matched")),
    }
}

/// One agent at most for each PR in a forge round.
#[derive(Default)]
struct PrRound {
    author: Option<String>,
    start: Option<Decision>,
}

pub const REQUESTED_CELL: &str = "Review requested";

const WAIT_CELL: &str = "Review waits: starts at the next check if the PR is not a draft";

/// The hub gives a review request a second event, its release, after the wait.
fn is_released(event: &Event) -> bool {
    event.waited == Some(true)
}

fn pr_round(events: &[&RowEvent], facts: &Facts) -> PrRound {
    let author = events.iter().find_map(|routed| routed.event.author.clone());
    let start = match author.as_deref() {
        None => None,
        Some(author) if facts.bots.contain(author) => match facts.routes.is_on("bump") {
            true => events
                .iter()
                .find(|routed| routed.event.kind == EventKind::Opened)
                .or(events.iter().find(|routed| !is_released(&routed.event)))
                .map(|routed| start_of(routed, StartKind::Bump)),
            false => None,
        },
        Some(_) if !facts.routes.is_on("review") => None,
        Some(_) => events
            .iter()
            .find(|routed| routed.event.is_review_request() && is_released(&routed.event))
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
        (EventKind::TrunkFailed, HubMode::Auto) => return trunk_failed_actions(&routed.event, &facts.routes),
        (EventKind::TrunkFailed, HubMode::Manual) => manual_trunk_failed_action(&routed.event, &facts.routes),
        (EventKind::Opened, HubMode::Manual) => Action::Dismiss,
        (EventKind::Scheduled, HubMode::Auto) => scheduled_action(&routed.event),
        // A route is not due for a hub in manual mode.
        (EventKind::Scheduled, HubMode::Manual) => Action::ReportOnly { cell: None },
        (EventKind::PullBlocked | EventKind::Notice | EventKind::Reaction, HubMode::Auto | HubMode::Manual) => {
            Action::ReportOnly { cell: None }
        }
        (EventKind::Comment, HubMode::Auto | HubMode::Manual) if routed.event.is_hub_comment() => {
            Action::ReportOnly { cell: None }
        }
        (
            EventKind::Ci
            | EventKind::Comment
            | EventKind::OwnComment
            | EventKind::Approved
            | EventKind::Unapproved
            | EventKind::Assigned
            | EventKind::Unassigned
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
            | EventKind::NoCi
            | EventKind::Resolved,
            HubMode::Auto | HubMode::Manual,
        ) => worktree_item_action(facts),
    };
    vec![action]
}

/// The title has the due time, so that each start gets its own branch.
fn scheduled_action(event: &Event) -> Action {
    let route = event.route.clone().unwrap_or_default();
    Action::StartRoute(RouteStart {
        title: format!("route {route} at {}", event.detail.replace(':', "")),
        route,
        number: None,
        pr_title: String::new(),
        branch: String::new(),
        url: String::new(),
    })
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
    if !event.is_review_request() {
        return Action::ReportOnly { cell: None };
    }
    let reviewed = event.number.and_then(|number| facts.reviewed.get(&number));
    match (reviewed, is_released(event) || facts.bots.contain(author)) {
        (Some(path), _) => Action::ReportOnly {
            cell: Some(format!("Already reviewed: {}", path.display())),
        },
        (None, false) => {
            let cell = match facts.routes.is_on("review") {
                true => WAIT_CELL,
                false => REQUESTED_CELL,
            };
            Action::ReportOnly {
                cell: Some(cell.to_string()),
            }
        }
        (None, true) => Action::ReportOnly { cell: None },
    }
}

/// The user starts each agent: a review request is a row, also for a bot PR.
fn manual_todo_action(routed: &RowEvent, facts: &Facts) -> Action {
    let event = &routed.event;
    if !event.is_review_request() {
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

fn is_runner_failure(job: &FailedJob) -> bool {
    job.failure_class == FailureClass::Runner
}

fn job_route<'a>(job: &str, routes: &'a Routes) -> Option<&'a str> {
    routes.custom().find_map(|(name, route)| match route.matcher()? {
        Matcher::TrunkJob(glob) => glob_matches(&glob, job).then_some(name),
        Matcher::Label(_) | Matcher::Comment { .. } | Matcher::Cron(_) | Matcher::Pr { .. } => None,
    })
}

/// The names of the failed jobs that the runner retry does not take. A failure with no job, for
/// example of a check of another app, is only in `jobs`.
fn other_failures(event: &Event) -> Vec<&str> {
    let failed = event.failed.as_deref().unwrap_or_default();
    let with_no_job = event.jobs.iter().flatten().map(String::as_str);
    let with_no_job = with_no_job.filter(|name| failed.iter().all(|job| job.name != *name));
    let jobs = failed.iter().filter(|job| !is_runner_failure(job));
    jobs.map(|job| job.name.as_str()).chain(with_no_job).collect()
}

/// The custom route of a CI run: the route of each of its `failures`. Jobs of two routes, or a job of
/// no route, can have one cause, so the CI run goes to `debug` and its triage.
fn ci_route<'a>(failures: &[&str], routes: &'a Routes) -> Option<&'a str> {
    let mut job_routes = failures.iter().map(|name| job_route(name, routes));
    let first = job_routes.next()??;
    job_routes.all(|route| route == Some(first)).then_some(first)
}

/// The text of a CI id in a title, which gives the branch name. A full commit SHA has no place there.
fn short_ci(ci: &str) -> &str {
    match is_commit(ci) {
        true => &ci[..8],
        false => ci,
    }
}

fn trunk_failed_actions(event: &Event, routes: &Routes) -> Vec<Action> {
    let (Some(failed), Some(ci)) = (event.failed.as_deref(), event.ci.as_deref()) else {
        return vec![Action::AskAgent];
    };
    let mut actions: Vec<Action> = failed
        .iter()
        .filter(|job| is_runner_failure(job))
        .map(|job| Action::RetryJob {
            job: job.clone(),
            branch: event.branch.clone(),
            ci: ci.to_string(),
            url: event.url.clone(),
        })
        .collect();
    let failures = other_failures(event);
    if !failures.is_empty() || actions.is_empty() {
        let (route, title) = match ci_route(&failures, routes) {
            Some(route) => (route, format!("route {route} ci {}", short_ci(ci))),
            None if routes.is_on("debug") => ("debug", format!("debug {} ci {}", event.branch, short_ci(ci))),
            None => {
                if actions.is_empty() {
                    actions.push(Action::ReportOnly { cell: None });
                }
                return actions;
            }
        };
        actions.push(Action::StartRoute(RouteStart {
            route: route.to_string(),
            number: None,
            title,
            pr_title: String::new(),
            branch: event.branch.clone(),
            url: event.url.clone(),
        }));
    }
    actions
}

fn manual_trunk_failed_action(event: &Event, routes: &Routes) -> Action {
    match ci_route(&other_failures(event), routes) {
        Some(route) => matched_cell(route),
        None => Action::Dismiss,
    }
}

/// These kinds come to the hub only as items of an own worktree.
fn worktree_item_action(facts: &Facts) -> Action {
    match facts.worktree {
        true => Action::ReportOnly { cell: None },
        false => Action::AskAgent,
    }
}

/// The agent gets the jobs of `debug`: no runner retry and no custom route. A handled row keeps all
/// jobs, for the view.
pub fn narrow(events: &mut [RowEvent], handled: &[u64]) {
    let to_agent =
        |routed: &&mut RowEvent| routed.event.kind == EventKind::TrunkFailed && !handled.contains(&routed.row);
    for routed in events.iter_mut().filter(to_agent) {
        let names: Vec<String> = other_failures(&routed.event).into_iter().map(str::to_string).collect();
        let Some(failed) = routed.event.failed.as_mut() else {
            continue;
        };
        failed.retain(|job| !is_runner_failure(job));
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
            Action::StartReview { .. } | Action::StartBump { .. } | Action::StartRoute(_) => {}
        }
    }
    routing.leave_to_agent(&asked);
    routing
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{Config, Match, Route};

    fn routed(kind: EventKind, row: u64) -> RowEvent {
        RowEvent {
            event: Event::new(kind, Some(5), Some("Add foo"), "u", "anna", "d", "foo"),
            row,
        }
    }

    fn action_of(event: RowEvent) -> Vec<Action> {
        decide(&[event], &facts())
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

    fn facts() -> Facts {
        let config = Config::with_agents();
        Facts {
            bots: config.bots,
            routes: config.routes,
            ..Facts::default()
        }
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
            ..facts()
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

        assert_eq!(actions(&events, &facts()), [(1, wait_cell())]);
    }

    #[test]
    fn released_review_request_of_a_person_starts_a_review() {
        let events = [released(pr_event(EventKind::Todo, "review_requested", Some("bob"), 1))];

        assert_eq!(actions(&events, &facts()), [(1, start_review())]);
    }

    #[test]
    fn released_review_request_of_a_reviewed_pr_is_report_only_with_the_report() {
        let facts = Facts {
            reviewed: BTreeMap::from([(5, PathBuf::from("/r/2026-10-01-pr-5-x.md"))]),
            ..facts()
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

        assert_eq!(actions(&events, &facts()), [(1, Action::ReportOnly { cell: None })]);
    }

    #[test]
    fn released_review_request_with_no_author_is_report_only() {
        let events = [released(pr_event(EventKind::Todo, "review_requested", None, 1))];

        assert_eq!(actions(&events, &facts()), [(1, Action::ReportOnly { cell: None })]);
    }

    #[test]
    fn opened_pr_of_a_bot_starts_a_bump() {
        let events = [pr_event(EventKind::Opened, "opened", Some("renovate-bot"), 1)];

        assert_eq!(actions(&events, &facts()), [(1, start_bump())]);
    }

    #[test]
    fn author_route_takes_an_opened_bot_pr_before_bump() {
        let facts = with_routes(vec![("copy", author_match("renovate*"))]);
        let events = [pr_event(EventKind::Opened, "opened", Some("renovate-bot"), 1)];

        let decisions = actions(&events, &facts);

        assert!(
            matches!(decisions.as_slice(), [(1, Action::StartRoute(start))] if start.route == "copy"),
            "{decisions:?}"
        );
    }

    #[test]
    fn author_route_takes_the_other_events_of_the_pr() {
        let facts = with_routes(vec![("copy", author_match("renovate*"))]);
        let events = [
            pr_event(EventKind::Opened, "opened", Some("renovate-bot"), 1),
            pr_event(EventKind::Todo, "mentioned", Some("renovate-bot"), 2),
        ];

        let decisions = actions(&events, &facts);

        assert!(
            matches!(decisions.as_slice(), [(1, Action::StartRoute(_)), (2, Action::Dismiss)]),
            "{decisions:?}"
        );
    }

    #[test]
    fn author_route_takes_the_events_of_a_later_round() {
        let facts = Facts {
            started: BTreeSet::from([("copy".to_string(), 5)]),
            ..with_routes(vec![("copy", author_match("renovate*"))])
        };
        let events = [pr_event(EventKind::Todo, "mentioned", Some("renovate-bot"), 1)];

        assert_eq!(actions(&events, &facts), [(1, Action::Dismiss)]);
    }

    #[test]
    fn branch_route_takes_an_opened_bot_pr_before_bump() {
        let facts = with_routes(vec![("major", branch_match("ABC-1/*", None))]);
        let events = [pr_event(EventKind::Opened, "opened", Some("renovate-bot"), 1)];

        let decisions = actions(&events, &facts);

        assert!(
            matches!(decisions.as_slice(), [(1, Action::StartRoute(start))] if start.route == "major"),
            "{decisions:?}"
        );
    }

    #[test]
    fn branch_route_with_no_event_author_starts_the_route() {
        let facts = with_routes(vec![("major", branch_match("ABC-1/*", None))]);
        let events = [pr_event(EventKind::Opened, "opened", None, 1)];

        let decisions = actions(&events, &facts);

        assert!(
            matches!(decisions.as_slice(), [(1, Action::StartRoute(_))]),
            "{decisions:?}"
        );
    }

    #[test]
    fn branch_and_author_route_starts_only_if_both_match() {
        let opened = |author| [pr_event(EventKind::Opened, "opened", author, 1)];
        let both = with_routes(vec![("major", branch_match("ABC-1/*", Some("renovate*")))]);
        let other_branch = with_routes(vec![("major", branch_match("renovate/*", Some("renovate*")))]);

        let decisions = actions(&opened(Some("renovate-bot")), &both);

        assert!(
            matches!(decisions.as_slice(), [(1, Action::StartRoute(_))]),
            "{decisions:?}"
        );
        assert_eq!(actions(&opened(Some("bob")), &both), [(1, Action::Dismiss)]);
        assert_eq!(actions(&opened(None), &both), [(1, Action::AskAgent)]);
        assert_eq!(
            actions(&opened(Some("renovate-bot")), &other_branch),
            [(1, start_bump())]
        );
    }

    #[test]
    fn branch_route_takes_the_other_events_of_the_pr() {
        let facts = with_routes(vec![("major", branch_match("ABC-1/*", None))]);
        let events = [
            pr_event(EventKind::Opened, "opened", Some("bob"), 1),
            released(pr_event(EventKind::Todo, "review_requested", Some("bob"), 2)),
        ];

        let decisions = actions(&events, &facts);

        assert!(
            matches!(decisions.as_slice(), [(1, Action::StartRoute(_)), (2, Action::Dismiss)]),
            "{decisions:?}"
        );
    }

    #[test]
    fn branch_route_takes_the_events_of_a_later_round() {
        let facts = Facts {
            started: BTreeSet::from([("major".to_string(), 5)]),
            ..with_routes(vec![("major", branch_match("ABC-1/*", None))])
        };
        let review = [released(pr_event(EventKind::Todo, "review_requested", Some("bob"), 1))];
        let mention = [pr_event(EventKind::Todo, "mentioned", Some("renovate-bot"), 1)];

        assert_eq!(actions(&review, &facts), [(1, Action::Dismiss)]);
        assert_eq!(actions(&mention, &facts), [(1, Action::Dismiss)]);
    }

    #[test]
    fn custom_bot_author_starts_a_bump() {
        let facts = Facts {
            bots: Bots {
                authors: vec!["copy-bot".to_string()],
            },
            ..facts()
        };
        let events = [pr_event(EventKind::Opened, "opened", Some("Copy-Bot"), 1)];

        assert_eq!(actions(&events, &facts), [(1, start_bump())]);
    }

    #[test]
    fn todo_of_a_bot_pr_starts_a_bump() {
        let events = [pr_event(EventKind::Todo, "mentioned", Some("dependabot[bot]"), 1)];

        assert_eq!(actions(&events, &facts()), [(1, start_bump())]);
    }

    #[test]
    fn opened_pr_of_a_person_is_dismissed() {
        let events = [pr_event(EventKind::Opened, "opened", Some("bob"), 1)];

        assert_eq!(actions(&events, &facts()), [(1, Action::Dismiss)]);
    }

    #[test]
    fn other_todo_is_report_only() {
        let events = [pr_event(EventKind::Todo, "mentioned", Some("bob"), 1)];

        assert_eq!(actions(&events, &facts()), [(1, Action::ReportOnly { cell: None })]);
    }

    #[test]
    fn pr_event_with_no_author_asks_the_agent() {
        let events = [
            pr_event(EventKind::Todo, "review_requested", None, 1),
            pr_event(EventKind::Opened, "opened", None, 2),
        ];

        assert_eq!(
            actions(&events, &facts()),
            [(1, Action::AskAgent), (2, Action::AskAgent)]
        );
    }

    #[test]
    fn bot_pr_with_review_request_starts_a_bump() {
        let events = [pr_event(EventKind::Todo, "review_requested", Some("renovate"), 1)];

        assert_eq!(actions(&events, &facts()), [(1, start_bump())]);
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

        assert_eq!(actions(&review, &facts()), [(1, Action::Dismiss), (2, wait_cell())]);
        assert_eq!(actions(&bump, &facts()), [(1, Action::Dismiss), (2, start_bump())]);
    }

    #[test]
    fn read_facts_finds_the_first_review_report_of_each_pr() {
        let reviews = crate::scratch::Scratch::new("router", "reviews");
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

        let files = PrFiles {
            folder: reviews.to_path_buf(),
            name: "*-pr-{number}-*.md".to_string(),
        };
        let facts = read_facts(&[files], &events);

        assert_eq!(
            facts.reviewed,
            BTreeMap::from([(5, reviews.join("2026-10-01-pr-5-a.md"))])
        );
    }

    fn failed_job(id: u64, name: &str, failure_class: FailureClass) -> FailedJob {
        FailedJob {
            id,
            name: name.to_string(),
            failure_class,
            failure_reason: None,
            run_id: None,
        }
    }

    fn trunk_failed(jobs: Vec<FailedJob>) -> RowEvent {
        RowEvent {
            event: Event {
                jobs: Some(jobs.iter().map(|job| job.name.clone()).collect()),
                failed: Some(jobs),
                ci: Some("7".to_string()),
                item: Some("trunk-failed:main".to_string()),
                ..Event::new(
                    EventKind::TrunkFailed,
                    None,
                    None,
                    "https://g/-/pipelines/7",
                    "",
                    "CI 7 failed",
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
            ci: "7".to_string(),
            url: "https://g/-/pipelines/7".to_string(),
        }
    }

    fn off() -> Facts {
        Facts {
            routes: Config::default().routes,
            ..facts()
        }
    }

    #[test]
    fn off_review_route_starts_no_review_agent() {
        let request = pr_event(EventKind::Todo, "review_requested", Some("bob"), 1);
        let requested = Action::ReportOnly {
            cell: Some(REQUESTED_CELL.to_string()),
        };

        assert_eq!(actions(std::slice::from_ref(&request), &off()), [(1, requested)]);
        assert_eq!(
            actions(&[released(request)], &off()),
            [(1, Action::ReportOnly { cell: None })]
        );
    }

    #[test]
    fn off_bump_route_starts_no_bump_agent() {
        let events = [pr_event(EventKind::Opened, "opened", Some("renovate-bot"), 1)];

        assert_eq!(actions(&events, &off()), [(1, Action::Dismiss)]);
    }

    #[test]
    fn off_debug_route_starts_no_debug_agent() {
        let build = failed_job(11, "build", FailureClass::Runner);
        let lint = failed_job(12, "lint", FailureClass::Script);

        assert_eq!(
            actions(&[trunk_failed(vec![lint.clone()])], &off()),
            [(3, Action::ReportOnly { cell: None })]
        );
        assert_eq!(
            actions(&[trunk_failed(vec![build.clone(), lint])], &off()),
            [(3, retry(build))]
        );
    }

    #[test]
    fn trunk_failure_with_other_jobs_starts_the_debug_route() {
        let build = failed_job(11, "build", FailureClass::Runner);
        let lint = failed_job(12, "lint", FailureClass::Script);
        let test = failed_job(13, "test", FailureClass::Runner);
        let events = [trunk_failed(vec![build.clone(), lint.clone(), test.clone()])];

        let actions = actions(&events, &facts());

        let debug = Action::StartRoute(RouteStart {
            route: "debug".to_string(),
            number: None,
            title: "debug main ci 7".to_string(),
            pr_title: String::new(),
            branch: "main".to_string(),
            url: "https://g/-/pipelines/7".to_string(),
        });
        assert_eq!(actions, [(3, retry(build)), (3, retry(test)), (3, debug)]);
        let mut agent = events.to_vec();
        narrow(&mut agent, &[]);
        assert_eq!(agent[0].event.jobs, Some(vec!["lint".to_string()]));
        assert_eq!(agent[0].event.failed, Some(vec![lint]));
    }

    /// For example a check of another app, or a workflow file with an error.
    #[test]
    fn trunk_failure_with_no_job_starts_the_debug_route_and_keeps_its_name() {
        let build = failed_job(11, "build", FailureClass::Runner);
        let mut mixed = trunk_failed(vec![build.clone()]);
        mixed.event.jobs = Some(vec!["build".to_string(), "codecov".to_string()]);
        let mut only = trunk_failed(Vec::new());
        only.event.jobs = Some(vec!["codecov".to_string()]);

        for (event, retries) in [(mixed, vec![(3, retry(build))]), (only, Vec::new())] {
            let mut actions = actions(std::slice::from_ref(&event), &facts());
            let start = actions.pop();
            let mut agent = [event];
            narrow(&mut agent, &[]);

            assert!(
                matches!(&start, Some((3, Action::StartRoute(start))) if start.route == "debug"),
                "{start:?}"
            );
            assert_eq!(actions, retries);
            assert_eq!(agent[0].event.jobs, Some(vec!["codecov".to_string()]));
            assert_eq!(agent[0].event.failed, Some(Vec::new()));
        }
    }

    #[test]
    fn title_of_a_trunk_route_has_the_short_form_of_a_commit() {
        let mut failed = trunk_failed(vec![failed_job(12, "lint", FailureClass::Script)]);
        failed.event.ci = Some("550e7f68bd952ea24c22991c9c2aa6cc82174e94".to_string());

        let actions = actions(&[failed], &facts());

        let titles: Vec<&str> = actions
            .iter()
            .filter_map(|(_, action)| match action {
                Action::StartRoute(start) => Some(start.title.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(titles, ["debug main ci 550e7f68"]);
    }

    #[test]
    fn trunk_failed_with_only_runner_jobs_is_an_agent_row() {
        let events = [trunk_failed(vec![failed_job(11, "build", FailureClass::Runner)])];

        let routing = routing(&decide(&events, &facts()));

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
    fn notice_is_report_only() {
        for hub_mode in [HubMode::Auto, HubMode::Manual] {
            let facts = Facts { hub_mode, ..facts() };

            let actions: Vec<Action> = decide(&[routed(EventKind::Notice, 1)], &facts)
                .into_iter()
                .map(|decision| decision.action)
                .collect();

            assert_eq!(actions, [Action::ReportOnly { cell: None }]);
        }
    }

    #[test]
    fn comment_of_the_hub_and_reaction_are_report_only() {
        assert_eq!(
            action_of(comment_event(EventKind::Comment, "Why?", "anna", 1)),
            [Action::ReportOnly { cell: None }]
        );
        assert_eq!(
            action_of(routed(EventKind::Reaction, 1)),
            [Action::ReportOnly { cell: None }]
        );
    }

    #[test]
    fn comment_of_a_worktree_item_is_report_only_and_other_pr_comments_ask_the_agent() {
        let comment = || {
            let mut routed = comment_event(EventKind::Comment, "Why?", "anna", 1);
            routed.event.item = Some("thread:d1".to_string());
            routed
        };
        let of_worktree = Facts {
            worktree: true,
            ..facts()
        };

        assert_eq!(action_of(comment()), [Action::AskAgent]);
        assert_eq!(
            actions(&[comment()], &of_worktree),
            [(1, Action::ReportOnly { cell: None })]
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
            ..facts()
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
    fn trunk_failure_in_manual_mode_is_dismissed() {
        let runner = [trunk_failed(vec![failed_job(11, "build", FailureClass::Runner)])];
        let script = [trunk_failed(vec![failed_job(12, "test", FailureClass::Script)])];

        assert_eq!(actions(&runner, &manual()), [(3, Action::Dismiss)]);
        assert_eq!(actions(&script, &manual()), [(3, Action::Dismiss)]);
    }

    #[test]
    fn manual_todo_with_no_review_request_is_a_row() {
        let events = [pr_event(EventKind::Todo, "mentioned", Some("anna"), 1)];

        assert_eq!(actions(&events, &manual()), [(1, Action::ReportOnly { cell: None })]);
    }

    fn route(matcher: Match) -> Route {
        Route {
            matcher: Some(matcher),
            skill: Some("fix".to_string()),
            args: None,
            prompt: None,
            ask: None,
            notify: true,
            role: None,
        }
    }

    fn author_match(glob: &str) -> Match {
        Match {
            label: None,
            comment: None,
            author: Some(glob.to_string()),
            branch: None,
            trunk_job: None,
            ..Match::default()
        }
    }

    fn branch_match(branch: &str, author: Option<&str>) -> Match {
        Match {
            label: None,
            comment: None,
            author: author.map(str::to_string),
            branch: Some(branch.to_string()),
            trunk_job: None,
            ..Match::default()
        }
    }

    fn label_match(label: &str) -> Match {
        Match {
            label: Some(label.to_string()),
            comment: None,
            author: None,
            branch: None,
            trunk_job: None,
            ..Match::default()
        }
    }

    fn comment_match(regex: &str, author: &str) -> Match {
        Match {
            label: None,
            comment: Some(regex.to_string()),
            author: Some(author.to_string()),
            branch: None,
            trunk_job: None,
            ..Match::default()
        }
    }

    fn with_routes(routes: Vec<(&str, Match)>) -> Facts {
        let mut facts = facts();
        facts.routes.0.extend(
            routes
                .into_iter()
                .map(|(name, matcher)| (name.to_string(), route(matcher))),
        );
        facts
    }

    fn flaky() -> Facts {
        with_routes(vec![("flaky", label_match("flaky-test"))])
    }

    fn label_event(detail: &str, row: u64) -> RowEvent {
        RowEvent {
            event: Event::new(
                EventKind::Labels,
                Some(12),
                Some("Fix login"),
                "https://g/pr/12",
                "bob",
                detail,
                "ABC-3/login",
            ),
            row,
        }
    }

    fn comment_event(kind: EventKind, body: &str, actor: &str, row: u64) -> RowEvent {
        RowEvent {
            event: Event {
                body: Some(body.to_string()),
                item: Some(format!("comment:{row}")),
                ..Event::new(
                    kind,
                    Some(12),
                    Some("Fix login"),
                    "https://g/pr/12#note_9",
                    actor,
                    body,
                    "ABC-3/login",
                )
            },
            row,
        }
    }

    fn mr_start(route: &str, url: &str) -> Action {
        Action::StartRoute(RouteStart {
            route: route.to_string(),
            number: Some(12),
            title: format!("route {route} mr 12"),
            pr_title: "Fix login".to_string(),
            branch: "ABC-3/login".to_string(),
            url: url.to_string(),
        })
    }

    #[test]
    fn label_event_starts_the_route() {
        let events = [label_event("+flaky-test", 1)];

        assert_eq!(actions(&events, &flaky()), [(1, mr_start("flaky", "https://g/pr/12"))]);
    }

    #[test]
    fn label_in_a_list_of_changes_starts_the_route() {
        let events = [label_event("+a, +flaky-test, -b", 1)];

        assert_eq!(actions(&events, &flaky()), [(1, mr_start("flaky", "https://g/pr/12"))]);
    }

    #[test]
    fn removed_label_starts_nothing() {
        let events = [label_event("-flaky-test", 1)];

        assert_eq!(actions(&events, &flaky()), [(1, Action::AskAgent)]);
    }

    #[test]
    fn started_pair_starts_nothing() {
        let facts = Facts {
            started: BTreeSet::from([("flaky".to_string(), 12)]),
            ..flaky()
        };
        let events = [label_event("+flaky-test", 1)];

        assert_eq!(actions(&events, &facts), [(1, Action::ReportOnly { cell: None })]);
    }

    #[test]
    fn second_match_of_a_pair_in_one_round_starts_nothing() {
        let facts = with_routes(vec![("lint", comment_match("^/agent fix-lint", "alexkrupa"))]);
        let events = [
            comment_event(EventKind::Comment, "/agent fix-lint", "alexkrupa", 1),
            comment_event(EventKind::Comment, "/agent fix-lint again", "alexkrupa", 2),
        ];

        assert_eq!(
            actions(&events, &facts),
            [
                (1, mr_start("lint", "https://g/pr/12#note_9")),
                (2, Action::ReportOnly { cell: None })
            ]
        );
    }

    #[test]
    fn comment_route_matches_the_body_and_author() {
        let facts = with_routes(vec![("lint", comment_match("^/agent fix-lint", "alexkrupa"))]);
        let events = [comment_event(
            EventKind::Comment,
            "/agent fix-lint\n\nThe detekt job fails.",
            "alexkrupa",
            1,
        )];

        assert_eq!(
            actions(&events, &facts),
            [(1, mr_start("lint", "https://g/pr/12#note_9"))]
        );
    }

    #[test]
    fn comment_route_with_another_author_starts_nothing() {
        let facts = with_routes(vec![("lint", comment_match("^/agent fix-lint", "alexkrupa"))]);
        let events = [comment_event(EventKind::Comment, "/agent fix-lint", "anna", 1)];

        assert_eq!(actions(&events, &facts), [(1, Action::ReportOnly { cell: None })]);
    }

    #[test]
    fn custom_route_wins_over_a_review_request() {
        let facts = with_routes(vec![("lint", comment_match("^/agent fix-lint", "anna"))]);
        let mut request = released(pr_event(EventKind::Todo, "review_requested", Some("bob"), 1));
        request.event.body = Some("/agent fix-lint".to_string());

        let actions = actions(&[request], &facts);

        let start = RouteStart {
            route: "lint".to_string(),
            number: Some(5),
            title: "route lint mr 5".to_string(),
            pr_title: "Add foo".to_string(),
            branch: "ABC-1/foo".to_string(),
            url: "https://g/pr/5".to_string(),
        };
        assert_eq!(actions, [(1, Action::StartRoute(start))]);
    }

    #[test]
    fn first_custom_route_by_name_wins() {
        let facts = with_routes(vec![
            ("beta", label_match("flaky-test")),
            ("alpha", label_match("flaky-test")),
        ]);
        let events = [label_event("+flaky-test", 1)];

        assert_eq!(actions(&events, &facts), [(1, mr_start("alpha", "https://g/pr/12"))]);
    }

    fn lint_jobs() -> Facts {
        let detekt = Match {
            label: None,
            comment: None,
            author: None,
            branch: None,
            trunk_job: Some("detekt*".to_string()),
            ..Match::default()
        };
        with_routes(vec![("lint", detekt)])
    }

    fn trunk_start(route: &str, title: &str) -> Action {
        Action::StartRoute(RouteStart {
            route: route.to_string(),
            number: None,
            title: title.to_string(),
            pr_title: String::new(),
            branch: "main".to_string(),
            url: "https://g/-/pipelines/7".to_string(),
        })
    }

    #[test]
    fn trunk_job_route_takes_a_ci_run_with_only_its_jobs() {
        let runner = failed_job(11, "test", FailureClass::Runner);
        let events = [trunk_failed(vec![
            runner.clone(),
            failed_job(12, "detekt", FailureClass::Script),
            failed_job(13, "detekt-ios", FailureClass::Script),
        ])];

        assert_eq!(
            actions(&events, &lint_jobs()),
            [(3, retry(runner)), (3, trunk_start("lint", "route lint ci 7"))]
        );
    }

    #[test]
    fn ci_run_with_jobs_of_a_route_and_other_jobs_goes_to_debug() {
        let detekt = failed_job(12, "detekt", FailureClass::Script);
        let test = failed_job(13, "test", FailureClass::Script);
        let events = [trunk_failed(vec![detekt.clone(), test.clone()])];

        let actions = actions(&events, &lint_jobs());

        assert_eq!(actions, [(3, trunk_start("debug", "debug main ci 7"))]);
        let mut agent = events.to_vec();
        narrow(&mut agent, &[]);
        assert_eq!(agent[0].event.failed, Some(vec![detekt, test]));
    }

    #[test]
    fn manual_trunk_job_match_gives_the_matched_cell() {
        let facts = Facts {
            hub_mode: HubMode::Manual,
            ..lint_jobs()
        };
        let events = [trunk_failed(vec![failed_job(12, "detekt", FailureClass::Script)])];

        assert_eq!(
            actions(&events, &facts),
            [(
                3,
                Action::ReportOnly {
                    cell: Some("Route lint matched".to_string())
                }
            )]
        );
    }

    #[test]
    fn manual_mode_gives_the_matched_cell() {
        let facts = Facts {
            hub_mode: HubMode::Manual,
            ..flaky()
        };
        let events = [label_event("+flaky-test", 1)];

        assert_eq!(
            actions(&events, &facts),
            [(
                1,
                Action::ReportOnly {
                    cell: Some("Route flaky matched".to_string())
                }
            )]
        );
    }
}
