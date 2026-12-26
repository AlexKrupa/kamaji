//! The finished CI of the trunk.

use std::collections::HashMap;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;

use super::ci::{Commit, FailedCheck, FailedJobRef, Failures, commit_fields, state};
use super::jobs::failed_jobs;
use super::prs::{job_nodes, set_failed_checks};
use super::summary::{fetch_failures, fetch_other_pages};
use super::{Nodes, Project};
use crate::forge::ci::{CiId, CiStatus};
use crate::forge::event::{Event, EventKind};
use crate::forge::hub::HubCi;
use crate::forge::{ForgeError, uri_encode};
use crate::gh::{ApiError, Gh};
use crate::parallel::{Task, parallel};
use crate::platform::utc_milliseconds;

/// CI that ends after this count of newer commits gives no event.
const COMMITS: usize = 20;

/// The same for the runs of one trigger, which are of all workflows.
const RUNS: usize = 50;

const TRUNK_QUERY: &str = concat!(
    "query Trunk($owner: String!, $repo: String!, $count: Int!) {
  repository(owner: $owner, name: $repo) { defaultBranchRef { target { ... on Commit {
    history(first: $count) { nodes { committedDate parents(first: 1) { nodes { oid } } ",
    commit_fields!("", "", "createdAt branch { name } "),
    " } } } } } }
}"
);

const CANCELED_QUERY: &str = "query CanceledJobs($ids: [ID!]!) {
  nodes(ids: $ids) { ... on CheckSuite { id
    checkRuns(first: 100, filterBy: {conclusions: [CANCELLED]}) { nodes { id } } } }
}";

#[derive(Default)]
pub(super) struct Trunk {
    /// The newest first.
    pub ci: Vec<HubCi>,
    /// By `HubCi::logs`, only of failed CI.
    failed: HashMap<String, FailedCi>,
}

enum FailedCi {
    Commit(Vec<FailedCheck>),
    Run(Run),
}

/// The states of a GitLab pipeline that ended.
fn has_ended(status: CiStatus) -> bool {
    match status {
        CiStatus::Passed | CiStatus::Failed | CiStatus::Canceled => true,
        CiStatus::Running | CiStatus::Held | CiStatus::Skipped => false,
    }
}

/// CI that passed can fail later, because GitHub has no end of the CI of a commit. A re-run that
/// fails again has the same id, as on GitLab.
fn ci_id(logs: &str, status: CiStatus) -> CiId {
    match status {
        CiStatus::Failed => CiId::new(format!("{logs}:failed")),
        CiStatus::Running | CiStatus::Passed | CiStatus::Held | CiStatus::Canceled | CiStatus::Skipped => {
            CiId::new(logs)
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrunkCommit {
    committed_date: String,
    parents: Nodes<Parent>,
    #[serde(flatten)]
    commit: Commit,
}

#[derive(Deserialize)]
struct Parent {
    oid: String,
}

/// The newest first.
async fn fetch_history(gh: &Gh, project: &Project) -> Result<Vec<TrunkCommit>, ForgeError> {
    #[derive(Deserialize)]
    struct Answer {
        repository: Repository,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Repository {
        default_branch_ref: Option<Branch>,
    }
    #[derive(Deserialize)]
    struct Branch {
        target: Target,
    }
    #[derive(Deserialize)]
    struct Target {
        history: Nodes<TrunkCommit>,
    }
    let mut count = COMMITS;
    let answer: Answer = loop {
        let mut variables = project.variables();
        variables["count"] = json!(count);
        match gh.graphql(TRUNK_QUERY, variables).await {
            Err(ApiError::TooLarge(_)) if count > 1 => count /= 2,
            answer => break answer?,
        }
    };
    let branch = answer.repository.default_branch_ref;
    Ok(branch.map(|branch| branch.target.history.nodes).unwrap_or_default())
}

/// Without the commits that a merge added: their CI is of their PR.
fn first_parents(history: Vec<TrunkCommit>) -> Vec<TrunkCommit> {
    let mut next = history.first().map(|commit| commit.commit.oid.clone());
    let mut commits = Vec::new();
    for commit in history {
        if next.as_ref() == Some(&commit.commit.oid) {
            next = commit.parents.nodes.first().map(|parent| parent.oid.clone());
            commits.push(commit);
        }
    }
    commits
}

async fn commit_ci(gh: &Arc<Gh>, project: &Project, trunk: &str) -> Result<Vec<(HubCi, Option<FailedCi>)>, ForgeError> {
    let fetches = first_parents(fetch_history(gh, project).await?)
        .into_iter()
        .map(
            |TrunkCommit {
                 committed_date,
                 mut commit,
                 ..
             }| {
                let (gh, project) = (gh.clone(), project.clone());
                let time = commit.keep_trunk_push(trunk).unwrap_or(committed_date);
                Box::pin(async move {
                    if commit.needs_other_pages() {
                        fetch_other_pages(&gh, &project, &mut commit).await?;
                    }
                    Ok((time, commit))
                }) as Task<_>
            },
        )
        .collect();
    let commits: Vec<(String, Commit)> = parallel(fetches).await.into_iter().collect::<Result<_, ForgeError>>()?;
    let canceled: Vec<String> = commits.iter().flat_map(|(_, commit)| commit.canceled_jobs()).collect();
    let failures = fetch_failures(gh, &canceled).await?;
    let Project { owner, name } = project;
    let of_commit = |(time, commit): &(String, Commit)| {
        let ci = commit.ci(&failures).filter(|ci| has_ended(ci.status))?;
        let hub_ci = HubCi {
            id: ci_id(&commit.oid, ci.status),
            status: ci.status,
            time_ms: utc_milliseconds(time).unwrap_or_default(),
            logs: commit.oid.clone(),
            url: format!("https://github.com/{owner}/{name}/commit/{}/checks", commit.oid),
            trigger: None,
        };
        let failed = (ci.status == CiStatus::Failed).then_some(FailedCi::Commit(ci.failed));
        Some((hub_ci, failed))
    };
    let mut all: Vec<(HubCi, Option<FailedCi>)> = commits.iter().filter_map(of_commit).collect();
    set_history_order(all.iter_mut().map(|(ci, _)| ci));
    Ok(all)
}

/// `commits` are the newest first. With no run of the push, the time is the one of the commit, which
/// can be older than the push of its parent.
fn set_history_order<'a>(commits: impl DoubleEndedIterator<Item = &'a mut HubCi>) {
    let mut newest_ms = i64::MIN;
    for ci in commits.rev() {
        newest_ms = newest_ms.max(ci.time_ms);
        ci.time_ms = newest_ms;
    }
}

#[derive(Deserialize)]
struct Run {
    id: u64,
    name: Option<String>,
    conclusion: Option<String>,
    created_at: String,
    html_url: String,
    check_suite_node_id: String,
}

impl Run {
    fn status(&self) -> Option<CiStatus> {
        let conclusion = self.conclusion.as_ref().map(|text| text.to_ascii_uppercase());
        state("COMPLETED", conclusion.as_deref())
    }
}

/// The node ids of the canceled jobs of each check suite.
async fn fetch_canceled_jobs(gh: &Gh, suites: &[&str]) -> Result<HashMap<String, Vec<String>>, ForgeError> {
    #[derive(Deserialize)]
    struct Answer {
        nodes: Vec<Option<Suite>>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Suite {
        id: String,
        check_runs: Option<Nodes<Job>>,
    }
    #[derive(Deserialize)]
    struct Job {
        id: String,
    }
    if suites.is_empty() {
        return Ok(HashMap::new());
    }
    let answer: Answer = gh.graphql(CANCELED_QUERY, json!({"ids": suites})).await?;
    let suites = answer.nodes.into_iter().flatten().map(|suite| {
        let jobs = suite.check_runs.map(|jobs| jobs.nodes).unwrap_or_default();
        (suite.id, jobs.into_iter().map(|job| job.id).collect())
    });
    Ok(suites.collect())
}

/// `trigger` is an event of GitHub Actions.
async fn run_ci(
    gh: &Gh,
    project: &Project,
    trunk: &str,
    trigger: &str,
) -> Result<Vec<(HubCi, Option<FailedCi>)>, ForgeError> {
    #[derive(Deserialize)]
    struct Answer {
        workflow_runs: Vec<Run>,
    }
    let path = format!(
        "actions/runs?branch={}&event={trigger}&status=completed&per_page={RUNS}&exclude_pull_requests=true",
        uri_encode(trunk)
    );
    let Answer { workflow_runs: runs } = gh.get_json(&project.rest(&path)).await?;
    let canceled = runs.iter().filter(|run| run.status() == Some(CiStatus::Canceled));
    let suites: Vec<&str> = canceled.map(|run| run.check_suite_node_id.as_str()).collect();
    let jobs = fetch_canceled_jobs(gh, &suites).await?;
    let failures: Failures = fetch_failures(gh, &jobs.values().flatten().cloned().collect::<Vec<_>>()).await?;
    // A timeout or a runner problem also cancels a run.
    let has_failed_job = |run: &Run| {
        let mut jobs = jobs.get(&run.check_suite_node_id).into_iter().flatten();
        jobs.any(|job| failures.get(job).is_some_and(|failure| failure.is_failure()))
    };
    let of_run = |run: Run| {
        let status = match run.status()? {
            CiStatus::Canceled if has_failed_job(&run) => CiStatus::Failed,
            status => status,
        };
        let logs = run.id.to_string();
        let ci = has_ended(status).then(|| HubCi {
            id: ci_id(&logs, status),
            status,
            time_ms: utc_milliseconds(&run.created_at).unwrap_or_default(),
            logs,
            url: run.html_url.clone(),
            trigger: Some(trigger.to_string()),
        })?;
        let failed = (status == CiStatus::Failed).then_some(FailedCi::Run(run));
        Some((ci, failed))
    };
    Ok(runs.into_iter().filter_map(of_run).collect())
}

/// `trunk` is None for a repo with no commit.
pub(super) async fn fetch_trunk(gh: &Arc<Gh>, project: &Project, trunk: Option<&str>) -> Result<Trunk, ForgeError> {
    let Some(trunk) = trunk else {
        return Ok(Trunk::default());
    };
    let (commits, scheduled, manual) = tokio::join!(
        commit_ci(gh, project, trunk),
        run_ci(gh, project, trunk, "schedule"),
        run_ci(gh, project, trunk, "workflow_dispatch"),
    );
    let mut all = Trunk::default();
    for (ci, failed) in commits?.into_iter().chain(scheduled?).chain(manual?) {
        if let Some(failed) = failed {
            all.failed.insert(ci.logs.clone(), failed);
        }
        all.ci.push(ci);
    }
    all.ci.sort_by_key(|ci| std::cmp::Reverse(ci.time_ms));
    Ok(all)
}

/// Adds the failed jobs to the events of failed CI. Call this before the state is saved, so that a
/// failed call gives the events again.
pub(super) async fn add_jobs(
    gh: &Gh,
    project: &Project,
    trunk: &Trunk,
    events: &mut [Event],
) -> Result<(), ForgeError> {
    for event in events.iter_mut().filter(|event| event.kind == EventKind::TrunkFailed) {
        match event.ci.as_ref().and_then(|ci| trunk.failed.get(ci)) {
            Some(FailedCi::Commit(checks)) => {
                let failures = fetch_failures(gh, &job_nodes(checks)).await?;
                set_failed_checks(event, checks, failures);
            }
            Some(FailedCi::Run(run)) => {
                let (checks, failures) = checks_of_run(gh, project, run).await?;
                set_failed_checks(event, &checks, failures);
            }
            None => {}
        }
    }
    Ok(())
}

async fn checks_of_run(gh: &Gh, project: &Project, run: &Run) -> Result<(Vec<FailedCheck>, Failures), ForgeError> {
    let jobs = failed_jobs(gh, project, run.id).await?;
    if jobs.is_empty() {
        // An error in the workflow file: the run has no job.
        let check = FailedCheck {
            name: run.name.clone().unwrap_or_else(|| "workflow run".to_string()),
            url: None,
            job: None,
        };
        return Ok((vec![check], Failures::new()));
    }
    let checks = jobs.into_iter().map(|(job, failure)| {
        let node_id = job.node_id.clone();
        let check = FailedCheck {
            name: job.name,
            url: job.html_url,
            job: Some(FailedJobRef {
                id: job.id,
                run_id: run.id,
                node_id: job.node_id,
            }),
        };
        (check, (node_id, failure))
    });
    Ok(checks.unzip())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn commit(oid: &str, parent: &str, suites: Value, contexts: Value) -> TrunkCommit {
        let page = json!({"hasNextPage": true, "endCursor": "c"});
        serde_json::from_value(json!({"committedDate": "2026-12-01T10:00:00Z", "oid": oid,
            "parents": {"nodes": [{"oid": parent}]}, "checkSuites": {"pageInfo": page, "nodes": suites},
            "statusCheckRollup": {"contexts": {"pageInfo": {}, "nodes": contexts}}}))
        .unwrap()
    }

    fn suite(id: u64, event: &str, branch: Option<&str>, conclusion: &str) -> Value {
        json!({"status": "COMPLETED", "conclusion": conclusion, "createdAt": format!("2026-12-01T10:0{id}:00Z"),
            "branch": branch.map(|name| json!({"name": name})), "workflowRun": {"databaseId": id, "event": event,
                "runAttempt": 1, "url": "u", "workflow": {"databaseId": id, "name": "CI"}}})
    }

    #[test]
    fn the_commits_of_a_merged_branch_do_not_count() {
        let commits = [("m", "b"), ("x2", "x1"), ("b", "a"), ("x1", "a"), ("a", "0")];
        let history = commits.map(|(oid, parent)| commit(oid, parent, json!([]), json!([])));

        let kept = first_parents(history.into());

        let oids: Vec<&str> = kept.iter().map(|commit| commit.commit.oid.as_str()).collect();
        assert_eq!(oids, ["m", "b", "a"]);
    }

    #[test]
    fn a_commit_is_not_older_than_its_parent() {
        let ci = |id: &str, time_ms: i64| HubCi {
            id: CiId::new(id),
            status: CiStatus::Passed,
            time_ms,
            logs: id.to_string(),
            url: String::new(),
            trigger: None,
        };
        let mut commits = [ci("d", 50), ci("c", 10), ci("b", 40), ci("a", 30)];

        set_history_order(commits.iter_mut());

        assert_eq!(commits.map(|ci| ci.time_ms), [50, 40, 40, 30]);
    }

    /// The status is of another app, for example of a coverage service.
    #[test]
    fn a_commit_status_counts_except_for_a_commit_with_only_the_ci_of_its_pr() {
        let status = json!([{"__typename": "StatusContext", "context": "ext", "state": "FAILURE", "targetUrl": null,
            "createdAt": "2026-12-01T10:00:00Z"}]);
        let result = |suites: Value| {
            let mut commit = commit("a", "0", suites, status.clone()).commit;
            let time = commit.keep_trunk_push("main");
            (time, commit.ci(&Failures::new()).map(|ci| ci.status))
        };

        let push = suite(3, "push", Some("main"), "SUCCESS");
        let of_pr = suite(1, "pull_request", None, "SUCCESS");
        let issue = suite(2, "issues", Some("main"), "SUCCESS");
        let time = Some("2026-12-01T10:03:00Z".to_string());
        assert_eq!(result(json!([push, of_pr])), (time, Some(CiStatus::Failed)));
        assert_eq!(result(json!([issue])), (None, Some(CiStatus::Failed)));
        assert_eq!(result(json!([])), (None, Some(CiStatus::Failed)));
        assert_eq!(result(json!([of_pr])), (None, None));
    }
}
