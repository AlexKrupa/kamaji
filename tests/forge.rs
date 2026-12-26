mod support;

use std::fmt;
use std::sync::OnceLock;

use serde_json::{Value, json};
use support::{
    Checks, PIPELINES, TestEnv, URL, counted, each, field, gql_calls, hub_mrs, hub_notes_gql, note_emoji, raw,
    read_json, todos, yes_no,
};

fn u(text: &str) -> String {
    text.replace("$url", URL).replace("$pipelines", PIPELINES)
}

fn pr(iid: u64, title: &str, state: &str, updated_at: &str, author: &str, branch: &str) -> Value {
    json!({"iid": iid, "title": title, "state": state, "updated_at": updated_at, "source_branch": branch,
        "web_url": format!("{URL}/{iid}"), "author": {"username": author}})
}

fn gql(env: &TestEnv, iid: u64, change: impl FnOnce(&mut Value)) {
    let mut pr = json!({"iid": iid.to_string(), "title": "Add foo", "webUrl": format!("{URL}/{iid}"),
        "sourceBranch": "ABC-1/foo", "state": "opened", "draft": false, "author": {"username": "me"},
        "mergeUser": null, "headPipeline": null, "approvedBy": {"nodes": []},
        "detailedMergeStatus": "NOT_APPROVED", "conflicts": false, "mergeable": false,
        "updatedAt": "2026-12-01T10:00:00Z", "userNotesCount": 0});
    change(&mut pr);
    env.fixture(&format!("gql_{iid}"), &pr.to_string());
}

fn opened(env: &TestEnv, prs: &[Value]) {
    let nodes: Vec<Value> = prs
        .iter()
        .map(|pr| {
            json!({"iid": pr["iid"].to_string(), "title": pr["title"], "state": pr["state"],
                "updatedAt": pr["updated_at"], "sourceBranch": pr["source_branch"], "webUrl": pr["web_url"],
                "author": pr["author"], "labels": {"nodes": []}, "mergedAt": null, "closedAt": null})
        })
        .collect();
    env.fixture("gql_opened", &Value::from(nodes).to_string());
}

fn plain(_: &mut Value) {}

fn pipeline(id: u64, status: &str) -> impl FnOnce(&mut Value) {
    move |pr| pr["headPipeline"] = json!({"id": format!("gid://gitlab/Ci::Pipeline/{id}"), "status": status})
}

fn discussions(env: &TestEnv, iid: u64, threads: &[Value]) {
    env.fixture(
        &format!("discussions_{iid}"),
        &Value::from(threads.to_vec()).to_string(),
    );
}

fn pos() -> Value {
    json!({"new_path": "app/Foo.kt", "new_line": 42, "old_path": "app/Foo.kt", "old_line": null})
}

fn note(id: u64, author: &str, body: &str, position: Option<Value>) -> Value {
    json!({"id": id, "body": body, "system": false, "author": {"username": author},
        "position": position.unwrap_or(Value::Null), "resolvable": true, "resolved": false, "resolved_by": null})
}

fn thread(resolver: &str, notes: Vec<Value>) -> Value {
    let id = format!("d{}", notes[0]["id"]);
    let notes: Vec<Value> = notes
        .into_iter()
        .map(|mut note| {
            note["resolved"] = json!(!resolver.is_empty());
            note["resolved_by"] = if resolver.is_empty() {
                Value::Null
            } else {
                json!({"username": resolver})
            };
            note
        })
        .collect();
    json!({"id": id, "individual_note": false, "notes": notes})
}

fn system_note(id: u64, author: &str, body: &str) -> Value {
    json!({"id": format!("s{id}"), "individual_note": true, "notes": [{"id": id, "body": body, "system": true,
        "author": {"username": author}, "resolvable": false, "resolved": false, "resolved_by": null}]})
}

fn refs(env: &TestEnv, base: &str, head: &str) {
    env.fixture(
        "pr_5",
        &json!({"diff_refs": {"base_sha": base, "head_sha": head}}).to_string(),
    );
}

fn todo_9(id: u64, action: &str) -> Value {
    json!({"id": id, "action_name": action, "author": {"username": "anna"},
        "target": {"iid": 9, "title": "Fix bar", "source_branch": "ABC-2/bar", "author": {"username": "bob"}},
        "target_url": format!("{URL}/9")})
}

fn hub_note(id: u64, author: &str, resolved: bool) -> Value {
    json!({"id": id, "system": false, "body": "Why?", "author": {"username": author}, "resolvable": true,
        "resolved": resolved})
}

fn failed_pipeline(id: u64, status: &str) -> String {
    let created_at = format!(
        "1970-01-{:02}T{:02}:{:02}:{:02}Z",
        id / 86400 + 1,
        id / 3600 % 24,
        id / 60 % 60,
        id % 60
    );
    json!([{"id": id, "status": status, "created_at": created_at, "web_url": format!("{PIPELINES}/{id}")}]).to_string()
}

/// The fields are in the order of the forge output.
struct Line(Vec<(&'static str, Value)>);

impl Line {
    fn sev(kind: &str, number: u64, actor: &str, detail: &str) -> Line {
        Line(vec![
            ("kind", json!(kind)),
            ("number", json!(number)),
            ("title", json!("Add foo")),
            ("url", json!(format!("{URL}/{number}"))),
            ("actor", json!(actor)),
            ("detail", json!(detail)),
            ("branch", json!("ABC-1/foo")),
        ])
    }

    fn note(self, id: u64) -> Line {
        self.set("url", json!(format!("{URL}/5#note_{id}")))
    }

    fn at(self, path: &str, line: u64) -> Line {
        self.add("path", json!(path)).add("line", json!(line))
    }

    fn item(self, item: &str) -> Line {
        self.add("item", json!(item))
    }

    fn body(self, body: &str) -> Line {
        self.add("body", json!(body))
    }

    fn you_commented(self, you_commented: bool) -> Line {
        self.add("you_commented", json!(you_commented))
    }

    fn add(mut self, key: &'static str, value: Value) -> Line {
        self.0.push((key, value));
        self
    }

    fn set(mut self, key: &'static str, value: Value) -> Line {
        self.0
            .iter_mut()
            .find(|(field, _)| *field == key)
            .expect("a field of the line")
            .1 = value;
        self
    }
}

impl fmt::Display for Line {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let fields: Vec<String> = self
            .0
            .iter()
            .map(|(key, value)| format!("{}:{value}", json!(key)))
            .collect();
        write!(formatter, "{{{}}}", fields.join(","))
    }
}

fn lines(lines: &[Line]) -> String {
    lines.iter().map(Line::to_string).collect::<Vec<_>>().join("\n")
}

fn pushed(head: &str, old_base: &str, old_head: &str, new_base: &str) -> Line {
    Line::sev("pushed", 5, "", &format!("pushed {head}"))
        .add("old_base", json!(old_base))
        .add("old_head", json!(old_head))
        .add("new_base", json!(new_base))
        .add("new_head", json!(head))
}

const EMPTY_HUB: &str = r#"{"version": 6, "todos": []}"#;

fn author_key(env: &TestEnv) -> String {
    format!("app-{}", env.worktree_hash())
}

fn review_key(env: &TestEnv) -> String {
    format!("app-{}-review-5", env.worktree_hash())
}

fn hub_basics() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut env = TestEnv::new();
        let mut c = Checks::default();
        let state = env.forge_state("app");

        let run = env.run(&[]);
        c.check("first check: exit 0", 0, run.code);
        c.check("first check: no events", "", run.out);
        c.check("first check: state saved", "[]", field(&state, "todos"));

        todos(&env, &[json!({"id": 11, "action_name": "review_requested", "author": {"username": "anna"},
            "target": {"iid": 5, "title": "Add foo", "source_branch": "ABC-1/foo"},
            "target_url": format!("{URL}/5")})]);
        c.check("new to-do item",
            u(r#"{"kind":"todo","number":5,"title":"Add foo","url":"$url/5","actor":"anna","detail":"review_requested","branch":"ABC-1/foo","item":"todo:11","draft":false}"#),
            env.run(&[]).out);
        c.check("same to-do item: release event",
            u(r#"{"kind":"todo","number":5,"title":"Add foo","url":"$url/5","actor":"anna","detail":"review_requested","branch":"ABC-1/foo","item":"todo:11","draft":false,"waited":true}"#),
            env.run(&[]).out);
        c.check("released to-do item: no events", "", env.run(&[]).out);
        todos(&env, &[json!({"id": 12, "action_name": "assigned", "author": {"username": "me"},
            "target": {"iid": 6, "title": "Add baz", "source_branch": "ABC-3/baz", "author": {"username": "me"}},
            "target_url": format!("{URL}/6")})]);
        c.check("assigned to own PR: no events", "", env.run(&[]).out);

        env.set_env("MOCK_FAIL", "projects/7/pipelines*");
        env.set_env("MOCK_FAIL_MSG", "glab: 403 Forbidden (HTTP 403)");
        let run = env.run(&[]);
        c.check("HTTP 403: exit 5", 5, run.code);
        c.check("HTTP 403: message",
            "kamaji: HTTP 403 on projects/7/pipelines?ref=dev%2Fx&scope=finished&per_page=20. The token needs the Read permission for Pipeline (group or project boundary).",
            run.err);
        env.set_env("MOCK_FAIL_MSG", "dial tcp: i/o timeout");
        c.check("network error: exit 4", 4, env.run(&[]).code);
        env.set_env("MOCK_FAIL_MSG", "glab: 500 Internal Server Error (HTTP 500)");
        c.check("HTTP 500: exit 4", 4, env.run(&[]).code);
        env.set_env("MOCK_FAIL_MSG", "something odd");
        c.check("other error: exit 1", 1, env.run(&[]).code);
        env.set_env("MOCK_FAIL_MSG", "HTTP 404 Not Found");
        c.check("other error: message",
            "kamaji: projects/7/pipelines?ref=dev%2Fx&scope=finished&per_page=20: HTTP 404 Not Found",
            env.run(&[]).err);
        env.remove_env("MOCK_FAIL");
        env.remove_env("MOCK_FAIL_MSG");

        env.set_env("MOCK_NOAUTH", "No token found");
        let run = env.run(&[]);
        c.check("failed auth check: exit 1", 1, run.code);
        c.check("failed auth check: message", "kamaji: glab auth status: No token found", run.err);
        env.set_env("MOCK_NOAUTH", "dial tcp: i/o timeout");
        c.check("failed auth check with network text: exit 4", 4, env.run(&[]).code);
        env.remove_env("MOCK_NOAUTH");

        let app2 = env.dir.join("app2");
        env.git_repo(&app2, "git@gitlab.example.com:group/sub/app.git");
        let run = env.run_in(&app2, &[]);
        c.check("scp-style SSH remote: same project", "0 ", format!("{} {}{}", run.code, run.out, run.err));
        c
    })
}

fn hub_notes() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        env.write_forge_state("app", EMPTY_HUB);
        env.fixture("events", &json!([
            {"project_id": 7, "note": {"noteable_type": "MergeRequest", "noteable_iid": 9}},
            {"project_id": 8, "note": {"noteable_type": "MergeRequest", "noteable_iid": 4}},
            {"project_id": 7, "note": {"noteable_type": "Issue", "noteable_iid": 3}}]).to_string());
        let merged = |updated_at: &str, notes: u64| {
            counted(pr(9, "Fix bar", "merged", updated_at, "bob", "ABC-2/bar"), notes, 0)
        };
        hub_mrs(&env, &[merged("t1", 1)], &[]);
        hub_notes_gql(&env, &[(9, vec![json!({"id": 100, "system": false, "body": "old", "author": {"username": "bob"}})])]);
        c.check("state with no prs: no events for old notes", "", env.run(&[]).out);
        let mr_calls = gql_calls(&env, "HubMrs");
        c.check("commented PRs: only PRs of this project", "1 true",
            format!("{} {}", mr_calls.len(), mr_calls[0].contains(r#"iids=["9"]"#)));

        hub_mrs(&env, &[merged("t2", 3)], &[]);
        hub_notes_gql(&env, &[(9, vec![
            json!({"id": 102, "system": true, "body": "added 1 commit", "author": {"username": "anna"}}),
            json!({"id": 101, "system": false, "body": "Please\nrename this", "author": {"username": "anna"}}),
            json!({"id": 100, "system": false, "body": "old", "author": {"username": "bob"}})])]);
        c.check("new note from a different user",
            u(r#"{"kind":"note","number":9,"title":"Fix bar","url":"$url/9#note_101","actor":"anna","detail":"Please rename this","branch":"ABC-2/bar","item":"note:101","body":"Please\nrename this"}"#),
            env.run(&[]).out);

        hub_mrs(&env, &[merged("t3", 4)], &[]);
        hub_notes_gql(&env, &[(9, vec![json!({"id": 104, "system": false, "body": "x".repeat(300),
            "author": {"username": "anna"}})])]);
        let out = env.run(&[]).out;
        c.check("long note: one line", 1, out.lines().count());
        c.check("long note: detail has 100 characters", 100,
            serde_json::from_str::<Value>(&out).unwrap()["detail"].as_str().unwrap().chars().count());

        env.clear_calls();
        env.run(&[]);
        c.check("same counts: no notes call", 0, gql_calls(&env, "HubNotes").len());

        env.fixture("events", &json!([
            {"project_id": 7, "note": {"noteable_type": "MergeRequest", "noteable_iid": 9}},
            {"project_id": 7, "note": {"noteable_type": "MergeRequest", "noteable_iid": 5}}]).to_string());
        hub_mrs(&env, &[merged("t3", 4), pr(5, "Add foo", "opened", "t1", "me", "ABC-1/foo")], &[]);
        env.run(&[]);
        hub_mrs(&env, &[merged("t3", 4), counted(pr(5, "Add foo", "opened", "t2", "me", "ABC-1/foo"), 1, 0)], &[]);
        hub_notes_gql(&env, &[(5, vec![json!({"id": 105, "system": false, "body": "Why?", "author": {"username": "anna"}})])]);
        let run = env.run(&[]);
        c.check("note on an own PR: no events", "", run.out);

        todos(&env, &[json!({"id": 13, "action_name": "mentioned", "author": {"username": "anna"},
            "target": {"iid": 5, "title": "Add foo", "source_branch": "ABC-1/foo", "author": {"username": "me"}},
            "target_url": format!("{URL}/5")})]);
        c.check("to-do item on an own PR: no events", "", env.run(&[]).out);
        c
    })
}

fn hub_event_pages() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        env.write_forge_state("app", EMPTY_HUB);
        let events: Vec<Value> = (1..=100)
            .map(|iid| json!({"project_id": 7, "note": {"noteable_type": "MergeRequest", "noteable_iid": iid}}))
            .collect();
        env.fixture("events", &Value::from(events).to_string());
        env.fixture(
            "events_p1",
            r#"[{"project_id": 7, "note": {"noteable_type": "MergeRequest", "noteable_iid": 101}}]"#,
        );
        let items: Vec<Value> = (1..=101)
            .map(|iid| pr(iid, "Fix bar", "opened", "t1", "bob", "ABC-2/bar"))
            .collect();
        hub_mrs(&env, &items, &[]);
        env.clear_calls();
        env.run(&[]);
        let mut calls = gql_calls(&env, "HubMrs");
        calls.sort_by_key(|call| call.contains(r#"iids=["101"]"#));
        c.check(
            "commented PRs: all event pages, one query for each 100 PRs",
            "2 true 101",
            format!(
                "{} {} {}",
                calls.len(),
                calls.last().is_some_and(|call| call.contains(r#"iids=["101"]"#)),
                read_json(&env.forge_state("app"))["prs"]
                    .as_object()
                    .map_or(0, |prs| prs.len())
            ),
        );
        c
    })
}

fn hub_reactions() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        env.write_forge_state("app", EMPTY_HUB);
        env.fixture("events", r#"[{"project_id": 7, "note": {"id": 200, "noteable_type": "MergeRequest", "noteable_iid": 9}}]"#);
        hub_mrs(&env, &[pr(9, "Fix bar", "opened", "t1", "bob", "ABC-2/bar")], &[]);
        note_emoji(&env, &[(201, vec![json!({"name": "eyes", "user": {"username": "anna"}})])]);
        env.run(&[]);
        note_emoji(&env, &[
            (200, vec![json!({"name": "tada", "user": {"username": "anna"}}),
                json!({"name": "eyes", "user": {"username": "me"}})]),
            (201, vec![json!({"name": "eyes", "user": {"username": "anna"}})])]);
        env.clear_calls();
        let out = env.run(&[]).out;
        c.check("hub: reactions from GraphQL", "0 1", format!("{} {}",
            env.calls().lines().filter(|line| line.contains("award_emoji")).count(),
            gql_calls(&env, "HubEmoji").len()));
        c.check("hub: reaction on an own comment, not own reactions or reactions on other comments",
            u(r#"{"kind":"reaction","number":9,"title":"Fix bar","url":"$url/9#note_200","actor":"anna","detail":":tada: on your comment","branch":"ABC-2/bar"}"#),
            out);
        c.check("hub: same reaction: no events", "", env.run(&[]).out);
        c
    })
}

fn trunk_pipeline() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        let state = env.forge_state("app");
        env.write_forge_state("app", EMPTY_HUB);
        env.fixture("pipelines", &failed_pipeline(70, "failed"));
        env.clear_calls();
        let out = env.run(&[]).out;
        c.check("trunk pipeline: ref and scope", "api projects/7/pipelines?ref=dev%2Fx&scope=finished&per_page=20",
            env.calls_with("api projects/7/pipelines"));
        c.check("state with no trunk pipeline: no events", "", out);
        env.fixture("pipelines", &failed_pipeline(71, "failed"));
        c.check("trunk pipeline failed",
            u(r#"{"kind":"trunk-failed","number":null,"title":null,"url":"$pipelines/71","actor":"","detail":"pipeline 71 failed","branch":"dev/x","ci":"71","previous":"failed","item":"trunk-failed:dev/x","jobs":[],"failed":[]}"#),
            env.run(&[]).out);
        c.check("same trunk pipeline: no events", "", env.run(&[]).out);
        env.fixture("pipelines", &failed_pipeline(72, "success"));
        c.check("trunk pipeline passed: no events", "", env.run(&[]).out);
        env.fixture("pipelines", &failed_pipeline(69, "failed"));
        c.check("older pipeline during a retry: no events", "", env.run(&[]).out);
        c.check("older pipeline during a retry: state keeps 72", r#"{"id":"72","status":"passed","time_ms":72000}"#,
            field(&state, "trunk_ci"));
        env.fixture("pipelines", &failed_pipeline(72, "failed"));
        c.check("retried pipeline failed again: no events", "", env.run(&[]).out);
        env.fixture("pipelines", &failed_pipeline(73, "failed"));
        c.check("failure after a failure: previous failed", "failed", each(&env.run(&[]).out, "previous"));
        env.fixture("pipelines", &failed_pipeline(74, "success"));
        env.run(&[]);
        env.fixture("pipelines", &failed_pipeline(75, "failed"));
        c.check("failure after a pass: previous passed", "passed", each(&env.run(&[]).out, "previous"));
        env.write_forge_state("app", r#"{"version": 6, "todos": [], "prs": {}, "trunk_ci": null, "trunk_seen": {}}"#);
        c.check("saved null pipeline: event with previous null", "null", each(&env.run(&[]).out, "previous"));
        env.fixture("pipelines", &failed_pipeline(88123, "failed"));
        env.fixture("jobs_88123", r#"[{"id": 501, "name": "unit-tests", "failure_reason": "script_failure"}]"#);
        let out = env.run(&[]).out;
        c.check("trunk-failed: jobs", r#"["unit-tests"]"#, each(&out, "jobs"));
        c.check(
            "trunk-failed: failed jobs with id, class, and reason",
            r#"[{"failure_class":"script","failure_reason":"script_failure","id":501,"name":"unit-tests"}]"#,
            each(&out, "failed"),
        );
        c
    })
}

fn opened_prs() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        env.write_forge_state("app", EMPTY_HUB);
        let foo_bump = pr(20, "Update dependency foo to v2", "opened", "t1", "renovate-bot", "renovate/foo-2.x");
        opened(&env, std::slice::from_ref(&foo_bump));
        env.clear_calls();
        let out = env.run(&[]).out;
        c.check("open PRs: one summary call, no REST list", "1 0", format!("{} {}",
            env.calls_with("api graphql -f query=query Summary(").lines().count(),
            env.calls_with("api projects/7/merge_requests?state=opened").lines().count()));
        c.check("state with no open PRs: no events for open PRs", "", out);
        opened(&env, &[pr(22, "Add qux", "opened", "t1", "me", "ABC-4/qux"),
            pr(21, "Update dependency bar to v3", "opened", "t1", "renovate-bot", "renovate/bar-3.x"), foo_bump]);
        c.check("new PR of a different user, not own PRs",
            u(r#"{"kind":"opened","number":21,"title":"Update dependency bar to v3","url":"$url/21","actor":"renovate-bot","detail":"opened","branch":"renovate/bar-3.x","author":"renovate-bot"}"#),
            env.run(&[]).out);
        c.check("same open PRs: no events", "", env.run(&[]).out);
        c
    })
}

fn skip_pr() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        env.write_forge_state("app", EMPTY_HUB);
        hub_mrs(&env, &[pr(9, "Fix bar", "opened", "t1", "bob", "ABC-2/bar")], &[]);
        env.fixture("events", r#"[{"project_id": 7, "note": {"noteable_type": "MergeRequest", "noteable_iid": 9}}]"#);
        env.run(&[]);
        todos(&env, &[todo_9(21, "mentioned"), todo_9(22, "review_requested")]);
        hub_mrs(&env, &[counted(pr(9, "Fix bar", "opened", "t2", "bob", "ABC-2/bar"), 1, 0)], &[]);
        hub_notes_gql(&env, &[(9, vec![json!({"id": 301, "system": false, "body": "Odd", "author": {"username": "anna"}})])]);
        c.check("--skip-pr: only the review request and opened",
            u(r#"{"kind":"todo","number":9,"title":"Fix bar","url":"$url/9","actor":"anna","detail":"review_requested","branch":"ABC-2/bar","item":"todo:22","author":"bob","draft":false}"#),
            env.run(&["--skip-pr", "9"]).out);
        c
    })
}

fn author_basics() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut env = TestEnv::new();
        let mut c = Checks::default();
        let sstate = env.forge_state(&author_key(&env));
        let detail_calls = |env: &TestEnv| {
            let call = "api projects/group%2Fsub%2Fapp/merge_requests/5";
            env.calls().lines().filter(|line| *line == call).count()
        };

        gql(&env, 5, plain);
        env.clear_calls();
        let run = env.run(&["--pr", "5"]);
        c.check("author: first check: exit 0", 0, run.code);
        c.check("author: first check: no events", "", run.out);
        c.check("author: own state file", "yes", yes_no(&sstate));
        let cache = env.dir.join("cache");
        std::fs::create_dir_all(&cache).unwrap();
        env.clear_calls();
        env.set_env("KAMAJI_PR_CACHE", cache.to_str().unwrap());
        env.run(&["--pr", "5"]);
        env.run(&["--reset", "--pr", "5"]);
        c.check("PR cache: second fetch reads the cache", 1, detail_calls(&env));
        c.check("PR cache: one auth check", 1, env.calls_with("auth ").lines().count());
        c.check(
            "PR cache: file written",
            "yes",
            yes_no(&cache.join("group%2Fsub%2Fapp-5.json")),
        );
        let other = env.dir.join("cache-other");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(
            other.join("5.json"),
            r#"{"note": "PR 5 of a different project with the same repo directory name"}"#,
        )
        .unwrap();
        env.clear_calls();
        env.set_env("KAMAJI_PR_CACHE", other.to_str().unwrap());
        env.run(&["--reset", "--pr", "5"]);
        c.check(
            "PR cache: the PR of a different project is not read",
            1,
            detail_calls(&env),
        );
        env.remove_env("KAMAJI_PR_CACHE");

        gql(&env, 5, pipeline(50, "FAILED"));
        c.check(
            "author: pipeline failed",
            Line::sev("pipeline", 5, "", "pipeline 50 failed")
                .add("ci", json!("50"))
                .item("pipeline:5")
                .add("jobs", json!([]))
                .add("failed", json!([])),
            env.run(&["--pr", "5"]).out,
        );
        c.check("author: same pipeline: no events", "", env.run(&["--pr", "5"]).out);
        gql(&env, 5, pipeline(51, "RUNNING"));
        c.check("author: running pipeline: no events", "", env.run(&["--pr", "5"]).out);
        gql(&env, 5, pipeline(51, "SUCCESS"));
        c.check(
            "author: pipeline passed, number with !",
            Line::sev("pipeline", 5, "", "pipeline 51 passed").add("ci", json!("51")),
            env.run(&["--pr", "!5"]).out,
        );
        gql(&env, 5, pipeline(4567, "FAILED"));
        env.fixture(
            "jobs_4567",
            r#"[{"id": 3, "name": "unit-tests"}, {"id": 1, "name": "ktlint"}, {"id": 2, "name": "ktlint"}]"#,
        );
        c.check(
            "pipeline failed: jobs",
            r#"["ktlint","unit-tests"]"#,
            each(&env.run(&["--pr", "5"]).out, "jobs"),
        );
        gql(&env, 5, pipeline(4568, "SUCCESS"));
        c.check(
            "pipeline passed: no jobs",
            "null",
            each(&env.run(&["--pr", "5"]).out, "jobs"),
        );

        gql(&env, 5, |pr| pr["approvedBy"]["nodes"] = json!([{"username": "anna"}]));
        c.check(
            "author: approved",
            Line::sev("approved", 5, "anna", "approved"),
            env.run(&["--pr", "5"]).out,
        );
        gql(&env, 5, plain);
        c.check(
            "author: unapproved",
            Line::sev("unapproved", 5, "anna", "approval removed"),
            env.run(&["--pr", "5"]).out,
        );
        gql(&env, 5, |pr| pr["approvedBy"]["nodes"] = json!([{"username": "me"}]));
        c.check("author: own approval: no events", "", env.run(&["--pr", "5"]).out);
        gql(&env, 5, plain);
        c.check(
            "author: own approval removed: no events",
            "",
            env.run(&["--pr", "5"]).out,
        );

        gql(&env, 5, |pr| {
            pr["conflicts"] = json!(true);
            pr["detailedMergeStatus"] = json!("CONFLICT");
        });
        c.check(
            "author: conflict",
            Line::sev("conflict", 5, "", "merge conflict").item("conflict:5"),
            env.run(&["--pr", "5"]).out,
        );
        gql(&env, 5, |pr| pr["detailedMergeStatus"] = json!("CHECKING"));
        c.check("author: transient status: no events", "", env.run(&["--pr", "5"]).out);
        c.check(
            "author: transient status: old conflict value stays",
            "true",
            raw(&read_json(&sstate)["prs"]["5"]["conflicts"]),
        );
        gql(&env, 5, |pr| {
            pr["detailedMergeStatus"] = json!("MERGEABLE");
            pr["mergeable"] = json!(true);
        });
        discussions(
            &env,
            5,
            &[
                thread("", vec![note(99, "anna", "Nit", None)]),
                thread("", vec![note(98, "anna", "Another nit", None)]),
            ],
        );
        let out = env.run(&["--pr", "5"]).out;
        c.check(
            "author: mergeable with open threads",
            Line::sev("mergeable", 5, "", "2 open threads"),
            out.lines()
                .filter(|line| line.contains(r#""mergeable""#))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        gql(&env, 5, plain);
        env.run(&["--pr", "5"]);
        gql(&env, 5, |pr| {
            pr["detailedMergeStatus"] = json!("MERGEABLE");
            pr["mergeable"] = json!(true);
        });
        discussions(&env, 5, &[thread("", vec![note(99, "anna", "Nit", None)])]);
        let out = env.run(&["--pr", "5"]).out;
        c.check(
            "author: mergeable with one open thread",
            Line::sev("mergeable", 5, "", "1 open thread"),
            out.lines()
                .filter(|line| line.contains(r#""mergeable""#))
                .collect::<Vec<_>>()
                .join("\n"),
        );
        c
    })
}

fn author_comments() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        let why = || note(101, "anna", "Why\nnot X?", Some(pos()));
        gql(&env, 5, plain);
        discussions(&env, 5, &[thread("", vec![note(100, "anna", "old", None)])]);
        c.check(
            "author: old comments of a new PR: no events",
            "",
            env.run(&["--pr", "5"]).out,
        );
        discussions(&env, 5, &[thread("", vec![note(100, "anna", "old", None), why()])]);
        c.check(
            "author: new comment and its thread",
            lines(&[
                Line::sev("comment", 5, "anna", "Why not X?")
                    .note(101)
                    .at("app/Foo.kt", 42)
                    .item("thread:d100")
                    .body("Why\nnot X?"),
                Line::sev("unaddressed", 5, "anna", "Why not X?")
                    .note(101)
                    .item("thread:d100")
                    .you_commented(false),
            ]),
            env.run(&["--pr", "5"]).out,
        );
        discussions(
            &env,
            5,
            &[thread(
                "",
                vec![
                    note(100, "anna", "old", None),
                    why(),
                    note(102, "me", "Because Y.", None),
                ],
            )],
        );
        c.check(
            "author: own reply",
            Line::sev("own-comment", 5, "me", "Because Y.")
                .note(102)
                .body("Because Y."),
            env.run(&["--pr", "5"]).out,
        );
        discussions(
            &env,
            5,
            &[
                thread("bob", vec![note(103, "bob", "Done?", Some(pos()))]),
                thread("", vec![note(104, "bob", "Typo", Some(pos()))]),
                system_note(105, "anna", "added 1 commit"),
            ],
        );
        env.clear_calls();
        c.check(
            "author: resolved thread and system note: no unaddressed line for them",
            lines(&[
                Line::sev("comment", 5, "bob", "Done?")
                    .note(103)
                    .at("app/Foo.kt", 42)
                    .body("Done?"),
                Line::sev("comment", 5, "bob", "Typo")
                    .note(104)
                    .at("app/Foo.kt", 42)
                    .item("thread:d104")
                    .body("Typo"),
                Line::sev("unaddressed", 5, "bob", "Typo")
                    .note(104)
                    .at("app/Foo.kt", 42)
                    .item("thread:d104")
                    .you_commented(false),
            ]),
            env.run(&["--pr", "5"]).out,
        );
        let reacted: std::collections::BTreeSet<String> = env
            .calls()
            .split("notes/")
            .skip(1)
            .filter_map(|rest| rest.split_once("/award_emoji").map(|(id, _)| id.to_string()))
            .filter(|id| !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()))
            .collect();
        c.check(
            "author: one reaction call for each comment, none for a system note",
            "103 104",
            reacted.into_iter().collect::<Vec<_>>().join(" "),
        );
        c
    })
}

fn author_reactions() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        gql(&env, 5, plain);
        discussions(&env, 5, &[thread("", vec![note(110, "me", "See this", Some(pos()))])]);
        env.run(&["--pr", "5"]);
        env.fixture(
            "award_pr_5",
            r#"[{"name": "thumbsup", "user": {"username": "bob"}},
            {"name": "eyes", "user": {"username": "me"}}]"#,
        );
        env.fixture("award_note_110", r#"[{"name": "tada", "user": {"username": "anna"}}]"#);
        c.check(
            "author: reactions on the PR and on an own comment, not own reactions",
            lines(&[
                Line::sev("reaction", 5, "bob", ":thumbsup: on the PR"),
                Line::sev("reaction", 5, "anna", ":tada: on your comment")
                    .note(110)
                    .at("app/Foo.kt", 42),
            ]),
            env.run(&["--pr", "5"]).out,
        );
        c.check("author: same reactions: no events", "", env.run(&["--pr", "5"]).out);
        gql(&env, 5, |pr| {
            pr["state"] = json!("merged");
            pr["mergeUser"] = json!({"username": "anna"});
        });
        c.check(
            "author: merged",
            Line::sev("merged", 5, "anna", "merged"),
            env.run(&["--pr", "5"]).out,
        );
        c
    })
}

fn after_change(env: &TestEnv, change: impl FnOnce(&mut Value), threads: Option<&[Value]>) -> String {
    gql(env, 5, plain);
    env.run(&["--pr", "5"]);
    gql(env, 5, change);
    if let Some(threads) = threads {
        discussions(env, 5, threads);
    }
    env.run(&["--pr", "5"]).out
}

fn author_ends() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut c = Checks::default();
        let closed = |pr: &mut Value| pr["state"] = json!("closed");
        let merged_by = |user: &'static str| {
            move |pr: &mut Value| {
                pr["state"] = json!("merged");
                pr["mergeUser"] = json!({"username": user});
            }
        };
        c.check(
            "author: closed",
            Line::sev("closed", 5, "anna", "closed"),
            after_change(&TestEnv::new(), closed, Some(&[system_note(120, "anna", "closed")])),
        );
        c.check(
            "author: own close",
            Line::sev("closed", 5, "me", "closed").add("own", json!(true)),
            after_change(&TestEnv::new(), closed, Some(&[system_note(121, "me", "closed")])),
        );
        c.check(
            "author: own merge",
            Line::sev("merged", 5, "me", "merged").add("own", json!(true)),
            after_change(&TestEnv::new(), merged_by("me"), None),
        );
        c
    })
}

fn author_draft() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        let draft = system_note(122, "anna", "marked this merge request as **draft**");
        c.check(
            "author: marked as draft",
            Line::sev("draft", 5, "anna", "marked as draft"),
            after_change(&env, |pr| pr["draft"] = json!(true), Some(std::slice::from_ref(&draft))),
        );
        gql(&env, 5, plain);
        discussions(
            &env,
            5,
            &[draft, system_note(123, "me", "marked this merge request as **ready**")],
        );
        c.check("author: own ready: no events", "", env.run(&["--pr", "5"]).out);
        env.run(&["--pr", "5"]);
        gql(&env, 5, |pr| pr["draft"] = json!(true));
        discussions(&env, 5, &[]);
        c.check(
            "author: draft with no system note",
            Line::sev("draft", 5, "", "marked as draft"),
            env.run(&["--pr", "5"]).out,
        );
        c
    })
}

fn author_title() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        gql(&env, 5, plain);
        env.fixture("pr_5", r#"{"description": "Old text", "labels": ["wip", "app"]}"#);
        env.run(&["--pr", "5"]);
        gql(&env, 5, |pr| pr["title"] = json!("Add foo and bar"));
        env.fixture("pr_5", r#"{"description": "New text", "labels": ["app", "bug"]}"#);
        discussions(
            &env,
            5,
            &[
                system_note(130, "anna", "changed title from **Add foo** to **Add foo and bar**"),
                system_note(131, "anna", "changed the description"),
                system_note(132, "bob", "added ~7 label and removed ~8 label"),
            ],
        );
        let title = json!("Add foo and bar");
        c.check(
            "author: title, description, and labels changed",
            lines(&[
                Line::sev("title", 5, "anna", "Add foo and bar").set("title", title.clone()),
                Line::sev("description", 5, "anna", "description changed").set("title", title.clone()),
                Line::sev("labels", 5, "bob", "+bug, -wip").set("title", title),
            ]),
            env.run(&["--pr", "5"]).out,
        );
        gql(&env, 5, plain);
        env.fixture("pr_5", r#"{"description": "Own text", "labels": []}"#);
        discussions(
            &env,
            5,
            &[
                system_note(133, "me", "changed title from **Add foo and bar** to **Add foo**"),
                system_note(134, "me", "changed the description"),
                system_note(135, "me", "removed ~7 ~9 labels"),
            ],
        );
        c.check(
            "author: own title, description, and label changes: no events",
            "",
            env.run(&["--pr", "5"]).out,
        );
        c
    })
}

fn author_pages() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut c = Checks::default();

        let env = TestEnv::new();
        gql(&env, 5, plain);
        gql(&env, 6, plain);
        env.run(&["--pr", "5", "--pr", "6"]);
        gql(&env, 5, |pr| pr["approvedBy"]["nodes"] = json!([{"username": "anna"}]));
        gql(&env, 6, |pr| pr["approvedBy"]["nodes"] = json!([{"username": "bob"}]));
        c.check(
            "author: two PRs in the order of the options",
            lines(&[
                Line::sev("approved", 6, "bob", "approved"),
                Line::sev("approved", 5, "anna", "approved"),
            ]),
            env.run(&["--pr", "6", "--pr", "5"]).out,
        );

        let env = TestEnv::new();
        gql(&env, 5, plain);
        discussions(&env, 5, &[thread("", vec![note(120, "anna", "old", None)])]);
        env.run(&["--pr", "5"]);
        env.fixture(
            "discussions_5_p2",
            &json!([thread("", vec![note(121, "bob", "On page 2", None)])]).to_string(),
        );
        c.check(
            "author: comment on the second page of discussions",
            lines(&[
                Line::sev("comment", 5, "bob", "On page 2")
                    .note(121)
                    .item("thread:d121")
                    .body("On page 2"),
                Line::sev("unaddressed", 5, "anna", "old")
                    .note(120)
                    .item("thread:d120")
                    .you_commented(false),
                Line::sev("unaddressed", 5, "bob", "On page 2")
                    .note(121)
                    .item("thread:d121")
                    .you_commented(false),
            ]),
            env.run(&["--pr", "5"]).out,
        );
        c
    })
}

fn author_errors() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut env = TestEnv::new();
        let mut c = Checks::default();
        gql(&env, 5, plain);
        env.fixture("pr_5", r#"{"user_notes_count": 2}"#);
        discussions(&env, 5, &[system_note(125, "anna", "added 1 commit")]);
        let run = env.run(&["--pr", "5"]);
        c.check("author: comments that the token cannot read: exit 5", 5, run.code);
        c.check("author: comments that the token cannot read: message",
            "kamaji: PR !5 has 2 comment(s), but projects/group%2Fsub%2Fapp/merge_requests/5/discussions?per_page=100 gave none. The token needs the Read permission for Work Item (group or project boundary).",
            run.err);
        env.fixture("pr_5", "{}");
        env.set_env("MOCK_FAIL", "*/discussions*");
        env.set_env("MOCK_FAIL_MSG", "glab: 403 Forbidden (HTTP 403)");
        c.check("author: HTTP 403 on discussions: message",
            "kamaji: HTTP 403 on projects/group%2Fsub%2Fapp/merge_requests/5/discussions?per_page=100. The token needs the Read permission for Work Item (group or project boundary).",
            env.run(&["--pr", "5"]).err);
        env.remove_env("MOCK_FAIL");
        env.remove_env("MOCK_FAIL_MSG");

        let run = env.run(&["--pr", "7"]);
        c.check("author: unknown PR: exit 5", 5, run.code);
        c.check("author: unknown PR: message", "kamaji: graphql: !7 missing", run.err);
        env.fixture("gql_Summary", r#"{"errors": [{"message": "Field 'awardEmoji' does not exist"}]}"#);
        let run = env.run(&["--pr", "5"]);
        c.check("author: GraphQL error: exit 5", 5, run.code);
        c.check("author: GraphQL error: message", "kamaji: graphql: Field 'awardEmoji' does not exist", run.err);
        env.fixture("gql_Summary", r#"{"errors": [{"message": "Internal server error"}]}"#);
        c.check("author: GraphQL server error: exit 4", 4, env.run(&["--pr", "5"]).code);
        c.check("author: bad PR: message", "kamaji: --pr needs a PR number", env.run(&["--pr", "x"]).err);
        c.check("review: no --pr: message", "kamaji: --review needs exactly one --pr", env.run(&["--review"]).err);
        c.check("review: two --pr: message", "kamaji: --review needs exactly one --pr",
            env.run(&["--review", "--pr", "5", "--pr", "6"]).err);
        c
    })
}

fn review_pushes() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        let review = ["--review", "--pr", "5"];
        gql(&env, 5, plain);
        c.check("review: first check: no events", "", env.run(&review).out);
        c.check(
            "review: own state file",
            "yes",
            yes_no(&env.forge_state(&review_key(&env))),
        );
        c.check(
            "review: no author state file",
            "no",
            yes_no(&env.forge_state(&author_key(&env))),
        );
        refs(&env, "b1", "h1");
        c.check(
            "review: diffRefs after no diffRefs: no events",
            "",
            env.run(&review).out,
        );
        refs(&env, "b1", "h2");
        c.check("review: pushed", pushed("h2", "b1", "h1", "b1"), env.run(&review).out);
        refs(&env, "b2", "h3");
        c.check(
            "review: pushed after a rebase",
            pushed("h3", "b1", "h2", "b2"),
            env.run(&review).out,
        );
        refs(&env, "b2", "h4");
        let run = env.run(&["--review", "--reset", "--pr", "5"]);
        c.check(
            "review: --reset: old state not used, exit 0 and no events",
            "0 ",
            format!("{} {}", run.code, run.out),
        );
        refs(&env, "b2", "h5");
        c.check(
            "review: --reset: new state saved",
            pushed("h5", "b2", "h4", "b2"),
            env.run(&review).out,
        );
        c
    })
}

fn author_push() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        gql(&env, 5, plain);
        refs(&env, "b1", "h1");
        env.run(&["--pr", "5"]);
        refs(&env, "b1", "h2");
        c.check(
            "author: push: pushed",
            pushed("h2", "b1", "h1", "b1"),
            env.run(&["--pr", "5"]).out,
        );
        c
    })
}

fn review_threads() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut c = Checks::default();
        let review = ["--review", "--pr", "5"];

        let env = TestEnv::new();
        gql(&env, 5, plain);
        let rename = || note(130, "me", "Rename this", Some(pos()));
        let typo = || note(131, "anna", "Typo", Some(pos()));
        discussions(&env, 5, &[thread("", vec![rename()]), thread("", vec![typo()])]);
        env.run(&review);
        discussions(&env, 5, &[thread("bob", vec![rename()]), thread("bob", vec![typo()])]);
        c.check(
            "review: resolved, only threads that the user started",
            Line::sev("resolved", 5, "bob", "Rename this")
                .note(130)
                .at("app/Foo.kt", 42),
            env.run(&review).out,
        );
        c.check("review: same resolved thread: no events", "", env.run(&review).out);

        let env = TestEnv::new();
        gql(&env, 5, plain);
        discussions(
            &env,
            5,
            &[thread("", vec![note(135, "me", "Rename this", Some(pos()))])],
        );
        env.run(&review);
        discussions(
            &env,
            5,
            &[thread("me", vec![note(135, "me", "Rename this", Some(pos()))])],
        );
        c.check(
            "review: thread resolved by the user: no events",
            "",
            env.run(&review).out,
        );

        let env = TestEnv::new();
        gql(&env, 5, plain);
        let why = || note(140, "me", "Why?", Some(pos()));
        let nit = || thread("", vec![note(141, "anna", "Nit", Some(pos()))]);
        discussions(&env, 5, &[thread("", vec![why()]), nit()]);
        env.run(&review);
        discussions(
            &env,
            5,
            &[thread("", vec![why(), note(142, "bob", "Because.", None)]), nit()],
        );
        c.check(
            "review: unaddressed has you_commented for threads with a note from the user",
            lines(&[
                Line::sev("comment", 5, "bob", "Because.")
                    .note(142)
                    .item("thread:d140")
                    .body("Because."),
                Line::sev("unaddressed", 5, "bob", "Because.")
                    .note(142)
                    .at("app/Foo.kt", 42)
                    .item("thread:d140")
                    .you_commented(true),
                Line::sev("unaddressed", 5, "anna", "Nit")
                    .note(141)
                    .at("app/Foo.kt", 42)
                    .item("thread:d141")
                    .you_commented(false),
            ]),
            env.run(&review).out,
        );
        c
    })
}

fn author_status(change: impl FnOnce(&TestEnv), numbers: &[&str]) -> String {
    let env = TestEnv::new();
    change(&env);
    let mut args = Vec::new();
    for number in numbers {
        args.extend(["--pr", number]);
    }
    env.run(&args);
    field(&env.forge_state(&author_key(&env)), "status")
}

fn status() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut c = Checks::default();
        c.check(
            "author status: failed pipeline and an open thread",
            r#"["pipeline-failed","unaddressed"]"#,
            author_status(
                |env| {
                    gql(env, 5, pipeline(60, "FAILED"));
                    discussions(env, 5, &[thread("", vec![note(150, "anna", "Nit", None)])]);
                },
                &["5"],
            ),
        );

        let env = TestEnv::new();
        let sstate = env.forge_state(&author_key(&env));
        gql(&env, 5, |pr| {
            pr["detailedMergeStatus"] = json!("MERGEABLE");
            pr["mergeable"] = json!(true);
        });
        env.run(&["--pr", "5"]);
        c.check(
            "author status: a mergeable PR",
            r#"["mergeable"]"#,
            field(&sstate, "status"),
        );
        gql(&env, 5, |pr| pr["detailedMergeStatus"] = json!("CHECKING"));
        env.run(&["--pr", "5"]);
        c.check(
            "author status: a transient merge status keeps mergeable",
            r#"["mergeable"]"#,
            field(&sstate, "status"),
        );

        c.check(
            "author status: need_rebase is a conflict",
            r#"["conflict"]"#,
            author_status(
                |env| gql(env, 5, |pr| pr["detailedMergeStatus"] = json!("NEED_REBASE")),
                &["5"],
            ),
        );
        c.check(
            "author status: worst over two PRs",
            r#"["pipeline-failed","draft"]"#,
            author_status(
                |env| {
                    gql(env, 5, pipeline(61, "FAILED"));
                    gql(env, 6, |pr| pr["draft"] = json!(true));
                },
                &["5", "6"],
            ),
        );
        c.check(
            "author status: a merged PR has no status",
            "[]",
            author_status(
                |env| {
                    gql(env, 5, |pr| {
                        pr["state"] = json!("merged");
                        pr["draft"] = json!(true);
                    })
                },
                &["5"],
            ),
        );

        let env = TestEnv::new();
        let rstate = env.forge_state(&review_key(&env));
        let review = ["--review", "--pr", "5"];
        gql(&env, 5, plain);
        refs(&env, "b1", "h1");
        env.run(&review);
        refs(&env, "b1", "h2");
        env.run(&review);
        c.check(
            "review status: a push after the first check gives new-commits",
            r#"["new-commits"]"#,
            field(&rstate, "status"),
        );
        discussions(&env, 5, &[thread("", vec![note(160, "me", "Looks good now", None)])]);
        env.run(&review);
        c.check(
            "review status: a comment of the user after the push clears new-commits",
            "[]",
            field(&rstate, "status"),
        );
        refs(&env, "b1", "h3");
        env.run(&review);
        gql(&env, 5, |pr| pr["approvedBy"]["nodes"] = json!([{"username": "me"}]));
        env.run(&review);
        c.check(
            "review status: an approval of the user after the push clears new-commits",
            "[]",
            field(&rstate, "status"),
        );

        let env = TestEnv::new();
        todos(&env, &[todo_9(31, "review_requested")]);
        env.fixture("pipelines", &failed_pipeline(80, "failed"));
        env.run(&[]);
        c.check(
            "hub status: pending to-do and failed trunk pipeline",
            r#"["todo","pipeline-failed"]"#,
            field(&env.forge_state("app"), "status"),
        );

        c.check(
            "author status: nothing",
            "[]",
            author_status(|env| gql(env, 5, plain), &["5"]),
        );
        c
    })
}

fn present() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut c = Checks::default();

        let env = TestEnv::new();
        let state = env.forge_state("app");
        env.write_forge_state("app", EMPTY_HUB);
        todos(&env, &[todo_9(41, "mentioned")]);
        c.check("todo: item key", "todo:41", each(&env.run(&[]).out, "item"));
        c.check("todo: present", r#"["todo:41"]"#, field(&state, "present"));
        todos(&env, &[]);
        env.run(&[]);
        c.check("todo done: not present", "[]", field(&state, "present"));

        let env = TestEnv::new();
        let state = env.forge_state("app");
        env.write_forge_state("app", EMPTY_HUB);
        env.fixture(
            "events",
            r#"[{"project_id": 7, "note": {"noteable_type": "MergeRequest", "noteable_iid": 9}}]"#,
        );
        let notes = |updated_at: &str, notes: Value| {
            let notes_count = notes.as_array().map_or(0, |notes| notes.len() as u64);
            let resolved = notes
                .as_array()
                .into_iter()
                .flatten()
                .filter(|note| note["resolved"] == true);
            let mr = pr(9, "Fix bar", "opened", updated_at, "bob", "ABC-2/bar");
            hub_mrs(&env, &[counted(mr, notes_count, resolved.count() as u64)], &[]);
            hub_notes_gql(&env, &[(9, notes.as_array().cloned().unwrap_or_default())]);
            env.run(&[]).out
        };
        notes("t1", json!([hub_note(500, "anna", false)]));
        let out = notes(
            "t2",
            json!([hub_note(501, "anna", false), hub_note(500, "anna", false)]),
        );
        c.check("note: item key", "note:501", each(&out, "item"));
        c.check("note: present", r#"["note:501"]"#, field(&state, "present"));
        notes(
            "t3",
            json!([
                hub_note(502, "me", false),
                hub_note(501, "anna", false),
                hub_note(500, "anna", false)
            ]),
        );
        c.check("own reply: note not present", "[]", field(&state, "present"));
        notes("t4", json!([hub_note(503, "anna", false), hub_note(502, "me", false)]));
        notes("t5", json!([hub_note(503, "anna", true), hub_note(502, "me", false)]));
        c.check("resolved: note not present", "[]", field(&state, "present"));

        let env = TestEnv::new();
        let state = env.forge_state("app");
        env.write_forge_state("app", EMPTY_HUB);
        env.fixture("pipelines", &failed_pipeline(90, "failed"));
        env.run(&[]);
        env.fixture("pipelines", &failed_pipeline(91, "failed"));
        c.check(
            "trunk-failed: item key",
            "trunk-failed:dev/x",
            each(&env.run(&[]).out, "item"),
        );
        c.check(
            "trunk-failed: present",
            r#"["trunk-failed:dev/x"]"#,
            field(&state, "present"),
        );
        env.fixture("pipelines", &failed_pipeline(92, "success"));
        env.run(&[]);
        c.check("trunk passed: not present", "[]", field(&state, "present"));

        let env = TestEnv::new();
        let sstate = env.forge_state(&author_key(&env));
        let old = || note(600, "anna", "old", None);
        let why = || note(601, "anna", "Why?", None);
        gql(&env, 5, plain);
        discussions(&env, 5, &[thread("", vec![old()])]);
        env.run(&["--pr", "5"]);
        discussions(&env, 5, &[thread("", vec![old(), why()])]);
        c.check(
            "comment and unaddressed: one item key",
            "thread:d600 thread:d600",
            each(&env.run(&["--pr", "5"]).out, "item"),
        );
        c.check(
            "unaddressed thread: present",
            r#"["thread:d600"]"#,
            field(&sstate, "present"),
        );
        discussions(
            &env,
            5,
            &[thread("", vec![old(), why(), note(602, "me", "Because.", None)])],
        );
        env.run(&["--pr", "5"]);
        c.check("answered thread: not present", "[]", field(&sstate, "present"));

        let env = TestEnv::new();
        let sstate = env.forge_state(&author_key(&env));
        gql(&env, 5, pipeline(62, "FAILED"));
        env.run(&["--pr", "5"]);
        c.check(
            "pipeline failed: present",
            r#"["pipeline:5"]"#,
            field(&sstate, "present"),
        );
        gql(&env, 5, |pr| {
            pr["conflicts"] = json!(true);
            pr["detailedMergeStatus"] = json!("CONFLICT");
        });
        env.run(&["--pr", "5"]);
        c.check("conflict: present", r#"["conflict:5"]"#, field(&sstate, "present"));
        c
    })
}

fn arguments() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let env = TestEnv::new();
        let mut c = Checks::default();
        let repo = env.repo.to_str().unwrap().to_string();
        c.check(
            "--repo from a different folder: exit 0",
            0,
            env.run_in(&env.dir, &["--repo", &repo]).code,
        );

        gql(&env, 5, plain);
        env.run(&["--pr", "5"]);
        let run = env.run(&["--pr", "5", "--deadline", "1"]);
        c.check(
            "author: --deadline is unknown",
            "1 kamaji: unexpected argument: --deadline",
            format!("{} {}{}", run.code, run.out, run.err),
        );

        let run = env.run_in(&env.dir, &["--bogus"]);
        c.check("unexpected argument: exit 1", 1, run.code);
        c.check(
            "unexpected argument: message",
            "kamaji: unexpected argument: --bogus",
            format!("{}{}", run.out, run.err),
        );
        c
    })
}

#[test]
fn first_check_exit_0() {
    hub_basics().assert("first check: exit 0");
}

#[test]
fn first_check_no_events() {
    hub_basics().assert("first check: no events");
}

#[test]
fn first_check_state_saved() {
    hub_basics().assert("first check: state saved");
}

#[test]
fn new_to_do_item() {
    hub_basics().assert("new to-do item");
}

#[test]
fn same_to_do_item_release_event() {
    hub_basics().assert("same to-do item: release event");
}

#[test]
fn released_to_do_item_no_events() {
    hub_basics().assert("released to-do item: no events");
}

#[test]
fn assigned_to_own_pr_no_events() {
    hub_basics().assert("assigned to own PR: no events");
}

#[test]
fn http_403_exit_5() {
    hub_basics().assert("HTTP 403: exit 5");
}

#[test]
fn http_403_message() {
    hub_basics().assert("HTTP 403: message");
}

#[test]
fn network_error_exit_4() {
    hub_basics().assert("network error: exit 4");
}

#[test]
fn http_500_exit_4() {
    hub_basics().assert("HTTP 500: exit 4");
}

#[test]
fn other_error_exit_1() {
    hub_basics().assert("other error: exit 1");
}

#[test]
fn other_error_message() {
    hub_basics().assert("other error: message");
}

#[test]
fn failed_auth_check_exit_1() {
    hub_basics().assert("failed auth check: exit 1");
}

#[test]
fn failed_auth_check_message() {
    hub_basics().assert("failed auth check: message");
}

#[test]
fn failed_auth_check_with_network_text_exit_4() {
    hub_basics().assert("failed auth check with network text: exit 4");
}

#[test]
fn scp_style_ssh_remote_same_project() {
    hub_basics().assert("scp-style SSH remote: same project");
}

#[test]
fn state_with_no_prs_no_events_for_old_notes() {
    hub_notes().assert("state with no prs: no events for old notes");
}

#[test]
fn commented_prs_only_prs_of_this_project() {
    hub_notes().assert("commented PRs: only PRs of this project");
}

#[test]
fn new_note_from_a_different_user() {
    hub_notes().assert("new note from a different user");
}

#[test]
fn long_note_one_line() {
    hub_notes().assert("long note: one line");
}

#[test]
fn long_note_detail_has_100_characters() {
    hub_notes().assert("long note: detail has 100 characters");
}

#[test]
fn same_counts_no_notes_call() {
    hub_notes().assert("same counts: no notes call");
}

#[test]
fn note_on_an_own_pr_no_events() {
    hub_notes().assert("note on an own PR: no events");
}

#[test]
fn to_do_item_on_an_own_pr_no_events() {
    hub_notes().assert("to-do item on an own PR: no events");
}

#[test]
fn more_than_100_commented_mrs_take_two_mr_queries() {
    hub_event_pages().assert("commented PRs: all event pages, one query for each 100 PRs");
}

#[test]
fn hub_reactions_from_graphql() {
    hub_reactions().assert("hub: reactions from GraphQL");
}

#[test]
fn hub_reaction_on_an_own_comment_not_own_reactions_or_reactions_on_other_comments() {
    hub_reactions().assert("hub: reaction on an own comment, not own reactions or reactions on other comments");
}

#[test]
fn hub_same_reaction_no_events() {
    hub_reactions().assert("hub: same reaction: no events");
}

#[test]
fn trunk_pipeline_ref_and_scope() {
    trunk_pipeline().assert("trunk pipeline: ref and scope");
}

#[test]
fn state_with_no_trunk_pipeline_no_events() {
    trunk_pipeline().assert("state with no trunk pipeline: no events");
}

#[test]
fn trunk_pipeline_failed() {
    trunk_pipeline().assert("trunk pipeline failed");
}

#[test]
fn same_trunk_pipeline_no_events() {
    trunk_pipeline().assert("same trunk pipeline: no events");
}

#[test]
fn trunk_pipeline_passed_no_events() {
    trunk_pipeline().assert("trunk pipeline passed: no events");
}

#[test]
fn older_pipeline_during_a_retry_no_events() {
    trunk_pipeline().assert("older pipeline during a retry: no events");
}

#[test]
fn older_pipeline_during_a_retry_state_keeps_72() {
    trunk_pipeline().assert("older pipeline during a retry: state keeps 72");
}

#[test]
fn retried_pipeline_failed_again_no_events() {
    trunk_pipeline().assert("retried pipeline failed again: no events");
}

#[test]
fn failure_after_a_failure_previous_failed() {
    trunk_pipeline().assert("failure after a failure: previous failed");
}

#[test]
fn failure_after_a_pass_previous_passed() {
    trunk_pipeline().assert("failure after a pass: previous passed");
}

#[test]
fn saved_null_pipeline_event_with_previous_null() {
    trunk_pipeline().assert("saved null pipeline: event with previous null");
}

#[test]
fn trunk_failed_jobs() {
    trunk_pipeline().assert("trunk-failed: jobs");
}

#[test]
fn trunk_failed_has_the_failed_jobs_with_id_and_reason() {
    trunk_pipeline().assert("trunk-failed: failed jobs with id, class, and reason");
}

#[test]
fn open_prs_one_summary_call_no_rest_list() {
    opened_prs().assert("open PRs: one summary call, no REST list");
}

#[test]
fn state_with_no_open_prs_no_events_for_open_prs() {
    opened_prs().assert("state with no open PRs: no events for open PRs");
}

#[test]
fn new_pr_of_a_different_user_not_own_prs() {
    opened_prs().assert("new PR of a different user, not own PRs");
}

#[test]
fn same_open_prs_no_events() {
    opened_prs().assert("same open PRs: no events");
}

#[test]
fn skip_pr_only_the_review_request_and_opened() {
    skip_pr().assert("--skip-pr: only the review request and opened");
}

#[test]
fn author_first_check_exit_0() {
    author_basics().assert("author: first check: exit 0");
}

#[test]
fn author_first_check_no_events() {
    author_basics().assert("author: first check: no events");
}

#[test]
fn author_own_state_file() {
    author_basics().assert("author: own state file");
}

#[test]
fn pr_cache_second_fetch_reads_the_cache() {
    author_basics().assert("PR cache: second fetch reads the cache");
}

#[test]
fn pr_cache_one_auth_check() {
    author_basics().assert("PR cache: one auth check");
}

#[test]
fn pr_cache_file_written() {
    author_basics().assert("PR cache: file written");
}

#[test]
fn pr_cache_the_pr_of_a_different_project_is_not_read() {
    author_basics().assert("PR cache: the PR of a different project is not read");
}

#[test]
fn author_pipeline_failed() {
    author_basics().assert("author: pipeline failed");
}

#[test]
fn author_same_pipeline_no_events() {
    author_basics().assert("author: same pipeline: no events");
}

#[test]
fn author_running_pipeline_no_events() {
    author_basics().assert("author: running pipeline: no events");
}

#[test]
fn author_pipeline_passed_number_with() {
    author_basics().assert("author: pipeline passed, number with !");
}

#[test]
fn pipeline_failed_jobs() {
    author_basics().assert("pipeline failed: jobs");
}

#[test]
fn pipeline_passed_no_jobs() {
    author_basics().assert("pipeline passed: no jobs");
}

#[test]
fn author_approved() {
    author_basics().assert("author: approved");
}

#[test]
fn author_unapproved() {
    author_basics().assert("author: unapproved");
}

#[test]
fn author_own_approval_no_events() {
    author_basics().assert("author: own approval: no events");
}

#[test]
fn author_own_approval_removed_no_events() {
    author_basics().assert("author: own approval removed: no events");
}

#[test]
fn author_conflict() {
    author_basics().assert("author: conflict");
}

#[test]
fn author_transient_status_no_events() {
    author_basics().assert("author: transient status: no events");
}

#[test]
fn author_transient_status_old_conflict_value_stays() {
    author_basics().assert("author: transient status: old conflict value stays");
}

#[test]
fn author_mergeable_with_open_threads() {
    author_basics().assert("author: mergeable with open threads");
}

#[test]
fn author_mergeable_with_one_open_thread() {
    author_basics().assert("author: mergeable with one open thread");
}

#[test]
fn author_old_comments_of_a_new_pr_no_events() {
    author_comments().assert("author: old comments of a new PR: no events");
}

#[test]
fn author_new_comment_and_its_thread() {
    author_comments().assert("author: new comment and its thread");
}

#[test]
fn author_own_reply() {
    author_comments().assert("author: own reply");
}

#[test]
fn author_resolved_thread_and_system_note_no_unaddressed_line_for_them() {
    author_comments().assert("author: resolved thread and system note: no unaddressed line for them");
}

#[test]
fn author_one_reaction_call_for_each_comment_none_for_a_system_note() {
    author_comments().assert("author: one reaction call for each comment, none for a system note");
}

#[test]
fn author_reactions_on_the_pr_and_on_an_own_comment_not_own_reactions() {
    author_reactions().assert("author: reactions on the PR and on an own comment, not own reactions");
}

#[test]
fn author_same_reactions_no_events() {
    author_reactions().assert("author: same reactions: no events");
}

#[test]
fn author_merged() {
    author_reactions().assert("author: merged");
}

#[test]
fn author_closed() {
    author_ends().assert("author: closed");
}

#[test]
fn author_own_close() {
    author_ends().assert("author: own close");
}

#[test]
fn author_own_merge() {
    author_ends().assert("author: own merge");
}

#[test]
fn author_marked_as_draft() {
    author_draft().assert("author: marked as draft");
}

#[test]
fn author_own_ready_no_events() {
    author_draft().assert("author: own ready: no events");
}

#[test]
fn author_draft_with_no_system_note() {
    author_draft().assert("author: draft with no system note");
}

#[test]
fn author_title_description_and_labels_changed() {
    author_title().assert("author: title, description, and labels changed");
}

#[test]
fn author_own_title_description_and_label_changes_no_events() {
    author_title().assert("author: own title, description, and label changes: no events");
}

#[test]
fn author_two_prs_in_the_order_of_the_options() {
    author_pages().assert("author: two PRs in the order of the options");
}

#[test]
fn author_comment_on_the_second_page_of_discussions() {
    author_pages().assert("author: comment on the second page of discussions");
}

#[test]
fn author_comments_that_the_token_cannot_read_exit_5() {
    author_errors().assert("author: comments that the token cannot read: exit 5");
}

#[test]
fn author_comments_that_the_token_cannot_read_message() {
    author_errors().assert("author: comments that the token cannot read: message");
}

#[test]
fn author_http_403_on_discussions_message() {
    author_errors().assert("author: HTTP 403 on discussions: message");
}

#[test]
fn author_unknown_pr_exit_5() {
    author_errors().assert("author: unknown PR: exit 5");
}

#[test]
fn author_unknown_pr_message() {
    author_errors().assert("author: unknown PR: message");
}

#[test]
fn author_graphql_error_exit_5() {
    author_errors().assert("author: GraphQL error: exit 5");
}

#[test]
fn author_graphql_error_message() {
    author_errors().assert("author: GraphQL error: message");
}

#[test]
fn author_graphql_server_error_exit_4() {
    author_errors().assert("author: GraphQL server error: exit 4");
}

#[test]
fn author_bad_pr_message() {
    author_errors().assert("author: bad PR: message");
}

#[test]
fn review_no_pr_message() {
    author_errors().assert("review: no --pr: message");
}

#[test]
fn review_two_pr_message() {
    author_errors().assert("review: two --pr: message");
}

#[test]
fn review_first_check_no_events() {
    review_pushes().assert("review: first check: no events");
}

#[test]
fn review_own_state_file() {
    review_pushes().assert("review: own state file");
}

#[test]
fn review_no_author_state_file() {
    review_pushes().assert("review: no author state file");
}

#[test]
fn review_diffrefs_after_no_diffrefs_no_events() {
    review_pushes().assert("review: diffRefs after no diffRefs: no events");
}

#[test]
fn review_pushed() {
    review_pushes().assert("review: pushed");
}

#[test]
fn review_pushed_after_a_rebase() {
    review_pushes().assert("review: pushed after a rebase");
}

#[test]
fn review_reset_old_state_not_used_exit_0_and_no_events() {
    review_pushes().assert("review: --reset: old state not used, exit 0 and no events");
}

#[test]
fn review_reset_new_state_saved() {
    review_pushes().assert("review: --reset: new state saved");
}

#[test]
fn author_push_gives_pushed() {
    author_push().assert("author: push: pushed");
}

#[test]
fn review_resolved_only_threads_that_the_user_started() {
    review_threads().assert("review: resolved, only threads that the user started");
}

#[test]
fn review_same_resolved_thread_no_events() {
    review_threads().assert("review: same resolved thread: no events");
}

#[test]
fn review_thread_resolved_by_the_user_no_events() {
    review_threads().assert("review: thread resolved by the user: no events");
}

#[test]
fn review_unaddressed_has_you_commented_for_threads_with_a_note_from_the_user() {
    review_threads().assert("review: unaddressed has you_commented for threads with a note from the user");
}

#[test]
fn author_status_failed_pipeline_and_an_open_thread() {
    status().assert("author status: failed pipeline and an open thread");
}

#[test]
fn author_status_a_mergeable_pr() {
    status().assert("author status: a mergeable PR");
}

#[test]
fn author_status_a_transient_merge_status_keeps_mergeable() {
    status().assert("author status: a transient merge status keeps mergeable");
}

#[test]
fn author_status_need_rebase_is_a_conflict() {
    status().assert("author status: need_rebase is a conflict");
}

#[test]
fn author_status_worst_over_two_prs() {
    status().assert("author status: worst over two PRs");
}

#[test]
fn author_status_a_merged_pr_has_no_status() {
    status().assert("author status: a merged PR has no status");
}

#[test]
fn review_status_a_push_after_the_first_check_gives_new_commits() {
    status().assert("review status: a push after the first check gives new-commits");
}

#[test]
fn review_status_a_comment_of_the_user_after_the_push_clears_new_commits() {
    status().assert("review status: a comment of the user after the push clears new-commits");
}

#[test]
fn review_status_an_approval_of_the_user_after_the_push_clears_new_commits() {
    status().assert("review status: an approval of the user after the push clears new-commits");
}

#[test]
fn hub_status_pending_to_do_and_failed_trunk_pipeline() {
    status().assert("hub status: pending to-do and failed trunk pipeline");
}

#[test]
fn author_status_nothing() {
    status().assert("author status: nothing");
}

#[test]
fn todo_item_key() {
    present().assert("todo: item key");
}

#[test]
fn todo_present() {
    present().assert("todo: present");
}

#[test]
fn todo_done_not_present() {
    present().assert("todo done: not present");
}

#[test]
fn note_item_key() {
    present().assert("note: item key");
}

#[test]
fn note_present() {
    present().assert("note: present");
}

#[test]
fn own_reply_note_not_present() {
    present().assert("own reply: note not present");
}

#[test]
fn resolved_note_not_present() {
    present().assert("resolved: note not present");
}

#[test]
fn trunk_failed_item_key() {
    present().assert("trunk-failed: item key");
}

#[test]
fn trunk_failed_present() {
    present().assert("trunk-failed: present");
}

#[test]
fn trunk_passed_not_present() {
    present().assert("trunk passed: not present");
}

#[test]
fn comment_and_unaddressed_one_item_key() {
    present().assert("comment and unaddressed: one item key");
}

#[test]
fn unaddressed_thread_present() {
    present().assert("unaddressed thread: present");
}

#[test]
fn answered_thread_not_present() {
    present().assert("answered thread: not present");
}

#[test]
fn pipeline_failed_present() {
    present().assert("pipeline failed: present");
}

#[test]
fn conflict_present() {
    present().assert("conflict: present");
}

#[test]
fn repo_from_a_different_folder_exit_0() {
    arguments().assert("--repo from a different folder: exit 0");
}

#[test]
fn author_deadline_is_unknown() {
    arguments().assert("author: --deadline is unknown");
}

#[test]
fn unexpected_argument_exit_1() {
    arguments().assert("unexpected argument: exit 1");
}

#[test]
fn unexpected_argument_message() {
    arguments().assert("unexpected argument: message");
}

#[test]
fn hub_check_saves_the_own_open_prs() {
    let env = TestEnv::new();
    hub_mrs(&env, &[], &[12, 14]);

    let run = env.run(&[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(
        read_json(&env.forge_state("app"))["own_prs"],
        json!([{"number": 12}, {"number": 14}])
    );
}

#[test]
fn lookup_finds_the_pr_of_a_branch() {
    let env = TestEnv::new();
    env.fixture(
        "lookup",
        &json!([pr(20, "Fix bar", "opened", "t1", "anna", "ABC-3/bar")]).to_string(),
    );

    let run = env.run(&["--lookup", "ABC-3/bar"]);

    assert_eq!((run.code, run.out.as_str()), (0, "20"), "{}", run.err);
    let call = "api projects/group%2Fsub%2Fapp/merge_requests?source_branch=ABC-3%2Fbar&state=opened";
    assert!(env.calls().lines().any(|line| line == call), "{}", env.calls());
}

#[test]
fn lookup_of_a_branch_with_no_pr_is_none() {
    let env = TestEnv::new();

    let run = env.run(&["--lookup", "ABC-3/bar"]);

    assert_eq!((run.code, run.out.as_str()), (0, ""), "{}", run.err);
}

#[test]
fn forge_debug_run_does_not_change_the_state() {
    let mut env = TestEnv::new();
    env.remove_env("KAMAJI_FORGE_SAVE");
    let key = author_key(&env);
    env.write_forge_state(
        &key,
        r#"{"version": 6, "prs": {"5": {"state": "opened", "text_changed_at": 0, "ci": {"id": "50", "status": "passed"}}}}"#,
    );
    let saved = std::fs::read(env.forge_state(&key)).unwrap();
    gql(&env, 5, pipeline(51, "SUCCESS"));
    let event = Line::sev("pipeline", 5, "", "pipeline 51 passed")
        .add("ci", json!("51"))
        .to_string();

    let first = env.run(&["--pr", "5"]);
    let again = env.run(&["--pr", "5"]);

    assert_eq!((first.code, first.out.as_str()), (0, event.as_str()), "{}", first.err);
    assert_eq!((again.code, again.out.as_str()), (0, event.as_str()), "{}", again.err);
    assert_eq!(std::fs::read(env.forge_state(&key)).unwrap(), saved);
}

#[test]
fn pr_check_reads_the_summary() {
    let env = TestEnv::new();
    env.write_forge_state(
        &author_key(&env),
        r#"{"version": 6, "prs": {"5": {"state": "opened", "text_changed_at": 0, "ci": {"id": "50", "status": "passed"}}}}"#,
    );
    gql(&env, 5, pipeline(51, "SUCCESS"));
    env.clear_calls();

    let run = env.run(&["--pr", "5"]);

    let event = Line::sev("pipeline", 5, "", "pipeline 51 passed")
        .add("ci", json!("51"))
        .to_string();
    assert_eq!((run.code, run.out.as_str()), (0, event.as_str()), "{}", run.err);
    let graphql = env.calls_with("api graphql");
    assert_eq!(graphql.lines().count(), 1, "{}", env.calls());
    assert!(graphql.starts_with("api graphql -f query=query Summary("), "{graphql}");
    assert!(env.calls().contains(r#"-F iids=["5"]"#), "{}", env.calls());
}

#[test]
fn summary_error_fails_the_check() {
    let env = TestEnv::new();
    gql(&env, 5, plain);
    env.fixture(
        "gql_Summary",
        r#"{"data": null, "errors": [{"message": "Field 'x' does not exist"}]}"#,
    );

    let run = env.run(&["--pr", "5"]);

    assert_eq!(
        (run.code, run.err.as_str()),
        (5, "kamaji: graphql: Field 'x' does not exist")
    );
}

#[test]
fn hub_todos_come_from_graphql() {
    let env = TestEnv::new();
    env.write_forge_state("app", EMPTY_HUB);
    todos(&env, &[todo_9(31, "review_requested")]);
    env.clear_calls();

    let run = env.run(&[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(each(&run.out, "item"), "todo:31");
    assert_eq!(env.calls_with("api todos?"), "");
    assert_eq!(env.calls().matches("query=query HubTodos(").count(), 1);
}

#[test]
fn todo_with_no_target_is_skipped() {
    let env = TestEnv::new();
    env.write_forge_state("app", EMPTY_HUB);
    let deleted = json!({"id": 30, "action_name": "mentioned", "author": {"username": "anna"},
        "target": null, "target_url": format!("{URL}/8")});
    todos(&env, &[deleted, todo_9(31, "mentioned")]);

    let run = env.run(&[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(each(&run.out, "item"), "todo:31");
}

fn commented_9(env: &TestEnv, state: &str, updated_at: &str, notes: u64, resolved: u64) {
    let mr = pr(9, "Fix bar", "opened", updated_at, state, "ABC-2/bar");
    hub_mrs(env, &[counted(mr, notes, resolved)], &[]);
}

fn note_events(env: &TestEnv, iids: &[u64]) {
    let events: Vec<Value> = iids
        .iter()
        .map(|iid| json!({"project_id": 7, "note": {"noteable_type": "MergeRequest", "noteable_iid": iid}}))
        .collect();
    env.fixture("events", &Value::from(events).to_string());
}

fn notes_calls(env: &TestEnv, iid: u64) -> usize {
    let iid = format!("\"{iid}\"");
    gql_calls(env, "HubNotes")
        .iter()
        .filter(|call| call.contains(&iid))
        .count()
}

#[test]
fn resolve_with_the_same_updated_at_fetches_the_notes() {
    let env = TestEnv::new();
    env.write_forge_state("app", EMPTY_HUB);
    note_events(&env, &[9]);
    commented_9(&env, "bob", "t1", 2, 0);
    env.run(&[]);
    commented_9(&env, "bob", "t1", 2, 1);
    env.clear_calls();

    let run = env.run(&[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(notes_calls(&env, 9), 1);
}

#[test]
fn new_updated_at_with_the_same_counts_fetches_no_notes() {
    let env = TestEnv::new();
    env.write_forge_state("app", EMPTY_HUB);
    note_events(&env, &[9]);
    hub_notes_gql(
        &env,
        &[(9, vec![hub_note(51, "anna", false), hub_note(52, "anna", false)])],
    );
    commented_9(&env, "bob", "t1", 2, 0);
    env.run(&[]);
    commented_9(&env, "bob", "t2", 2, 0);
    env.clear_calls();

    let run = env.run(&[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(notes_calls(&env, 9), 0);
}

#[test]
fn own_mr_gets_no_notes_call() {
    let env = TestEnv::new();
    env.write_forge_state("app", EMPTY_HUB);
    note_events(&env, &[5]);
    hub_mrs(&env, &[pr(5, "Add foo", "opened", "t1", "me", "ABC-1/foo")], &[]);

    let run = env.run(&[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(gql_calls(&env, "HubMrs")[0].contains(r#"iids=["5"]"#));
    assert_eq!(notes_calls(&env, 5), 0);
}

#[test]
fn state_with_no_counts_fetches_the_notes_once() {
    let env = TestEnv::new();
    env.write_forge_state(
        "app",
        r#"{"version": 6, "todos": [], "prs": {"9": {"comments": {"300": 300}}}}"#,
    );
    note_events(&env, &[9]);
    commented_9(&env, "bob", "t1", 2, 0);
    hub_notes_gql(
        &env,
        &[(9, vec![hub_note(301, "anna", false), hub_note(300, "anna", false)])],
    );
    env.clear_calls();

    let first = env.run(&[]);
    let calls = notes_calls(&env, 9);
    env.clear_calls();
    let second = env.run(&[]);

    assert_eq!(each(&first.out, "item"), "note:301");
    assert_eq!(calls, 1);
    assert_eq!(second.out, "");
    assert_eq!(notes_calls(&env, 9), 0);
}

#[test]
fn hub_notes_come_from_graphql() {
    let env = TestEnv::new();
    env.write_forge_state("app", EMPTY_HUB);
    note_events(&env, &[9]);
    commented_9(&env, "bob", "t1", 1, 0);
    hub_notes_gql(&env, &[(9, vec![hub_note(300, "bob", false)])]);
    env.run(&[]);
    commented_9(&env, "bob", "t2", 2, 0);
    hub_notes_gql(
        &env,
        &[(9, vec![hub_note(301, "anna", false), hub_note(300, "bob", false)])],
    );
    env.clear_calls();

    let run = env.run(&[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(each(&run.out, "item"), "note:301");
    assert_eq!(notes_calls(&env, 9), 1);
    assert_eq!(env.calls_with("api projects/7/merge_requests/9/notes?"), "");
}

fn own_notes_9(env: &TestEnv, ids: std::ops::RangeInclusive<u64>) {
    let events: Vec<Value> = ids
        .map(|id| json!({"project_id": 7, "note": {"id": id, "noteable_type": "MergeRequest", "noteable_iid": 9}}))
        .collect();
    env.fixture("events", &Value::from(events).to_string());
}

#[test]
fn thirty_one_notes_take_two_emoji_queries() {
    let env = TestEnv::new();
    env.write_forge_state("app", EMPTY_HUB);
    own_notes_9(&env, 200..=230);
    commented_9(&env, "bob", "t1", 0, 0);

    let run = env.run(&[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(gql_calls(&env, "HubEmoji").len(), 2);
}

#[test]
fn deleted_note_gives_no_emoji_and_no_error() {
    let env = TestEnv::new();
    env.write_forge_state("app", EMPTY_HUB);
    own_notes_9(&env, 301..=302);
    commented_9(&env, "bob", "t1", 0, 0);
    env.run(&[]);
    env.fixture(
        "gql_HubEmoji",
        &json!({"data": {"n301": null,
            "n302": {"awardEmoji": {"nodes": [{"name": "tada", "user": {"username": "anna"}}]}}}})
        .to_string(),
    );

    let run = env.run(&[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(each(&run.out, "url"), format!("{URL}/9#note_302"));
}
