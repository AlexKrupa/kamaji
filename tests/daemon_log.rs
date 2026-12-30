mod support;

use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use serde_json::{Value, json};
use support::Checks;
use support::daemon::{Kamaji, alive, end, ev, norm, sleep, wait_for};

fn fields(value: &Value, keys: &[&str]) -> String {
    Value::from(
        keys.iter()
            .map(|key| value.pointer(key).cloned().unwrap_or(Value::Null))
            .collect::<Vec<_>>(),
    )
    .to_string()
}

fn work_of(w: &Kamaji) -> Value {
    let state = w.worktree_state(&w.env.repo);
    json!({"role": state["role"], "stage": state["stage"]})
}

fn role(w: &Kamaji, folder: &std::path::Path, args: &[&str]) -> support::Run {
    let mut command = w.command();
    command.current_dir(folder).arg("role").args(args);
    let run = w.run(command);
    support::Run {
        out: [run.out, run.err].concat(),
        err: String::new(),
        code: run.code,
    }
}

fn kind(w: &Kamaji, folder: &std::path::Path, args: &[&str]) -> support::Run {
    let mut command = w.command();
    command.current_dir(folder).arg("kind").args(args);
    let run = w.run(command);
    support::Run {
        out: [run.out, run.err].concat(),
        err: String::new(),
        code: run.code,
    }
}

fn write_work(w: &Kamaji, work: Value) {
    let repo = &w.env.repo;
    let repos = json!({"version": 6, "repos": [repo]});
    w.write_state("repos.json", &repos.to_string());
    let mut state = json!({"version": 6, "path": repo, "repo": repo, "branch": null, "key": "",
        "stack": [], "prs": []});
    state.as_object_mut().unwrap().extend(work.as_object().unwrap().clone());
    w.write_state(&format!("worktrees/{}.json", support::hash12(repo)), &state.to_string());
}

/// Branch `b` has the PR of the `ev` events, and branch `c` above it has no PR.
const STACK: &str = r#"{"name":"main","ups":[{"name":"b"}]}
{"name":"b","down":{"name":"main"},"ups":[{"name":"c"}],"change":{"id":"!5","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/5"}}
{"name":"c","current":true,"down":{"name":"b"}}
"#;

fn works(w: &Kamaji) -> String {
    let state = w.worktree_state(&w.env.repo);
    let works: Vec<serde_json::Value> = state["works"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|work| {
            let mut summary = serde_json::json!({"id": work["id"], "kind": work["kind"]});
            if !work["ticket_title"].is_null() {
                summary["ticket_title"] = work["ticket_title"].clone();
            }
            summary
        })
        .collect();
    norm(&serde_json::Value::Array(works).to_string())
}

fn event_lines_of_a_hub() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut c = Checks::default();
        let w = Kamaji::new();
        w.events("app", &[ev("todo", 5)]);
        w.watch_wait(&[]);
        c.check(
            "routed event: log line",
            r#"["event","app","todo","request"]"#,
            fields(&w.log_last(), &["/type", "/key", "/event/kind", "/sound"]),
        );
        w.events("app", &[ev("reaction", 5)]);
        w.watch_wait(&[]);
        c.check("reaction: sound none", "none", support::raw(&w.log_last()["sound"]));
        w.unwatch(&["--repo", w.env.repo.to_str().unwrap()]);
        assert!(!w.herdr_called());
        c
    })
}

fn role_and_kind() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut c = Checks::default();
        let w = Kamaji::new();
        let run = role(&w, &w.env.dir, &["mine"]);
        let worktrees = w.state()["worktrees"]
            .as_object()
            .map_or(String::new(), |map| map.keys().cloned().collect::<Vec<_>>().join(" "));
        c.check(
            "role outside a git repo does nothing",
            "0 ",
            format!("{} {worktrees}", run.code),
        );
        let run = role(&w, &w.env.repo, &["theirs"]);
        c.check(
            "role: writes the worktree state",
            format!("0 {}", norm(r#"{"role":"theirs","stage":null}"#)),
            format!("{} {}", run.code, work_of(&w)),
        );
        let run = role(&w, &w.env.repo, &["foo"]);
        c.check(
            "unknown role",
            "1 kamaji: unknown role: foo",
            format!("{} {}", run.code, run.out),
        );
        let run = role(&w, &w.env.repo, &["--help"]);
        c.check(
            "role --help: prints the usage and keeps the role",
            format!("0 true {}", norm(r#"{"role":"theirs","stage":null}"#)),
            format!(
                "{} {} {}",
                run.code,
                run.out.contains("Usage: kamaji role"),
                work_of(&w)
            ),
        );
        let run = kind(&w, &w.env.dir, &["problem"]);
        c.check("kind outside a git repo does nothing", "0", run.code.to_string());
        let run = kind(&w, &w.env.repo, &["problem"]);
        c.check(
            "kind with no work starts a work with the kind",
            format!("0 {}", norm(r#"[{"id":1,"kind":"problem"}]"#)),
            format!("{} {}", run.code, works(&w)),
        );
        let mut command = w.command();
        command.current_dir(&w.env.repo).args(["work", "--title", "Add login"]);
        let run = w.run(command);
        let run_kind = kind(&w, &w.env.repo, &["change"]);
        c.check(
            "work starts a new work, and kind sets the kind of the active work",
            format!(
                "0 0 {}",
                norm(r#"[{"id":1,"kind":"problem"},{"id":2,"kind":"change","ticket_title":"Add login"}]"#)
            ),
            format!("{} {} {}", run.code, run_kind.code, works(&w)),
        );
        let mut command = w.command();
        command.current_dir(&w.env.dir).arg("work");
        c.check(
            "work outside a git repo does nothing",
            "0",
            w.run(command).code.to_string(),
        );
        let run = kind(&w, &w.env.repo, &["foo"]);
        c.check(
            "kind rejects an unknown value",
            "1 kamaji: unknown kind: foo. Kinds: change, problem, question",
            format!("{} {}", run.code, run.out),
        );
        assert!(!w.herdr_called());
        c
    })
}

fn watch_sets_the_role(role: &str, key: fn(&Kamaji) -> String, args: &[&str]) {
    let w = Kamaji::with_real_wait();
    let key = key(&w);
    w.events(&key, &[ev("comment", 5)]);
    w.watch_wait(args);
    assert_eq!(support::raw(&work_of(&w)["role"]), role);
    let repo = w.env.repo.to_str().unwrap();
    let mut unwatch = vec!["--repo", repo];
    unwatch.extend(args);
    w.unwatch(&unwatch);
    assert!(!w.herdr_called());
}

fn route() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let mut c = Checks::default();
        let w = Kamaji::new();
        let run = w.client(&["route", "--pr", "61", "--action", "bump"]);
        c.check(
            "route: log line",
            r#"0 ["route","app",61,"bump"]"#,
            format!(
                "{} {}",
                run.code,
                fields(&w.log_last(), &["/type", "/key", "/number", "/action"])
            ),
        );
        let run = w.client(&["route", "--pr", "61", "--action", "merge"]);
        c.check(
            "route: unknown action",
            "1 kamaji: unknown action: merge",
            format!("{} {}{}", run.code, run.out, run.err),
        );
        assert!(!w.herdr_called());
        c
    })
}

fn prune() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let lines = format!(
            "{}\n{}\n",
            json!({"time": now - 8 * 86400, "type": "route", "number": 1}),
            json!({"time": now, "type": "route", "number": 2})
        );
        w.write_state("events.jsonl", &lines);
        w.env.write_forge_state("old", r#"{"version": 6}"#);
        w.env.write_forge_state("new", r#"{"version": 6}"#);
        let old = std::fs::File::options()
            .write(true)
            .open(w.env.forge_state("old"))
            .unwrap();
        old.set_modified(SystemTime::now() - Duration::from_secs(8 * 86400))
            .unwrap();
        w.events("app", &[ev("todo", 5)]);
        w.watch_wait(&[]);
        let log = std::fs::read_to_string(w.kamaji.join("events.jsonl")).unwrap();
        let routes: Vec<Value> = log
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|line| line["type"] == "route")
            .map(|line| line["number"].clone())
            .collect();
        c.check("old log lines go away", "[2]", Value::from(routes).to_string());
        let gone = |key: &str| if w.env.forge_state(key).exists() { "no" } else { "yes" };
        c.check(
            "old forge state goes away",
            "yes no",
            format!("{} {}", gone("old"), gone("new")),
        );
        c
    })
}

fn event_lines(path: &std::path::Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect()
}

fn follow() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let follow = |after: u64, name: &str| {
            let mut command = w.command();
            command.args(["follow", "--after", &after.to_string()]);
            w.spawn_logged(command, name)
        };
        w.events("app", &[ev("todo", 5)]);
        w.watch_wait(&[]);
        let first = w.log_last()["id"].as_u64().unwrap();
        let (follower, out) = follow(first, "follow.out");
        wait_for(5, || std::fs::metadata(&out).is_ok_and(|meta| meta.len() > 0));
        w.events("app", &[ev("comment", 6)]);
        w.watch_wait(&[]);
        wait_for(5, || {
            std::fs::read_to_string(&out)
                .unwrap_or_default()
                .contains(r#""comment""#)
        });
        let lines = event_lines(&out);
        let event = lines
            .iter()
            .find(|line| line["type"] == "event")
            .cloned()
            .unwrap_or(Value::Null);
        c.check(
            "follow gets the sidebar state, then a new event with a greater id",
            r#"["sidebar","comment",true]"#,
            json!([
                lines.first().map_or(Value::Null, |line| line["type"].clone()),
                event["event"]["kind"],
                event["id"].as_u64().is_some_and(|id| id > first)
            ])
            .to_string(),
        );
        let last = lines
            .iter()
            .rfind(|line| line["type"] == "event")
            .and_then(|line| line["id"].as_u64())
            .unwrap_or(0);
        end(follower);
        w.stop_daemon();
        w.events("app", &[ev("todo", 7)]);
        w.watch_wait(&[]);
        let (follower, out) = follow(last, "follow2.out");
        wait_for(5, || {
            std::fs::read_to_string(&out).unwrap_or_default().contains(r#""todo""#)
        });
        w.local_rounds(2);
        end(follower);
        let events: Vec<Value> = event_lines(&out)
            .iter()
            .filter(|line| line["type"] == "event")
            .map(|line| {
                json!([
                    line["event"]["kind"],
                    line["event"]["number"],
                    line["id"].as_u64().is_some_and(|id| id > last)
                ])
            })
            .collect();
        c.check(
            "follow --after the last id after a daemon restart: no line comes two times",
            r#"[["todo",7,true]]"#,
            Value::from(events).to_string(),
        );
        c
    })
}

fn follow_idle() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let mut command = w.command();
        command.arg("follow").env("KAMAJI_IDLE_SECONDS", "2");
        let (follower, out) = w.spawn_logged(command, "follow.out");
        wait_for(5, || std::fs::metadata(&out).is_ok_and(|meta| meta.len() > 0));
        let pid = w.daemon_pid().unwrap_or(0);
        sleep(5);
        c.check(
            "a follow client keeps the daemon alive past the idle limit",
            "yes",
            if alive(pid) { "yes" } else { "no" },
        );
        end(follower);
        wait_for(8, || !alive(pid));
        c.check(
            "with no follow client, the daemon stops at the idle limit",
            "no",
            if alive(pid) { "yes" } else { "no" },
        );
        c
    })
}

#[test]
fn all_prs_merged_worktree_stage_done() {
    let w = Kamaji::with_real_wait();
    let author = w.author_key();
    w.events(&author, &[ev("ci", 5)]);
    w.watch_wait(&["--pr", "5"]);
    w.events(&author, &[ev("merged", 5)]);
    w.watch(&["--pr", "5"]);
    wait_for(5, || !w.has_watch(&author));
    assert_eq!(support::raw(&work_of(&w)["stage"]), "done");
    assert!(!w.herdr_called());
}

#[test]
fn all_prs_merged_with_an_open_branch_above_no_stage() {
    let w = Kamaji::with_real_wait();
    let author = w.author_key();
    w.env.commit(&w.env.repo, "one");
    w.env.git(&w.env.repo, &["switch", "-q", "-c", "c"]);
    w.env.git(&w.env.repo, &["update-ref", "refs/spice/data", "HEAD"]);
    w.env.fake_spice(&w.env.repo, STACK);
    w.events(&author, &[ev("ci", 5)]);
    w.watch_wait(&["--pr", "5"]);
    assert!(wait_for(5, || w.worktree_state(&w.env.repo)["stack"] == json!(["b", "c"])));
    w.events(&author, &[ev("merged", 5)]);
    w.watch(&["--pr", "5"]);
    wait_for(5, || !w.has_watch(&author));
    assert_eq!(support::raw(&work_of(&w)["stage"]), "null");
    assert!(!w.herdr_called());
}

#[test]
fn unwatch_worktree_stage_stopped() {
    let w = Kamaji::with_real_wait();
    w.events(&w.author_key(), &[ev("ci", 5)]);
    w.watch_wait(&["--pr", "5"]);
    w.unwatch(&["--repo", w.env.repo.to_str().unwrap(), "--pr", "5"]);
    assert_eq!(support::raw(&work_of(&w)["stage"]), "stopped");
    assert!(!w.herdr_called());
}

#[test]
fn permanent_error_stopped_line() {
    let w = Kamaji::new();
    w.fake("app", "exit", "5\n");
    w.fake("app", "err", "kamaji: HTTP 403 on todos\n");
    w.watch_wait(&[]);
    assert_eq!(
        fields(&w.log_last(), &["/type", "/error", "/title"]),
        r#"["stopped","kamaji: HTTP 403 on todos",null]"#
    );
    assert!(!w.herdr_called());
}

#[test]
fn permanent_error_of_an_author_watch_stopped_line_has_the_pr_title() {
    let w = Kamaji::new();
    let author = w.author_key();
    w.fake(
        &author,
        "state",
        r#"{"version": 6, "prs": {"5": {"title": "Add foo"}}, "status": []}"#,
    );
    w.fake(&author, "exit", "5\n");
    w.fake(&author, "err", "kamaji: HTTP 403 on graphql\n");
    w.watch_wait(&["--pr", "5"]);
    assert_eq!(fields(&w.log_last(), &["/type", "/title"]), r#"["stopped","Add foo"]"#);
    assert!(!w.herdr_called());
}

#[test]
fn role_during_a_live_watch_keeps_the_stage() {
    let w = Kamaji::with_real_wait();
    write_work(&w, json!({"role": "mine", "stage": "done"}));
    w.events(&w.author_key(), &[ev("ci", 5)]);
    w.watch_wait(&["--pr", "5"]);
    let run = role(&w, &w.env.repo, &["theirs"]);
    assert_eq!(
        format!("{} {}", run.code, work_of(&w)),
        format!("0 {}", norm(r#"{"role":"theirs","stage":"done"}"#))
    );
    w.unwatch(&["--repo", w.env.repo.to_str().unwrap(), "--pr", "5"]);
    assert!(!w.herdr_called());
}

#[test]
fn watch_with_no_role_sets_the_role_of_the_watch_mine() {
    watch_sets_the_role("mine", Kamaji::author_key, &["--pr", "5"]);
}

#[test]
fn watch_with_no_role_sets_the_role_of_the_watch_theirs() {
    watch_sets_the_role(
        "theirs",
        |w| format!("{}-review-5", w.author_key()),
        &["--review", "--pr", "5"],
    );
}

#[test]
fn watch_with_no_role_sets_the_role_of_the_watch_hub() {
    watch_sets_the_role("hub", |_| "app".to_string(), &[]);
}

#[test]
fn watch_keeps_an_existing_role() {
    let w = Kamaji::with_real_wait();
    write_work(&w, json!({"role": "bot"}));
    w.events(&w.author_key(), &[ev("ci", 5)]);
    w.watch_wait(&["--pr", "5"]);
    assert_eq!(support::raw(&work_of(&w)["role"]), "bot");
    w.unwatch(&["--repo", w.env.repo.to_str().unwrap(), "--pr", "5"]);
    assert!(!w.herdr_called());
}

#[test]
fn routed_event_log_line() {
    event_lines_of_a_hub().assert("routed event: log line");
}

#[test]
fn reaction_sound_none() {
    event_lines_of_a_hub().assert("reaction: sound none");
}

#[test]
fn role_outside_a_git_repo_does_nothing() {
    role_and_kind().assert("role outside a git repo does nothing");
}

#[test]
fn role_writes_the_worktree_state() {
    role_and_kind().assert("role: writes the worktree state");
}

#[test]
fn unknown_role() {
    role_and_kind().assert("unknown role");
}

#[test]
fn role_help_prints_the_usage_and_keeps_the_role() {
    role_and_kind().assert("role --help: prints the usage and keeps the role");
}

#[test]
fn kind_outside_a_git_repo_does_nothing() {
    role_and_kind().assert("kind outside a git repo does nothing");
}

#[test]
fn kind_with_no_work_starts_a_work_with_the_kind() {
    role_and_kind().assert("kind with no work starts a work with the kind");
}

#[test]
fn work_starts_a_new_work_and_kind_sets_the_kind_of_the_active_work() {
    role_and_kind().assert("work starts a new work, and kind sets the kind of the active work");
}

#[test]
fn work_outside_a_git_repo_does_nothing() {
    role_and_kind().assert("work outside a git repo does nothing");
}

#[test]
fn kind_rejects_an_unknown_value() {
    role_and_kind().assert("kind rejects an unknown value");
}

#[test]
fn route_log_line() {
    route().assert("route: log line");
}

#[test]
fn route_unknown_action() {
    route().assert("route: unknown action");
}

#[test]
fn old_log_lines_go_away() {
    prune().assert("old log lines go away");
}

#[test]
fn old_forge_state_goes_away() {
    prune().assert("old forge state goes away");
}

#[test]
fn follow_gets_the_sidebar_state_then_a_new_event_with_a_greater_id() {
    follow().assert("follow gets the sidebar state, then a new event with a greater id");
}

#[test]
fn follow_after_the_last_id_after_a_daemon_restart_no_line_comes_two_times() {
    follow().assert("follow --after the last id after a daemon restart: no line comes two times");
}

#[test]
fn a_follow_client_keeps_the_daemon_alive_past_the_idle_limit() {
    follow_idle().assert("a follow client keeps the daemon alive past the idle limit");
}

#[test]
fn with_no_follow_client_the_daemon_stops_at_the_idle_limit() {
    follow_idle().assert("with no follow client, the daemon stops at the idle limit");
}
