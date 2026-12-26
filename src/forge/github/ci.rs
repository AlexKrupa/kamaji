//! The CI of a commit. GitHub has no object for all CI of a commit: it is made of the workflow runs
//! of GitHub Actions, the check runs of other apps, and the commit statuses.

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

use super::{Nodes, Page};
use crate::forge::ci::{CiId, CiStatus, FailureClass};
use crate::forge::event::short;
use crate::platform::shasum12;

/// The fields of `Commit`. The check runs of a workflow run that waits for approval do not exist, so
/// the suites give the runs.
macro_rules! commit_fields {
    ($after_suites:literal, $after_contexts:literal) => {
        commit_fields!($after_suites, $after_contexts, "")
    };
    ($after_suites:literal, $after_contexts:literal, $more_suite_fields:literal) => {
        concat!(
            "oid checkSuites(first: 100",
            $after_suites,
            ") { pageInfo { hasNextPage endCursor } nodes { ",
            $more_suite_fields,
            "status conclusion
      workflowRun { databaseId event runAttempt url workflow { databaseId name } } } }
    statusCheckRollup { state contexts(first: 100",
            $after_contexts,
            ") { pageInfo { hasNextPage endCursor } nodes { __typename
      ... on CheckRun { id databaseId name status conclusion detailsUrl
        checkSuite { app { slug } workflowRun { databaseId } } }
      ... on StatusContext { context state targetUrl createdAt } } } }"
        )
    };
}
pub(super) use commit_fields;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Commit {
    pub oid: String,
    pub check_suites: Option<Page<Suite>>,
    pub status_check_rollup: Option<Rollup>,
}

#[derive(Clone, Debug, Deserialize)]
pub(super) struct Rollup {
    /// Of all pages of the contexts.
    state: Option<String>,
    pub contexts: Page<Context>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Suite {
    status: String,
    conclusion: Option<String>,
    /// Only the query of the trunk has the next two fields.
    created_at: Option<String>,
    branch: Option<Branch>,
    workflow_run: Option<WorkflowRun>,
}

#[derive(Clone, Debug, Deserialize)]
struct Branch {
    name: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorkflowRun {
    database_id: u64,
    event: String,
    run_attempt: u64,
    url: String,
    workflow: Workflow,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Workflow {
    database_id: u64,
    name: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "__typename")]
pub(super) enum Context {
    CheckRun(CheckRun),
    StatusContext(Status),
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CheckRun {
    id: String,
    database_id: u64,
    name: String,
    status: String,
    conclusion: Option<String>,
    details_url: Option<String>,
    check_suite: Option<CheckSuiteRef>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CheckSuiteRef {
    app: Option<App>,
    workflow_run: Option<RunRef>,
}

#[derive(Clone, Debug, Deserialize)]
struct App {
    slug: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunRef {
    database_id: u64,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Status {
    context: String,
    state: String,
    target_url: Option<String>,
    created_at: String,
}

/// The rules of the base branch. Rulesets are in `rules`, and classic branch protection is in
/// `ref_update_rule`.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct BaseRules {
    ref_update_rule: Option<ClassicRule>,
    rules: Option<Nodes<Rule>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ClassicRule {
    required_status_check_contexts: Option<Vec<Option<String>>>,
}

#[derive(Clone, Debug, Deserialize)]
struct Rule {
    parameters: Option<RuleParameters>,
}

/// Empty for a rule of another type.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RuleParameters {
    #[serde(default)]
    required_status_checks: Vec<RequiredCheck>,
}

#[derive(Clone, Debug, Deserialize)]
struct RequiredCheck {
    context: String,
}

impl BaseRules {
    fn required(&self) -> impl Iterator<Item = &str> {
        let classic = self.ref_update_rule.iter();
        let classic = classic.flat_map(|rule| rule.required_status_check_contexts.iter().flatten().flatten());
        let rulesets = self.rules.iter().flat_map(|rules| &rules.nodes);
        let rulesets = rulesets.filter_map(|rule| rule.parameters.as_ref());
        classic.map(String::as_str).chain(rulesets.flat_map(|parameters| {
            parameters
                .required_status_checks
                .iter()
                .map(|check| check.context.as_str())
        }))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct JobFailure {
    pub class: FailureClass,
    /// The annotation that gave the class.
    pub reason: Option<String>,
}

/// GitHub has no field for the reason. The texts are no contract: an unknown one is not a runner
/// failure. A job with a timeout also has the text of a canceled job, so the order counts.
const FAILURE_TEXTS: &[(&str, FailureClass)] = &[
    ("lost communication with the server", FailureClass::Runner),
    ("was not acquired by Runner of type", FailureClass::Runner),
    ("no enabled runners online", FailureClass::Runner),
    ("while awaiting a runner", FailureClass::Runner),
    ("encountered an error while running your job", FailureClass::Runner),
    ("encountered an internal error", FailureClass::Runner),
    ("received a shutdown signal", FailureClass::Runner),
    ("has exceeded the maximum execution time of", FailureClass::Timeout),
    (
        "Canceling since a higher priority waiting request",
        FailureClass::Canceled,
    ),
    ("The run was canceled by", FailureClass::Canceled),
    ("Process completed with exit code", FailureClass::Script),
];

impl JobFailure {
    /// `annotations` are the ones with the level `failure`.
    pub fn from_annotations(annotations: &[String]) -> JobFailure {
        let known = FAILURE_TEXTS.iter().find_map(|(text, class)| {
            let message = annotations.iter().find(|message| message.contains(text))?;
            Some((*class, message))
        });
        JobFailure {
            class: known.map(|(class, _)| class).unwrap_or_default(),
            reason: known
                .map(|(_, message)| message)
                .or(annotations.first())
                .map(|message| short(message.trim())),
        }
    }

    /// False also for an unknown reason.
    pub fn is_failure(&self) -> bool {
        match self.class {
            FailureClass::Runner | FailureClass::Timeout | FailureClass::Script => true,
            FailureClass::Canceled | FailureClass::Unknown => false,
        }
    }
}

/// The failures of jobs by the node id of their check run.
pub(super) type Failures = HashMap<String, JobFailure>;

#[derive(Clone, Debug, PartialEq)]
pub(super) struct FailedCheck {
    pub name: String,
    pub url: Option<String>,
    /// None for a check that is not of GitHub Actions.
    pub job: Option<FailedJobRef>,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct FailedJobRef {
    pub id: u64,
    pub run_id: u64,
    pub node_id: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct CommitCi {
    pub id: CiId,
    pub status: CiStatus,
    /// The id of a failed result with the same failed units. Other units can still run.
    pub failure_id: Option<CiId>,
    /// Of the first unit that waits for a person.
    pub held_url: Option<String>,
    pub failed: Vec<FailedCheck>,
}

struct Unit {
    status: CiStatus,
    /// A re-run changes it.
    identity: String,
    url: Option<String>,
    failed: Vec<FailedCheck>,
}

/// None for a state that does not count: GitHub makes old checks stale.
pub(super) fn state(status: &str, conclusion: Option<&str>) -> Option<CiStatus> {
    match (status, conclusion) {
        ("COMPLETED", Some("STALE")) => None,
        ("COMPLETED", Some("FAILURE" | "TIMED_OUT" | "STARTUP_FAILURE")) => Some(CiStatus::Failed),
        ("COMPLETED", Some("ACTION_REQUIRED")) | ("WAITING", _) => Some(CiStatus::Held),
        ("COMPLETED", Some("CANCELLED")) => Some(CiStatus::Canceled),
        ("COMPLETED", Some("SKIPPED")) => Some(CiStatus::Skipped),
        ("COMPLETED", Some(_)) => Some(CiStatus::Passed),
        _ => Some(CiStatus::Running),
    }
}

impl CheckRun {
    fn state(&self) -> Option<CiStatus> {
        state(&self.status, self.conclusion.as_deref())
    }

    fn run_id(&self) -> Option<u64> {
        Some(self.check_suite.as_ref()?.workflow_run.as_ref()?.database_id)
    }

    fn app(&self) -> Option<&str> {
        Some(&self.check_suite.as_ref()?.app.as_ref()?.slug)
    }

    fn failed(&self) -> FailedCheck {
        FailedCheck {
            name: self.name.clone(),
            url: self.details_url.clone(),
            job: self.run_id().map(|run_id| FailedJobRef {
                id: self.database_id,
                run_id,
                node_id: self.id.clone(),
            }),
        }
    }
}

impl Suite {
    fn is_push_to(&self, branch: &str) -> bool {
        self.workflow_run.as_ref().is_some_and(|run| run.event == "push") && self.is_on(branch)
    }

    fn is_on(&self, branch: &str) -> bool {
        self.branch.as_ref().is_some_and(|known| known.name == branch)
    }
}

impl Commit {
    /// Keeps the CI of the push of the commit to `trunk`, and gives the time of its first run. With no
    /// such run and a run of another branch, the other checks are of the PR of the commit.
    pub fn keep_trunk_push(&mut self, trunk: &str) -> Option<String> {
        let page = self.check_suites.as_mut()?;
        // The oldest suites come first, and the push starts them. Later ones are for example of issues.
        page.page_info.has_next_page = false;
        let suites = &mut page.nodes;
        let is_of_pr = suites
            .iter()
            .any(|suite| suite.workflow_run.is_some() && !suite.is_on(trunk));
        suites.retain(|suite| suite.is_push_to(trunk));
        if suites.is_empty() && is_of_pr {
            self.status_check_rollup = None;
        }
        suites.iter().filter_map(|suite| suite.created_at.clone()).min()
    }

    /// The other pages of the checks cannot change CI that passed if all checks passed.
    pub fn needs_other_pages(&self) -> bool {
        let all_passed = self
            .status_check_rollup
            .as_ref()
            .is_some_and(|rollup| rollup.state.as_deref() == Some("SUCCESS"));
        match self.ci(&Failures::new()).map(|ci| ci.status) {
            // More checks do not end the CI of this commit.
            Some(CiStatus::Running) => false,
            Some(CiStatus::Passed) => !all_passed,
            Some(CiStatus::Failed | CiStatus::Held | CiStatus::Canceled | CiStatus::Skipped) | None => true,
        }
    }

    /// The newest run of each workflow and event. A manual or scheduled run does not count for the
    /// commit.
    fn runs(&self) -> Vec<(&WorkflowRun, Option<CiStatus>)> {
        let mut newest: BTreeMap<(u64, &str), (&WorkflowRun, Option<CiStatus>)> = BTreeMap::new();
        for suite in self.check_suites.iter().flat_map(|suites| &suites.nodes) {
            let Some(run) = &suite.workflow_run else {
                continue;
            };
            if matches!(run.event.as_str(), "workflow_dispatch" | "schedule") {
                continue;
            }
            let state = state(&suite.status, suite.conclusion.as_deref());
            let entry = newest
                .entry((run.workflow.database_id, &run.event))
                .or_insert((run, state));
            if run.database_id > entry.0.database_id {
                *entry = (run, state);
            }
        }
        newest.into_values().collect()
    }

    fn contexts(&self) -> impl Iterator<Item = &Context> {
        self.status_check_rollup
            .iter()
            .flat_map(|rollup| &rollup.contexts.nodes)
    }

    fn check_runs(&self) -> impl Iterator<Item = &CheckRun> {
        self.contexts().filter_map(|context| match context {
            Context::CheckRun(check) => Some(check),
            Context::StatusContext(_) => None,
        })
    }

    fn statuses(&self) -> impl Iterator<Item = &Status> {
        self.contexts().filter_map(|context| match context {
            Context::CheckRun(_) => None,
            Context::StatusContext(status) => Some(status),
        })
    }

    /// The newest check run of each app and name, without GitHub Actions.
    fn other_checks(&self) -> impl Iterator<Item = &CheckRun> {
        let mut newest: BTreeMap<(Option<&str>, &str), &CheckRun> = BTreeMap::new();
        for check in self.check_runs().filter(|check| check.run_id().is_none()) {
            let entry = newest.entry((check.app(), &check.name)).or_insert(check);
            if check.database_id > entry.database_id {
                *entry = check;
            }
        }
        newest.into_values()
    }

    fn jobs_of(&self, run_id: u64) -> impl Iterator<Item = &CheckRun> {
        self.check_runs().filter(move |check| check.run_id() == Some(run_id))
    }

    /// The node ids of the jobs whose annotations tell if they failed. A failed run can also have
    /// them.
    pub fn canceled_jobs(&self) -> Vec<String> {
        self.runs()
            .into_iter()
            .filter(|(_, state)| matches!(state, Some(CiStatus::Canceled | CiStatus::Failed)))
            .flat_map(|(run, _)| self.jobs_of(run.database_id))
            .filter(|job| job.state() == Some(CiStatus::Canceled))
            .map(|job| job.id.clone())
            .collect()
    }

    fn run_unit(&self, run: &WorkflowRun, state: CiStatus, failures: &Failures) -> Unit {
        let is_failed = |job: &&CheckRun| match job.state() {
            Some(CiStatus::Failed) => true,
            Some(CiStatus::Canceled) => failures.get(&job.id).is_some_and(JobFailure::is_failure),
            Some(CiStatus::Running | CiStatus::Passed | CiStatus::Held | CiStatus::Skipped) | None => false,
        };
        let mut failed: Vec<FailedCheck> = self
            .jobs_of(run.database_id)
            .filter(is_failed)
            .map(CheckRun::failed)
            .collect();
        let status = match state {
            // A timeout or a runner problem also cancels a run.
            CiStatus::Canceled if !failed.is_empty() => CiStatus::Failed,
            state => state,
        };
        if status != CiStatus::Failed {
            failed.clear();
        } else if failed.is_empty() {
            // An error in the workflow file: the run has no job.
            failed.push(FailedCheck {
                name: run.workflow.name.clone(),
                url: Some(run.url.clone()),
                job: None,
            });
        }
        Unit {
            status,
            identity: format!("{}.{}", run.database_id, run.run_attempt),
            url: Some(run.url.clone()),
            failed,
        }
    }

    fn units(&self, failures: &Failures) -> Vec<Unit> {
        let runs: Vec<(&WorkflowRun, Unit)> = self
            .runs()
            .into_iter()
            .filter_map(|(run, state)| Some((run, self.run_unit(run, state?, failures))))
            .collect();
        // Runs of different events can share a concurrency group, and the newer one cancels the other.
        let known: Vec<(u64, u64)> = runs
            .iter()
            .map(|(run, _)| (run.workflow.database_id, run.database_id))
            .collect();
        let is_replaced = |run: &WorkflowRun| {
            let mut others = known.iter();
            others.any(|(workflow, id)| *workflow == run.workflow.database_id && *id > run.database_id)
        };
        let runs = runs
            .into_iter()
            .filter(|(run, unit)| unit.status != CiStatus::Canceled || !is_replaced(run))
            .map(|(_, unit)| unit);
        let checks = self.other_checks().filter_map(|check| {
            let status = check.state()?;
            Some(Unit {
                status,
                identity: check.database_id.to_string(),
                url: check.details_url.clone(),
                failed: match status {
                    CiStatus::Failed => vec![check.failed()],
                    CiStatus::Running | CiStatus::Passed | CiStatus::Held | CiStatus::Canceled | CiStatus::Skipped => {
                        Vec::new()
                    }
                },
            })
        });
        let statuses = self.statuses().map(|status| {
            let failed = FailedCheck {
                name: status.context.clone(),
                url: status.target_url.clone(),
                job: None,
            };
            let (state, failed) = match status.state.as_str() {
                "SUCCESS" => (CiStatus::Passed, Vec::new()),
                "FAILURE" | "ERROR" => (CiStatus::Failed, vec![failed]),
                _ => (CiStatus::Running, Vec::new()),
            };
            Unit {
                status: state,
                identity: format!("{}@{}", status.context, status.created_at),
                url: status.target_url.clone(),
                failed,
            }
        });
        runs.chain(checks).chain(statuses).collect()
    }

    /// None for a commit with no CI. `failures` has the jobs of `canceled_jobs`.
    pub fn ci(&self, failures: &Failures) -> Option<CommitCi> {
        let units = self.units(failures);
        let has = |status: CiStatus| units.iter().any(|unit| unit.status == status);
        let status = match units.is_empty() {
            true => return None,
            false if has(CiStatus::Running) => CiStatus::Running,
            false if has(CiStatus::Failed) => CiStatus::Failed,
            false if has(CiStatus::Held) => CiStatus::Held,
            false if has(CiStatus::Canceled) => CiStatus::Canceled,
            false if has(CiStatus::Passed) => CiStatus::Passed,
            false => CiStatus::Skipped,
        };
        let failed_units = || units.iter().filter(|unit| unit.status == CiStatus::Failed);
        // The attempt makes a re-run that fails again a new result.
        let mut identities: Vec<&str> = failed_units().map(|unit| unit.identity.as_str()).collect();
        identities.sort_unstable();
        let failure_id =
            (!identities.is_empty()).then(|| CiId::new(format!("{}:{}", self.oid, shasum12(&identities.join(" ")))));
        let id = match status {
            CiStatus::Failed => failure_id.clone(),
            CiStatus::Running | CiStatus::Passed | CiStatus::Held | CiStatus::Canceled | CiStatus::Skipped => None,
        };
        let held = units.iter().find(|unit| unit.status == CiStatus::Held);
        Some(CommitCi {
            id: id.unwrap_or_else(|| CiId::new(&self.oid)),
            status,
            failure_id,
            held_url: held.and_then(|unit| unit.url.clone()),
            failed: failed_units().flat_map(|unit| unit.failed.clone()).collect(),
        })
    }

    /// The required checks that did not start.
    pub fn missing_checks<'a>(&self, rules: &'a BaseRules) -> Vec<&'a str> {
        let is_known = |name: &str| {
            self.check_runs().any(|check| check.name == name) || self.statuses().any(|status| status.context == name)
        };
        let mut missing: Vec<&str> = rules.required().filter(|name| !is_known(name)).collect();
        missing.sort_unstable();
        missing.dedup();
        missing
    }

    /// Two runs of a commit can have a check with the same name: the newest one counts.
    pub fn has_canceled_required_check(&self, rules: &BaseRules) -> bool {
        rules.required().any(|name| {
            let checks = self.check_runs().filter(|check| check.name == name);
            let newest = checks.max_by_key(|check| check.database_id);
            newest.is_some_and(|check| check.state() == Some(CiStatus::Canceled))
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn run(id: u64, workflow: u64, event: &str, status: &str, conclusion: Value) -> Value {
        json!({"status": status, "conclusion": conclusion, "workflowRun": {
            "databaseId": id, "event": event, "runAttempt": 1, "url": format!("u/runs/{id}"),
            "workflow": {"databaseId": workflow, "name": format!("W{workflow}")}}})
    }

    fn ended(id: u64, conclusion: &str) -> Value {
        run(id, id, "pull_request", "COMPLETED", json!(conclusion))
    }

    fn job(id: u64, run: u64, name: &str, conclusion: &str) -> Value {
        json!({"__typename": "CheckRun", "id": format!("CR_{id}"), "databaseId": id, "name": name,
            "status": "COMPLETED", "conclusion": conclusion, "detailsUrl": format!("u/job/{id}"),
            "checkSuite": {"app": {"slug": "github-actions"}, "workflowRun": {"databaseId": run}}})
    }

    fn check(id: u64, name: &str, status: &str, conclusion: Value) -> Value {
        json!({"__typename": "CheckRun", "id": format!("CR_{id}"), "databaseId": id, "name": name,
            "status": status, "conclusion": conclusion, "detailsUrl": format!("u/check/{id}"),
            "checkSuite": {"app": {"slug": "circleci"}, "workflowRun": null}})
    }

    fn status(context: &str, state: &str) -> Value {
        json!({"__typename": "StatusContext", "context": context, "state": state, "targetUrl": null,
            "createdAt": "2026-12-25T22:48:37Z"})
    }

    fn commit(suites: Vec<Value>, contexts: Vec<Value>) -> Commit {
        let page = json!({"hasNextPage": false, "endCursor": null});
        serde_json::from_value(json!({"oid": "abc", "checkSuites": {"pageInfo": page, "nodes": suites},
            "statusCheckRollup": {"contexts": {"pageInfo": page, "nodes": contexts}}}))
        .unwrap()
    }

    fn status_of(suites: Vec<Value>, contexts: Vec<Value>) -> Option<CiStatus> {
        commit(suites, contexts).ci(&Failures::new()).map(|ci| ci.status)
    }

    fn rules(classic: &[&str], rulesets: &[&str]) -> BaseRules {
        let rulesets: Vec<Value> = rulesets.iter().map(|name| json!({"context": name})).collect();
        serde_json::from_value(json!({
            "refUpdateRule": {"requiredStatusCheckContexts": classic},
            "rules": {"nodes": [{"type": "DELETION", "parameters": null}, {"type": "PULL_REQUEST", "parameters": {}},
                {"type": "REQUIRED_STATUS_CHECKS", "parameters": {"requiredStatusChecks": rulesets}}]}}))
        .unwrap()
    }

    #[test]
    fn the_first_state_of_the_order_gives_the_result() {
        use CiStatus::{Canceled, Failed, Held, Passed, Running, Skipped};
        let states = |list: &[&str]| -> Option<CiStatus> {
            let suites = list.iter().enumerate().map(|(index, state)| match *state {
                "IN_PROGRESS" | "WAITING" => run(index as u64, index as u64, "push", state, Value::Null),
                conclusion => ended(index as u64, conclusion),
            });
            status_of(suites.collect(), Vec::new())
        };

        for (units, expected) in [
            (&["SUCCESS", "FAILURE", "IN_PROGRESS"][..], Some(Running)),
            (&["ACTION_REQUIRED", "FAILURE"], Some(Failed)),
            (&["SUCCESS", "STARTUP_FAILURE"], Some(Failed)),
            (&["TIMED_OUT"], Some(Failed)),
            (&["CANCELLED", "ACTION_REQUIRED"], Some(Held)),
            (&["SUCCESS", "WAITING"], Some(Held)),
            (&["SUCCESS", "CANCELLED"], Some(Canceled)),
            (&["SKIPPED", "SKIPPED"], Some(Skipped)),
            (&["SKIPPED", "SUCCESS"], Some(Passed)),
            (&["NEUTRAL"], Some(Passed)),
            (&["STALE", "SUCCESS"], Some(Passed)),
            (&["STALE"], None),
            (&[], None),
        ] {
            assert_eq!(states(units), expected, "{units:?}");
        }
    }

    #[test]
    fn a_check_of_another_app_and_a_commit_status_count() {
        let passed = || vec![ended(1, "SUCCESS")];

        for (context, expected) in [
            (check(5, "lint", "IN_PROGRESS", Value::Null), CiStatus::Running),
            (check(5, "lint", "COMPLETED", json!("FAILURE")), CiStatus::Failed),
            (status("ext", "PENDING"), CiStatus::Running),
            (status("ext", "ERROR"), CiStatus::Failed),
            (status("ext", "SUCCESS"), CiStatus::Passed),
        ] {
            assert_eq!(status_of(passed(), vec![context.clone()]), Some(expected), "{context}");
        }
    }

    #[test]
    fn a_failed_job_of_a_passed_run_does_not_count() {
        let ci = commit(vec![ended(1, "SUCCESS")], vec![job(10, 1, "optional", "FAILURE")])
            .ci(&Failures::new())
            .unwrap();

        assert_eq!((ci.status, ci.failed), (CiStatus::Passed, Vec::new()));
    }

    #[test]
    fn only_the_newest_run_of_a_workflow_and_event_counts() {
        let of = |id: u64, event: &str, conclusion: &str| run(id, 7, event, "COMPLETED", json!(conclusion));

        let newest = status_of(
            vec![of(2, "pull_request", "SUCCESS"), of(1, "pull_request", "FAILURE")],
            Vec::new(),
        );
        let both_events = status_of(
            vec![of(2, "push", "SUCCESS"), of(1, "pull_request", "FAILURE")],
            Vec::new(),
        );
        let manual = status_of(
            vec![of(2, "workflow_dispatch", "FAILURE"), of(3, "schedule", "FAILURE")],
            Vec::new(),
        );

        assert_eq!(newest, Some(CiStatus::Passed));
        assert_eq!(both_events, Some(CiStatus::Failed));
        assert_eq!(manual, None);
    }

    #[test]
    fn a_newer_run_of_the_same_workflow_replaces_a_canceled_run() {
        let of = |id: u64, workflow: u64, event: &str, conclusion: &str| {
            run(id, workflow, event, "COMPLETED", json!(conclusion))
        };
        let after_canceled_push = |newer: Value| status_of(vec![of(1, 7, "push", "CANCELLED"), newer], Vec::new());

        for (newer, expected) in [
            (of(2, 7, "pull_request", "SUCCESS"), CiStatus::Passed),
            (of(2, 7, "pull_request", "FAILURE"), CiStatus::Failed),
            (run(2, 7, "pull_request", "IN_PROGRESS", Value::Null), CiStatus::Running),
            (of(2, 7, "pull_request", "CANCELLED"), CiStatus::Canceled),
            (of(2, 8, "pull_request", "SUCCESS"), CiStatus::Canceled),
        ] {
            assert_eq!(after_canceled_push(newer.clone()), Some(expected), "{newer}");
        }
        let older = vec![of(1, 7, "push", "SUCCESS"), of(2, 7, "pull_request", "CANCELLED")];
        assert_eq!(status_of(older, Vec::new()), Some(CiStatus::Canceled));
    }

    #[test]
    fn a_newer_run_of_another_event_does_not_replace_a_run_with_a_timeout() {
        let commit = commit(
            vec![
                run(1, 7, "push", "COMPLETED", json!("CANCELLED")),
                run(2, 7, "pull_request", "COMPLETED", json!("SUCCESS")),
            ],
            vec![job(10, 1, "slow", "CANCELLED")],
        );
        let text = "The job has exceeded the maximum execution time of 1m0s".to_string();
        let failures = Failures::from([("CR_10".to_string(), JobFailure::from_annotations(&[text]))]);

        assert_eq!(commit.ci(&failures).unwrap().status, CiStatus::Failed);
    }

    #[test]
    fn a_run_that_a_timeout_canceled_is_failed_with_its_job() {
        let commit = commit(
            vec![ended(1, "CANCELLED")],
            vec![job(10, 1, "slow", "CANCELLED"), job(11, 1, "test", "SUCCESS")],
        );
        let with_text = |text: &str| {
            let failure = JobFailure::from_annotations(&[text.to_string()]);
            commit.ci(&Failures::from([("CR_10".to_string(), failure)])).unwrap()
        };

        assert_eq!(commit.canceled_jobs(), ["CR_10"]);
        let timeout = with_text("The job has exceeded the maximum execution time of 1m0s");
        let names: Vec<&str> = timeout.failed.iter().map(|job| job.name.as_str()).collect();
        assert_eq!((timeout.status, names), (CiStatus::Failed, vec!["slow"]));
        assert_eq!(with_text("The run was canceled by @anna.").status, CiStatus::Canceled);
        assert_eq!(with_text("Something new").status, CiStatus::Canceled);
    }

    #[test]
    fn a_job_that_a_timeout_canceled_is_in_a_failed_run_too() {
        let commit = commit(
            vec![ended(1, "FAILURE")],
            vec![job(10, 1, "slow", "CANCELLED"), job(11, 1, "test", "FAILURE")],
        );
        let text = "The job has exceeded the maximum execution time of 1m0s".to_string();
        let failures = Failures::from([("CR_10".to_string(), JobFailure::from_annotations(&[text]))]);

        let failed = commit.ci(&failures).unwrap().failed;

        assert_eq!(commit.canceled_jobs(), ["CR_10"]);
        let names: Vec<&str> = failed.iter().map(|job| job.name.as_str()).collect();
        assert_eq!(names, ["slow", "test"]);
    }

    #[test]
    fn a_startup_failure_has_the_name_of_its_workflow() {
        let ci = commit(vec![ended(4, "STARTUP_FAILURE")], Vec::new())
            .ci(&Failures::new())
            .unwrap();

        assert_eq!(ci.failed[0].name, "W4");
    }

    #[test]
    fn a_rerun_that_fails_again_has_a_different_id_and_a_later_success_does_not_change_it() {
        let failed_attempt = |attempt: u64, contexts: Vec<Value>| {
            let mut suite = ended(1, "FAILURE");
            suite["workflowRun"]["runAttempt"] = json!(attempt);
            commit(vec![suite], contexts).ci(&Failures::new()).unwrap().id
        };

        assert_ne!(failed_attempt(1, Vec::new()), failed_attempt(2, Vec::new()));
        assert_eq!(
            failed_attempt(1, Vec::new()),
            failed_attempt(1, vec![status("ext", "SUCCESS")])
        );
    }

    #[test]
    fn a_failure_keeps_its_id_while_other_ci_runs() {
        let failure_id = |contexts: Vec<Value>| {
            let ci = commit(vec![ended(1, "FAILURE")], contexts)
                .ci(&Failures::new())
                .unwrap();
            (ci.status, ci.failure_id.unwrap())
        };

        let (failed, id) = failure_id(Vec::new());
        let (running, same_id) = failure_id(vec![status("ext", "PENDING")]);

        assert_eq!([failed, running], [CiStatus::Failed, CiStatus::Running]);
        assert_eq!(id, same_id);
    }

    #[test]
    fn only_the_newest_check_of_a_name_can_be_a_canceled_required_check() {
        let canceled = |jobs: Vec<Value>| commit(Vec::new(), jobs).has_canceled_required_check(&rules(&[], &["build"]));
        let old = || job(10, 1, "build", "CANCELLED");

        assert!(canceled(vec![old()]));
        assert!(!canceled(vec![old(), job(11, 2, "build", "SUCCESS")]));
        assert!(!canceled(vec![job(10, 1, "other", "CANCELLED")]));
    }

    #[test]
    fn held_ci_has_the_url_of_its_run() {
        let ci = commit(vec![ended(1, "SUCCESS"), ended(2, "ACTION_REQUIRED")], Vec::new())
            .ci(&Failures::new())
            .unwrap();

        assert_eq!(ci.held_url.as_deref(), Some("u/runs/2"));
    }

    #[test]
    fn missing_checks_come_from_both_kinds_of_rules() {
        let commit = commit(
            vec![ended(1, "SUCCESS")],
            vec![job(10, 1, "build", "SUCCESS"), status("ext", "SUCCESS")],
        );

        assert_eq!(
            commit.missing_checks(&rules(&["build", "deploy"], &["ext", "all"])),
            ["all", "deploy"]
        );
        assert!(commit.missing_checks(&BaseRules::default()).is_empty());
    }

    #[test]
    fn annotations_give_the_failure_class() {
        let class = |texts: &[&str]| {
            let texts: Vec<String> = texts.iter().map(|text| text.to_string()).collect();
            JobFailure::from_annotations(&texts).class
        };

        for (texts, expected) in [
            (
                &["The hosted runner lost communication with the server."][..],
                FailureClass::Runner,
            ),
            (
                &["The job was not acquired by Runner of type hosted even after multiple attempts"],
                FailureClass::Runner,
            ),
            (
                &[
                    "The operation was canceled.",
                    "The job has exceeded the maximum execution time of 1m0s",
                ],
                FailureClass::Timeout,
            ),
            (&["The run was canceled by @anna."], FailureClass::Canceled),
            (
                &["assert failed", "Process completed with exit code 3."],
                FailureClass::Script,
            ),
            (&["Something new"], FailureClass::Unknown),
            (&[], FailureClass::Unknown),
        ] {
            assert_eq!(class(texts), expected, "{texts:?}");
        }
    }
}
