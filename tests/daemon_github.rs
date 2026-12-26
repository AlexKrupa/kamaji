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
