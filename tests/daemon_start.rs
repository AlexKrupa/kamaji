//! The watches that the daemon starts and ends from the state of the work.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use support::daemon::{Background, Kamaji, end, ev, norow, session, wait_for};

const NO_PR: &str = r#"{"name":"main","ups":[{"name":"b"}]}
{"name":"b","current":true,"down":{"name":"main"}}
"#;

const PR_12: &str = r#"{"name":"main","ups":[{"name":"b"}]}
{"name":"b","current":true,"down":{"name":"main"},"change":{"id":"!12","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/12"}}
"#;

/// A linked worktree on branch `b` with the role `mine` and a work, as `work-start.sh` makes it.
fn mine_worktree(w: &Kamaji, spice: &str) -> PathBuf {
    let wt = w.env.dir.join("wt");
    w.env.commit(&w.env.repo, "one");
    w.env
        .git(&w.env.repo, &["worktree", "add", "-q", "-b", "b", wt.to_str().unwrap()]);
    w.env.git(&w.env.repo, &["update-ref", "refs/spice/data", "HEAD"]);
    w.env.fake_spice(&wt, spice);
    assert_eq!(w.client_in(&wt, &["work"]).code, 0);
    assert_eq!(w.client_in(&wt, &["role", "mine"]).code, 0);
    wt
}

/// git-spice gives PR 12 for branch `b`, and a commit makes the local round read it.
fn open_pr(w: &Kamaji, wt: &Path) {
    w.env.fake_spice(wt, PR_12);
    w.env.commit(wt, "two");
}

fn author_key(folder: &Path) -> String {
    format!("app-{}", support::hash12(folder))
}

fn wait_command_in(w: &Kamaji, id: &str, pid: u32, dir: &Path) -> Command {
    let mut command = w.as_session(w.wait_command(), id, pid);
    command.args(["--dir", dir.to_str().unwrap()]);
    command
}

fn wait_in(w: &Kamaji, dir: &Path) -> Background {
    w.start(wait_command_in(w, &w.session_id(), w.session_pid(), dir))
}

fn command_in(w: &Kamaji, folder: &Path, args: &[&str]) -> Command {
    let mut command = w.command();
    command.current_dir(folder).args(args);
    command
}

fn session_keys(w: &Kamaji, id: &str) -> Vec<String> {
    let watches = w.state()["watches"].as_object().cloned().unwrap_or_default();
    watches
        .into_iter()
        .filter(|(_, watch)| watch["session"] == json!(id))
        .map(|(key, _)| key)
        .collect()
}

fn started_line(w: &Kamaji, key: &str, role: &str, file: &str) -> String {
    let file = w.root().join("references").join(file);
    format!(
        r#"{{"kind":"watch-started","key":"{key}","role":"{role}","role_file":"{}"}}"#,
        file.display()
    )
}

fn active_work(w: &Kamaji, folder: &Path) -> Value {
    let works = w.worktree_state(folder)["works"].clone();
    works
        .as_array()
        .and_then(|works| works.last().cloned())
        .unwrap_or(Value::Null)
}

/// The session waits in a `mine` worktree with no PR, and the watch starts when the PR opens.
fn started_mine(w: &Kamaji) -> (PathBuf, String) {
    let wt = mine_worktree(w, NO_PR);
    w.local_rounds(2);
    let waiter = wait_in(w, &wt);
    wait_for(5, || w.waiting(&w.session_id()));
    w.local_rounds(2);
    assert!(waiter.running(), "a wait with no watch in a managed worktree waits");
    assert_eq!(
        session_keys(w, &w.session_id()),
        Vec::<String>::new(),
        "no PR, no watch"
    );

    open_pr(w, &wt);
    let run = waiter.wait(10).expect("the start ends the wait");

    let key = author_key(&wt);
    assert_eq!(
        (run.code, run.out),
        (0, started_line(w, &key, "mine", "author.md")),
        "{}",
        run.err
    );
    (wt, key)
}

#[test]
fn a_mine_watch_starts_at_the_first_open_pr_with_the_key_of_the_watch_command() {
    let w = Kamaji::new();

    let (_, key) = started_mine(&w);

    let watch = w.watch_of(&key);
    assert_eq!(
        (&watch["role"], &watch["prs"], &watch["session"], &watch["events"]),
        (&json!("mine"), &json!([]), &json!(w.session_id()), &Value::Null),
        "{watch}"
    );
}

#[test]
fn a_bot_watch_starts_with_the_review_key_of_the_open_pr() {
    let w = Kamaji::new();
    let wt = mine_worktree(&w, PR_12);
    assert_eq!(w.client_in(&wt, &["role", "bot"]).code, 0);

    let run = w.run(wait_command_in(&w, &w.session_id(), w.session_pid(), &wt));

    let key = format!("{}-review-12", author_key(&wt));
    assert_eq!(
        (run.code, run.out),
        (0, started_line(&w, &key, "bot", "bot.md")),
        "{}",
        run.err
    );
    assert_eq!(w.watch_of(&key)["prs"], json!([12]));
}

#[test]
fn a_plain_unwatch_ends_the_review_key_watch_of_the_session_in_the_worktree() {
    let w = Kamaji::new();
    let wt = mine_worktree(&w, PR_12);
    assert_eq!(w.client_in(&wt, &["role", "bot"]).code, 0);
    let id = w.session_id();
    let started = w.run(wait_command_in(&w, &id, w.session_pid(), &wt));
    let key = format!("{}-review-12", author_key(&wt));
    let had = w.has_watch(&key);

    let run = w.run(command_in(&w, &wt, &["unwatch", "--session", &id]));

    assert_eq!(started.code, 0, "{}", started.err);
    assert!(had, "{}", w.state()["watches"]);
    assert_eq!(run.code, 0, "{}", run.err);
    assert!(!w.has_watch(&key), "{}", w.state()["watches"]);
    assert_eq!(active_work(&w, &wt)["stop_mark"], json!(true));
}

#[test]
fn a_wait_outside_the_managed_worktrees_gives_no_watch_and_no_session_file() {
    let w = Kamaji::new();
    mine_worktree(&w, PR_12);
    let other = w.env.dir.join("other");
    w.env.git_repo(&other, "https://gitlab.example.com/group/sub/other.git");

    let run = w.run(wait_command_in(&w, &w.session_id(), w.session_pid(), &other));

    assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
    let file = w.kamaji.join(format!("sessions/{}.json", w.session_id()));
    assert!(!file.exists(), "{}", w.state());
}

#[test]
fn the_daemon_takes_no_key_from_a_live_watch_of_another_session() {
    let w = Kamaji::new();
    let wt = mine_worktree(&w, PR_12);
    assert_eq!(
        w.run(command_in(&w, &wt, &["watch", "--session", &w.session_id()]))
            .code,
        0
    );
    let mut first = w.wait_command();
    first.current_dir(&wt);
    let first = w.start(first);
    let other = session();
    let id = format!("session-{}", other.id());

    let second = w.start(wait_command_in(&w, &id, other.id(), &wt));
    wait_for(5, || w.waiting(&id));
    w.local_rounds(3);

    assert!(second.running(), "{}", w.state()["sessions"]);
    assert_eq!(w.watch_of(&author_key(&wt))["session"], json!(w.session_id()));
    assert!(first.running());
    end(other);
}

#[test]
fn the_daemon_takes_no_key_from_a_session_that_a_resume_made_away() {
    let w = Kamaji::new();
    let wt = mine_worktree(&w, PR_12);
    assert_eq!(
        w.run(command_in(&w, &wt, &["watch", "--session", &w.session_id()]))
            .code,
        0
    );
    let first = wait_in(&w, &wt);
    wait_for(5, || w.waiting(&w.session_id()));

    let resumed = w.start(wait_command_in(&w, "resumed", w.session_pid(), &wt));
    wait_for(5, || w.waiting("resumed"));
    w.local_rounds(3);

    assert!(first.wait(10).is_some(), "the waiter of the old ID exits");
    assert!(resumed.running(), "{}", w.state()["sessions"]);
    assert_eq!(w.watch_of(&author_key(&wt))["session"], json!(w.session_id()));
    assert_eq!(session_keys(&w, "resumed"), Vec::<String>::new());
}

#[test]
fn the_watch_ends_after_its_prs_end_and_the_results_stay_until_the_next_wait_after_a_report() {
    let w = Kamaji::new();
    let (wt, key) = started_mine(&w);
    w.events(&key, &[ev("merged", 12)]);
    let ended = wait_for(10, || !w.has_watch(&key));

    let delivery = w.run(wait_command_in(&w, &w.session_id(), w.session_pid(), &wt));
    let rows = w.kamaji.join(format!("items/{key}.rows"));
    let unreported = wait_in(&w, &wt);
    wait_for(5, || w.waiting(&w.session_id()));
    w.local_rounds(3);
    let report = w.report("{}", &["--repo", wt.to_str().unwrap(), "--print"]);
    let kept = rows.exists();
    let next = wait_in(&w, &wt);
    wait_for(5, || w.waiting(&w.session_id()));
    w.local_rounds(3);

    assert!(ended, "{}", w.log());
    assert_eq!(
        (delivery.code, norow(&delivery.out)),
        (0, ev("merged", 12)),
        "{}",
        delivery.err
    );
    assert!(report.out.contains("Merged"), "{}", report.out);
    assert!(kept, "the report rows stay until the next wait");
    assert!(!rows.exists(), "the next wait after the report removes the results");
    assert!(!w.has_watch(&key), "no new start for an ended PR");
    assert!(unreported.wait(10).is_some(), "the newer waiter replaces the older one");
    assert!(next.running());
}

#[test]
fn a_watch_that_ends_with_an_error_does_not_start_again() {
    let w = Kamaji::new();
    let (wt, key) = started_mine(&w);
    w.fake(&key, "err", "kamaji: HTTP 403 on todos\n");
    w.fake(&key, "exit", "5\n");
    let ended = wait_for(10, || !w.has_watch(&key));

    let delivery = w.run(wait_command_in(&w, &w.session_id(), w.session_pid(), &wt));
    let next = wait_in(&w, &wt);
    wait_for(5, || w.waiting(&w.session_id()));
    w.local_rounds(3);

    assert!(ended, "{}", w.log());
    assert_eq!(delivery.code, 1, "{}", delivery.out);
    assert!(!w.has_watch(&key), "{}", w.log());
    assert_eq!(active_work(&w, &wt)["stop_mark"], json!(true));
    assert!(next.running());
}

#[test]
fn a_stop_mark_blocks_the_start_also_after_a_restart_and_watch_removes_it() {
    let w = Kamaji::new();
    let wt = mine_worktree(&w, NO_PR);
    let id = w.session_id();
    assert_eq!(w.run(command_in(&w, &wt, &["unwatch", "--session", &id])).code, 0);
    let marked = active_work(&w, &wt)["stop_mark"].clone();
    w.stop_daemon();

    open_pr(&w, &wt);
    let waiter = wait_in(&w, &wt);
    wait_for(5, || w.waiting(&id));
    w.local_rounds(3);
    let blocked = session_keys(&w, &id);
    assert_eq!(w.run(command_in(&w, &wt, &["watch", "--session", &id])).code, 0);

    assert_eq!(marked, json!(true));
    assert_eq!(blocked, Vec::<String>::new(), "{}", w.log());
    assert_eq!(session_keys(&w, &id), [author_key(&wt)]);
    assert_eq!(active_work(&w, &wt)["stop_mark"], Value::Null, "watch removes the mark");
    assert!(waiter.running());
}

#[test]
fn a_stop_mark_blocks_the_start_also_after_a_format_change() {
    let w = Kamaji::new();
    let wt = mine_worktree(&w, PR_12);
    let id = w.session_id();
    assert_eq!(w.run(command_in(&w, &wt, &["unwatch", "--session", &id])).code, 0);
    w.stop_daemon();
    std::fs::write(w.kamaji.join("format"), "5\n").unwrap();

    let waiter = wait_in(&w, &wt);
    wait_for(5, || w.waiting(&id));
    w.local_rounds(3);

    assert_eq!(w.log_count("state reset: format 5 to 6"), 1, "{}", w.log());
    assert_eq!(active_work(&w, &wt)["stop_mark"], json!(true));
    assert_eq!(session_keys(&w, &id), Vec::<String>::new(), "{}", w.log());
    assert!(waiter.running());
}

#[test]
fn an_ended_pr_gets_no_new_watch_after_a_format_change() {
    let w = Kamaji::new();
    let (wt, key) = started_mine(&w);
    w.events(&key, &[ev("merged", 12)]);
    assert!(wait_for(10, || !w.has_watch(&key)), "{}", w.log());
    assert_eq!(
        w.run(wait_command_in(&w, &w.session_id(), w.session_pid(), &wt)).code,
        0
    );
    w.stop_daemon();
    std::fs::write(w.kamaji.join("format"), "5\n").unwrap();

    let waiter = wait_in(&w, &wt);
    wait_for(5, || w.waiting(&w.session_id()));
    w.local_rounds(3);

    assert_eq!(w.log_count("state reset: format 5 to 6"), 1, "{}", w.log());
    assert!(!w.has_watch(&key), "{}", w.log());
    assert_eq!(w.worktree_state(&wt)["ended"], json!([12]));
    assert!(waiter.running());
}

#[test]
fn a_watch_with_no_open_pr_gets_the_events_when_the_pr_opens() {
    let w = Kamaji::new();
    let wt = mine_worktree(&w, NO_PR);
    let id = w.session_id();
    assert_eq!(w.run(command_in(&w, &wt, &["unwatch", "--session", &id])).code, 0);
    assert_eq!(w.run(command_in(&w, &wt, &["watch", "--session", &id])).code, 0);
    let key = author_key(&wt);

    open_pr(&w, &wt);
    w.events(&key, &[ev("comment", 12)]);
    let run = w.run(wait_command_in(&w, &id, w.session_pid(), &wt));

    assert_eq!((run.code, norow(&run.out)), (0, ev("comment", 12)), "{}", run.err);
}

/// A review worktree on branch `b` with the role `theirs`, and the lookup of PR 20.
fn theirs_worktree(w: &Kamaji) -> PathBuf {
    let wb = w.env.dir.join("wb");
    w.env.commit(&w.env.repo, "one");
    w.env
        .git(&w.env.repo, &["worktree", "add", "-q", "-b", "b", wb.to_str().unwrap()]);
    std::fs::write(w.events.join("lookup-b"), "20\n").unwrap();
    assert_eq!(w.client_in(&wb, &["work"]).code, 0);
    assert_eq!(w.client_in(&wb, &["role", "theirs"]).code, 0);
    wb
}

#[test]
fn a_theirs_watch_starts_at_an_open_pr_with_no_review_and_no_earlier_state() {
    let w = Kamaji::new();
    let wb = theirs_worktree(&w);
    let key = format!("{}-review-20", author_key(&wb));
    w.env.write_forge_state(&key, r#"{"version": 6, "prs": {}}"#);

    let run = wait_in(&w, &wb).wait(10).expect("the start ends the wait");

    assert_eq!(
        (run.code, run.out),
        (0, started_line(&w, &key, "theirs", "review.md")),
        "{}",
        run.err
    );
    let watch = w.watch_of(&key);
    assert_eq!(
        (&watch["role"], &watch["prs"]),
        (&json!("theirs"), &json!([20])),
        "{watch}"
    );
    assert!(
        !w.env.forge_state(&key).exists(),
        "the first start deletes the earlier state"
    );
}

#[test]
fn a_wait_in_a_worktree_with_an_unknown_pr_starts_the_lookup_at_once() {
    let w = Kamaji::with_real_wait();
    w.env.commit(&w.env.repo, "one");
    let follow = w.follower(&w.env.dir);
    assert_eq!(w.client(&["status"]).code, 0);
    w.managed_rounds(1);
    let wb = w.env.dir.join("wb");
    w.env
        .git(&w.env.repo, &["worktree", "add", "-q", "-b", "b", wb.to_str().unwrap()]);
    std::fs::write(w.events.join("lookup-b"), "20\n").unwrap();
    assert_eq!(w.client_in(&wb, &["work"]).code, 0);
    assert_eq!(w.client_in(&wb, &["role", "bot"]).code, 0);
    w.local_rounds(2);

    let run = w.run(wait_command_in(&w, &w.session_id(), w.session_pid(), &wb));

    let key = format!("{}-review-20", author_key(&wb));
    assert_eq!(
        (run.code, run.out),
        (0, started_line(&w, &key, "bot", "bot.md")),
        "{}",
        w.log()
    );
    end(follow);
}

#[test]
fn only_the_session_of_role_hub_gets_the_hub_watch() {
    let w = Kamaji::new();
    let id = w.session_id();

    let role = w.client(&["role", "hub", "--session", &id]);
    let other = session();
    let other_id = format!("session-{}", other.id());
    let second = w.start(wait_command_in(&w, &other_id, other.id(), &w.env.repo));
    wait_for(5, || w.waiting(&other_id));
    w.local_rounds(3);
    let first = w.run(wait_command_in(&w, &id, w.session_pid(), &w.env.repo));

    assert_eq!(role.code, 0, "{}", role.err);
    let watch = w.watch_of("app");
    assert_eq!(
        (&watch["role"], &watch["session"]),
        (&json!("hub"), &json!(id)),
        "{watch}"
    );
    assert_eq!(watch["hub_mode"], Value::Null, "auto mode");
    assert_eq!((first.code, first.out), (0, started_line(&w, "app", "hub", "hub.md")));
    assert!(second.running(), "another session in the main worktree gets nothing");
    assert_eq!(session_keys(&w, &other_id), Vec::<String>::new());
    end(other);
}

#[test]
fn role_hub_with_manual_gives_the_manual_mode() {
    let w = Kamaji::new();
    let id = w.session_id();

    let role = w.client(&["role", "hub", "--session", &id, "--manual"]);

    assert_eq!(role.code, 0, "{}", role.err);
    assert_eq!(w.watch_of("app")["hub_mode"], json!("manual"));
}

#[test]
fn role_flags_apply_only_to_the_hub() {
    let w = Kamaji::new();

    let run = w.client(&["role", "mine", "--session", "s"]);

    assert_eq!(
        (run.code, run.err.as_str()),
        (1, "kamaji: --session and --manual apply only to the hub role, not mine")
    );
}

#[test]
fn role_hub_again_with_a_new_mode_starts_the_hub_watch_again() {
    let w = Kamaji::new();
    let id = w.session_id();
    assert_eq!(w.client(&["role", "hub", "--session", &id]).code, 0);
    let auto = w.watch_of("app")["hub_mode"].clone();

    let role = w.client(&["role", "hub", "--session", &id, "--manual"]);

    assert_eq!(role.code, 0, "{}", role.err);
    assert_eq!(auto, Value::Null);
    assert_eq!(w.watch_of("app")["hub_mode"], json!("manual"));
}

#[test]
fn an_inherit_wait_after_clear_moves_the_hub_session_and_its_watch() {
    let w = Kamaji::new();
    let id = w.session_id();
    assert_eq!(w.client(&["role", "hub", "--session", &id]).code, 0);
    let first = w.run(wait_command_in(&w, &id, w.session_pid(), &w.env.repo));
    let mut inherit = wait_command_in(&w, "cleared", w.session_pid(), &w.env.repo);
    inherit.arg("--inherit-watches");

    let cleared = w.start(inherit);
    wait_for(5, || w.waiting("cleared"));
    w.local_rounds(2);

    assert_eq!((first.code, first.out), (0, started_line(&w, "app", "hub", "hub.md")));
    assert_eq!(w.worktree_state(&w.env.repo)["hub"]["session"], json!("cleared"));
    assert_eq!(w.watch_of("app")["session"], json!("cleared"));
    assert!(cleared.running(), "the hub watch moves with no new start");
}

#[test]
fn each_wait_with_a_folder_updates_the_link_of_the_session() {
    let w = Kamaji::new();
    let wt = mine_worktree(&w, NO_PR);
    let id = w.session_id();
    let linked = wait_in(&w, &wt);
    wait_for(5, || w.waiting(&id));
    let link = w.state()["sessions"][&id]["worktree"].clone();

    let outside = w.run(wait_command_in(&w, &id, w.session_pid(), &w.env.dir));

    assert_eq!(link, json!(wt.canonicalize().unwrap()));
    assert!(linked.wait(10).is_some(), "the newer waiter replaces the first");
    assert_eq!((outside.code, outside.out.as_str()), (0, ""), "{}", outside.err);
    assert_eq!(w.state()["sessions"][&id]["worktree"], Value::Null);
}

#[test]
fn a_watch_that_ended_before_the_next_wait_gives_no_watch_started_line() {
    let w = Kamaji::new();
    let id = w.session_id();
    assert_eq!(w.client(&["role", "hub", "--session", &id]).code, 0);
    assert_eq!(
        w.run(command_in(&w, &w.env.repo, &["unwatch", "--session", &id])).code,
        0
    );

    let waiter = wait_in(&w, &w.env.repo);
    wait_for(5, || w.waiting(&id));

    assert!(waiter.running(), "{}", w.state()["sessions"]);
    assert!(!w.has_watch("app"));
}
