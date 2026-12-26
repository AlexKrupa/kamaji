//! The events of PRs on GitHub, from real answers.

mod support;

use serde_json::{Value, json};
use support::{TestEnv, github_pr};

const FAILED_JOB: &str = "CR_kwDOWh2HHM8AAAAlVIg5kw";
const CANCELED_JOB: &str = "CR_kwDOWh2HHM8AAAAlVI816w";

/// A PR of the fake GitHub that a test changes between two checks.
struct Pr {
    env: TestEnv,
    number: u64,
    answer: Value,
    args: Vec<&'static str>,
}

impl Pr {
    /// `name` is a file in `tests/fixtures/github/`.
    fn new(name: &str) -> Pr {
        let answer = github_pr(name);
        let pr = Pr {
            env: TestEnv::github(),
            number: answer["Base"]["number"].as_u64().unwrap(),
            answer,
            args: Vec::new(),
        };
        pr.save();
        pr
    }

    /// With no known event.
    fn known(name: &str) -> Pr {
        let pr = Pr::new(name);
        pr.events();
        pr
    }

    /// As `known`, for a watch of the PR of another person.
    fn known_review(name: &str) -> Pr {
        let mut pr = Pr::new(name);
        pr.args = vec!["--review"];
        pr.events();
        pr
    }

    fn save(&self) {
        let name = format!("pr_{}.json", self.number);
        self.env.gh_answer(&name, &self.answer.to_string());
    }

    fn base(&mut self) -> &mut Value {
        &mut self.answer["Base"]
    }

    fn detail(&mut self) -> &mut Value {
        &mut self.answer["Detail"]
    }

    fn commit(&mut self) -> &mut Value {
        &mut self.answer["Ci"]["commits"]["nodes"][0]["commit"]
    }

    /// As GitHub: each change of the detail also changes the time of the PR.
    fn touch(&mut self) {
        let time = self.answer["Base"]["updatedAt"].as_str().unwrap();
        self.answer["Base"]["updatedAt"] = json!(format!("{time}+"));
    }

    fn check(&self) -> support::Run {
        let number = self.number.to_string();
        self.env.run(&[&["--pr", &number], &self.args[..]].concat())
    }

    fn events(&self) -> Vec<Value> {
        let run = self.check();
        assert_eq!(run.code, 0, "{}", run.err);
        let lines = run.out.lines();
        lines.map(|line| serde_json::from_str(line).unwrap()).collect()
    }

    fn after(&mut self, change: impl FnOnce(&mut Pr)) -> Vec<Value> {
        change(self);
        self.touch();
        self.save();
        self.events()
    }

    /// A push of a commit with this CI.
    fn push(&mut self, head: &str, suites: Value) {
        self.base()["headRefOid"] = json!(head);
        self.commit()["oid"] = json!(head);
        self.commit()["checkSuites"]["nodes"] = suites;
        self.commit()["statusCheckRollup"] = Value::Null;
    }

    fn timeline(&mut self, kind: &str, actor: &str) {
        let item = json!({"__typename": kind, "actor": {"login": actor}});
        let items = self.detail()["timelineItems"]["nodes"].as_array_mut().unwrap();
        items.push(item);
    }
}

fn fields(events: &[Value], names: &[&str]) -> Vec<Value> {
    let of = |event: &Value| names.iter().map(|name| event[name].clone()).collect();
    events.iter().map(of).collect()
}

fn suite(id: u64, status: &str, conclusion: Value) -> Value {
    json!([{"status": status, "conclusion": conclusion, "workflowRun": {"databaseId": id,
        "event": "pull_request", "runAttempt": 1, "url": format!("https://github.com/me/app/actions/runs/{id}"),
        "workflow": {"databaseId": 1, "name": "CI"}}}])
}

fn comment(id: u64, author: &str, body: &str) -> Value {
    json!({"fullDatabaseId": id.to_string(), "url": format!("u#{id}"), "body": body,
        "createdAt": "2026-12-26T12:00:00Z", "publishedAt": "2026-12-26T12:00:00Z",
        "author": {"login": author}, "reactions": {"nodes": []}})
}

fn thread(id: &str, comments: &[Value]) -> Value {
    json!({"id": id, "isResolved": false, "path": "src/foo.rs", "line": null, "originalLine": 7,
        "resolvedBy": null, "comments": {"pageInfo": {"hasPreviousPage": false, "startCursor": null},
            "nodes": comments}})
}

#[test]
fn a_real_answer_gives_the_events_of_the_first_two_checks() {
    for (name, first, second) in [
        ("merged", json!([]), json!([])),
        ("closed", json!([]), json!([])),
        ("held", json!([]), json!(["no-ci"])),
        ("approved", json!([]), json!([])),
        ("changes-requested", json!([]), json!([])),
        ("bot-approved", json!([]), json!([])),
    ] {
        let pr = Pr::new(name);

        let kinds = || -> Value { pr.events().iter().map(|event| event["kind"].clone()).collect() };

        assert_eq!([kinds(), kinds()], [first, second], "{name}");
    }
}

#[test]
fn failed_ci_gives_the_commit_and_the_failed_jobs() {
    let pr = Pr::new("failed");
    pr.env.gh_answer(
        "annotations.json",
        &json!({FAILED_JOB: ["Process completed with exit code 3."]}).to_string(),
    );

    let events = pr.events();

    let head = "c0f0655fe0554b3c63504d0e4e1baf96badeae6d";
    assert_eq!(
        fields(&events, &["kind", "number", "branch", "ci", "url", "jobs"]),
        [json!([
            "ci",
            1,
            "fail",
            head,
            "https://github.com/me/app/pull/1",
            ["test"]
        ])]
    );
    let failed = json!([{"id": 160332003731u64, "name": "test", "failure_class": "script",
        "failure_reason": "Process completed with exit code 3."}]);
    assert_eq!(events[0]["failed"], failed);
    assert!(pr.events().is_empty());
}

#[test]
fn a_failed_check_of_another_app_has_no_job_to_retry() {
    let mut pr = Pr::known("stacked");

    let events = pr.after(|pr| {
        pr.commit()["checkSuites"]["nodes"][0]["conclusion"] = json!("SUCCESS");
        let contexts = &mut pr.commit()["statusCheckRollup"]["contexts"]["nodes"];
        let contexts = contexts.as_array_mut().unwrap();
        let status = contexts.iter_mut().find(|context| context["context"] == "ext");
        status.unwrap()["state"] = json!("FAILURE");
    });

    assert_eq!(
        fields(&events, &["kind", "jobs", "failed"]),
        [json!(["ci", ["ext"], []])]
    );
}

#[test]
fn an_allowed_failure_gives_passed_ci() {
    let mut pr = Pr::known("failed");

    let events = pr.after(|pr| {
        pr.push("1111", suite(5, "COMPLETED", json!("SUCCESS")));
        pr.commit()["statusCheckRollup"] =
            github_pr("failed")["Ci"]["commits"]["nodes"][0]["commit"]["statusCheckRollup"].clone();
    });

    let ci: Vec<Value> = events.into_iter().filter(|event| event["kind"] == "ci").collect();
    assert_eq!(fields(&ci, &["detail"]), [json!(["CI 1111 passed"])]);
}

#[test]
fn only_a_job_that_a_timeout_canceled_gives_failed_ci() {
    let events = |text: &str| {
        let pr = Pr::new("canceled");
        pr.env
            .gh_answer("annotations.json", &json!({CANCELED_JOB: [text]}).to_string());
        pr.events()
    };

    let timeout = events("The job has exceeded the maximum execution time of 1m0s");
    let person = events("The run was canceled by @anna.");

    assert_eq!(fields(&timeout, &["kind", "jobs"]), [json!(["ci", ["slow"]])]);
    assert_eq!(timeout[0]["failed"][0]["failure_class"], "timeout");
    assert!(person.is_empty(), "{person:?}");
}

#[test]
fn more_ci_of_the_same_head_gives_no_second_event_and_keeps_the_item() {
    for (name, conclusion) in [("failed", "FAILURE"), ("passed", "SUCCESS")] {
        let mut pr = Pr::known("closed");
        pr.base()["state"] = json!("OPEN");
        let ended = suite(5, "COMPLETED", json!(conclusion));
        let with_labeled = |status: &str, conclusion: Value| {
            let mut suites = ended.clone();
            let mut labeled = suite(6, status, conclusion)[0].take();
            labeled["workflowRun"]["workflow"]["databaseId"] = json!(2);
            suites.as_array_mut().unwrap().push(labeled);
            suites
        };
        let mut ci_after = |suites: Value| {
            let events = pr.after(|pr| pr.push("1111", suites));
            let ci = events.into_iter().filter(|event| event["kind"] == "ci");
            let state = pr.env.forge_state(&format!("app-{}", pr.env.worktree_hash()));
            let present = support::read_json(&state)["present"].to_string();
            (ci.count(), present.contains("ci:3"))
        };

        let first = ci_after(ended.clone());
        let running = ci_after(with_labeled("IN_PROGRESS", Value::Null));
        let again = ci_after(with_labeled("COMPLETED", json!("SUCCESS")));

        let has_item = name == "failed";
        assert_eq!(
            [first, running, again],
            [(1, has_item), (0, has_item), (0, has_item)],
            "{name}"
        );
    }
}

#[test]
fn a_run_that_waits_for_approval_gives_no_ci_with_its_url() {
    let pr = Pr::known("held");

    let second = pr.events();
    let third = pr.events();

    let url = "https://github.com/me/app/actions/runs/51932716651";
    assert_eq!(
        fields(&second, &["kind", "url", "detail"]),
        [json!(["no-ci", url, "a CI run waits for approval"])]
    );
    assert!(third.is_empty(), "{third:?}");
}

#[test]
fn a_required_check_that_did_not_start_gives_no_ci() {
    let mut pr = Pr::known("approved");

    let events = pr.after(|pr| pr.answer["Ci"]["baseRef"]["rules"] = requires("deploy"));

    let detail = "no result of the required checks: deploy";
    assert_eq!(fields(&events, &["kind", "detail"]), [json!(["no-ci", detail])]);
}

fn requires(check: &str) -> Value {
    json!({"nodes": [{"parameters": {"requiredStatusChecks": [{"context": check}]}}]})
}

#[test]
fn a_required_check_that_comes_directly_after_the_other_ci_gives_no_event() {
    let mut pr = Pr::known("failed");
    pr.answer["Ci"]["baseRef"]["rules"] = requires("coverage");
    pr.after(|pr| pr.push("1111", suite(5, "IN_PROGRESS", Value::Null)));

    let ended = pr.after(|pr| pr.commit()["checkSuites"]["nodes"] = suite(5, "COMPLETED", json!("SUCCESS")));
    let coverage = pr.after(|pr| {
        let status = json!({"__typename": "StatusContext", "context": "coverage", "state": "SUCCESS",
            "targetUrl": null, "createdAt": "2026-12-25T22:48:37Z"});
        let page = json!({"hasNextPage": false, "endCursor": null});
        pr.commit()["statusCheckRollup"] = json!({"contexts": {"pageInfo": page, "nodes": [status]}});
    });

    let no_ci = |events: &[Value]| events.iter().any(|event| event["kind"] == "no-ci");
    assert!(!no_ci(&ended) && !no_ci(&coverage), "{ended:?} {coverage:?}");
}

#[test]
fn a_required_check_that_waits_for_failed_ci_gives_no_event_until_the_ci_passes() {
    let mut pr = Pr::known("approved");
    pr.answer["Ci"]["baseRef"]["rules"] = requires("deploy");
    let mut kinds_after = |conclusion: &str| {
        let ended = pr.after(|pr| pr.push("1111", suite(5, "COMPLETED", json!(conclusion))));
        let events = [ended, pr.events(), pr.events()].concat();
        let kinds = events.iter().map(|event| event["kind"].clone());
        kinds.filter(|kind| kind == "ci" || kind == "no-ci").collect::<Vec<_>>()
    };

    let failed = kinds_after("FAILURE");
    let passed = kinds_after("SUCCESS");

    assert_eq!(failed, ["ci"]);
    assert_eq!(passed, ["ci", "no-ci"]);
}

#[test]
fn a_conflict_does_not_repeat_the_event_of_a_check_that_never_starts() {
    let mut pr = Pr::known("approved");
    let first = pr.after(|pr| pr.answer["Ci"]["baseRef"]["rules"] = requires("deploy"));
    pr.after(|pr| pr.base()["mergeable"] = json!("CONFLICTING"));

    let after_conflict = pr.after(|pr| pr.base()["mergeable"] = json!("MERGEABLE"));
    let next = pr.events();

    assert_eq!(fields(&first, &["kind"]), [json!(["no-ci"])]);
    let no_ci = after_conflict.iter().chain(&next).any(|event| event["kind"] == "no-ci");
    assert!(!no_ci, "{after_conflict:?} {next:?}");
}

#[test]
fn a_canceled_required_check_gives_no_ci() {
    let after_first_check = |required: &str| {
        let mut pr = Pr::new("canceled");
        let text = json!({CANCELED_JOB: ["The run was canceled by @anna."]});
        pr.env.gh_answer("annotations.json", &text.to_string());
        pr.answer["Ci"]["baseRef"]["rules"] = requires(required);
        pr.save();
        pr.events();
        let events = [pr.events(), pr.events(), pr.events()].concat();
        fields(&events, &["kind", "detail"])
    };

    assert_eq!(
        after_first_check("slow"),
        [json!(["no-ci", "a required check is canceled"])]
    );
    assert!(after_first_check("test").is_empty());
}

#[test]
fn a_pr_with_no_ci_in_its_past_gives_no_event() {
    let mut pr = Pr::new("failed");
    pr.push("1111", json!([]));
    pr.save();

    assert!(pr.events().is_empty());
    assert!(pr.events().is_empty());
}

#[test]
fn a_restack_with_no_new_ci_gives_no_second_no_ci() {
    let mut pr = Pr::known("failed");
    let mut no_ci_after = |head: &str, suites: Value| {
        let push = pr.after(|pr| pr.push(head, suites));
        let next = pr.events();
        assert!(push.iter().all(|event| event["kind"] != "no-ci"), "{push:?}");
        fields(&next, &["kind"])
    };

    let first = no_ci_after("1111", json!([]));
    let restack = no_ci_after("2222", json!([]));
    let passed = no_ci_after("3333", suite(5, "COMPLETED", json!("SUCCESS")));
    let after_passed = no_ci_after("4444", json!([]));

    assert_eq!(first, [json!(["no-ci"])]);
    assert!(restack.is_empty(), "{restack:?}");
    assert!(passed.is_empty(), "{passed:?}");
    assert_eq!(after_passed, [json!(["no-ci"])]);
}

#[test]
fn a_conflict_gives_no_missing_ci() {
    let mut pr = Pr::known("failed");

    let events = pr.after(|pr| {
        pr.push("1111", json!([]));
        pr.base()["mergeable"] = json!("CONFLICTING");
        pr.answer["Merge"]["mergeStateStatus"] = json!("DIRTY");
    });
    let next = pr.events();

    assert!(events.iter().any(|event| event["kind"] == "conflict"), "{events:?}");
    assert!(next.is_empty(), "{next:?}");
}

#[test]
fn the_merge_status_stays_while_github_computes_it() {
    let mut pr = Pr::known("failed");
    let set = |mergeable: &str, state: &str| {
        let (mergeable, state) = (json!(mergeable), json!(state));
        move |pr: &mut Pr| {
            pr.base()["mergeable"] = mergeable;
            pr.answer["Merge"]["mergeStateStatus"] = state;
        }
    };

    let conflict = pr.after(set("CONFLICTING", "DIRTY"));
    let unknown = pr.after(set("UNKNOWN", "UNKNOWN"));
    let again = pr.after(set("CONFLICTING", "DIRTY"));
    let clean = pr.after(set("MERGEABLE", "CLEAN"));

    assert_eq!(fields(&conflict, &["kind"]), [json!(["conflict"])]);
    assert!(unknown.is_empty() && again.is_empty(), "{unknown:?} {again:?}");
    assert_eq!(fields(&clean, &["kind"]), [json!(["mergeable"])]);
}

#[test]
fn a_review_gives_an_approval_and_its_dismissal() {
    let opinion = |state: &str| json!({"nodes": [{"state": state, "author": {"login": "vercel"}}]});
    let mut pr = Pr::known("failed");

    let approved = pr.after(|pr| pr.base()["latestOpinionatedReviews"] = opinion("APPROVED"));
    let changed = pr.after(|pr| pr.base()["latestOpinionatedReviews"] = opinion("CHANGES_REQUESTED"));

    assert_eq!(fields(&approved, &["kind", "actor"]), [json!(["approved", "vercel"])]);
    assert_eq!(fields(&changed, &["kind", "actor"]), [json!(["unapproved", "vercel"])]);
}

#[test]
fn a_comment_and_a_review_text_give_a_comment_but_an_empty_review_does_not() {
    let mut pr = Pr::known_review("failed");

    let events = pr.after(|pr| {
        let review = |id: u64, state: &str, body: &str| {
            let mut review = comment(id, "anna", body);
            review["state"] = json!(state);
            review["submittedAt"] = json!("2026-12-26T12:01:00Z");
            review
        };
        pr.detail()["comments"]["nodes"] = json!([comment(1, "anna", "On the PR"), comment(2, "me", "Mine")]);
        pr.detail()["reviews"]["nodes"] = json!([
            review(3, "COMMENTED", "In a review"),
            review(4, "APPROVED", ""),
            review(5, "PENDING", "Not sent"),
        ]);
    });

    assert_eq!(
        fields(&events, &["kind", "actor", "detail", "url"]),
        [
            json!(["comment", "anna", "On the PR", "u#1"]),
            json!(["own-comment", "me", "Mine", "u#2"]),
            json!(["comment", "anna", "In a review", "u#3"]),
        ]
    );
}

#[test]
fn only_a_review_thread_is_unaddressed() {
    let mut pr = Pr::known("failed");

    let events = pr.after(|pr| {
        pr.detail()["comments"]["nodes"] = json!([comment(1, "anna", "On the PR")]);
        pr.detail()["reviewThreads"]["nodes"] = json!([
            thread("T1", &[comment(2, "me", "Why?"), comment(3, "anna", "Because")]),
            thread("T2", &[comment(4, "anna", "Rename"), comment(5, "me", "Done")]),
        ]);
    });

    let unaddressed: Vec<Value> = events
        .into_iter()
        .filter(|event| event["kind"] == "unaddressed")
        .collect();
    assert_eq!(
        fields(&unaddressed, &["item", "actor", "path", "line", "you_commented"]),
        [json!(["thread:T1", "anna", "src/foo.rs", 7, true])]
    );
}

#[test]
fn each_comment_of_a_long_thread_gives_an_event() {
    let mut pr = Pr::known_review("failed");
    let list = json!({"pageInfo": {"hasPreviousPage": false, "startCursor": null},
        "nodes": [comment(1, "anna", "First"), comment(2, "anna", "Middle")]});
    let answer = json!({"data": {"node": {"list": list}}});
    pr.env.gh_answer("ThreadPage.json", &answer.to_string());

    let events = pr.after(|pr| {
        let mut long = thread("T1", &[comment(3, "anna", "Last")]);
        long["comments"]["pageInfo"] = json!({"hasPreviousPage": true, "startCursor": "x"});
        pr.detail()["reviewThreads"]["nodes"] = json!([long]);
    });

    let comments: Vec<Value> = events.into_iter().filter(|event| event["kind"] == "comment").collect();
    assert_eq!(
        fields(&comments, &["detail"]),
        [json!(["First"]), json!(["Middle"]), json!(["Last"])]
    );
}

#[test]
fn a_thread_that_another_person_resolves_gives_resolved() {
    let mut pr = Pr::known_review("failed");
    pr.after(|pr| pr.detail()["reviewThreads"]["nodes"] = json!([thread("T1", &[comment(2, "me", "Why?")])]));

    let events = pr.after(|pr| {
        let thread = &mut pr.detail()["reviewThreads"]["nodes"][0];
        thread["isResolved"] = json!(true);
        thread["resolvedBy"] = json!({"login": "anna"});
    });

    assert_eq!(
        fields(&events, &["kind", "actor", "detail"]),
        [json!(["resolved", "anna", "Why?"])]
    );
}

#[test]
fn a_reaction_gives_its_gitlab_name() {
    let mut pr = Pr::known("failed");
    let reaction = |content: &str| json!([{"content": content, "user": {"login": "anna"}}]);

    let events = pr.after(|pr| {
        pr.detail()["reactions"]["nodes"] = reaction("THUMBS_UP");
        let mut own = comment(1, "me", "Mine");
        own["reactions"]["nodes"] = reaction("HOORAY");
        pr.detail()["comments"]["nodes"] = json!([own]);
    });

    let reactions: Vec<Value> = events.into_iter().filter(|event| event["kind"] == "reaction").collect();
    let details: Vec<&str> = reactions
        .iter()
        .map(|event| event["detail"].as_str().unwrap())
        .collect();
    assert_eq!(details.len(), 2, "{reactions:?}");
    assert!(details.iter().any(|detail| detail.contains("thumbsup")), "{details:?}");
    assert!(details.iter().any(|detail| detail.contains("tada")), "{details:?}");
}

#[test]
fn a_change_of_a_field_has_the_person_who_made_it() {
    type Change = fn(&mut Pr);
    let changes: [(&str, Change); 8] = [
        ("draft", |pr| {
            pr.base()["isDraft"] = json!(true);
            pr.timeline("ConvertToDraftEvent", "anna");
        }),
        ("ready", |pr| {
            pr.base()["isDraft"] = json!(false);
            pr.timeline("ReadyForReviewEvent", "anna");
        }),
        ("title", |pr| {
            pr.base()["title"] = json!("New");
            pr.timeline("RenamedTitleEvent", "anna");
        }),
        ("labels", |pr| {
            pr.base()["labels"]["nodes"] = json!([{"name": "bug"}]);
            pr.timeline("LabeledEvent", "anna");
        }),
        ("description", |pr| {
            pr.base()["body"] = json!("New text");
            pr.detail()["userContentEdits"] = json!({"nodes": [{"editor": {"login": "anna"}}]});
        }),
        ("assigned", |pr| {
            pr.base()["assignees"]["nodes"] = json!([{"login": "me"}]);
        }),
        ("unassigned", |pr| {
            pr.base()["assignees"]["nodes"] = json!([]);
        }),
        ("closed", |pr| {
            pr.base()["state"] = json!("CLOSED");
            pr.timeline("ClosedEvent", "anna");
        }),
    ];
    let mut pr = Pr::known_review("failed");

    for (kind, change) in changes {
        let mut events = pr.after(change);

        // A PR that is ready can also become mergeable.
        events.retain(|event| event["kind"] != "mergeable");
        assert_eq!(fields(&events, &["kind"]), [json!([kind])], "{events:?}");
        if !kind.ends_with("assigned") {
            assert_eq!(events[0]["actor"], "anna", "{kind}");
        }
    }
}

#[test]
fn a_merge_gives_only_merged_with_its_user() {
    let mut pr = Pr::known("failed");

    let events = pr.after(|pr| {
        pr.base()["state"] = json!("MERGED");
        pr.base()["mergedBy"] = json!({"login": "anna"});
        pr.timeline("ClosedEvent", "anna");
    });

    assert_eq!(fields(&events, &["kind", "actor"]), [json!(["merged", "anna"])]);
}

#[test]
fn a_push_gives_the_old_and_the_new_head() {
    let mut pr = Pr::known_review("failed");

    let events = pr.after(|pr| pr.push("1111", suite(5, "IN_PROGRESS", Value::Null)));

    let head = "c0f0655fe0554b3c63504d0e4e1baf96badeae6d";
    assert_eq!(
        fields(&events, &["kind", "old_head", "new_head"]),
        [json!(["pushed", head, "1111"])]
    );
}

#[test]
fn a_check_and_a_comment_on_another_page_count() {
    let mut pr = Pr::known_review("stacked");
    let failed = json!({"__typename": "StatusContext", "context": "late", "state": "FAILURE",
        "targetUrl": null, "createdAt": "2026-12-25T22:48:37Z"});
    let last = json!({"hasNextPage": false, "endCursor": null});
    let commit = json!({"oid": "1111", "checkSuites": {"pageInfo": last, "nodes": []},
        "statusCheckRollup": {"contexts": {"pageInfo": last, "nodes": [failed]}}});
    let answer = json!({"data": {"repository": {"object": commit}}});
    pr.env.gh_answer("Commit.json", &answer.to_string());
    let list = json!({"pageInfo": {"hasPreviousPage": false, "startCursor": null},
        "nodes": [comment(1, "anna", "Early")]});
    let answer = json!({"data": {"repository": {"pullRequest": {"list": list}}}});
    pr.env.gh_answer("Page.json", &answer.to_string());

    let events = pr.after(|pr| {
        pr.push("1111", suite(5, "COMPLETED", json!("SUCCESS")));
        let more = json!({"hasNextPage": true, "endCursor": "x"});
        pr.commit()["statusCheckRollup"] = json!({"contexts": {"pageInfo": more, "nodes": []}});
        pr.detail()["comments"] = json!({"pageInfo": {"hasPreviousPage": true, "startCursor": "x"},
            "nodes": [comment(2, "anna", "Late")]});
    });

    let of = |kind: &str| -> Vec<Value> {
        let of_kind = events.iter().filter(|event| event["kind"] == kind);
        of_kind.cloned().collect()
    };
    assert_eq!(fields(&of("ci"), &["jobs"]), [json!([["late"]])]);
    assert_eq!(fields(&of("comment"), &["detail"]), [json!(["Early"]), json!(["Late"])]);
}

#[test]
fn an_error_of_github_has_its_exit_code() {
    let reply = |status: &str, headers: &str, body: Value| format!("HTTP/2.0 {status}\r\n{headers}\r\n{body}");
    let with_reply = |text: &str| {
        let pr = Pr::new("failed");
        pr.env.gh_answer("reply_Base", text);
        pr.check()
    };
    let limit = "X-Ratelimit-Limit: 5000\r\nX-Ratelimit-Remaining: 0\r\nX-Ratelimit-Reset: 4102444800\r\n";

    let limited = with_reply(&reply(
        "403 Forbidden",
        limit,
        json!({"message": "API rate limit exceeded"}),
    ));
    let bad_token = with_reply(&reply("401 Unauthorized", "", json!({"message": "Bad credentials"})));
    let mut unknown = Pr::new("failed");
    unknown.number = 77;
    let unknown = unknown.check();
    let mut no_login = Pr::new("failed");
    no_login.env.set_env("MOCK_NOAUTH", "1");
    let no_login = no_login.check();

    assert!(
        limited.err.contains("the rate limit of GitHub is reached"),
        "{}",
        limited.err
    );
    assert_eq!(limited.code, 4);
    assert!(bad_token.err.contains("gh auth login"), "{}", bad_token.err);
    assert!(no_login.err.contains("gh auth login"), "{}", no_login.err);
    assert!(unknown.err.contains("PR #77: not found"), "{}", unknown.err);
    assert_eq!([bad_token.code, no_login.code, unknown.code], [5, 5, 5]);
}

#[test]
fn a_query_that_needs_too_long_runs_again_with_fewer_prs() {
    let env = TestEnv::github();
    for name in ["failed", "stacked"] {
        let answer = github_pr(name);
        env.gh_answer(&format!("pr_{}.json", answer["Base"]["number"]), &answer.to_string());
    }
    env.gh_answer("reply_Merge", "HTTP/2.0 502 Bad Gateway\r\n\r\n{}");

    let run = env.run(&["--pr", "1", "--pr", "5"]);

    let merges = env.calls().lines().filter(|line| line.ends_with("Merge")).count();
    assert_eq!((run.code, merges), (4, 3), "{}", run.err);
}

#[test]
fn the_lookup_gives_the_open_pr_of_the_branch() {
    let env = TestEnv::github();
    env.gh_answer(
        "pulls_state_open_head_me_3Afeat_2Ffoo_per_page_100.json",
        r#"[{"number": 12, "title": "T", "html_url": "u"}]"#,
    );
    env.gh_answer("pulls_state_open_head_me_3Aother_per_page_100.json", "[]");

    assert_eq!(env.run(&["--lookup", "feat/foo"]).out, "12");
    assert_eq!(env.run(&["--lookup", "other"]).out, "");
}

/// GitHub finds no PR with the old owner in `head`.
#[test]
fn the_lookup_finds_the_pr_after_a_transfer_of_the_repo() {
    let env = TestEnv::github();
    env.set_github_owner("team");
    env.gh_answer("pulls_state_open_head_me_3Afeat_per_page_100.json", "[]");
    env.gh_answer(
        "pulls_state_open_head_team_3Afeat_per_page_100.json",
        r#"[{"number": 12, "title": "T", "html_url": "u"}]"#,
    );

    assert_eq!(env.run(&["--lookup", "feat"]).out, "12");
}

#[test]
fn the_hub_gets_no_forge_event_and_a_reason() {
    let env = TestEnv::github();

    let run = env.run(&[]);

    assert_eq!((run.code, run.out.as_str()), (0, ""), "{}", run.err);
    assert_eq!(env.calls_with("gh"), "");
}
