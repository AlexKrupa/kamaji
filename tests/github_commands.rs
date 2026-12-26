//! The commands of the agents in a GitHub repo.

mod support;

use serde_json::{Value, json};
use support::{Run, TestEnv, github_pr, kamaji};

const HEAD: &str = "c0f0655fe0554b3c63504d0e4e1baf96badeae6d";
const JOB: u64 = 160332003731;
const RUN: u64 = 51859665462;
const ANNOTATION: &str = "Process completed with exit code 3.";
const LOG: &str = "\u{feff}2026-12-25T22:49:10.2867371Z ##[group]Run ./test.sh\r\n\
    2026-12-25T22:49:10.2894536Z ##[endgroup]\r\n\
    2026-12-25T22:49:10.2976968Z assertion one\r\n\
    2026-12-25T22:49:10.2997808Z ##[error]Process completed with exit code 3.\r\n";

fn job(id: u64, name: &str, status: &str, conclusion: Option<&str>) -> Value {
    json!({"id": id, "node_id": format!("CR_{id}"), "run_id": RUN, "name": name, "workflow_name": "CI",
        "status": status, "conclusion": conclusion,
        "html_url": format!("https://github.com/me/app/actions/runs/{RUN}/job/{id}"),
        "started_at": "2026-12-25T22:49:07Z", "completed_at": "2026-12-25T22:49:12Z",
        "steps": [{"name": "Set up job", "number": 1, "conclusion": "success"},
            {"name": "Unit tests", "number": 3, "conclusion": conclusion}]})
}

fn jobs_name() -> String {
    format!("actions_runs_{RUN}_jobs_filter_latest_per_page_100_page_1.json")
}

fn save_run(env: &TestEnv, status: &str, jobs: &[Value]) {
    let run = json!({"id": RUN, "status": status, "head_branch": "fail", "pull_requests": [{"number": 1}],
        "head_repository": {"owner": {"login": "me"}}});
    env.gh_answer(&format!("actions_runs_{RUN}.json"), &run.to_string());
    let answer = json!({"total_count": jobs.len(), "jobs": jobs});
    env.gh_answer(&jobs_name(), &answer.to_string());
}

fn save_job(env: &TestEnv, job: &Value) {
    env.gh_answer(&format!("actions_jobs_{}.json", job["id"]), &job.to_string());
}

fn save_commit(env: &TestEnv, commit: &Value) {
    let answer = json!({"data": {"repository": {"object": commit}}});
    env.gh_answer("Commit.json", &answer.to_string());
}

/// PR 1 with its failed CI.
fn failed_pr() -> TestEnv {
    let test = TestEnv::github();
    let pull = json!({"number": 1, "title": "PR fail", "state": "open", "merged": false, "draft": true,
        "html_url": "https://github.com/me/app/pull/1", "user": {"login": "anna"}, "body": null,
        "head": {"ref": "fail", "sha": HEAD}, "base": {"ref": "main"},
        "labels": [{"name": "bug"}], "assignees": [{"login": "me"}]});
    test.gh_answer("pulls_1.json", &pull.to_string());
    save_commit(&test, &github_pr("failed")["Ci"]["commits"]["nodes"][0]["commit"]);
    let failed = job(JOB, "test", "completed", Some("failure"));
    save_job(&test, &failed);
    save_run(&test, "completed", &[failed]);
    test.gh_answer(&format!("actions_jobs_{JOB}_steps_3_logs.txt"), LOG);
    let annotations = json!({"CR_kwDOWh2HHM8AAAAlVIg5kw": [ANNOTATION], format!("CR_{JOB}"): [ANNOTATION]});
    test.gh_answer("annotations.json", &annotations.to_string());
    test
}

fn open_prs(numbers: &[u64]) -> String {
    let pr = |number: &u64| {
        json!({"number": number, "title": format!("T{number}"),
            "html_url": format!("https://github.com/me/app/pull/{number}")})
    };
    Value::from(numbers.iter().map(pr).collect::<Vec<_>>()).to_string()
}

#[test]
fn pr_show_prints_the_same_fields_as_for_gitlab() {
    let env = failed_pr();

    let run = kamaji(&env, &["pr", "show", "https://github.com/me/app/pull/1/files?w=1#r2"]);

    assert_eq!(run.code, 0, "{}", run.err);
    let expected = json!({
        "number": 1, "title": "PR fail", "project_path": "me/app", "source_branch": "fail",
        "target_branch": "main", "web_url": "https://github.com/me/app/pull/1", "state": "opened",
        "draft": true, "labels": ["bug"], "author": "anna", "assignees": ["me"], "ci_status": "failed",
        "description": "",
    });
    assert_eq!(serde_json::from_str::<Value>(&run.out).unwrap(), expected);
}

#[test]
fn pr_show_has_the_state_of_an_ended_pr() {
    for (merged, expected) in [(true, "merged"), (false, "closed")] {
        let env = failed_pr();
        let mut pull = support::read_json(&env.mock.join("gh/pulls_1.json"));
        pull["state"] = json!("closed");
        pull["merged"] = json!(merged);
        env.gh_answer("pulls_1.json", &pull.to_string());

        let run = kamaji(&env, &["pr", "show", "1"]);

        let shown: Value = serde_json::from_str(&run.out).unwrap();
        assert_eq!(shown["state"], expected);
    }
}

#[test]
fn pr_show_takes_each_form_of_a_pr() {
    let env = failed_pr();
    env.gh_answer("pulls_state_open_head_me_3Afail_per_page_100.json", &open_prs(&[1]));
    let run_url = format!("https://github.com/me/app/actions/runs/{RUN}");
    let job_url = format!("{run_url}/job/{JOB}?pr=1");

    for target in ["1", "#1", "!1", "fail", &run_url, &job_url] {
        let run = kamaji(&env, &["pr", "show", target]);

        assert_eq!(run.code, 0, "{target}: {}", run.err);
        let shown: Value = serde_json::from_str(&run.out).unwrap();
        assert_eq!(shown["number"], 1, "{target}");
    }
}

#[test]
fn pr_show_finds_the_pr_of_a_branch_after_a_transfer_of_the_repo() {
    let env = failed_pr();
    env.set_github_owner("team");
    env.gh_answer("pulls_state_open_head_me_3Afail_per_page_100.json", &open_prs(&[]));
    env.gh_answer("pulls_state_open_head_team_3Afail_per_page_100.json", &open_prs(&[1]));

    let run = kamaji(&env, &["pr", "show", "fail"]);

    assert_eq!(run.code, 0, "{}", run.err);
}

/// GitHub gives no PR for the run of a fork.
#[test]
fn pr_show_finds_the_pr_of_a_run_of_a_fork() {
    let env = failed_pr();
    let run = json!({"id": 7, "status": "completed", "head_branch": "patch", "pull_requests": [],
        "head_repository": {"owner": {"login": "anna"}}});
    env.gh_answer("actions_runs_7.json", &run.to_string());
    env.gh_answer("pulls_state_open_head_anna_3Apatch_per_page_100.json", &open_prs(&[1]));

    let run = kamaji(&env, &["pr", "show", "https://github.com/me/app/actions/runs/7"]);

    assert_eq!(run.code, 0, "{}", run.err);
}

#[test]
fn pr_show_of_a_github_url_works_in_a_gitlab_repo() {
    let env = failed_pr();
    let url = "https://gitlab.example.com/group/sub/app.git";
    env.git(&env.repo, &["remote", "set-url", "origin", url]);

    let run = kamaji(&env, &["pr", "show", "https://github.com/me/app/pull/1"]);

    assert_eq!(run.code, 0, "{}", run.err);
}

#[test]
fn an_ssh_alias_of_github_gives_the_github_forge() {
    let env = failed_pr();
    env.git(&env.repo, &["remote", "set-url", "origin", "git@work:me/app.git"]);
    support::executable(&env.dir.join("bin/ssh"), "#!/bin/sh\necho 'hostname github.com'\n");

    let run = kamaji(&env, &["pr", "show", "1"]);

    assert_eq!(run.code, 0, "{}", run.err);
}

/// The fake `gh` refuses each of these variables.
#[test]
fn gh_gets_no_token_and_no_agent_variable() {
    let mut env = failed_pr();
    for name in ["GH_TOKEN", "GITHUB_TOKEN", "CLAUDECODE", "AI_AGENT"] {
        env.set_env(name, "1");
    }

    let run = kamaji(&env, &["pr", "show", "1"]);

    assert_eq!(run.code, 0, "{}", run.err);
}

#[test]
fn pr_show_has_an_exit_code_for_each_error() {
    let mut env = failed_pr();
    env.gh_answer("pulls_state_open_head_me_3Anone_per_page_100.json", &open_prs(&[]));
    env.gh_answer("pulls_state_open_head_me_3Atwo_per_page_100.json", &open_prs(&[1, 2]));
    env.gh_answer("reply_pulls_3", "HTTP/2.0 503 Unavailable\r\n\r\n{}");
    let issue = "https://github.com/me/app/issues/1";

    for (target, code, text) in [
        ("none", 2, "no open PR for branch 'none'".to_string()),
        (
            "two",
            3,
            "more than one open PR for branch 'two':\n  #1: T1 (https://github.com/me/app/pull/1)\
             \n  #2: T2 (https://github.com/me/app/pull/2)"
                .to_string(),
        ),
        ("9", 1, "repos/me/app/pulls/9: not found, or no access".to_string()),
        ("3", 5, "repos/me/app/pulls/3: HTTP 503:".to_string()),
        (issue, 1, format!("could not parse the PR, run, or job URL: {issue}")),
        (
            "https://github.example.com/me/app/pull/1",
            1,
            "no supported forge (github.example.com)".to_string(),
        ),
    ] {
        let run = kamaji(&env, &["pr", "show", target]);
        assert_eq!(
            (run.code, run.err.trim_end()),
            (code, format!("kamaji: {text}").as_str())
        );
    }
    env.set_env("MOCK_NOAUTH", "1");
    let no_login = kamaji(&env, &["pr", "show", "1"]);
    assert_eq!(no_login.code, 4);
    assert!(no_login.err.contains("gh auth login"), "{}", no_login.err);
}

/// The JSON at the start of the output.
fn listed(out: &str) -> Value {
    let mut values = serde_json::Deserializer::from_str(out).into_iter::<Value>();
    values.next().unwrap().unwrap()
}

#[test]
fn failed_logs_of_a_commit_and_of_a_run_have_only_the_failed_step() {
    let env = failed_pr();

    for id in [HEAD, &RUN.to_string()] {
        let run = kamaji(&env, &["ci", "failed-logs", id]);

        assert_eq!(run.code, 0, "{}", run.err);
        let jobs = listed(&run.out);
        let job = &jobs[0];
        assert_eq!(jobs.as_array().unwrap().len(), 1);
        assert_eq!(
            [
                &job["id"],
                &job["name"],
                &job["stage"],
                &job["failure_reason"],
                &job["duration"]
            ],
            [
                &json!(JOB),
                &json!("test"),
                &json!("CI"),
                &json!(ANNOTATION),
                &json!(5.0)
            ]
        );
        assert_eq!([&job["verdict"], &job["action"]], ["needs-analysis", "analyze"]);
        let file = env.dir.join(format!("gh-log-{JOB}-3.log"));
        let text = format!("##[group]Run ./test.sh\n##[endgroup]\nassertion one\n##[error]{ANNOTATION}");
        assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
        let header = format!("== job {JOB} test, step 3 Unit tests ==\n== log: {} ==", file.display());
        assert!(run.out.contains(&header), "{}", run.out);
        assert!(run.out.contains(&format!("4:##[error]{ANNOTATION}")), "{}", run.out);
        assert!(run.out.ends_with("1:##[group]Run ./test.sh"), "{}", run.out);
    }
}

#[test]
fn failed_logs_have_the_url_of_a_failed_check_of_another_app() {
    let env = failed_pr();
    let mut commit = github_pr("stacked")["Ci"]["commits"]["nodes"][0]["commit"].clone();
    commit["checkSuites"]["nodes"] = json!([]);
    commit["statusCheckRollup"]["contexts"]["nodes"] = json!([{"__typename": "StatusContext",
        "context": "ext/ci", "state": "FAILURE", "targetUrl": "https://ci.example.com/7",
        "createdAt": "2026-12-25T22:48:37Z"}]);
    save_commit(&env, &commit);

    let run = kamaji(&env, &["ci", "failed-logs", HEAD]);

    assert_eq!(run.code, 0, "{}", run.err);
    let expected = "[]\n\n== failed checks with no log ==\next/ci: https://ci.example.com/7";
    assert_eq!(run.out, expected);
}

#[test]
fn failed_logs_of_a_run_with_no_job_have_its_url() {
    let env = failed_pr();
    let url = "https://github.com/me/app/actions/runs/7";
    let run = json!({"id": 7, "name": "CI", "status": "completed", "conclusion": "startup_failure",
        "html_url": url, "head_branch": "fail", "pull_requests": [], "head_repository": null});
    env.gh_answer("actions_runs_7.json", &run.to_string());
    let jobs = jobs_name().replace(&RUN.to_string(), "7");
    env.gh_answer(&jobs, r#"{"total_count": 0, "jobs": []}"#);

    let run = kamaji(&env, &["ci", "failed-logs", "7"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(run.out, format!("[]\n\n== failed checks with no log ==\nCI: {url}"));
}

#[test]
fn failed_logs_show_the_whole_job_log_with_no_failed_step_and_a_text_with_no_log() {
    let env = failed_pr();
    let mut no_step = job(8, "lost", "completed", Some("failure"));
    no_step["steps"] = json!([]);
    let no_log = job(9, "no-log", "completed", Some("failure"));
    save_run(&env, "completed", &[no_step, no_log]);
    env.gh_answer("actions_jobs_8_logs.txt", LOG);

    let run = kamaji(&env, &["ci", "failed-logs", &RUN.to_string()]);

    assert_eq!(run.code, 0, "{}", run.err);
    let log = env.dir.join("gh-log-8.log");
    let whole = format!("== job 8 lost ==\n== log: {} ==", log.display());
    assert!(run.out.contains(&whole), "{}", run.out);
    let missing = "== job 9 no-log, step 3 Unit tests ==\n\
                   (no log: repos/me/app/actions/jobs/9/steps/3/logs: not found, or no access)";
    assert!(run.out.contains(missing), "{}", run.out);
}

#[test]
fn failed_logs_need_a_commit_or_a_run() {
    let env = failed_pr();

    let short = kamaji(&env, &["ci", "failed-logs", "c0f0655"]);
    let unknown = kamaji(&env, &["ci", "failed-logs", "77"]);

    let usage = "kamaji: usage: kamaji ci failed-logs <id>";
    assert_eq!((short.code, short.err.as_str()), (1, usage));
    assert_eq!(unknown.code, 1);
    assert!(unknown.err.contains("not found, or no access"), "{}", unknown.err);
}

/// A retry of the job gives the job 12, which ends with `conclusion`.
fn save_retry(env: &TestEnv, conclusion: &str) {
    let new = job(12, "test", "completed", Some(conclusion));
    let folder = format!("actions_jobs_{JOB}_rerun.d");
    env.gh_answer(&format!("{folder}/actions_jobs_12.json"), &new.to_string());
    let answer = json!({"total_count": 1, "jobs": [job(12, "test", "queued", None)]});
    env.gh_answer(&format!("{folder}/{}", jobs_name()), &answer.to_string());
}

fn retry(env: &TestEnv, flags: &[&str]) -> Run {
    let id = JOB.to_string();
    kamaji(env, &[&["job", "retry", &id, "--interval", "1"], flags].concat())
}

#[test]
fn job_retry_prints_the_new_job() {
    let env = failed_pr();
    save_retry(&env, "success");

    let run = retry(&env, &[]);

    assert_eq!(run.code, 0, "{}", run.err);
    let expected = json!({"job_id": JOB, "new_job_id": 12, "name": "test", "status": "passed",
        "failure_reason": null, "url": format!("https://github.com/me/app/actions/runs/{RUN}/job/12")});
    assert_eq!(serde_json::from_str::<Value>(&run.out).unwrap(), expected);
}

#[test]
fn job_retry_gives_the_status_of_each_end() {
    let timeout = "The job has exceeded the maximum execution time of 1m0s";
    for (conclusion, annotation, status) in [
        ("failure", ANNOTATION, "failed"),
        ("cancelled", timeout, "failed"),
        ("cancelled", "The run was canceled by @anna.", "canceled"),
        ("skipped", "", "skipped"),
    ] {
        let env = failed_pr();
        save_retry(&env, conclusion);
        env.gh_answer("annotations.json", &json!({"CR_12": [annotation]}).to_string());

        let run = retry(&env, &[]);

        assert_eq!(run.code, 0, "{}", run.err);
        let shown: Value = serde_json::from_str(&run.out).unwrap();
        assert_eq!(shown["status"], status, "{conclusion}: {annotation}");
    }
}

#[test]
fn job_retry_waits_for_the_end_of_the_run() {
    let env = failed_pr();
    save_retry(&env, "success");
    let failed = [job(JOB, "test", "completed", Some("failure"))];
    save_run(&env, "in_progress", &failed);
    let reruns = || env.calls().lines().filter(|line| line.contains("POST")).count();

    let (before, run) = std::thread::scope(|scope| {
        let command = scope.spawn(|| retry(&env, &[]));
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let before = reruns();
        save_run(&env, "completed", &failed);
        (before, command.join().unwrap())
    });

    assert_eq!((run.code, before, reruns()), (0, 0, 1), "{}", run.err);
}

#[test]
fn job_retry_after_a_wait_calls_the_retry_one_time_also_after_an_error() {
    let env = failed_pr();
    let failed = [job(JOB, "test", "completed", Some("failure"))];
    save_run(&env, "in_progress", &failed);
    env.gh_answer(
        &format!("reply_actions_jobs_{JOB}_rerun"),
        "HTTP/2.0 502 Bad Gateway\r\n\r\n{}",
    );

    let run = std::thread::scope(|scope| {
        let command = scope.spawn(|| retry(&env, &[]));
        std::thread::sleep(std::time::Duration::from_millis(1500));
        save_run(&env, "completed", &failed);
        command.join().unwrap()
    });

    let reruns = env.calls().lines().filter(|line| line.contains("POST")).count();
    assert_eq!((run.code, reruns), (5, 1), "{}", run.err);
}

#[test]
fn job_retry_finds_the_new_job_after_a_failed_read() {
    let env = failed_pr();
    save_retry(&env, "success");
    let refusal = format!("reply_{}", jobs_name().trim_end_matches(".json"));
    let folder = format!("actions_jobs_{JOB}_rerun.d");
    env.gh_answer(&format!("{folder}/{refusal}"), "HTTP/2.0 502 Bad Gateway\r\n\r\n{}");
    let file = env.mock.join("gh").join(refusal);

    let run = std::thread::scope(|scope| {
        let command = scope.spawn(|| retry(&env, &[]));
        assert!(support::daemon::wait_for(10, || file.exists()));
        std::thread::sleep(std::time::Duration::from_millis(500));
        std::fs::remove_file(&file).unwrap();
        command.join().unwrap()
    });

    assert_eq!(run.code, 0, "{}", run.err);
}

#[test]
fn job_retry_takes_the_given_job_of_two_with_the_same_name() {
    let env = failed_pr();
    let passed = job(5, "test", "completed", Some("success"));
    save_run(
        &env,
        "completed",
        &[passed, job(JOB, "test", "completed", Some("failure"))],
    );
    save_retry(&env, "success");

    let run = retry(&env, &[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(
        env.calls().contains(&format!("actions/jobs/{JOB}/rerun")),
        "{}",
        env.calls()
    );
}

#[test]
fn job_retry_exits_6_when_the_run_does_not_end_in_time() {
    let env = failed_pr();
    save_run(&env, "in_progress", &[]);

    let run = retry(&env, &["--timeout", "1"]);

    let text = format!("kamaji: the CI run of job {JOB} did not end in 1 seconds");
    assert_eq!((run.code, run.err), (6, text));
}

#[test]
fn job_retry_of_an_old_attempt_uses_the_newest_job() {
    let ended = |id: u64, conclusion: &str| job(id, "test", "completed", Some(conclusion));
    let passed = failed_pr();
    save_run(&passed, "completed", &[ended(12, "success")]);
    save_job(&passed, &ended(12, "success"));
    let failed = failed_pr();
    save_run(&failed, "completed", &[ended(11, "failure")]);
    let new = json!({"total_count": 1, "jobs": [job(12, "test", "queued", None)]});
    failed.gh_answer(&format!("actions_jobs_11_rerun.d/{}", jobs_name()), &new.to_string());
    save_job(&failed, &ended(12, "success"));

    let of_passed = retry(&passed, &[]);
    let of_failed = retry(&failed, &[]);

    assert_eq!(
        (of_passed.code, of_failed.code),
        (0, 0),
        "{}{}",
        of_passed.err,
        of_failed.err
    );
    assert!(!passed.calls().contains("POST"), "{}", passed.calls());
    assert!(failed.calls().contains("actions/jobs/11/rerun"), "{}", failed.calls());
}

#[test]
fn job_retry_exits_4_with_no_login_and_1_for_a_refusal() {
    let mut env = failed_pr();
    let body = json!({"message": "The workflow run was created over a month ago"});
    let refusal = format!("HTTP/2.0 403 Forbidden\r\n\r\n{body}");
    env.gh_answer(&format!("reply_actions_jobs_{JOB}_rerun"), &refusal);

    let refused = retry(&env, &[]);
    env.set_env("MOCK_NOAUTH", "1");
    let no_login = retry(&env, &[]);

    assert_eq!((refused.code, no_login.code), (1, 4), "{}", refused.err);
    assert!(refused.err.contains("over a month ago"), "{}", refused.err);
}

#[test]
fn pr_role_comes_from_the_author_of_the_pr() {
    let env = failed_pr();
    env.gh_answer("pulls_state_open_head_me_3Afail_per_page_100.json", &open_prs(&[1]));
    env.gh_answer("pulls_state_open_head_me_3Aother_per_page_100.json", &open_prs(&[]));
    env.gh_answer("reply_Commit", "HTTP/2.0 502 Bad Gateway\r\n\r\n{}");
    let role = |author: &str, me: &str| {
        let path = env.mock.join("gh/pulls_1.json");
        let mut pull = support::read_json(&path);
        pull["user"]["login"] = json!(author);
        env.gh_answer("pulls_1.json", &pull.to_string());
        env.gh_answer("user.json", &json!({"login": me}).to_string());
        kamaji(&env, &["pr", "role", "fail"]).out
    };

    assert_eq!(role("Me", "me"), "mine");
    assert_eq!(role("anna", "me"), "theirs");
    assert_eq!(role("dependabot[bot]", "me"), "bot");
    assert_eq!(kamaji(&env, &["pr", "role", "other"]).code, 2);
    assert!(!env.calls().contains("glab"), "{}", env.calls());
}

#[test]
fn pr_merged_finds_the_merged_pr_with_the_head() {
    let env = TestEnv::github();
    let other = "0000000000000000000000000000000000000000";
    let pr = |number: u64, merged_at: Value, sha: &str| json!({"number": number, "merged_at": merged_at, "head": {"ref": "fail", "sha": sha}});
    let closed = json!([
        pr(4, Value::Null, HEAD),
        pr(3, json!("2026-12-25T22:49:50Z"), HEAD),
        pr(2, Value::Null, other)
    ]);
    let name = "pulls_state_closed_head_me_3Afail_sort_updated_direction_desc_per_page_100.json";
    env.gh_answer(name, &closed.to_string());

    let merged = kamaji(&env, &["pr", "merged", "fail", HEAD]);
    let closed = kamaji(&env, &["pr", "merged", "fail", other]);

    assert_eq!((merged.code, merged.out.as_str()), (0, "3"), "{}", merged.err);
    let text = format!("kamaji: no merged PR of branch 'fail' with the head {other}");
    assert_eq!((closed.code, closed.err), (2, text));
}

#[test]
fn pr_role_and_pr_merged_find_the_pr_after_a_transfer_of_the_repo() {
    let env = failed_pr();
    env.set_github_owner("team");
    env.gh_answer("pulls_state_open_head_me_3Afail_per_page_100.json", &open_prs(&[]));
    env.gh_answer("pulls_state_open_head_team_3Afail_per_page_100.json", &open_prs(&[1]));
    env.gh_answer("user.json", &json!({"login": "me"}).to_string());
    let closed = json!([{"number": 3, "merged_at": "2026-12-25T22:49:50Z", "head": {"ref": "fail", "sha": HEAD}}]);
    for (owner, answer) in [("me", json!([])), ("team", closed)] {
        let name = format!("pulls_state_closed_head_{owner}_3Afail_sort_updated_direction_desc_per_page_100.json");
        env.gh_answer(&name, &answer.to_string());
    }

    let role = kamaji(&env, &["pr", "role", "fail"]);
    let merged = kamaji(&env, &["pr", "merged", "fail", HEAD]);

    assert_eq!(role.out, "theirs", "{}", role.err);
    assert_eq!(merged.out, "3", "{}", merged.err);
}
