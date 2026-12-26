//! The daemon with a GitHub repo.

mod support;

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use support::daemon::{Kamaji, wait_for};
use support::{URL, github_pr, hash12};

/// A repo with a worktree on `branch`, which has a PR.
fn github_worktree(w: &Kamaji, branch: &str) -> PathBuf {
    let repo = w.env.dir.join("hubapp");
    w.env.git_repo(&repo, "git@github.com:me/app.git");
    w.env.commit(&repo, "one");
    let worktree = w.env.dir.join("github-wt");
    let path = worktree.to_str().unwrap();
    w.env.git(&repo, &["worktree", "add", "-q", "-b", branch, path]);
    worktree
}

fn save(w: &Kamaji, answer: &Value) {
    let name = format!("pr_{}.json", answer["Base"]["number"]);
    w.env.gh_answer(&name, &answer.to_string());
}

/// The PR of `failed.json` before its CI ends.
fn running() -> Value {
    let mut answer = github_pr("failed");
    let suite = &mut answer["Ci"]["commits"]["nodes"][0]["commit"]["checkSuites"]["nodes"][0];
    suite["status"] = json!("IN_PROGRESS");
    suite["conclusion"] = Value::Null;
    answer
}

fn watch(w: &Kamaji, folder: &Path, args: &[&str]) -> support::Run {
    let mut command = w.watch_command(args);
    command.current_dir(folder);
    w.run(command)
}

fn event_lines(w: &Kamaji, text: &str) -> usize {
    let events = std::fs::read_to_string(w.kamaji.join("events.jsonl")).unwrap_or_default();
    events.lines().filter(|line| line.contains(text)).count()
}

fn calls(w: &Kamaji, name: &str) -> usize {
    w.env.calls().lines().filter(|line| line.ends_with(name)).count()
}

#[test]
fn one_daemon_serves_a_gitlab_repo_and_a_github_repo() {
    let w = Kamaji::with_real_forges();
    save(&w, &running());
    let github = github_worktree(&w, "fail");
    let gitlab = w.env.dir.join("gitlab-wt");
    w.env.commit(&w.env.repo, "one");
    let path = gitlab.to_str().unwrap();
    w.env.git(&w.env.repo, &["worktree", "add", "-q", "-b", "foo", path]);
    let pr = |pipeline: Value| {
        json!({"iid": "5", "title": "Add foo", "webUrl": format!("{URL}/5"), "sourceBranch": "foo",
            "state": "opened", "draft": false, "mergeUser": null, "headPipeline": pipeline,
            "approvedBy": {"nodes": []}, "detailedMergeStatus": "NOT_APPROVED", "conflicts": false,
            "mergeable": false, "updatedAt": "2026-12-01T10:00:00Z", "userNotesCount": 0})
    };
    w.env.fixture("gql_5", &pr(Value::Null).to_string());

    for (folder, number) in [(&github, "1"), (&gitlab, "5")] {
        let run = watch(&w, folder, &["--pr", number]);
        assert_eq!(run.code, 0, "{}", run.err);
    }
    let keys = [&github, &gitlab].map(|folder| {
        let name = if folder == &github { "hubapp" } else { "app" };
        format!("{name}-{}", hash12(folder))
    });
    let started = wait_for(15, || keys.iter().all(|key| w.rounds_of(key) >= 1));
    assert!(started, "{}", w.log());
    save(&w, &github_pr("failed"));
    let pipeline = json!({"id": "gid://gitlab/Ci::Pipeline/50", "status": "FAILED"});
    w.env.fixture("gql_5", &pr(pipeline).to_string());
    let both = wait_for(15, || {
        event_lines(&w, "/pull/1") == 1 && event_lines(&w, "merge_requests/5") == 1
    });

    assert!(both, "{}", w.log());
    let forge = |folder: &Path| w.worktree_state(folder)["forge"].clone();
    assert_eq!([forge(&github), forge(&gitlab)], [json!("github"), json!("gitlab")]);
}

#[test]
fn a_refused_call_at_the_rate_limit_does_not_end_the_watch() {
    let w = Kamaji::with_real_forges();
    save(&w, &running());
    let folder = github_worktree(&w, "fail");
    let key = format!("hubapp-{}", hash12(&folder));
    assert_eq!(watch(&w, &folder, &["--pr", "1"]).code, 0);
    assert!(wait_for(15, || w.rounds_of(&key) >= 1), "{}", w.log());

    let refusal = "HTTP/2.0 403 Forbidden\r\nRetry-After: 3\r\n\r\n{\"message\": \"API rate limit exceeded\"}";
    w.env.gh_answer("reply_Base", refusal);
    let refused = wait_for(10, || w.log_count("the rate limit of GitHub is reached") >= 1);
    let base_calls = calls(&w, "Base");
    std::fs::remove_file(w.env.mock.join("gh/reply_Base")).unwrap();
    save(&w, &github_pr("failed"));
    support::daemon::sleep(1);
    let calls_in_the_wait = calls(&w, "Base") - base_calls;
    let event = wait_for(15, || event_lines(&w, "/pull/1") == 1);

    assert!(refused, "{}", w.log());
    assert_eq!(calls_in_the_wait, 0, "{}", w.log());
    assert!(w.has_watch(&key) && event, "{}", w.log());
}

#[test]
fn a_new_detail_comes_only_after_a_change() {
    let w = Kamaji::with_real_forges();
    let mut answer = running();
    save(&w, &answer);
    let folder = github_worktree(&w, "fail");
    let key = format!("hubapp-{}", hash12(&folder));
    assert_eq!(watch(&w, &folder, &["--pr", "1"]).code, 0);
    assert!(wait_for(15, || w.rounds_of(&key) >= 3), "{}", w.log());
    let unchanged = calls(&w, "Detail");

    answer["Base"]["totalCommentsCount"] = json!(9);
    save(&w, &answer);
    let fetched = wait_for(5, || calls(&w, "Detail") == unchanged + 1);

    assert!(unchanged < w.rounds_of(&key) as usize, "{unchanged} details");
    assert!(fetched, "{}", w.env.calls());
}

#[test]
fn a_watch_in_a_github_repo_with_no_gh_fails_with_its_name() {
    let mut w = Kamaji::with_real_forges();
    let folder = github_worktree(&w, "fail");
    std::fs::remove_file(w.env.dir.join("bin/gh")).unwrap();
    let path = format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", w.env.dir.join("bin").display());
    w.env.set_env("PATH", &path);

    let run = watch(&w, &folder, &["--pr", "1"]);

    let repo = w.env.dir.join("hubapp");
    let text = format!("kamaji: gh is not installed, and {} needs it", repo.display());
    assert_eq!((run.code, run.err), (1, text));
}

/// The answers of the hub check: the user commented on the open PR 5 and the merged PR 6.
fn save_hub(w: &Kamaji, answer: &Value) {
    w.env.gh_answer("Hub.json", &json!({"data": answer}).to_string());
}

fn hub_answer() -> Value {
    let numbers = |numbers: &[u64]| -> Value {
        let nodes: Vec<Value> = numbers.iter().map(|number| json!({"number": number})).collect();
        json!({"nodes": nodes})
    };
    json!({"viewer": {"login": "me"},
        "repository": {"nameWithOwner": "me/app", "defaultBranchRef": null, "pullRequests": {"nodes": []}},
        "own": numbers(&[]), "commented": numbers(&[5, 6]), "requested": numbers(&[]),
        "assigned": numbers(&[]), "mentioned": numbers(&[])})
}

fn commented_pr(number: u64, state: &str) -> Value {
    let mut answer = github_pr("hub-assigned");
    answer["HubPr"]["number"] = json!(number);
    answer["HubPr"]["state"] = json!(state);
    answer
}

#[test]
fn a_hub_of_a_github_repo_gets_events_and_saves_details() {
    let w = Kamaji::with_real_forges();
    let repo = w.env.dir.join("hubapp");
    w.env.git_repo(&repo, "https://github.com/me/app.git");
    w.env.commit(&repo, "one");
    let mut answer = hub_answer();
    save_hub(&w, &answer);
    for (number, state) in [(5, "OPEN"), (6, "MERGED")] {
        let name = format!("pr_{number}.json");
        w.env.gh_answer(&name, &commented_pr(number, state).to_string());
    }
    assert_eq!(watch(&w, &repo, &[]).code, 0);

    w.managed_rounds(7);
    let details = calls(&w, "Detail");
    let new = json!({"number": 8, "title": "Add foo", "url": "https://github.com/me/app/pull/8",
        "headRefName": "foo", "author": {"login": "bob"}, "labels": {"nodes": []}});
    answer["repository"]["pullRequests"]["nodes"] = json!([new]);
    save_hub(&w, &answer);
    let opened = wait_for(10, || event_lines(&w, "/pull/8") == 1);

    // Each fifth round is full: it fetches the detail of the open PR again, but not of the merged one.
    assert_eq!(details, 3, "{}", w.env.calls());
    assert!(opened, "{}", w.log());
    assert!(w.has_watch("hubapp"), "{}", w.log());
}

const FAILED_COMMIT: &str = "550e7f68bd952ea24c22991c9c2aa6cc82174e94";
const LOST_RUNNER: &str = "The hosted runner lost communication with the server.";

/// The trunk after a push whose CI run 71 ended with `conclusion`.
fn save_trunk(w: &Kamaji, conclusion: &str) {
    let page = |nodes: Value| json!({"pageInfo": {"hasNextPage": false, "endCursor": null}, "nodes": nodes});
    let job = json!({"__typename": "CheckRun", "id": "CR_11", "databaseId": 11, "name": "build",
        "status": "COMPLETED", "conclusion": conclusion, "detailsUrl": "u",
        "checkSuite": {"app": {"slug": "github-actions"}, "workflowRun": {"databaseId": 71}}});
    let suite = json!({"status": "COMPLETED", "conclusion": conclusion, "createdAt": "2026-12-26T10:00:00Z",
        "branch": {"name": "main"}, "workflowRun": {"databaseId": 71, "event": "push", "runAttempt": 1,
            "url": "u", "workflow": {"databaseId": 1, "name": "CI"}}});
    let commit = json!({"oid": FAILED_COMMIT, "committedDate": "2026-12-26T10:00:00Z", "parents": {"nodes": []},
        "checkSuites": page(json!([suite])), "statusCheckRollup": {"contexts": page(json!([job]))}});
    let trunk = json!({"data": {"repository": {"defaultBranchRef": {"target": {"history": {"nodes": [commit]}}}}}});
    w.env.gh_answer("Trunk.json", &trunk.to_string());
}

/// The jobs of run 71 and the job itself, in the folder of the answers after the retry of `after`.
fn save_job(w: &Kamaji, after: Option<u64>, id: u64, conclusion: &str) {
    let job = json!({"id": id, "node_id": format!("CR_{id}"), "run_id": 71, "name": "build",
        "workflow_name": "CI", "status": "completed", "conclusion": conclusion, "html_url": "u",
        "started_at": null, "completed_at": null});
    let folder = after.map_or(String::new(), |id| format!("actions_jobs_{id}_rerun.d/"));
    let jobs = "actions_runs_71_jobs_filter_latest_per_page_100_page_1.json";
    w.env
        .gh_answer(&format!("{folder}{jobs}"), &json!({"jobs": [job]}).to_string());
    w.env
        .gh_answer(&format!("{folder}actions_jobs_{id}.json"), &job.to_string());
}

/// A hub that sees the runner failure of job 11. Each retry gives a job with a new id: 12, then 13.
/// `reasons` are the annotations of the jobs.
fn hub_with_runner_failure(reasons: &Value) -> Kamaji {
    let mut w = Kamaji::with_real_forges();
    w.env.set_env("KAMAJI_RETRY_INTERVAL", "0");
    let repo = w.env.dir.join("hubapp");
    w.env.git_repo(&repo, "https://github.com/me/app.git");
    w.env.commit(&repo, "one");
    let mut answer = hub_answer();
    answer["repository"]["defaultBranchRef"] = json!({"name": "main"});
    answer["commented"] = json!({"nodes": []});
    save_hub(&w, &answer);
    for trigger in ["schedule", "workflow_dispatch"] {
        let name = format!(
            "actions_runs_branch_main_event_{trigger}_status_completed_per_page_50_exclude_pull_requests_true.json"
        );
        w.env.gh_answer(&name, r#"{"workflow_runs": []}"#);
    }
    w.env.gh_answer("annotations.json", &reasons.to_string());
    let run = json!({"id": 71, "status": "completed", "head_branch": "main", "pull_requests": []});
    w.env.gh_answer("actions_runs_71.json", &run.to_string());
    save_job(&w, None, 11, "failure");
    save_job(&w, Some(11), 12, "failure");
    save_job(&w, Some(12), 13, "failure");
    save_trunk(&w, "SUCCESS");
    assert_eq!(watch(&w, &repo, &[]).code, 0);
    w.managed_rounds(1);
    save_trunk(&w, "FAILURE");
    w
}

fn rows(w: &Kamaji) -> Vec<String> {
    let log = w.log();
    let rows = log.lines().filter_map(|line| line.split_once(" row: "));
    rows.map(|(_, row)| row.to_string()).collect()
}

#[test]
fn a_runner_failure_of_the_trunk_gets_at_most_two_retries() {
    let reasons = json!({"CR_11": [LOST_RUNNER], "CR_12": [LOST_RUNNER], "CR_13": [LOST_RUNNER]});
    let w = hub_with_runner_failure(&reasons);

    let stopped = wait_for(30, || rows(&w).len() >= 3);
    w.managed_rounds(2);

    assert!(stopped, "{}", w.log());
    assert_eq!(
        rows(&w),
        [
            "main: job build retried (runner failure), 1 of 2",
            "main: job build retried (runner failure), 2 of 2",
            "main: job build failed 3 times (runner failure), stopped",
        ]
    );
    let calls = w.env.calls();
    let reruns: Vec<&str> = calls.lines().filter(|line| line.contains("POST")).collect();
    assert_eq!(reruns.len(), 2, "{reruns:?}");
    assert_eq!(event_lines(&w, "trunk-failed"), 1, "{}", w.log());
}

#[test]
fn a_failure_for_another_reason_after_a_retry_goes_to_the_hub() {
    let reasons = json!({"CR_11": [LOST_RUNNER], "CR_12": ["Process completed with exit code 3."]});
    let w = hub_with_runner_failure(&reasons);

    let sent = wait_for(30, || w.inbox_of("hubapp").contains("trunk-failed"));

    assert!(sent, "{}", w.log());
    let event: Value = serde_json::from_str(&w.inbox_of("hubapp")).unwrap();
    assert_eq!(event["ci"], FAILED_COMMIT);
    let failed = json!([{"id": 12, "name": "build", "failure_class": "script",
        "failure_reason": "Process completed with exit code 3.", "run_id": 71}]);
    assert_eq!(event["failed"], failed);
    assert_eq!(rows(&w), ["main: job build retried (runner failure), 1 of 2"]);
}
