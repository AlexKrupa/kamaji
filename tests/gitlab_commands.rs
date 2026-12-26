mod support;

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use support::{PIPELINES, Run, TestEnv, URL, executable, kamaji};

const JOBS: &str = "https://gitlab.example.com/group/sub/app/-/jobs";

fn add_pr(env: &TestEnv) {
    let pr = json!({
        "id": 900, "iid": 5, "title": "Add foo", "description": null, "state": "opened", "draft": true,
        "source_branch": "ABC-1/foo", "target_branch": "main", "web_url": format!("{URL}/5"),
        "labels": ["bug", "ci"], "author": {"id": 2, "username": "ann"},
        "assignees": [{"id": 1, "username": "me"}], "head_pipeline": {"id": 70, "status": "failed"},
    });
    env.fixture("pr_5", &pr.to_string());
}

fn lookup_gives(env: &TestEnv, iids: &[u64]) {
    let prs: Vec<Value> = iids
        .iter()
        .map(|iid| json!({"iid": iid, "title": format!("T{iid}"), "web_url": format!("{URL}/{iid}")}))
        .collect();
    env.fixture("lookup", &Value::from(prs).to_string());
}

fn number_of(run: &Run) -> Value {
    assert_eq!(run.code, 0, "{}", run.err);
    serde_json::from_str::<Value>(&run.out).unwrap()["number"].clone()
}

#[test]
fn pr_show_prints_the_fields_of_a_pr_url() {
    let env = TestEnv::new();
    add_pr(&env);

    let run = kamaji(&env, &["pr", "show", &format!("{URL}/5/diffs?tab=x#note_1")]);

    assert_eq!(run.code, 0, "{}", run.err);
    let shown: Value = serde_json::from_str(&run.out).unwrap();
    let expected = json!({
        "number": 5, "title": "Add foo", "project_path": "group/sub/app", "source_branch": "ABC-1/foo",
        "target_branch": "main", "web_url": format!("{URL}/5"), "state": "opened", "draft": true,
        "labels": ["bug", "ci"], "author": "ann", "assignees": ["me"], "ci_status": "failed",
        "description": "",
    });
    assert_eq!(shown, expected);
}

#[test]
fn pr_show_gives_the_neutral_ci_status() {
    let env = TestEnv::new();
    let ci_status = |head_pipeline: Value| {
        let pr = json!({
            "id": 900, "iid": 5, "title": "Add foo", "description": null, "state": "opened", "draft": false,
            "source_branch": "ABC-1/foo", "target_branch": "main", "web_url": format!("{URL}/5"),
            "labels": [], "author": {"id": 2, "username": "ann"}, "assignees": [],
            "head_pipeline": head_pipeline,
        });
        env.fixture("pr_5", &pr.to_string());
        let run = kamaji(&env, &["pr", "show", "5"]);
        serde_json::from_str::<Value>(&run.out).unwrap()["ci_status"].clone()
    };

    assert_eq!(ci_status(json!({"id": 70, "status": "success"})), "passed");
    assert_eq!(ci_status(json!({"id": 70, "status": "manual"})), "held");
    assert_eq!(ci_status(Value::Null), "none");
}

#[test]
fn pr_show_takes_a_number_and_a_branch() {
    let env = TestEnv::new();
    add_pr(&env);
    lookup_gives(&env, &[5]);

    let number = kamaji(&env, &["pr", "show", "5"]);
    let reference = kamaji(&env, &["pr", "show", "!5"]);
    let hash = kamaji(&env, &["pr", "show", "#5"]);
    let branch = kamaji(&env, &["pr", "show", "ABC-1/foo"]);

    assert_eq!(
        [&number, &reference, &hash, &branch].map(number_of),
        [5, 5, 5, 5].map(Value::from)
    );
    assert!(
        env.calls().contains("source_branch=ABC-1%2Ffoo&state=opened"),
        "{}",
        env.calls()
    );
}

#[test]
fn pr_show_finds_the_pr_of_a_pipeline_and_of_a_job() {
    let env = TestEnv::new();
    add_pr(&env);
    lookup_gives(&env, &[5]);
    env.fixture("pipeline_70", r#"{"id": 70, "ref": "ABC-1/foo"}"#);
    env.fixture("job_81", r#"{"id": 81, "ref": "ABC-1/foo"}"#);

    let pipeline = kamaji(&env, &["pr", "show", &format!("{PIPELINES}/70")]);
    let job = kamaji(&env, &["pr", "show", &format!("{JOBS}/81")]);

    assert_eq!((number_of(&pipeline), number_of(&job)), (5.into(), 5.into()));
}

#[test]
fn pr_show_reads_the_number_from_the_ref_of_a_pr_pipeline() {
    let env = TestEnv::new();
    add_pr(&env);
    env.fixture("pipeline_70", r#"{"id": 70, "ref": "refs/merge-requests/5/head"}"#);
    env.fixture("pipeline_71", r#"{"id": 71, "ref": "refs/merge-requests/5/merge"}"#);

    let head = kamaji(&env, &["pr", "show", &format!("{PIPELINES}/70")]);
    let merge = kamaji(&env, &["pr", "show", &format!("{PIPELINES}/71")]);

    assert_eq!((number_of(&head), number_of(&merge)), (5.into(), 5.into()));
    assert!(!env.calls().contains("source_branch="), "{}", env.calls());
}

#[test]
fn pr_show_exits_2_with_the_ref_when_no_pr_is_open() {
    let env = TestEnv::new();
    env.fixture("pipeline_70", r#"{"id": 70, "ref": "dev/x"}"#);

    let pipeline = kamaji(&env, &["pr", "show", &format!("{PIPELINES}/70")]);
    let branch = kamaji(&env, &["pr", "show", "ABC-9/none"]);

    assert_eq!(
        (pipeline.code, pipeline.err.as_str()),
        (2, "kamaji: no open MR for branch 'dev/x'")
    );
    assert_eq!(
        (branch.code, branch.err.as_str()),
        (2, "kamaji: no open MR for branch 'ABC-9/none'")
    );
}

#[test]
fn pr_show_exits_3_with_each_open_pr_of_the_branch() {
    let env = TestEnv::new();
    lookup_gives(&env, &[5, 6]);

    let run = kamaji(&env, &["pr", "show", "ABC-1/foo"]);

    assert_eq!(run.code, 3);
    assert!(run.err.contains("!5: T5") && run.err.contains("!6: T6"), "{}", run.err);
}

#[test]
fn pr_show_has_an_exit_code_for_each_kind_of_error() {
    let mut env = TestEnv::new();
    let bad_url = kamaji(&env, &["pr", "show", "https://gitlab.example.com/group/sub/app"]);
    env.set_env("MOCK_FAIL", "projects/*/merge_requests/5");
    env.set_env("MOCK_FAIL_MSG", "glab: 403 Forbidden (HTTP 403)");
    let forbidden = kamaji(&env, &["pr", "show", "5"]);
    env.set_env("MOCK_FAIL_MSG", "dial tcp: no such host");
    let network = kamaji(&env, &["pr", "show", "5"]);

    assert_eq!(bad_url.code, 1, "{}", bad_url.err);
    assert_eq!(forbidden.code, 4, "{}", forbidden.err);
    assert!(forbidden.err.contains("Merge Request"), "{}", forbidden.err);
    assert_eq!(network.code, 5, "{}", network.err);
}

/// The repo `app` with a bare origin, and a clone `other` that pushes to it. `ABC-1/foo` is on both,
/// and `app` is on `main`.
fn fetch_env() -> (TestEnv, PathBuf) {
    let env = TestEnv::new();
    env.git(&env.dir, &["init", "-q", "--bare", "origin.git"]);
    let origin = env.dir.join("origin.git").display().to_string();
    env.git(&env.repo, &["remote", "set-url", "origin", &origin]);
    env.commit(&env.repo, "one");
    env.git(&env.repo, &["branch", "ABC-1/foo"]);
    env.git(&env.repo, &["push", "-q", "origin", "main", "ABC-1/foo"]);
    env.git(&env.dir, &["clone", "-q", "-b", "ABC-1/foo", &origin, "other"]);
    let other = env.dir.join("other");
    (env, other)
}

fn push_commit(env: &TestEnv, other: &Path) -> String {
    env.commit(other, "remote");
    env.git(other, &["push", "-q", "origin", "HEAD"]);
    env.git(other, &["rev-parse", "HEAD"])
}

fn head_of(env: &TestEnv, branch: &str) -> String {
    env.git(&env.repo, &["rev-parse", &format!("refs/heads/{branch}")])
}

#[test]
fn pr_fetch_moves_the_local_branch_to_the_remote_tip() {
    let (env, other) = fetch_env();
    let tip = push_commit(&env, &other);

    let run = kamaji(&env, &["pr", "fetch", "ABC-1/foo"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(
        serde_json::from_str::<Value>(&run.out).unwrap(),
        json!({"remote": "origin", "source_branch": "ABC-1/foo"})
    );
    assert_eq!(head_of(&env, "ABC-1/foo"), tip);
    assert_eq!(env.git(&env.repo, &["branch", "--show-current"]), "main");
}

#[test]
fn pr_fetch_creates_a_missing_branch_with_its_upstream() {
    let (env, _) = fetch_env();
    env.git(&env.repo, &["branch", "-q", "-D", "ABC-1/foo"]);

    let run = kamaji(&env, &["pr", "fetch", "ABC-1/foo"]);

    assert_eq!(run.code, 0, "{}", run.err);
    let upstream = env.git(&env.repo, &["rev-parse", "--abbrev-ref", "ABC-1/foo@{upstream}"]);
    assert_eq!(upstream, "origin/ABC-1/foo");
}

#[test]
fn pr_fetch_moves_the_files_of_the_worktree_that_has_the_branch() {
    let (env, other) = fetch_env();
    let linked = env.dir.join("linked");
    env.git(&env.repo, &["worktree", "add", "-q", "../linked", "ABC-1/foo"]);
    std::fs::write(other.join("new.txt"), "new\n").unwrap();
    env.git(&other, &["add", "new.txt"]);
    let tip = push_commit(&env, &other);

    let run = kamaji(&env, &["pr", "fetch", "ABC-1/foo"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(env.git(&linked, &["rev-parse", "HEAD"]), tip);
    assert!(linked.join("new.txt").exists());
}

#[test]
fn pr_fetch_changes_nothing_when_the_branch_is_at_the_remote_tip() {
    let (env, other) = fetch_env();
    let linked = env.dir.join("linked");
    env.git(&env.repo, &["worktree", "add", "-q", "../linked", "ABC-1/foo"]);
    let tip = push_commit(&env, &other);
    env.git(&linked, &["pull", "-q", "--ff-only", "origin", "ABC-1/foo"]);
    // git refuses to move a branch whose worktree folder is gone.
    std::fs::remove_dir_all(&linked).unwrap();

    let run = kamaji(&env, &["pr", "fetch", "ABC-1/foo"]);

    assert_eq!((run.code, run.err.as_str()), (0, ""));
    assert_eq!(head_of(&env, "ABC-1/foo"), tip);
}

#[test]
fn pr_fetch_keeps_local_commits_on_top_of_the_remote_tip() {
    let (env, _) = fetch_env();
    env.git(&env.repo, &["switch", "-q", "ABC-1/foo"]);
    env.commit(&env.repo, "local");
    let before = head_of(&env, "ABC-1/foo");

    let run = kamaji(&env, &["pr", "fetch", "ABC-1/foo"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(head_of(&env, "ABC-1/foo"), before);
}

#[test]
fn pr_fetch_fails_for_a_diverged_branch_and_does_not_move_it() {
    let (env, other) = fetch_env();
    env.git(&env.repo, &["switch", "-q", "ABC-1/foo"]);
    env.commit(&env.repo, "local");
    let before = head_of(&env, "ABC-1/foo");
    let tip = push_commit(&env, &other);

    let run = kamaji(&env, &["pr", "fetch", "ABC-1/foo"]);

    assert_eq!(
        (run.code, run.err.as_str()),
        (
            1,
            "kamaji: local ABC-1/foo and origin/ABC-1/foo diverged, reconcile them and re-run"
        )
    );
    assert_eq!(head_of(&env, "ABC-1/foo"), before);
    assert_eq!(env.git(&env.repo, &["rev-parse", "origin/ABC-1/foo"]), tip);
}

#[test]
fn pr_fetch_fails_for_a_branch_that_is_not_on_the_remote() {
    let (env, _) = fetch_env();

    let run = kamaji(&env, &["pr", "fetch", "ABC-9/none"]);

    assert_eq!(run.code, 1);
    assert!(run.err.contains("ABC-9/none"), "{}", run.err);
}

fn failed_job(id: u64, name: &str, reason: &str) -> Value {
    json!({
        "id": id, "name": name, "stage": "test", "status": "failed", "failure_reason": reason,
        "allow_failure": false, "web_url": format!("{JOBS}/{id}"), "started_at": "2026-01-01T00:00:00Z",
        "finished_at": "2026-01-01T00:01:00Z", "duration": 60.5,
    })
}

fn write_trace(env: &TestEnv, job: u64, text: &str) {
    std::fs::write(env.mock.join(format!("trace_{job}")), text).unwrap();
}

fn job_section<'a>(out: &'a str, job: &str) -> &'a str {
    let start = out.find(&format!("== job {job} ==")).unwrap_or(out.len());
    let section = &out[start..];
    let end = section[1.min(section.len())..].find("\n== job ").map(|index| index + 1);
    &section[..end.unwrap_or(section.len())]
}

#[test]
fn failed_logs_shows_the_other_jobs_when_one_has_no_trace() {
    let env = TestEnv::new();
    let jobs = [
        failed_job(1, "unit tests", "script_failure"),
        failed_job(2, "lint", "script_failure"),
        failed_job(3, "deploy", "runner_system_failure"),
        failed_job(4, "docs", "a_new_reason"),
    ];
    env.fixture("jobs_70", &Value::from(jobs.to_vec()).to_string());
    write_trace(
        &env,
        1,
        "\u{1b}[32;1m$ make test\u{1b}[0;m\nTests failed: 2\nerror: exit 1\n",
    );
    write_trace(&env, 4, "$ make docs\nall good\n");

    let run = kamaji(&env, &["ci", "failed-logs", "70"]);

    assert_eq!(run.code, 0, "{}", run.err);
    let list = run.out.split("\n\n== job ").next().unwrap();
    let verdicts: Vec<String> = serde_json::from_str::<Vec<Value>>(list)
        .unwrap()
        .iter()
        .map(|job| format!("{} {} {}", job["id"], job["verdict"], job["action"]).replace('"', ""))
        .collect();
    assert_eq!(
        verdicts,
        [
            "1 needs-analysis analyze",
            "2 needs-analysis analyze",
            "3 infra retry",
            "4 unknown analyze"
        ]
    );
    let tests = job_section(&run.out, "1 unit tests");
    assert!(tests.contains("2:Tests failed: 2\n3:error: exit 1"), "{tests}");
    assert!(tests.contains("1:$ make test"), "{tests}");
    assert!(job_section(&run.out, "2 lint").contains("(no trace: "), "{}", run.out);
    assert!(!run.out.contains("== job 3"), "{}", run.out);
    let docs = job_section(&run.out, "4 docs");
    assert!(docs.contains("all good") && docs.contains("(none)"), "{docs}");
}

#[test]
fn failed_logs_saves_the_full_trace_and_prints_its_end() {
    let env = TestEnv::new();
    env.fixture(
        "jobs_70",
        &Value::from(vec![failed_job(1, "t", "script_failure")]).to_string(),
    );
    let trace: String = (1..=300).map(|line| format!("line {line}\n")).collect();
    write_trace(&env, 1, &trace);

    let run = kamaji(&env, &["ci", "failed-logs", "70"]);

    let file = env.dir.join("gl-trace-1.log");
    assert!(
        run.out.contains(&format!("== trace: {} ==", file.display())),
        "{}",
        run.out
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), trace.trim_end());
    assert!(run.out.contains("\nline 101\n") && !run.out.contains("\nline 100\n"));
}

#[test]
fn failed_logs_retries_after_a_network_error() {
    let mut env = TestEnv::new();
    env.set_env("MOCK_FAIL", "projects/*/pipelines/70/jobs*");
    env.set_env("MOCK_FAIL_MSG", "glab: 502 Bad Gateway (HTTP 502)");
    env.set_env("MOCK_FAIL_TIMES", "1");

    let once = kamaji(&env, &["ci", "failed-logs", "70"]);
    env.set_env("MOCK_FAIL_TIMES", "9");
    let always = kamaji(&env, &["ci", "failed-logs", "70"]);

    assert_eq!((once.code, once.out.as_str()), (0, "[]"), "{}", once.err);
    assert_eq!(always.code, 5, "{}", always.err);
}

/// The new job 12 of a retry of job 11.
fn add_retried_job(env: &TestEnv, status: &str, reason: Option<&str>) {
    let job = |status: &str, reason: Option<&str>| json!({"id": 12, "name": "build", "status": status, "failure_reason": reason, "web_url": format!("{JOBS}/12")});
    env.fixture("retry_11", &job("pending", None).to_string());
    env.fixture("job_12", &job(status, reason).to_string());
}

fn retry_job(env: &TestEnv, flags: &[&str]) -> Run {
    kamaji(env, &[&["job", "retry", "11", "--interval", "1"], flags].concat())
}

#[test]
fn job_retry_prints_the_passed_job_with_no_failure_reason() {
    let env = TestEnv::new();
    add_retried_job(&env, "success", Some("script_failure"));

    let run = retry_job(&env, &[]);

    assert_eq!(run.code, 0, "{}", run.err);
    let expected = format!(
        r#"{{"job_id":11,"new_job_id":12,"name":"build","status":"passed","failure_reason":null,"url":"{JOBS}/12"}}"#
    );
    assert_eq!(run.out, expected);
    assert_eq!(
        env.calls(),
        "api projects/group%2Fsub%2Fapp/jobs/11/retry --method POST\napi projects/group%2Fsub%2Fapp/jobs/12\n"
    );
}

#[test]
fn job_retry_exits_0_for_each_end_of_the_job() {
    for (status, reason) in [
        ("failed", Some("runner_system_failure")),
        ("canceled", None),
        ("skipped", None),
    ] {
        let env = TestEnv::new();
        add_retried_job(&env, status, reason);

        let run = retry_job(&env, &[]);

        assert_eq!(run.code, 0, "{}", run.err);
        let shown: Value = serde_json::from_str(&run.out).unwrap();
        assert_eq!(
            (&shown["status"], &shown["failure_reason"]),
            (&json!(status), &json!(reason))
        );
    }
}

#[test]
fn job_retry_does_not_repeat_a_failed_retry_call() {
    for (message, code) in [
        ("glab: 403 Forbidden (HTTP 403)", 4),
        ("dial tcp: no such host", 5),
        ("glab: 404 Not Found (HTTP 404)", 1),
    ] {
        let mut env = TestEnv::new();
        add_retried_job(&env, "success", None);
        env.set_env("MOCK_FAIL", "projects/*/jobs/11/retry");
        env.set_env("MOCK_FAIL_MSG", message);

        let run = retry_job(&env, &[]);

        assert_eq!(run.code, code, "{}", run.err);
        assert!(run.err.starts_with("kamaji: retry of job 11: "), "{}", run.err);
        assert_eq!(env.calls().lines().count(), 1, "{}", env.calls());
    }
}

#[test]
fn job_retry_polls_again_after_network_errors() {
    let mut env = TestEnv::new();
    add_retried_job(&env, "success", None);
    env.set_env("MOCK_FAIL", "projects/*/jobs/12");
    env.set_env("MOCK_FAIL_MSG", "glab: 502 Bad Gateway (HTTP 502)");
    env.set_env("MOCK_FAIL_TIMES", "2");

    let run = retry_job(&env, &[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(run.out.contains(r#""status":"passed""#), "{}", run.out);
}

#[test]
fn job_retry_does_not_count_a_network_outage() {
    let mut env = TestEnv::new();
    add_retried_job(&env, "success", None);
    env.set_env("MOCK_FAIL", "projects/*/jobs/12");
    env.set_env("MOCK_FAIL_MSG", "dial tcp: no such host");
    env.set_env("MOCK_FAIL_TIMES", "1");
    // The network comes back after the first network test: the remote host and its SSH host.
    let nc = "#!/bin/sh\necho x >>\"$MOCK_DIR/nc\"\n[ \"$(wc -l <\"$MOCK_DIR/nc\")\" -gt 2 ]\n";
    executable(&env.dir.join("bin/nc"), nc);
    executable(&env.dir.join("bin/ssh"), "#!/bin/sh\necho \"hostname $2\"\n");

    let run = retry_job(&env, &["--timeout", "1"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(env.calls().lines().count(), 3, "{}", env.calls());
}

#[test]
fn job_retry_stops_at_another_error_of_a_status_call() {
    for (message, code) in [
        ("glab: 403 Forbidden (HTTP 403)", 4),
        ("glab: 404 Not Found (HTTP 404)", 1),
    ] {
        let mut env = TestEnv::new();
        add_retried_job(&env, "success", None);
        env.set_env("MOCK_FAIL", "projects/*/jobs/12");
        env.set_env("MOCK_FAIL_MSG", message);

        let run = retry_job(&env, &[]);

        assert_eq!(run.code, code, "{}", run.err);
        assert!(run.err.starts_with("kamaji: status of job 12: "), "{}", run.err);
    }
}

#[test]
fn job_retry_exits_6_with_the_id_and_the_last_status_after_the_timeout() {
    for (status, shown) in [
        ("running", "running"),
        ("canceling", "running"),
        ("manual", "pending"),
        ("a_new_status", "pending"),
    ] {
        let env = TestEnv::new();
        add_retried_job(&env, status, None);

        let run = retry_job(&env, &["--timeout", "1"]);

        let text = format!("kamaji: job 12 did not finish in 1 seconds, last status: {shown}");
        assert_eq!((run.code, run.err), (6, text));
    }
}

#[test]
fn job_retry_needs_a_supported_forge_and_its_cli() {
    let env = TestEnv::new();
    let no_cli = Run::of(
        env.command()
            .env("PATH", "/usr/bin:/bin")
            .args(["job", "retry", "11"])
            .output()
            .unwrap(),
    );
    env.git(
        &env.repo,
        &["remote", "set-url", "origin", "https://github.example.com/me/app.git"],
    );
    let no_forge = retry_job(&env, &[]);

    assert_eq!(
        (no_cli.code, no_cli.err.as_str()),
        (4, "kamaji: retry of job 11: glab not installed")
    );
    assert_eq!(no_forge.code, 1);
    assert!(no_forge.err.contains("(github.example.com)"), "{}", no_forge.err);
    assert_eq!(env.calls(), "");
}

#[test]
fn job_retry_uses_any_forge() {
    let mut env = TestEnv::new();
    let forge = env.dir.join("forge");
    std::fs::create_dir_all(&forge).unwrap();
    let job = |status: &str| json!({"id": 12, "name": "build", "status": status, "url": "https://f/12"});
    std::fs::write(forge.join("retry-11.json"), job("pending").to_string()).unwrap();
    let polls = format!("{}\n{}\n", job("running"), job("passed"));
    std::fs::write(forge.join("job-12.json"), polls).unwrap();
    env.set_env("KAMAJI_FAKE_FORGE", forge.to_str().unwrap());

    let run = retry_job(&env, &[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(run.out.contains(r#""status":"passed""#), "{}", run.out);
    assert_eq!(env.calls(), "");
}

#[test]
fn job_retry_prints_the_usage_for_wrong_arguments() {
    let env = TestEnv::new();

    for args in [
        &["job"][..],
        &["job", "retry"],
        &["job", "retry", "x"],
        &["job", "retry", "11", "12"],
        &["job", "retry", "11", "--interval"],
        &["job", "retry", "11", "--interval", "0"],
        &["job", "retry", "11", "--timeout", "1h"],
    ] {
        let run = kamaji(&env, args);

        assert_eq!(run.code, 1, "{args:?}");
        assert!(run.err.contains("usage: kamaji job retry <job id>"), "{}", run.err);
    }
    assert_eq!(env.calls(), "");
}

#[test]
fn a_wrong_command_prints_the_usage() {
    let env = TestEnv::new();

    let pr = kamaji(&env, &["pr", "show"]);
    let ci = kamaji(&env, &["ci", "failed-logs", "x"]);

    assert_eq!(pr.code, 1);
    assert!(pr.err.contains("pr show <URL | number | branch>"), "{}", pr.err);
    assert_eq!(ci.code, 1);
    assert!(ci.err.contains("ci failed-logs <id>"), "{}", ci.err);
}

#[test]
fn pr_role_comes_from_the_author_of_the_pr() {
    let env = TestEnv::new();
    env.write_config("[bots]\nauthors = [\"renovate\"]\n");
    add_pr(&env);
    lookup_gives(&env, &[5]);
    let role = |me: &str| {
        env.fixture("user", &json!({"id": 1, "username": me}).to_string());
        kamaji(&env, &["pr", "role", "ABC-1/foo"]).out
    };

    assert_eq!(role("Ann"), "mine");
    assert_eq!(role("me"), "theirs");
    let mut pr = support::read_json(&env.mock.join("pr_5.json"));
    pr["author"]["username"] = json!("My-Renovate-Bot");
    env.fixture("pr_5", &pr.to_string());
    assert_eq!(role("me"), "bot");
    lookup_gives(&env, &[]);
    assert_eq!(kamaji(&env, &["pr", "role", "ABC-1/foo"]).code, 2);
}

#[test]
fn pr_merged_finds_the_merged_mr_with_the_head() {
    let env = TestEnv::new();
    let head = "550e7f68bd952ea24c22991c9c2aa6cc82174e94";
    let mr =
        |iid: u64, state: &str, branch: &str| json!({"iid": iid, "state": state, "source_branch": branch, "sha": head});
    let mrs = json!([mr(3, "closed", "foo"), mr(4, "merged", "bar"), mr(5, "merged", "foo")]);
    env.fixture("commit_mrs", &mrs.to_string());

    let merged = kamaji(&env, &["pr", "merged", "foo", head]);
    let other = kamaji(&env, &["pr", "merged", "baz", head]);
    let short = kamaji(&env, &["pr", "merged", "foo", "550e7f68"]);

    assert_eq!((merged.code, merged.out.as_str()), (0, "5"), "{}", merged.err);
    assert_eq!((other.code, short.code), (2, 1));
    assert!(env.calls().contains(&format!("commits/{head}/merge_requests")));
}
