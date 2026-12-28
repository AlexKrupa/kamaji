//! The events of the hub of a GitHub repo.

mod support;

use kamaji::platform::{now_seconds, utc_milliseconds, utc_timestamp};
use serde_json::{Value, json};
use support::{TestEnv, github_pr, read_json};

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;
const COMMIT: &str = "550e7f68bd952ea24c22991c9c2aa6cc82174e94";
const SCHEDULE: &str = "schedule";

fn ago(seconds: i64) -> String {
    utc_timestamp(now_seconds() - seconds)
}

/// Moves all times, so that `now` in the value is the time of the test.
fn moved(value: Value, now: &str) -> Value {
    let offset = now_seconds() - utc_milliseconds(now).unwrap() / 1000;
    match value {
        Value::String(text) => match utc_milliseconds(&text) {
            Some(time) => json!(utc_timestamp(time / 1000 + offset)),
            None => Value::String(text),
        },
        Value::Array(items) => items.into_iter().map(|item| moved(item, now)).collect(),
        Value::Object(fields) => {
            let fields = fields.into_iter().map(|(name, field)| (name, moved(field, now)));
            Value::Object(fields.collect())
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => value,
    }
}

/// The fake GitHub that a test changes between two checks.
struct Hub {
    env: TestEnv,
    answer: Value,
    trunk: Value,
    args: Vec<&'static str>,
}

impl Hub {
    fn new() -> Hub {
        let env = TestEnv::github();
        let searches = ["own", "commented", "requested", "assigned", "mentioned"];
        let mut answer = json!({"viewer": {"login": "me"},
            "repository": {"nameWithOwner": "me/app", "defaultBranchRef": {"name": "main"}, "pullRequests": {"nodes": []}}});
        for search in searches {
            answer[search] = json!({"nodes": []});
        }
        let hub = Hub {
            env,
            answer,
            trunk: history(&[]),
            args: Vec::new(),
        };
        hub.save_runs(SCHEDULE, &[]);
        hub.save_runs("workflow_dispatch", &[]);
        hub
    }

    /// With one check in the past.
    fn known() -> Hub {
        let hub = Hub::new();
        hub.events();
        hub
    }

    /// The PRs that a search finds.
    fn find(&mut self, search: &str, numbers: &[u64]) {
        let nodes: Vec<Value> = numbers.iter().map(|number| json!({"number": number})).collect();
        self.answer[search] = json!({"nodes": nodes});
    }

    fn save_pr(&self, pr: &Value) {
        let name = format!("pr_{}.json", pr["HubPr"]["number"]);
        self.env.gh_answer(&name, &pr.to_string());
    }

    fn save_runs(&self, trigger: &str, runs: &[Value]) {
        let name = format!(
            "actions_runs_branch_main_event_{trigger}_status_completed_per_page_50_exclude_pull_requests_true.json"
        );
        self.env.gh_answer(&name, &json!({"workflow_runs": runs}).to_string());
    }

    fn save_jobs(&self, run_id: u64, jobs: &[Value]) {
        let name = format!("actions_runs_{run_id}_jobs_filter_latest_per_page_100_page_1.json");
        self.env.gh_answer(&name, &json!({"jobs": jobs}).to_string());
    }

    fn events(&self) -> Vec<Value> {
        self.env
            .gh_answer("Hub.json", &json!({"data": self.answer}).to_string());
        self.env.gh_answer("Trunk.json", &self.trunk.to_string());
        let run = self.env.run(&self.args);
        assert_eq!((run.code, run.err.as_str()), (0, ""));
        run.out
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn state(&self) -> Value {
        read_json(&self.env.forge_state("app"))
    }

    fn present(&self) -> Value {
        self.state()["present"].clone()
    }
}

/// A PR of `bob` with no activity.
fn pr(number: u64) -> Value {
    let empty = json!({"pageInfo": {"hasPreviousPage": false, "startCursor": null}, "nodes": []});
    json!({
        "HubPr": {"number": number, "title": "Add foo", "url": format!("https://github.com/me/app/pull/{number}"),
            "state": "OPEN", "isDraft": false, "body": "", "createdAt": ago(2 * DAY), "mergedAt": null,
            "closedAt": null, "headRefName": "foo", "author": {"login": "bob"}, "assignees": {"nodes": []},
            "reviewRequests": {"nodes": []}, "timelineItems": {"nodes": []}, "updatedAt": ago(DAY),
            "totalCommentsCount": 0, "reviews": {"totalCount": 0}, "reviewThreads": {"nodes": []}},
        "Detail": {"userContentEdits": {"nodes": []}, "reactions": {"nodes": []}, "comments": empty,
            "reviews": empty, "reviewThreads": empty, "timelineItems": {"nodes": []}}
    })
}

fn comment(id: u64, author: &str, body: &str, time: &str) -> Value {
    json!({"fullDatabaseId": id.to_string(), "url": format!("u#{id}"), "body": body, "createdAt": time,
        "publishedAt": time, "author": {"login": author}, "reactions": {"nodes": []}})
}

fn reaction(user: &str) -> Value {
    json!({"content": "EYES", "createdAt": ago(0), "user": {"login": user}})
}

fn push(list: &mut Value, item: Value) {
    list["nodes"].as_array_mut().unwrap().push(item);
}

fn comments(pr: &mut Value) -> &mut Value {
    &mut pr["Detail"]["comments"]
}

fn fields(events: &[Value], names: &[&str]) -> Vec<Value> {
    let of = |event: &Value| names.iter().map(|name| event[name].clone()).collect();
    events.iter().map(of).collect()
}

/// A real PR with an assignment and a mention of the user, who submits a review later.
fn assigned_pr() -> Value {
    moved(github_pr("hub-assigned"), "2026-12-09T00:00:00Z")
}

#[test]
fn an_assignment_and_a_mention_are_open_until_the_user_submits_a_review() {
    let mut hub = Hub::known();
    let reviewed = assigned_pr();
    let mut waiting = reviewed.clone();
    waiting["Detail"]["reviews"]["nodes"].as_array_mut().unwrap().pop();
    hub.find("assigned", &[15233]);
    hub.find("mentioned", &[15233]);

    hub.save_pr(&waiting);
    let started = hub.events();
    let present = hub.present();
    let repeated = hub.events();
    hub.save_pr(&reviewed);
    let ended = hub.events();

    let url = "https://github.com/me/app/pull/15233";
    assert_eq!(
        fields(&started, &["kind", "detail", "number", "actor", "author", "url"]),
        [
            json!(["todo", "assigned", 15233, "anna", "dependabot", url]),
            json!([
                "todo",
                "mentioned",
                15233,
                "anna",
                "dependabot",
                format!("{url}#issuecomment-7517470729")
            ]),
        ]
    );
    assert_eq!(present, json!(["todo:assigned-15233", "todo:mention-15233-0"]));
    assert_eq!((repeated, ended), (Vec::new(), Vec::new()));
    assert_eq!(hub.present(), json!([]));
}

#[test]
fn a_reaction_of_the_user_ends_an_assignment_and_a_mention() {
    let mut hub = Hub::known();
    let mut answer = assigned_pr();
    answer["Detail"]["reviews"]["nodes"].as_array_mut().unwrap().pop();
    hub.save_pr(&answer);
    hub.find("assigned", &[15233]);
    hub.find("mentioned", &[15233]);
    assert_eq!(hub.events().len(), 2);

    push(&mut comments(&mut answer)["nodes"][1]["reactions"], reaction("me"));
    hub.save_pr(&answer);
    hub.events();

    assert_eq!(hub.present(), json!([]));
}

#[test]
fn an_assignment_ends_when_the_user_is_not_an_assignee_or_the_pr_ends() {
    type Change = fn(&mut Value);
    let changes: [Change; 2] = [
        |answer| answer["HubPr"]["assignees"] = json!({"nodes": [{"login": "bob"}]}),
        |answer| answer["HubPr"]["state"] = json!("CLOSED"),
    ];

    for change in changes {
        let mut hub = Hub::known();
        let mut answer = assigned_pr();
        answer["Detail"]["reviews"]["nodes"].as_array_mut().unwrap().pop();
        hub.save_pr(&answer);
        hub.find("assigned", &[15233]);
        assert_eq!(hub.events().len(), 1);

        change(&mut answer);
        hub.save_pr(&answer);
        hub.events();

        assert_eq!(hub.present(), json!([]));
    }
}

#[test]
fn a_mention_ends_with_a_later_comment_and_starts_again_with_the_next_mention() {
    let mut hub = Hub::known();
    let mut answer = pr(5);
    hub.find("mentioned", &[5]);
    answer["HubPr"]["body"] = json!("cc @Me");
    hub.save_pr(&answer);
    let first = hub.events();

    push(comments(&mut answer), comment(1, "me", "Done", &ago(HOUR)));
    hub.save_pr(&answer);
    hub.events();
    let after_answer = hub.present();
    push(
        comments(&mut answer),
        comment(2, "anna", "Thanks @me. One more?", &ago(60)),
    );
    hub.save_pr(&answer);
    let second = hub.events();

    let names = ["detail", "actor", "url"];
    let url = "https://github.com/me/app/pull/5";
    assert_eq!(fields(&first, &names), [json!(["mentioned", "bob", url])]);
    assert_eq!(after_answer, json!([]));
    assert_eq!(fields(&second, &names), [json!(["mentioned", "anna", "u#2"])]);
}

#[test]
fn a_review_request_of_the_user_or_of_a_team_is_open_until_it_is_gone() {
    let user = json!({"__typename": "User", "login": "me"});
    let other = json!({"__typename": "User", "login": "carol"});
    let team = json!({"__typename": "Team"});

    // GitHub gives no value for a team that the user cannot see.
    for reviewer in [user, team, Value::Null] {
        let mut hub = Hub::known();
        hub.find("requested", &[5]);
        let mut answer = pr(5);
        let requested = |actor: &str, reviewer: &Value| {
            json!({"__typename": "ReviewRequestedEvent", "createdAt": ago(HOUR), "actor": {"login": actor},
                "requestedReviewer": reviewer})
        };
        for (actor, reviewer) in [("anna", &reviewer), ("dave", &other)] {
            push(
                &mut answer["HubPr"]["reviewRequests"],
                json!({"requestedReviewer": reviewer}),
            );
            push(&mut answer["HubPr"]["timelineItems"], requested(actor, reviewer));
        }
        hub.save_pr(&answer);
        let started = hub.events();
        let present = hub.present();
        // The search can still find the PR.
        answer["HubPr"]["reviewRequests"]["nodes"]
            .as_array_mut()
            .unwrap()
            .remove(0);
        hub.save_pr(&answer);
        hub.events();

        let expected = json!(["review_requested", "anna", false, "https://github.com/me/app/pull/5"]);
        assert_eq!(
            fields(&started, &["detail", "actor", "draft", "url"]),
            [expected],
            "{reviewer}"
        );
        assert_eq!(present, json!(["todo:review-5"]));
        assert_eq!(hub.present(), json!([]), "{reviewer}");
    }
}

#[test]
fn a_new_pr_and_a_route_label_give_events() {
    let mut hub = Hub::new();
    hub.args = vec!["--route-label", "fix-me"];
    let open = |number: u64, author: &str, labels: Value| {
        json!({"number": number, "title": "Add foo", "url": format!("u/{number}"), "headRefName": "foo",
            "author": {"login": author}, "labels": {"nodes": labels}})
    };
    push(&mut hub.answer["repository"]["pullRequests"], open(5, "bob", json!([])));
    hub.find("own", &[7]);
    let first = hub.events();

    let fix = json!([{"name": "fix-me"}, {"name": "other"}]);
    let prs = [open(7, "me", json!([])), open(6, "bob", json!([])), open(5, "bob", fix)];
    hub.answer["repository"]["pullRequests"] = json!({"nodes": prs});
    let events = hub.events();

    assert_eq!(first, Vec::<Value>::new());
    assert_eq!(
        fields(&events, &["kind", "number", "detail"]),
        [json!(["opened", 6, "opened"]), json!(["labels", 5, "+fix-me"])]
    );
    assert_eq!(hub.state()["own_prs"], json!([{"number": 7}]));
}

#[test]
fn a_commented_pr_gives_new_comments_and_reactions_and_keeps_open_comments() {
    let mut hub = Hub::new();
    let mut answer = pr(5);
    push(comments(&mut answer), comment(1, "me", "Why?", &ago(DAY)));
    hub.save_pr(&answer);
    hub.find("commented", &[5]);
    hub.events();

    push(comments(&mut answer), comment(2, "bob", "Because.", &ago(HOUR)));
    push(&mut comments(&mut answer)["nodes"][0]["reactions"], reaction("bob"));
    let thread = json!({"id": "T1", "isResolved": false, "path": "src/foo.rs", "line": 3, "originalLine": 3,
        "resolvedBy": null, "comments": {"pageInfo": {"hasPreviousPage": false, "startCursor": null},
            "nodes": [comment(1, "anna", "On the line", &ago(60))]}});
    push(&mut answer["Detail"]["reviewThreads"], thread);
    hub.save_pr(&answer);
    let events = hub.events();
    let present = hub.present();
    answer["Detail"]["reviewThreads"]["nodes"][0]["isResolved"] = json!(true);
    push(&mut comments(&mut answer)["nodes"][1]["reactions"], reaction("me"));
    hub.save_pr(&answer);
    hub.events();

    assert_eq!(
        fields(&events, &["kind", "actor", "detail"]),
        [
            json!(["comment", "bob", "Because."]),
            json!(["comment", "anna", "On the line"]),
            json!(["reaction", "bob", ":eyes: on your comment"]),
        ]
    );
    assert_eq!(present, json!(["comment:comment-2", "comment:thread-1"]));
    assert_eq!(hub.present(), json!([]));
}

#[test]
fn comments_count_for_14_days_after_the_last_comment_of_the_user() {
    let mut hub = Hub::new();
    let mut answer = pr(5);
    push(comments(&mut answer), comment(1, "me", "Why?", &ago(15 * DAY)));
    // An approval with no text is no comment.
    push(&mut answer["Detail"]["reviews"], {
        let mut review = comment(2, "me", "", &ago(DAY));
        review["state"] = json!("APPROVED");
        review
    });
    hub.save_pr(&answer);
    hub.find("commented", &[5]);

    hub.events();

    assert_eq!(hub.state()["prs"], json!({}));
}

#[test]
fn the_searches_have_the_repo_the_user_and_the_window() {
    let hub = Hub::known();

    let variables = read_json(&hub.env.mock.join("gh/Hub.variables"));

    let since = &ago(14 * DAY)[..10];
    let expected = [
        ("own", "is:open author:@me".to_string()),
        ("commented", format!("-author:@me commenter:@me updated:>={since}")),
        ("requested", "is:open -author:@me review-requested:@me".to_string()),
        ("assigned", "is:open -author:@me assignee:@me".to_string()),
        (
            "mentioned",
            format!("is:open -author:@me mentions:@me updated:>={since}"),
        ),
    ];
    for (name, filter) in expected {
        let text = format!("repo:me/app is:pr {filter} sort:updated-desc");
        assert_eq!(variables[name], json!(text));
    }
}

/// `origin` still has the old name.
#[test]
fn the_searches_of_a_renamed_repo_have_its_new_name() {
    let mut hub = Hub::new();
    hub.answer["repository"]["nameWithOwner"] = json!("team/new");

    hub.events();

    let variables = read_json(&hub.env.mock.join("gh/Hub.variables"));
    let search = variables["requested"].as_str().unwrap();
    assert!(search.starts_with("repo:team/new "), "{search}");
}

/// The commits of the trunk, the newest first.
fn history(commits: &[Value]) -> Value {
    json!({"data": {"repository": {"defaultBranchRef": {"target": {"history": {"nodes": commits}}}}}})
}

/// A real answer: the newest commit has two failed runs, and one of them has no job.
fn failed_trunk() -> Value {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/github");
    moved(read_json(&folder.join("trunk-failed.json")), "2026-12-26T15:07:00Z")
}

fn trunk_commits(trunk: &mut Value) -> &mut Vec<Value> {
    trunk["data"]["repository"]["defaultBranchRef"]["target"]["history"]["nodes"]
        .as_array_mut()
        .unwrap()
}

/// The trunk before the push of the newest commit.
fn hub_before_failure() -> Hub {
    let mut hub = Hub::new();
    hub.trunk = failed_trunk();
    trunk_commits(&mut hub.trunk).remove(0);
    hub.events();
    hub
}

#[test]
fn two_failed_runs_of_one_commit_give_one_event_after_all_ended() {
    let mut hub = hub_before_failure();
    let test_job =
        failed_trunk()["data"]["repository"]["defaultBranchRef"]["target"]["history"]["nodes"][0]["statusCheckRollup"]
            ["contexts"]["nodes"][0]
            .clone();
    let texts = json!({test_job["id"].as_str().unwrap(): ["Process completed with exit code 3."]});
    hub.env.gh_answer("annotations.json", &texts.to_string());

    hub.trunk = failed_trunk();
    trunk_commits(&mut hub.trunk)[0]["checkSuites"]["nodes"][1]["status"] = json!("IN_PROGRESS");
    let running = hub.events();
    hub.trunk = failed_trunk();
    let events = hub.events();
    let repeated = hub.events();

    assert_eq!((running, repeated), (Vec::new(), Vec::new()));
    let expected = json!([{"kind": "trunk-failed", "number": null, "title": null,
        "url": format!("https://github.com/me/app/commit/{COMMIT}/checks"), "actor": "",
        "detail": format!("CI {COMMIT} failed"), "branch": "main", "ci": COMMIT, "previous": "passed",
        "item": "trunk-failed:main", "jobs": [".github/workflows/lint.yml", "test"],
        "failed": [{"id": test_job["databaseId"], "name": "test", "failure_class": "script",
            "failure_reason": "Process completed with exit code 3.",
            "run_id": test_job["checkSuite"]["workflowRun"]["databaseId"]}]}]);
    assert_eq!(json!(events), expected);
    assert_eq!(hub.state()["status"], json!(["ci-failed"]));
}

#[test]
fn a_rerun_that_fails_again_gives_no_event_and_a_passed_one_ends_the_item() {
    let mut hub = hub_before_failure();
    hub.trunk = failed_trunk();
    assert_eq!(hub.events().len(), 1);

    let set = |hub: &mut Hub, status: &str, conclusion: Value| {
        for suite in trunk_commits(&mut hub.trunk)[0]["checkSuites"]["nodes"]
            .as_array_mut()
            .unwrap()
        {
            suite["status"] = json!(status);
            suite["conclusion"] = conclusion.clone();
        }
    };
    set(&mut hub, "IN_PROGRESS", Value::Null);
    let mut events = hub.events();
    let while_running = hub.present();
    set(&mut hub, "COMPLETED", json!("FAILURE"));
    events.extend(hub.events());
    set(&mut hub, "COMPLETED", json!("SUCCESS"));
    events.extend(hub.events());

    assert_eq!(events, Vec::<Value>::new());
    assert_eq!(while_running, json!(["trunk-failed:main"]));
    assert_eq!(hub.present(), json!([]));
}

#[test]
fn a_failed_run_of_another_event_or_branch_does_not_count_for_the_trunk() {
    for (event, branch) in [
        ("issues", "main"),
        ("pull_request", "foo"),
        ("push", "foo"),
        ("schedule", "main"),
    ] {
        let mut hub = hub_before_failure();
        hub.trunk = failed_trunk();
        for suite in trunk_commits(&mut hub.trunk)[0]["checkSuites"]["nodes"]
            .as_array_mut()
            .unwrap()
        {
            suite["workflowRun"]["event"] = json!(event);
            suite["branch"]["name"] = json!(branch);
        }

        assert_eq!(hub.events(), Vec::<Value>::new(), "{event} {branch}");
    }
}

/// The newest commit with a second page of its checks, which `rollup` includes. The page also has a
/// failed run of another event.
fn trunk_with_two_pages(rollup: &str) -> (Value, Value) {
    let mut trunk = failed_trunk();
    let commit = &mut trunk_commits(&mut trunk)[0];
    for suite in commit["checkSuites"]["nodes"].as_array_mut().unwrap() {
        suite["conclusion"] = json!("SUCCESS");
    }
    let mut other_event = commit["checkSuites"]["nodes"][0].clone();
    other_event["conclusion"] = json!("FAILURE");
    other_event["workflowRun"]["event"] = json!("workflow_run");
    let more = json!({"hasNextPage": true, "endCursor": "c"});
    let end = json!({"hasNextPage": false, "endCursor": null});
    commit["checkSuites"]["pageInfo"] = more.clone();
    let of_app = json!({"__typename": "StatusContext", "context": "ext", "state": rollup, "targetUrl": null,
        "createdAt": ago(0)});
    commit["statusCheckRollup"] = json!({"state": rollup, "contexts": {"pageInfo": more, "nodes": []}});
    let page = json!({"oid": COMMIT, "checkSuites": {"pageInfo": end, "nodes": [other_event]},
        "statusCheckRollup": {"state": rollup, "contexts": {"pageInfo": end, "nodes": [of_app]}}});
    (trunk, json!({"data": {"repository": {"object": page}}}))
}

#[test]
fn other_pages_of_checks_give_no_runs_of_other_events() {
    let mut hub = hub_before_failure();
    // One more check failed, but only a run of another event.
    let (trunk, mut page) = trunk_with_two_pages("FAILURE");
    page["data"]["repository"]["object"]["statusCheckRollup"]["contexts"]["nodes"][0]["state"] = json!("SUCCESS");
    hub.trunk = trunk;
    hub.env.gh_answer("Commit.json", &page.to_string());

    assert_eq!(hub.events(), Vec::<Value>::new());
    assert_eq!(hub.present(), json!([]));
}

#[test]
fn only_a_commit_with_a_failed_check_needs_its_other_pages() {
    for (rollup, events, calls) in [("SUCCESS", 0, 0), ("FAILURE", 1, 1)] {
        let mut hub = hub_before_failure();
        let (trunk, page) = trunk_with_two_pages(rollup);
        hub.trunk = trunk;
        hub.env.gh_answer("Commit.json", &page.to_string());
        hub.env.clear_calls();

        assert_eq!(hub.events().len(), events, "{rollup}");
        let pages = hub.env.calls().lines().filter(|line| line.ends_with(" Commit")).count();
        assert_eq!(pages, calls, "{rollup}");
    }
}

fn run(id: u64, conclusion: &str, time: &str) -> Value {
    json!({"id": id, "name": "Nightly", "conclusion": conclusion, "created_at": time,
        "html_url": format!("https://github.com/me/app/actions/runs/{id}"), "check_suite_node_id": format!("CS_{id}")})
}

fn job(id: u64, run_id: u64, conclusion: &str) -> Value {
    json!({"id": id, "node_id": format!("CR_{id}"), "run_id": run_id, "name": "nightly test",
        "workflow_name": "Nightly", "status": "completed", "conclusion": conclusion, "html_url": "u",
        "started_at": null, "completed_at": null})
}

#[test]
fn a_failed_scheduled_or_manual_run_gives_its_own_event() {
    for trigger in [SCHEDULE, "workflow_dispatch"] {
        let mut hub = hub_before_failure();
        let passed = run(70, "success", &ago(DAY));
        hub.save_runs(trigger, std::slice::from_ref(&passed));
        hub.events();

        hub.trunk = failed_trunk();
        hub.save_runs(trigger, &[run(71, "failure", &ago(0)), passed]);
        hub.save_jobs(71, &[job(11, 71, "failure"), job(12, 71, "success")]);
        let events = hub.events();

        assert_eq!(
            fields(&events, &["ci", "previous", "url", "jobs"])[1],
            json!([
                "71",
                "failed",
                "https://github.com/me/app/actions/runs/71",
                ["nightly test"]
            ]),
            "{trigger}"
        );
        assert_eq!(fields(&events, &["ci", "previous"])[0], json!([COMMIT, "passed"]));
        assert_eq!(events[1]["failed"][0]["id"], 11);
        assert_eq!(events.len(), 2);
    }
}

#[test]
fn a_run_that_the_runner_or_a_timeout_canceled_is_failed() {
    let hub = hub_before_failure();
    hub.save_runs(
        SCHEDULE,
        &[run(72, "cancelled", &ago(0)), run(71, "cancelled", &ago(60))],
    );
    let suite =
        |id: u64, job: u64| json!({"id": format!("CS_{id}"), "checkRuns": {"nodes": [{"id": format!("CR_{job}")}]}});
    let canceled = json!({"data": {"nodes": [suite(72, 12), suite(71, 11)]}});
    hub.env.gh_answer("CanceledJobs.json", &canceled.to_string());
    let lost = "The hosted runner lost communication with the server.";
    let texts = json!({"CR_11": [lost], "CR_12": ["The run was canceled by @anna."]});
    hub.env.gh_answer("annotations.json", &texts.to_string());
    hub.save_jobs(71, &[job(11, 71, "cancelled")]);

    let events = hub.events();

    assert_eq!(fields(&events, &["ci", "previous"]), [json!(["71", "passed"])]);
    assert_eq!(events[0]["failed"][0]["failure_class"], "runner");
}

#[test]
fn a_run_with_no_job_gives_the_name_of_its_workflow() {
    let hub = hub_before_failure();
    hub.save_runs(SCHEDULE, &[run(71, "startup_failure", &ago(0))]);
    hub.save_jobs(71, &[]);

    let events = hub.events();

    assert_eq!(fields(&events, &["jobs", "failed"]), [json!([["Nightly"], []])]);
}

#[test]
fn a_trunk_query_that_is_too_large_gets_fewer_commits() {
    let hub = hub_before_failure();
    let refusal = "HTTP/2.0 502 Bad Gateway\r\n\r\n{\"message\": \"timeout\"}";
    hub.env.gh_answer("reply_Trunk_20", refusal);
    hub.env.clear_calls();

    hub.events();

    let calls = hub.env.calls();
    assert_eq!(calls.lines().filter(|line| line.ends_with("Trunk")).count(), 2);
}

#[test]
fn a_repo_with_no_commit_has_no_trunk() {
    let mut hub = Hub::new();
    hub.answer["repository"]["defaultBranchRef"] = Value::Null;
    hub.env.clear_calls();

    hub.events();

    assert_eq!(hub.env.calls().lines().count(), 1, "{}", hub.env.calls());
}
