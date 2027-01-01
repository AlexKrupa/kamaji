mod support;

use std::path::Path;
use std::process::Command;
use std::sync::OnceLock;
use std::time::Instant;

use serde_json::{Value, json};
use support::Checks;
use support::daemon::{Kamaji, end, ev, norm, norow, session, sleep, wait_for};

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn iev(kind: &str, number: u64, item: &str) -> String {
    json!({"kind": kind, "number": number, "title": "Add foo", "url": "u", "actor": "anna", "detail": "d", "branch": "b",
        "item": item})
    .to_string()
}

fn item_keys(items: &Value) -> String {
    let items = items["items"].as_array().cloned().unwrap_or_default();
    Value::from(items.iter().map(|item| item["item"].clone()).collect::<Vec<_>>()).to_string()
}

fn harness_gone_at(w: &Kamaji, id: &str) -> Value {
    w.state()["sessions"][id]["harness_gone_at"].clone()
}

fn orphaned(w: &Kamaji, command: Command, output: &Path) -> Command {
    let mut shell = Command::new("sh");
    shell
        .arg("-c")
        .arg(r#"program=$1; output=$2; shift 2; "$program" "$@" >"$output" 2>&1 &"#)
        .arg("sh")
        .arg(command.get_program())
        .arg(output)
        .args(command.get_args())
        .current_dir(&w.env.repo);
    for (key, value) in command.get_envs() {
        match value {
            Some(value) => shell.env(key, value),
            None => shell.env_remove(key),
        };
    }
    shell
}

fn arg_line_ends(w: &Kamaji, end: &str) -> bool {
    w.args().lines().any(|line| line.ends_with(end))
}

fn leftover_error() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        w.events("app", &[ev("todo", 5)]);
        w.watch_wait(&[]);
        w.fake("app", "exit", "5\n");
        w.fake("app", "err", "kamaji: HTTP 403 on todos\n");
        wait_for(5, || w.has_error("app"));
        let other = "session-other";
        w.events("app", &[ev("todo", 6)]);
        w.run(w.as_session(w.watch_command(&[]), other, w.session_pid()));
        let run = w.run(w.as_session(w.wait_command(), other, w.session_pid()));
        c.check(
            "leftover error does not go to a new session",
            format!("0 {}", ev("todo", 6)),
            format!("{} {}", run.code, norow(&run.out)),
        );
        let run = w.wait();
        c.check(
            "the error of an ended watch goes to the next wait of its session",
            "1 kamaji: hub watch app: HTTP 403 on todos",
            format!("{} {}", run.code, run.err),
        );
        c
    })
}

fn review_skip() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let review = format!("{}-review-5", w.author_key());
        let repo = format!("--repo {}", w.env.repo.display());
        w.events(&review, &[ev("comment", 5)]);
        w.watch(&["--review", "--pr", "5"]);
        w.watch(&[]);
        let skip = format!("{repo} --skip-pr 5");
        wait_for(10, || arg_line_ends(&w, &skip));
        c.check(
            "review: hub gets --skip-pr for the reviewed PR",
            "yes",
            yes_no(arg_line_ends(&w, &skip)),
        );
        c
    })
}

fn all_merged() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let author = w.author_key();
        w.events(&author, &[ev("ci", 5)]);
        w.watch_wait(&["--pr", "5"]);
        w.events(&author, &[ev("merged", 5)]);
        wait_for(5, || !w.has_watch(&author));
        c.check("all PRs merged: watch ends", "yes", w.watch_gone(&author));
        c.check(
            "all PRs merged: inbox waits for the client",
            norm(&ev("merged", 5)),
            w.inbox_of(&author),
        );
        let run = w.wait();
        c.check(
            "all PRs merged: the client takes the inbox",
            format!("0 {}", ev("merged", 5)),
            format!("{} {}", run.code, norow(&run.out)),
        );
        c
    })
}

fn watch_again() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::with_real_wait();
        let mut c = Checks::default();
        w.events("app", &[ev("todo", 5)]);
        w.watch_wait(&[]);
        w.events("app", &[ev("todo", 6)]);
        let started = Instant::now();
        let run = w.watch_wait(&[]);
        c.check(
            "watch of a key with a watch: one round now",
            format!("0 {} yes", ev("todo", 6)),
            format!(
                "{} {} {}",
                run.code,
                norow(&run.out),
                yes_no(started.elapsed().as_secs() <= 5)
            ),
        );
        c
    })
}

fn author_prs() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let author = w.author_key();
        w.watch(&["--pr", "5"]);
        w.watch(&["--pr", "5", "--pr", "6"]);
        c.check(
            "author: a new PR list refreshes the watch",
            "[5,6]",
            w.watch_of(&author)["prs"].to_string(),
        );
        w.watch(&[]);
        wait_for(10, || w.rounds_of("app") >= 2);
        let repo = format!("--repo {}", w.env.repo.display());
        c.check(
            "author: hub does not skip an author PR",
            "yes no",
            format!(
                "{} {}",
                yes_no(arg_line_ends(&w, &repo)),
                yes_no(w.args().contains("--skip-pr"))
            ),
        );
        c
    })
}

#[test]
fn leftover_error_does_not_go_to_a_new_session() {
    leftover_error().assert("leftover error does not go to a new session");
}

#[test]
fn the_error_of_an_ended_watch_goes_to_the_next_wait_of_its_session() {
    leftover_error().assert("the error of an ended watch goes to the next wait of its session");
}

#[test]
fn review_hub_gets_skip_pr_for_the_reviewed_pr() {
    review_skip().assert("review: hub gets --skip-pr for the reviewed PR");
}

#[test]
fn all_prs_merged_watch_ends() {
    all_merged().assert("all PRs merged: watch ends");
}

#[test]
fn all_prs_merged_inbox_waits_for_the_client() {
    all_merged().assert("all PRs merged: inbox waits for the client");
}

#[test]
fn all_prs_merged_the_client_takes_the_inbox() {
    all_merged().assert("all PRs merged: the client takes the inbox");
}

#[test]
fn all_prs_merged_the_report_after_a_sweep_has_the_merged_row() {
    let w = Kamaji::new();
    let author = w.author_key();
    w.events(&author, &[ev("comment", 5)]);
    w.watch_wait(&["--pr", "5"]);
    w.report("{}", &["--pr", "5"]);
    w.events(&author, &[ev("merged", 5)]);
    w.watch(&["--pr", "5"]);
    wait_for(5, || !w.has_watch(&author));
    let run = w.wait();
    w.local_rounds(2);

    let report = w.report("{}", &["--pr", "5", "--print"]);

    assert_eq!((run.code, norow(&run.out)), (0, ev("merged", 5)), "{}", run.err);
    assert!(report.out.contains("Merged"), "{}", report.out);
}

#[test]
fn watch_of_a_key_with_a_watch_one_round_now() {
    watch_again().assert("watch of a key with a watch: one round now");
}

#[test]
fn author_a_new_pr_list_refreshes_the_watch() {
    author_prs().assert("author: a new PR list refreshes the watch");
}

#[test]
fn author_hub_does_not_skip_an_author_pr() {
    author_prs().assert("author: hub does not skip an author PR");
}

#[test]
fn a_newer_waiter_replaces_the_older_one() {
    let w = Kamaji::new();
    assert_eq!(w.watch(&[]).code, 0);
    let older = w.start(w.wait_command());
    let first = wait_for(10, || w.waiting(&w.session_id()));
    let number = w.state()["waiters"][w.session_id()].clone();

    let newer = w.start(w.wait_command());
    let older = older.wait(10).expect("the older waiter exits");
    wait_for(10, || w.state()["waiters"][w.session_id()] != number);
    w.events("app", &[ev("todo", 5)]);
    let newer = newer.wait(10).expect("the newer waiter exits");

    assert!(first, "{}", w.state());
    assert_eq!((older.code, older.out.as_str(), older.err.as_str()), (0, "", ""));
    assert_eq!((newer.code, norow(&newer.out)), (0, ev("todo", 5)), "{}", newer.err);
}

#[test]
fn the_harness_process_ends_the_waiter_exits_0() {
    let w = Kamaji::new();
    assert_eq!(w.watch(&[]).code, 0);
    let harness = session();
    let waiter = w.start(w.as_session(w.wait_command(), &w.session_id(), harness.id()));
    let connected = wait_for(10, || w.waiting(&w.session_id()));

    end(harness);
    let run = waiter.wait(5).expect("the waiter exits in 5 seconds");

    assert!(connected, "{}", w.state());
    assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
}

#[test]
fn the_harness_process_ends_the_events_stay_in_the_inbox() {
    let w = Kamaji::new();
    assert_eq!(w.watch(&[]).code, 0);
    let harness = session();
    let mut command = w.as_session(w.wait_command(), &w.session_id(), harness.id());
    command.env("WATCH_CLIENT_TICK", "5");
    let waiter = w.start(command);
    let connected = wait_for(10, || w.waiting(&w.session_id()));

    end(harness);
    w.events("app", &[ev("todo", 5)]);
    let run = waiter.wait(10).expect("the waiter exits at its tick");

    assert!(connected, "{}", w.state());
    assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
    assert_eq!(w.inbox_of("app"), norm(&ev("todo", 5)));
}

#[test]
fn the_parent_of_the_waiter_ends_the_waiter_continues() {
    let w = Kamaji::new();
    assert_eq!(w.watch(&[]).code, 0);
    let output = w.env.dir.join("orphan.out");

    let status = orphaned(&w, w.wait_command(), &output).status().unwrap();
    let connected = wait_for(10, || w.waiting(&w.session_id()));
    sleep(4);
    let waiting = w.waiting(&w.session_id());
    w.events("app", &[ev("todo", 5)]);
    let delivered = wait_for(10, || {
        std::fs::read_to_string(&output).is_ok_and(|text| text.ends_with('\n'))
    });

    assert!(status.success());
    assert!(connected && waiting, "{}", w.state());
    assert!(delivered, "{}", w.log());
    let text = std::fs::read_to_string(&output).unwrap();
    assert_eq!(norow(text.trim_end()), ev("todo", 5));
}

#[test]
fn the_harness_process_comes_back_in_the_grace_period_the_inbox_stays() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_GRACE_SECONDS", "15");
    let id = w.session_id();
    let author = w.author_key();
    w.fake(&author, "state", r#"{"version": 6, "present": ["thread:d1"]}"#);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    let first = session();
    let waiter = w.start(w.as_session(w.wait_command(), &id, first.id()));
    wait_for(10, || w.waiting(&id));
    end(first);
    let away = wait_for(5, || !harness_gone_at(&w, &id).is_null());
    let exited = waiter.wait(5).map(|run| run.code);

    w.events(&author, &[iev("comment", 5, "thread:d1")]);
    let queued = wait_for(5, || !w.inbox_of(&author).is_empty());
    let hub = item_keys(&w.items_of("app"));
    let second = session();
    let run = w.run(w.as_session(w.wait_command(), &id, second.id()));

    assert!(away, "{}", w.state());
    assert_eq!(exited, Some(0));
    assert!(queued, "{}", w.state());
    assert_eq!(hub, "[]");
    assert_eq!(
        (run.code, norm(&norow(&run.out))),
        (0, norm(&iev("comment", 5, "thread:d1"))),
        "{}",
        run.err
    );
    assert!(w.has_watch(&author), "{}", w.log());
    assert_eq!(harness_gone_at(&w, &id), Value::Null);
    end(second);
}

#[test]
fn an_away_session_does_not_make_its_worktree_watching() {
    let w = Kamaji::new();
    let id = w.session_id();
    let author = w.author_key();
    let repo = w.env.repo.canonicalize().unwrap();
    w.fake(&author, "state", r#"{"version": 6, "present": []}"#);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    let first = session();
    let waiter = w.start(w.as_session(w.wait_command(), &id, first.id()));
    wait_for(10, || w.waiting(&id));
    let phase = || w.worktree_state(&repo)["works"][0]["phase"].clone();
    let watching = wait_for(10, || phase() == "watching");

    end(first);
    let away = wait_for(5, || !harness_gone_at(&w, &id).is_null());
    let exited = waiter.wait(5).map(|run| run.code);
    let left = wait_for(10, || phase() != "watching");

    assert!(watching, "{}", w.worktree_state(&repo));
    assert!(away, "{}", w.state());
    assert_eq!(exited, Some(0));
    assert!(left, "{}", w.worktree_state(&repo));
    assert!(w.has_watch(&author), "{}", w.log());
}

#[test]
fn no_waiter_comes_back_the_watches_end_after_the_grace_period() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_GRACE_SECONDS", "2");
    let id = w.session_id();
    let author = w.author_key();
    w.fake(&author, "state", r#"{"version": 6, "present": ["thread:d1"]}"#);
    w.events(&author, &[iev("comment", 5, "thread:d1")]);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    let harness = session();
    let run = w.run(w.as_session(w.wait_command(), &id, harness.id()));

    end(harness);
    let ended = wait_for(10, || !w.has_watch(&author));

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(ended, "{}", w.log());
    assert_eq!(w.state()["sessions"][&id], Value::Null);
    assert_eq!(item_keys(&w.items_of("app")), r#"["thread:d1"]"#);
}

#[test]
fn a_watch_with_no_waiter_ends_after_the_grace_period() {
    let mut w = Kamaji::new();
    w.env.set_env("KAMAJI_GRACE_SECONDS", "2");
    assert_eq!(w.watch(&[]).code, 0);

    let ended = wait_for(10, || !w.has_watch("app"));

    assert!(ended, "{}", w.log());
}

#[test]
fn the_worktree_is_gone_the_next_wait_gives_the_error() {
    let w = Kamaji::new();
    let wt = w.env.dir.join("wt");
    w.env.commit(&w.env.repo, "one");
    w.env
        .git(&w.env.repo, &["worktree", "add", "-q", "-b", "b", wt.to_str().unwrap()]);
    let mut command = w.watch_command(&[]);
    command.current_dir(&wt);
    assert_eq!(w.run(command).code, 0);
    let key = w.state()["watches"].as_object().unwrap().keys().next().unwrap().clone();

    std::fs::remove_dir_all(&wt).unwrap();
    let ended = wait_for(10, || {
        w.state()["watches"]
            .as_object()
            .is_some_and(|watches| watches.is_empty())
    });
    let run = w.wait();

    assert!(ended, "{}", w.log());
    assert_eq!(
        (run.code, run.err),
        (
            1,
            format!("kamaji: mine watch {key}: the worktree is gone: {}", wt.display())
        )
    );
}

#[test]
fn unwatch_of_a_different_live_session_exit_1() {
    let w = Kamaji::new();
    w.events("app", &[ev("todo", 5)]);
    assert_eq!(w.watch_wait(&[]).code, 0);
    let mut command = w.command();
    command.args([
        "unwatch",
        "--session",
        "session-other",
        "--repo",
        w.env.repo.to_str().unwrap(),
    ]);

    let run = w.run(command);

    assert_eq!(
        (run.code, run.err),
        (1, format!("kamaji: the watch app is of session {}", w.session_id()))
    );
    assert!(w.has_watch("app"));
}

#[test]
fn unwatch_of_an_away_session_exit_0() {
    let w = Kamaji::new();
    assert_eq!(w.watch(&[]).code, 0);
    let mut command = w.command();
    command.args([
        "unwatch",
        "--session",
        "session-other",
        "--repo",
        w.env.repo.to_str().unwrap(),
    ]);

    let run = w.run(command);

    assert_eq!((run.code, run.err.as_str()), (0, ""));
    assert!(!w.has_watch("app"));
}

#[test]
fn status_prints_away_for_an_away_session() {
    let w = Kamaji::new();
    assert_eq!(w.watch(&[]).code, 0);

    let status = w.client(&["status"]).out;

    let row: Vec<&str> = status.lines().filter(|line| line.starts_with("app\t")).collect();
    assert_eq!(row, ["app\thub\t-\taway\t0"], "{status}");
}

#[test]
fn watches_prints_the_watches_of_the_session_only() {
    let w = Kamaji::new();
    let repo = w.env.repo.to_str().unwrap();
    assert_eq!(w.watch(&[]).code, 0);
    assert_eq!(w.watch(&["--review", "--pr", "5"]).code, 0);
    let mut other = w.command();
    other.args([
        "watch",
        "--session",
        "session-other",
        "--repo",
        repo,
        "--review",
        "--pr",
        "6",
    ]);
    assert_eq!(w.run(other).code, 0);

    let run = w.client(&["watches", "--session", &w.session_id()]);

    let expected = format!("hub\t{repo}\t-\ntheirs\t{repo}\t5");
    assert_eq!((run.code, run.out, run.err.as_str()), (0, expected, ""));
}

#[test]
fn watches_prints_nothing_and_starts_no_daemon_for_a_session_with_no_watch() {
    let w = Kamaji::new();

    let run = w.client(&["watches", "--session", &w.session_id()]);

    assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
    assert_eq!(w.daemon_pid(), None);
}

#[test]
fn a_session_goes_away_when_a_different_process_has_its_harness_pid_after_a_restart() {
    let w = Kamaji::new();
    let id = w.session_id();
    let author = w.author_key();
    let repo = w.env.repo.canonicalize().unwrap();
    w.fake(&author, "state", r#"{"version": 6, "present": []}"#);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    let first = session();
    let waiter = w.start(w.as_session(w.wait_command(), &id, first.id()));
    wait_for(10, || w.waiting(&id));
    let phase = || w.worktree_state(&repo)["works"][0]["phase"].clone();
    let watching = wait_for(10, || phase() == "watching");

    w.kill_daemon();
    end(first);
    drop(waiter);
    // macOS gives no way to choose a PID: the file gets the PID of a process that started later.
    let other = session();
    let file = w.kamaji.join(format!("sessions/{id}.json"));
    let mut state: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    state["harness_pid"] = json!(other.id());
    std::fs::write(&file, state.to_string()).unwrap();
    let mut follower = w.follower(&w.env.repo);
    let away = wait_for(5, || !harness_gone_at(&w, &id).is_null());
    let left = wait_for(5, || phase() != "watching");

    let _ = follower.kill();
    let _ = follower.wait();
    end(other);
    assert!(watching);
    assert!(away, "{}", w.state());
    assert!(left, "{}", w.worktree_state(&repo));
}
