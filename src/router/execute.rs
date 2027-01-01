//! The side effects of the router actions: the agent starts and the route lines.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::retry::Retry;
use super::{Action, Decision, RouteStart, Routing, routing};
use crate::config::{Config, Route, Vars, glob_matches, route_role};
use crate::core::eventlog::{EventRoute, LogLine, RouteAction, StartFailedLine, route_line, start_failed_line};
use crate::core::items::RowEvent;
use crate::core::role::Role;
use crate::daemon::store;
use crate::forge::event::{Ask, EventKind};
use crate::paths::StateDirs;
use crate::platform::now_seconds;
use crate::report::{Add, AddSection};
use crate::workspaces::{AgentStart, NewStart, StartError, Workspaces};

pub struct ExecuteContext<'a> {
    /// For the hub, the main worktree.
    pub repo: &'a Path,
    pub key: &'a str,
    pub workspaces: &'a dyn Workspaces,
    pub config: &'a Config,
    pub dirs: &'a StateDirs,
    pub branches_of_ended_works: &'a BTreeSet<String>,
    /// The task runs after the forge round.
    pub spawn_retry: &'a (dyn Fn(Retry) + Sync),
}

pub fn event_routes(decisions: &[Decision], config: &Config) -> BTreeMap<u64, EventRoute> {
    decisions
        .iter()
        .filter_map(|decision| {
            let action = decision.action.route_start()?.route;
            let notify = config.routes.get(&action)?.notify;
            Some((decision.row, EventRoute { action, notify }))
        })
        .collect()
}

/// The caller writes the returned route and `start-failed` lines under the state lock.
pub async fn execute(
    decisions: Vec<Decision>,
    events: &[RowEvent],
    ctx: &ExecuteContext<'_>,
) -> (Routing, Vec<LogLine>) {
    let mut routing = routing(&decisions);
    let started: Vec<u64> = decisions
        .iter()
        .filter_map(|decision| match &decision.action {
            Action::StartReview { number, .. } | Action::StartBump { number, .. } => Some(*number),
            Action::StartRoute(_)
            | Action::RetryJob { .. }
            | Action::ReportOnly { .. }
            | Action::Dismiss
            | Action::AskAgent => None,
        })
        .collect();
    let now = now_seconds();
    let mut lines = Vec::new();
    let mut open: Option<Result<Vec<String>, String>> = None;
    for decision in decisions {
        let row = decision.row;
        let pr_start = || decision.action.route_start().expect("a review and a bump have a start");
        match decision.action {
            Action::StartReview { number, .. } => {
                lines.push(LogLine::Route(route_line(now, ctx.key, number, RouteAction::Review)));
                let failed = start_built_in(ctx, &mut routing, row, &pr_start(), "Review agent started");
                lines.extend(failed.map(LogLine::StartFailed));
            }
            Action::StartBump { number, .. } => {
                lines.push(LogLine::Route(route_line(now, ctx.key, number, RouteAction::Bump)));
                let start = pr_start();
                let failed = start_built_in(ctx, &mut routing, row, &start, "Bump agent started");
                if failed.is_none() {
                    let stale = tokio::task::block_in_place(|| {
                        stale_agents(ctx.workspaces, ctx.repo, ctx.dirs, ctx.key, &start.branch)
                    });
                    routing.input.add.extend(stale);
                }
                lines.extend(failed.map(LogLine::StartFailed));
            }
            Action::StartRoute(start) => {
                let pair = start.number.map(|number| (start.route.clone(), number));
                let open =
                    open.get_or_insert_with(|| tokio::task::block_in_place(|| ctx.workspaces.agent_branches(ctx.repo)));
                let of_route = open_branches(ctx, &start, open);
                if let Some(ask) = ask_of(ctx.config, &start, &of_route) {
                    routing.asks.insert(row, ask);
                    routing.started.extend(pair);
                    continue;
                }
                let launch = match new_start(ctx.config, &start, "", false) {
                    Ok(launch) => launch,
                    Err(cell) => {
                        route_cell(&mut routing, row, cell);
                        continue;
                    }
                };
                if let Some(cell) = skip_cell(ctx.config, &start, &of_route) {
                    route_cell(&mut routing, row, cell);
                    continue;
                }
                let result = run_start(ctx.workspaces, ctx.repo, &start.route, launch);
                match &result {
                    Ok((_, branch)) => {
                        routing.started.extend(pair);
                        if let Ok(branches) = open {
                            branches.push(branch.clone());
                        }
                    }
                    // The ask of the failed start keeps the pair, as each ask does.
                    Err(StartError::Failed(_)) => routing.started.extend(pair),
                    Err(StartError::Busy) => {}
                }
                let result = result.map(|(cell, _)| cell);
                lines.extend(route_result(ctx, &mut routing, row, &start, result).map(LogLine::StartFailed));
            }
            Action::Dismiss => {
                let opened = events
                    .iter()
                    .find(|routed| routed.row == row && routed.event.kind == EventKind::Opened)
                    .and_then(|routed| routed.event.number)
                    .filter(|number| !started.contains(number));
                if let Some(number) = opened {
                    lines.push(LogLine::Route(route_line(now, ctx.key, number, RouteAction::None)));
                }
            }
            Action::RetryJob { job, branch, ci, url } => (ctx.spawn_retry)(Retry { job, branch, ci, url }),
            Action::ReportOnly { .. } | Action::AskAgent => {}
        }
    }
    let asked: Vec<u64> = routing.asks.keys().copied().collect();
    routing.leave_to_agent(&asked);
    (routing, lines)
}

/// With no live hub, each route start of a watch is an ask: the next hub session decides.
pub fn queue(decisions: &[Decision], config: &Config) -> Routing {
    let mut routing = Routing::default();
    for decision in decisions {
        let Action::StartRoute(start) = &decision.action else {
            continue;
        };
        let text = config
            .routes
            .get(&start.route)
            .and_then(|route| route.ask.clone())
            .unwrap_or_else(|| format!("No hub session ran when route {} matched. Start it?", start.route));
        let ask = Ask {
            route: start.route.clone(),
            text,
            workspaces: Vec::new(),
            error: None,
            failed: None,
        };
        routing.asks.insert(decision.row, ask);
        routing
            .started
            .extend(start.number.map(|number| (start.route.clone(), number)));
    }
    routing
}

/// `debug` asks always, because its prompt needs the findings of the hub agent. Another route with
/// an ask asks only with an open workspace of the route, or with no list of the workspaces.
fn ask_of(config: &Config, start: &RouteStart, open: &Result<Vec<String>, String>) -> Option<Ask> {
    // With an error, no answer can start the agent.
    new_branch_id(config, &start.route).ok()?;
    let text = config.routes.get(&start.route)?.ask.clone()?;
    let (workspaces, error) = match open {
        Ok(branches) => (branches.clone(), None),
        Err(error) => (Vec::new(), Some(error.clone())),
    };
    let asks = start.route == "debug" || !workspaces.is_empty() || error.is_some();
    asks.then(|| Ask {
        route: start.route.clone(),
        text,
        workspaces,
        error,
        failed: None,
    })
}

/// The branches of `open` that belong to the route. For a scheduled route, an ended work does not
/// count: nobody closes its workspace before the next time.
fn open_branches(
    ctx: &ExecuteContext<'_>,
    start: &RouteStart,
    open: &Result<Vec<String>, String>,
) -> Result<Vec<String>, String> {
    // `-mr-`, `-ci-`, and `-at-` keep a route `a` from matching the workspaces of a route `a-b`.
    let slugs = match start.route.as_str() {
        "debug" => vec!["debug-*".to_string()],
        name => ["mr", "ci", "at"]
            .map(|source| format!("route-{name}-{source}-*"))
            .to_vec(),
    };
    let patterns: Vec<String> = slugs.iter().map(|slug| ctx.config.branch.format.glob(slug)).collect();
    let is_scheduled = is_scheduled(ctx.config, start);
    let is_open = |branch: &&String| {
        patterns.iter().any(|pattern| glob_matches(pattern, branch))
            && !(is_scheduled && ctx.branches_of_ended_works.contains(*branch))
    };
    Ok(open
        .as_ref()
        .map_err(String::clone)?
        .iter()
        .filter(is_open)
        .cloned()
        .collect())
}

fn is_scheduled(config: &Config, start: &RouteStart) -> bool {
    config.routes.get(&start.route).is_some_and(Route::is_scheduled)
}

/// A scheduled route with no ask starts only if no agent of the route is open.
fn skip_cell(config: &Config, start: &RouteStart, open: &Result<Vec<String>, String>) -> Option<String> {
    if !is_scheduled(config, start) {
        return None;
    }
    let reason = match open {
        Ok(branches) if branches.is_empty() => return None,
        Ok(_) => "an agent is open",
        Err(error) => error,
    };
    Some(format!("Route {} skipped: {reason}", start.route))
}

/// The hub agent decides on a new start after a failed one.
fn failed_ask(route: &str, error: &str) -> Ask {
    Ask {
        route: route.to_string(),
        text: format!("The {route} agent did not start. Start it again?"),
        workspaces: Vec::new(),
        error: None,
        failed: Some(error.to_string()),
    }
}

/// The placeholder id, or none if the branch format has no ticket id.
fn new_branch_id(config: &Config, route: &str) -> Result<Option<String>, String> {
    match (config.branch.format.has_ticket_id(), &config.ticket.placeholder) {
        (false, _) => Ok(None),
        (true, Some(placeholder)) => Ok(Some(placeholder.clone())),
        (true, None) => Err(format!("No placeholder id in the kamaji config, no {route} agent")),
    }
}

pub enum RouteLaunch {
    Existing(AgentStart),
    New(NewStart),
}

/// The error of a config that cannot start the route is the cell of the row. The bump and review
/// agents and a route with the role `bot` work on the PR branch. The other routes start a new
/// branch (`new_branch_id`). `reset_local` applies only to the PR branch.
pub fn new_start(config: &Config, start: &RouteStart, note: &str, reset_local: bool) -> Result<RouteLaunch, String> {
    let Some(route) = config.routes.get(&start.route) else {
        return Err(format!("No route {} in the kamaji config", start.route));
    };
    let role = route_role(&start.route, route);
    // Bump works on the PR branch with each role.
    let on_pr_branch = start.number.is_some()
        && match role {
            Role::Bot | Role::Theirs => true,
            Role::Mine | Role::Hub => start.route == "bump",
        };
    let new_branch = match on_pr_branch {
        true => None,
        false => Some(new_branch_id(config, &start.route)?),
    };
    let number = start.number.map(|number| number.to_string()).unwrap_or_default();
    let vars = Vars {
        url: &start.url,
        number: &number,
        title: &start.pr_title,
        branch: &start.branch,
        note,
    };
    let launch = route.launch(&vars)?;
    let title = start.title.clone();
    Ok(match new_branch {
        None => RouteLaunch::Existing(AgentStart {
            title,
            branch: start.branch.clone(),
            role,
            launch,
            reset_local,
        }),
        Some(placeholder) => RouteLaunch::New(NewStart {
            placeholder,
            title,
            role,
            launch,
        }),
    })
}

/// Gives the cell and the branch.
pub fn run_start(
    workspaces: &dyn Workspaces,
    repo: &Path,
    route: &str,
    launch: RouteLaunch,
) -> Result<(String, String), StartError> {
    let branch = match launch {
        RouteLaunch::Existing(agent) => {
            tokio::task::block_in_place(|| workspaces.start_agent(repo, &agent))?;
            agent.branch
        }
        RouteLaunch::New(new_start) => tokio::task::block_in_place(|| workspaces.start_new(repo, &new_start))?,
    };
    Ok((format!("Route {route}: agent started"), branch))
}

pub fn error_cell(error: StartError) -> String {
    match error {
        StartError::Busy => BUSY_CELL.to_string(),
        StartError::Failed(text) => text,
    }
}

/// Starts the agent of a built-in route. A config error is a failed start, and a busy branch is also an
/// agent row.
fn start_built_in(
    ctx: &ExecuteContext<'_>,
    routing: &mut Routing,
    row: u64,
    start: &RouteStart,
    started: &str,
) -> Option<StartFailedLine> {
    let result = new_start(ctx.config, start, "", false)
        .map_err(StartError::Failed)
        .and_then(|launch| run_start(ctx.workspaces, ctx.repo, &start.route, launch));
    if matches!(result, Err(StartError::Busy)) {
        agent_row(routing, row);
    }
    route_result(ctx, routing, row, start, result.map(|_| started.to_string()))
}

/// A failed start, not a busy branch, asks the hub agent. Only a new agent gives no line.
fn route_result(
    ctx: &ExecuteContext<'_>,
    routing: &mut Routing,
    row: u64,
    start: &RouteStart,
    result: Result<String, StartError>,
) -> Option<StartFailedLine> {
    let cell = match result {
        Ok(cell) => {
            agent_row(routing, row);
            route_cell(routing, row, cell);
            return None;
        }
        Err(StartError::Busy) => BUSY_CELL.to_string(),
        Err(StartError::Failed(text)) => {
            routing.asks.insert(row, failed_ask(&start.route, &text));
            text
        }
    };
    let line = start_failed_line(now_seconds(), ctx.key, start.number, &start.route, &start.title, &cell);
    route_cell(routing, row, cell);
    Some(line)
}

fn agent_row(routing: &mut Routing, row: u64) {
    if !routing.input.agent.contains(&row.into()) {
        routing.input.agent.push(row.into());
    }
}

fn route_cell(routing: &mut Routing, row: u64, cell: String) {
    routing.input.cells.insert(row.to_string(), cell.into());
    if !routing.handled.contains(&row) {
        routing.handled.push(row);
    }
}

fn dependency(branch: &str) -> Option<String> {
    let name = ["renovate/", "dependabot/"]
        .iter()
        .find_map(|prefix| branch.strip_prefix(prefix))?;
    let name = name.rsplit('/').next().unwrap_or(name);
    let is_version = |part: &str| {
        let digit_at = |index: usize| part.as_bytes().get(index).is_some_and(u8::is_ascii_digit);
        digit_at(0) || (part.starts_with('v') && digit_at(1)) || part.ends_with(".x")
    };
    match name.rsplit_once('-') {
        Some((dependency, version)) if is_version(version) => Some(dependency.to_string()),
        _ => Some(name.to_string()),
    }
}

/// The old workspace stays open, because it can have changes.
pub fn stale_agents(workspaces: &dyn Workspaces, repo: &Path, dirs: &StateDirs, key: &str, branch: &str) -> Vec<Add> {
    let Some(name) = dependency(branch) else {
        return Vec::new();
    };
    let branches = match workspaces.agent_branches(repo) {
        Ok(branches) => branches,
        Err(error) => {
            store::log(dirs, key, key, &format!("stale check: {error}"));
            return Vec::new();
        }
    };
    branches
        .iter()
        .filter(|old| old.as_str() != branch && dependency(old).as_ref() == Some(&name))
        .map(|old| Add {
            section: AddSection::Agent,
            number: None,
            what: Some(format!("The bump agent of {old} is stale")),
            result: None,
            url: None,
        })
        .collect()
}

const BUSY_CELL: &str = "An agent works on the branch";

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use serde_json::json;

    use crate::scratch::Scratch;

    use super::*;
    use crate::config::{Config, Match, Route, RouteRole};
    use crate::daemon::store::Store;
    use crate::forge::event::{Ask, Event};
    use crate::router::RouteStart;
    use crate::workspaces::FakeWorkspaces;

    struct Setup {
        base: Scratch,
        store: Store,
        workspaces: FakeWorkspaces,
        config: Config,
        branches_of_ended_works: BTreeSet<String>,
        retried: Arc<Mutex<Vec<u64>>>,
        spawn_retry: Box<dyn Fn(Retry) + Sync>,
    }

    impl Setup {
        /// `start` is the result of each agent start: `ok`, `busy`, or an error text.
        fn new(name: &str, start: &str) -> Setup {
            let base = Scratch::new("execute", name);
            let store = Store::new(StateDirs::from_base(&base));
            store.ensure_dirs().unwrap();
            let fake = base.join("fake");
            std::fs::create_dir_all(&fake).unwrap();
            std::fs::write(fake.join("start"), start).unwrap();
            let retried = Arc::new(Mutex::new(Vec::new()));
            let spawned = retried.clone();
            Setup {
                retried,
                spawn_retry: Box::new(move |retry: Retry| spawned.lock().unwrap().push(retry.job.id)),
                workspaces: FakeWorkspaces { dir: fake },
                config: Config::with_agents(),
                branches_of_ended_works: BTreeSet::new(),
                store,
                base,
            }
        }

        fn context(&self) -> ExecuteContext<'_> {
            ExecuteContext {
                repo: &self.base,
                key: "app",
                workspaces: &self.workspaces,
                config: &self.config,
                dirs: &self.store.dirs,
                branches_of_ended_works: &self.branches_of_ended_works,
                spawn_retry: self.spawn_retry.as_ref(),
            }
        }

        fn calls(&self) -> String {
            std::fs::read_to_string(self.base.join("fake/calls")).unwrap_or_default()
        }

        fn starts(&self) -> Vec<String> {
            self.calls()
                .lines()
                .filter(|line| line.starts_with("start_new "))
                .map(str::to_string)
                .collect()
        }
    }

    fn route_actions(lines: &[LogLine]) -> Vec<String> {
        lines
            .iter()
            .map(|line| serde_json::to_value(line).unwrap())
            .map(|line| format!("{} {}", line["number"], line["action"].as_str().unwrap_or_default()))
            .collect()
    }

    fn start_review(row: u64) -> Decision {
        Decision {
            row,
            action: Action::StartReview {
                number: 5,
                title: "Add foo".to_string(),
                branch: "ABC-1/foo".to_string(),
                url: "https://g/pr/5".to_string(),
            },
        }
    }

    fn opened(row: u64, number: u64) -> RowEvent {
        RowEvent {
            event: Event::new(EventKind::Opened, Some(number), Some("T"), "u", "bob", "opened", "b"),
            row,
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn started_agent_is_an_agent_row() {
        let setup = Setup::new("ok", "ok");

        let (routing, lines) = execute(vec![start_review(3)], &[], &setup.context()).await;

        assert_eq!(routing.handled, [3]);
        assert_eq!(routing.input.cells["3"], "Review agent started");
        assert_eq!(routing.input.agent, [json!(3)]);
        assert_eq!(setup.calls(), "start_agent ABC-1/foo review-pr https://g/pr/5\n");
        assert_eq!(route_actions(&lines), ["5 review"]);
        assert!(!setup.store.dirs.events().exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn review_start_uses_configured_skill_and_args() {
        let mut setup = Setup::new("configured", "ok");
        setup.config.routes.0.insert(
            "review".to_string(),
            Route {
                matcher: None,
                skill: Some("rev".to_string()),
                args: Some("{url} {title}".to_string()),
                prompt: None,
                ask: None,
                notify: true,
                role: None,
            },
        );

        execute(vec![start_review(3)], &[], &setup.context()).await;

        assert_eq!(setup.calls(), "start_agent ABC-1/foo rev https://g/pr/5 Add foo\n");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unknown_variable_in_the_args_gives_a_failed_start() {
        let mut setup = Setup::new("bad-args", "ok");
        setup.config.routes.0.get_mut("review").unwrap().args = Some("{url} {nope}".to_string());

        let (routing, _) = execute(vec![start_review(3)], &[], &setup.context()).await;

        assert_eq!(setup.calls(), "");
        assert_eq!(routing.input.cells["3"], "unknown variable: {nope}");
        assert!(routing.asks.contains_key(&3));
        assert!(routing.input.agent.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn busy_branch_is_an_agent_row() {
        let setup = Setup::new("busy", "busy");

        let (routing, _) = execute(vec![start_review(3)], &[], &setup.context()).await;

        assert_eq!(routing.handled, [3]);
        assert_eq!(routing.input.cells["3"], "An agent works on the branch");
        assert_eq!(routing.input.agent, [json!(3)]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failed_start_gives_its_text_and_asks_the_hub_agent() {
        let setup = Setup::new("failed", "work-start: not a git repo: /x");

        let (routing, _) = execute(vec![start_review(3)], &[], &setup.context()).await;

        assert!(routing.handled.is_empty());
        assert_eq!(routing.input.cells["3"], "work-start: not a git repo: /x");
        assert!(routing.input.agent.is_empty());
        assert!(routing.input.dismiss.is_empty());
        assert_eq!(routing.asks[&3].route, "review");
        assert_eq!(
            routing.asks[&3].failed.as_deref(),
            Some("work-start: not a git repo: /x")
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failed_bump_start_asks_the_hub_agent_with_the_error() {
        let setup = Setup::new("failed-bump", "work-start: diverged");
        let bump = Decision {
            row: 4,
            action: Action::StartBump {
                number: 7,
                title: "Update foo to v2".to_string(),
                branch: "renovate/foo-2.x".to_string(),
                url: "https://g/pr/7".to_string(),
            },
        };

        let (routing, _) = execute(vec![bump], &[], &setup.context()).await;

        assert!(routing.handled.is_empty());
        assert_eq!(
            routing.asks[&4],
            Ask {
                route: "bump".to_string(),
                text: "The bump agent did not start. Start it again?".to_string(),
                workspaces: Vec::new(),
                error: None,
                failed: Some("work-start: diverged".to_string()),
            }
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failed_route_start_asks_and_keeps_its_pair() {
        let setup = route_setup("route-failed", "work-start: no remote", None);
        let start = RouteStart {
            number: Some(5),
            ..trunk_start("lint", "route lint mr 5")
        };

        let (routing, lines) = execute(vec![start_route_at(3, start)], &[], &setup.context()).await;

        assert!(routing.handled.is_empty());
        assert_eq!(routing.asks[&3].failed.as_deref(), Some("work-start: no remote"));
        assert_eq!(routing.started, [("lint".to_string(), 5)]);
        assert_eq!(start_failed(&lines).len(), 1);
    }

    /// With no time.
    fn start_failed(lines: &[LogLine]) -> Vec<serde_json::Value> {
        lines
            .iter()
            .map(|line| serde_json::to_value(line).unwrap())
            .filter(|line| line["type"] == "start-failed")
            .map(|mut line| {
                line.as_object_mut().unwrap().remove("time");
                line
            })
            .collect()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn failed_start_writes_start_failed_line() {
        let setup = Setup::new(
            "failed-line",
            "hint: a warning of git\nwork-start: not a git repo: /x\n",
        );

        let (_, lines) = execute(vec![start_review(3)], &[], &setup.context()).await;

        assert_eq!(route_actions(&lines)[0], "5 review");
        assert_eq!(
            start_failed(&lines),
            [
                json!({"type": "start-failed", "slug": "app", "key": "app", "number": 5, "action": "review",
                "title": "Add foo", "error": "work-start: not a git repo: /x"})
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn busy_start_writes_start_failed_line() {
        let setup = Setup::new("busy-line", "busy");

        let (_, lines) = execute(vec![start_review(3)], &[], &setup.context()).await;

        assert_eq!(
            start_failed(&lines),
            [
                json!({"type": "start-failed", "slug": "app", "key": "app", "number": 5, "action": "review",
                "title": "Add foo", "error": "An agent works on the branch"})
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn started_agent_writes_no_start_failed_line() {
        let setup = Setup::new("ok-line", "ok");

        let (_, lines) = execute(vec![start_review(3)], &[], &setup.context()).await;

        assert_eq!(start_failed(&lines), Vec::<serde_json::Value>::new());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn retry_job_spawns_a_retry() {
        let setup = Setup::new("retry", "ok");
        let retry = Decision {
            row: 3,
            action: Action::RetryJob {
                job: crate::forge::event::FailedJob {
                    id: 11,
                    name: "build".to_string(),
                    failure_class: crate::forge::ci::FailureClass::Runner,
                    failure_reason: Some("api_failure".to_string()),
                    run_id: None,
                },
                branch: "main".to_string(),
                ci: "7".to_string(),
                url: "u".to_string(),
            },
        };

        let (routing, _) = execute(vec![retry], &[], &setup.context()).await;

        assert_eq!(*setup.retried.lock().unwrap(), [11]);
        assert_eq!(routing.handled, [3]);
    }

    fn trunk_start(route: &str, title: &str) -> RouteStart {
        RouteStart {
            route: route.to_string(),
            number: None,
            title: title.to_string(),
            pr_title: String::new(),
            branch: "main".to_string(),
            url: "https://g/-/pipelines/7".to_string(),
        }
    }

    fn start_route_at(row: u64, start: RouteStart) -> Decision {
        Decision {
            row,
            action: Action::StartRoute(start),
        }
    }

    fn debug_start(row: u64) -> Decision {
        start_route_at(row, trunk_start("debug", "debug main ci 7"))
    }

    fn lint_start(row: u64) -> Decision {
        start_route_at(row, trunk_start("lint", "route lint ci 7"))
    }

    fn set_format(setup: &mut Setup, format: &str) {
        setup.config.branch.format = serde_json::from_value(json!(format)).unwrap();
    }

    fn route_setup(name: &str, start: &str, ask: Option<&str>) -> Setup {
        let mut setup = Setup::new(name, start);
        setup.config.ticket.placeholder = Some("ABC-0".to_string());
        set_format(&mut setup, "{ticket-id}/{slug}");
        setup.config.routes.0.insert(
            "lint".to_string(),
            Route {
                matcher: None,
                skill: None,
                args: None,
                prompt: Some("Fix {url} on {branch}.{note}".to_string()),
                ask: ask.map(str::to_string),
                notify: true,
                role: None,
            },
        );
        setup
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bot_route_starts_on_the_pr_branch() {
        let mut setup = route_setup("route-bot", "ok", None);
        setup.config.routes.0.get_mut("lint").unwrap().role = Some(RouteRole::Bot);
        let start = RouteStart {
            number: Some(5),
            branch: "renovate/foo".to_string(),
            ..trunk_start("lint", "route lint pr 5")
        };

        let (routing, _) = execute(vec![start_route_at(3, start)], &[], &setup.context()).await;

        assert_eq!(routing.input.cells["3"], "Route lint: agent started");
        assert!(
            setup.calls().contains("start_agent renovate/foo prompt"),
            "{}",
            setup.calls()
        );
        assert!(setup.starts().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn debug_route_always_asks() {
        let setup = route_setup("debug-asks", "ok", None);
        std::fs::write(setup.base.join("fake/branches"), "ABC-0/debug-main-ci-5\nABC-1/foo\n").unwrap();

        let (routing, lines) = execute(vec![debug_start(3)], &[], &setup.context()).await;

        assert_eq!(setup.starts(), Vec::<String>::new());
        assert_eq!(
            routing.asks[&3],
            Ask {
                route: "debug".to_string(),
                text: setup.config.routes.get("debug").unwrap().ask.clone().unwrap(),
                workspaces: vec!["ABC-0/debug-main-ci-5".to_string()],
                error: None,
                failed: None,
            }
        );
        assert!(routing.handled.is_empty());
        assert!(routing.input.cells.is_empty());
        assert_eq!(start_failed(&lines), Vec::<serde_json::Value>::new());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn route_with_no_ask_starts() {
        let setup = route_setup("route-starts", "ok", None);

        let (routing, _) = execute(vec![lint_start(3)], &[], &setup.context()).await;

        assert_eq!(
            setup.starts(),
            ["start_new route lint ci 7 prompt Fix https://g/-/pipelines/7 on main."]
        );
        assert_eq!(routing.input.cells["3"], "Route lint: agent started");
        assert_eq!(routing.handled, [3]);
        assert_eq!(routing.input.agent, [json!(3)]);
        assert!(routing.asks.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn route_with_ask_and_no_open_workspace_starts() {
        let setup = route_setup("ask-no-workspace", "ok", Some("Same test?"));
        std::fs::write(
            setup.base.join("fake/branches"),
            "ABC-0/route-other-mr-5\nABC-0/debug-main-ci-5\n",
        )
        .unwrap();

        let (routing, _) = execute(vec![lint_start(3)], &[], &setup.context()).await;

        assert_eq!(setup.starts().len(), 1);
        assert_eq!(routing.input.cells["3"], "Route lint: agent started");
        assert!(routing.asks.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn route_with_ask_and_failed_branch_list_asks_with_the_error() {
        let setup = route_setup("ask-list-failed", "ok", Some("Same test?"));
        std::fs::write(setup.base.join("fake/branches-error"), "hub-status: no multiplexer").unwrap();

        let (routing, _) = execute(vec![lint_start(3)], &[], &setup.context()).await;

        assert_eq!(setup.starts(), Vec::<String>::new());
        assert_eq!(
            routing.asks[&3],
            Ask {
                route: "lint".to_string(),
                text: "Same test?".to_string(),
                workspaces: Vec::new(),
                error: Some("hub-status: no multiplexer".to_string()),
                failed: None,
            }
        );
        assert!(routing.handled.is_empty());
    }

    fn scheduled_setup(name: &str) -> (Setup, Decision) {
        let mut setup = route_setup(name, "ok", None);
        let lint = setup.config.routes.0.get_mut("lint").unwrap();
        lint.prompt = Some("Lint all.".to_string());
        lint.matcher = Some(Match {
            cron: Some("@daily".to_string()),
            ..Match::default()
        });
        let start = start_route_at(3, trunk_start("lint", "route lint at 2027-01-04 0000"));
        (setup, start)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn scheduled_route_with_a_failed_branch_list_is_skipped_with_the_error() {
        let (setup, start) = scheduled_setup("scheduled-list-failed");
        std::fs::write(setup.base.join("fake/branches-error"), "hub-status: no multiplexer").unwrap();

        let (routing, _) = execute(vec![start], &[], &setup.context()).await;

        assert_eq!(setup.starts(), [""; 0]);
        assert_eq!(
            routing.input.cells["3"],
            "Route lint skipped: hub-status: no multiplexer"
        );
        assert_eq!(routing.handled, [3]);
        assert!(routing.input.agent.is_empty());
        assert!(routing.asks.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn scheduled_route_with_no_placeholder_gives_the_cell_also_with_an_open_agent() {
        let (mut setup, start) = scheduled_setup("scheduled-no-placeholder");
        setup.config.ticket.placeholder = None;
        std::fs::write(
            setup.base.join("fake/branches"),
            "ABC-0/route-lint-at-2027-01-03-0000\n",
        )
        .unwrap();

        let (routing, _) = execute(vec![start], &[], &setup.context()).await;

        assert_eq!(setup.starts(), [""; 0]);
        assert_eq!(
            routing.input.cells["3"],
            "No placeholder id in the kamaji config, no lint agent"
        );
        assert_eq!(routing.handled, [3]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn scheduled_route_starts_with_an_open_agent_of_another_route() {
        let (setup, start) = scheduled_setup("scheduled-other-route");
        std::fs::write(
            setup.base.join("fake/branches"),
            "ABC-0/route-lint-all-at-2027-01-03-0000\n",
        )
        .unwrap();

        let (routing, _) = execute(vec![start], &[], &setup.context()).await;

        assert_eq!(
            setup.starts(),
            ["start_new route lint at 2027-01-04 0000 prompt Lint all."]
        );
        assert_eq!(routing.input.cells["3"], "Route lint: agent started");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn second_start_of_a_round_asks_with_the_branch_of_the_first() {
        let setup = route_setup("second-start", "ok", Some("Same test?"));

        let (routing, _) = execute(vec![lint_start(3), lint_start(4)], &[], &setup.context()).await;

        assert_eq!(setup.starts().len(), 1);
        assert_eq!(routing.handled, [3]);
        assert_eq!(routing.asks[&4].workspaces, ["ABC-0/route-lint-ci-7"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn start_with_no_placeholder_gives_the_cell() {
        let mut setup = Setup::new("no-placeholder", "ok");
        set_format(&mut setup, "{ticket-id}/{slug}");

        let (routing, lines) = execute(vec![debug_start(3)], &[], &setup.context()).await;

        assert_eq!(setup.starts(), Vec::<String>::new());
        assert_eq!(start_failed(&lines), Vec::<serde_json::Value>::new());
        assert_eq!(
            routing.input.cells["3"],
            "No placeholder id in the kamaji config, no debug agent"
        );
        assert_eq!(routing.handled, [3]);
        assert!(routing.input.agent.is_empty());
        assert!(routing.asks.is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn format_with_no_ticket_id_needs_no_placeholder() {
        let mut setup = route_setup("slug-format", "ok", Some("Same test?"));
        setup.config.ticket.placeholder = None;
        set_format(&mut setup, "{slug}");
        std::fs::write(
            setup.base.join("fake/branches"),
            "debug-main-ci-5\nroute-lint-b-ci-6\nfix-debug-main\n",
        )
        .unwrap();

        let decisions = vec![debug_start(3), lint_start(4), lint_start(5)];
        let (routing, _) = execute(decisions, &[], &setup.context()).await;

        assert_eq!(routing.asks[&3].workspaces, ["debug-main-ci-5"]);
        assert_eq!(setup.starts().len(), 1);
        assert_eq!(routing.input.cells["4"], "Route lint: agent started");
        assert_eq!(routing.asks[&5].workspaces, ["route-lint-ci-7"]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn busy_start_is_a_start_failed_line() {
        let setup = route_setup("route-busy", "busy", None);

        let (routing, lines) = execute(vec![lint_start(3)], &[], &setup.context()).await;

        assert_eq!(routing.input.cells["3"], "An agent works on the branch");
        assert_eq!(routing.handled, [3]);
        assert!(routing.input.agent.is_empty());
        assert_eq!(
            start_failed(&lines),
            [
                json!({"type": "start-failed", "slug": "app", "key": "app", "number": null, "action": "lint",
                "title": "route lint ci 7", "error": "An agent works on the branch"})
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn new_start_fills_the_note() {
        let setup = route_setup("route-note", "ok", Some("Same test?"));

        let context = setup.context();
        let start = trunk_start("lint", "route lint ci 7");

        let cell = new_start(context.config, &start, " Flaky DB.", false)
            .and_then(|launch| run_start(context.workspaces, context.repo, &start.route, launch).map_err(error_cell))
            .map(|(cell, _)| cell);

        assert_eq!(cell.as_deref(), Ok("Route lint: agent started"));
        assert_eq!(
            setup.starts(),
            ["start_new route lint ci 7 prompt Fix https://g/-/pipelines/7 on main. Flaky DB."]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn new_start_of_a_bump_with_the_role_mine_uses_the_pr_branch() {
        let mut setup = Setup::new("bump-mine", "ok");
        setup.config.routes.0.get_mut("bump").unwrap().role = Some(RouteRole::Mine);
        let start = RouteStart {
            route: "bump".to_string(),
            number: Some(7),
            title: "Update foo to v2".to_string(),
            pr_title: "Update foo to v2".to_string(),
            branch: "renovate/foo-2.x".to_string(),
            url: "https://g/pr/7".to_string(),
        };
        let context = setup.context();

        let cell = new_start(context.config, &start, "", true)
            .and_then(|launch| run_start(context.workspaces, context.repo, &start.route, launch).map_err(error_cell))
            .map(|(cell, _)| cell);

        assert_eq!(cell.as_deref(), Ok("Route bump: agent started"));
        assert_eq!(
            setup.calls(),
            "start_agent renovate/foo-2.x --reset-local bump https://g/pr/7\n"
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn review_start_from_a_prompt_route_gives_the_prompt() {
        let mut setup = Setup::new("review-prompt", "ok");
        setup.config.routes.0.insert(
            "review".to_string(),
            Route {
                matcher: None,
                skill: None,
                args: None,
                prompt: Some("Review {url}".to_string()),
                ask: None,
                notify: true,
                role: None,
            },
        );

        let (routing, _) = execute(vec![start_review(3)], &[], &setup.context()).await;

        assert_eq!(setup.calls(), "start_agent ABC-1/foo prompt Review https://g/pr/5\n");
        assert_eq!(routing.input.cells["3"], "Review agent started");
    }

    #[test]
    fn dependency_is_the_branch_name_with_no_bot_prefix_and_no_version() {
        assert_eq!(dependency("renovate/foo-1.x"), Some("foo".into()));
        assert_eq!(dependency("renovate/org-foo-bar-2.3.4"), Some("org-foo-bar".into()));
        assert_eq!(
            dependency("dependabot/npm_and_yarn/lodash-4.17.21"),
            Some("lodash".into())
        );
        assert_eq!(dependency("renovate/foo-v2"), Some("foo".into()));
        assert_eq!(dependency("feature/foo-1.x"), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn bump_start_marks_the_older_agent_of_the_dependency_stale() {
        let setup = Setup::new("stale", "ok");
        std::fs::write(setup.base.join("fake/branches"), "renovate/foo-1.x\nrenovate/bar-2.x\n").unwrap();
        let bump = Decision {
            row: 4,
            action: Action::StartBump {
                number: 7,
                title: "Update foo to v2".to_string(),
                branch: "renovate/foo-2.x".to_string(),
                url: "https://g/pr/7".to_string(),
            },
        };

        let (routing, _) = execute(vec![bump], &[], &setup.context()).await;

        let added: Vec<serde_json::Value> = routing.input.add.iter().map(|add| json!(add)).collect();
        assert_eq!(
            added,
            [
                json!({"section": "agent", "number": null, "what": "The bump agent of renovate/foo-1.x is stale",
                    "result": null, "url": null})
            ]
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dismissed_opened_pr_with_no_start_writes_the_none_line() {
        let setup = Setup::new("dismissed", "ok");
        let decisions = vec![
            Decision {
                row: 1,
                action: Action::Dismiss,
            },
            Decision {
                row: 2,
                action: Action::Dismiss,
            },
            start_review(3),
        ];

        let (routing, lines) = execute(decisions, &[opened(1, 6), opened(2, 5)], &setup.context()).await;

        assert_eq!(routing.input.dismiss, [json!(1), json!(2)]);
        assert_eq!(route_actions(&lines), ["6 none", "5 review"]);
    }
}
