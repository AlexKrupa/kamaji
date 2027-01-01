mod support;

use std::io::{BufRead, Write};
use std::process::Command;
use std::time::Instant;

use serde_json::{Value, json};
use support::daemon::{Kamaji, end, ev, norow, wait_for};

fn raw_request(w: &Kamaji, request: &Value) -> Value {
    let mut stream = std::os::unix::net::UnixStream::connect(w.kamaji.join("daemon.sock")).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(15)))
        .unwrap();
    stream.write_all(format!("{request}\n").as_bytes()).unwrap();
    let mut answer = String::new();
    std::io::BufReader::new(&stream).read_line(&mut answer).unwrap();
    serde_json::from_str(&answer).unwrap()
}

#[test]
fn a_client_that_closes_during_the_send_leaves_the_events_for_the_next_wait() {
    let w = Kamaji::with_real_wait();
    // The delivery is larger than the socket buffer: the send blocks until the client closes.
    let large = "x".repeat(1_000_000);
    let events = [
        ev("todo", 5).replace(r#""detail":"d""#, &format!(r#""detail":"{large}""#)),
        ev("todo", 6),
    ];
    w.events("app", &events);
    assert_eq!(w.watch(&[]).code, 0);
    assert!(wait_for(10, || !w.inbox_of("app").is_empty()), "{}", w.log());

    let request = json!({"type": "wait", "session": w.session_id(), "harness_pid": w.session_pid()});
    let mut stream = std::os::unix::net::UnixStream::connect(w.kamaji.join("daemon.sock")).unwrap();
    stream.write_all(format!("{request}\n").as_bytes()).unwrap();
    let taken = wait_for(10, || w.inbox_of("app").is_empty());
    drop(stream);
    let run = w.wait();

    assert!(taken, "the daemon did not start the send");
    assert_eq!(run.code, 0, "{}", run.err);
    assert!(
        norow(&run.out) == events.join("\n"),
        "{} bytes, {} lines",
        run.out.len(),
        run.out.lines().count()
    );
}

#[test]
fn a_report_has_no_events_of_a_failed_send() {
    let w = Kamaji::with_real_wait();
    let author = w.author_key();
    w.events(&author, &[ev("pushed", 5)]);
    w.watch_wait(&["--pr", "5"]);
    // The delivery is larger than the socket buffer: the send blocks until the client closes.
    let large = "x".repeat(1_000_000);
    let comment = ev("own-comment", 5).replace(r#""detail":"d""#, &format!(r#""detail":"{large}""#));
    w.events(&author, &[comment]);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    assert!(wait_for(10, || !w.inbox_of(&author).is_empty()), "{}", w.log());

    let request = json!({"type": "wait", "session": w.session_id(), "harness_pid": w.session_pid()});
    let mut stream = std::os::unix::net::UnixStream::connect(w.kamaji.join("daemon.sock")).unwrap();
    stream.write_all(format!("{request}\n").as_bytes()).unwrap();
    let taken = wait_for(10, || w.inbox_of(&author).is_empty());
    drop(stream);
    let is_back = wait_for(10, || !w.inbox_of(&author).is_empty());
    let report = reported(&w);

    assert!(taken && is_back, "{}", w.log());
    assert_eq!(report, ["New commits"]);
}

/// The text of the rows in the report of the author watch, with no row ids.
fn reported(w: &Kamaji) -> Vec<String> {
    let run = w.report("{}", &["--pr", "5", "--print"]);
    assert_eq!(run.code, 0, "{}", run.out);
    run.out
        .lines()
        .filter(|line| line.starts_with("| ") && !line.starts_with("| #") && !line.starts_with("| --"))
        .map(|line| line.split('|').nth(3).unwrap().trim().to_string())
        .collect()
}

#[test]
fn a_report_has_the_events_of_all_deliveries_since_the_last_report() {
    let w = Kamaji::new();
    let author = w.author_key();
    w.events(&author, &[ev("own-comment", 5)]);
    let first = w.watch_wait(&["--pr", "5"]);
    w.events(&author, &[ev("pushed", 5)]);
    let second = w.watch_wait(&["--pr", "5"]);

    let both = reported(&w);
    let again = reported(&w);
    w.events(&author, &[ev("merged", 5)]);
    let third = w.watch_wait(&["--pr", "5"]);
    let after = reported(&w);

    assert_eq!(norow(&first.out), ev("own-comment", 5));
    assert_eq!(norow(&second.out), ev("pushed", 5));
    assert_eq!(norow(&third.out), ev("merged", 5));
    assert_eq!(both, [r#"Your comment: "d""#, "New commits"]);
    assert_eq!(again, both);
    assert_eq!(after, ["Merged"]);
}

#[test]
fn a_report_has_the_events_of_an_ended_watch_after_more_waits() {
    let w = Kamaji::new();
    let author = w.author_key();
    w.events(&author, &[ev("merged", 5)]);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    assert!(wait_for(10, || !w.has_watch(&author)), "{}", w.log());
    let merged = w.wait();
    let empty = w.wait();
    w.local_rounds(2);

    let report = reported(&w);
    w.wait();
    let swept = wait_for(10, || w.log().contains("results of an ended watch removed"));

    assert_eq!(norow(&merged.out), ev("merged", 5));
    assert_eq!(empty.out, "");
    assert_eq!(report, ["Merged"]);
    assert!(swept, "{}", w.log());
}

#[test]
fn a_report_has_the_events_of_an_ended_watch_and_of_the_next_watch_of_its_key() {
    let w = Kamaji::new();
    let author = w.author_key();
    w.events(&author, &[ev("merged", 5)]);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    assert!(wait_for(10, || !w.has_watch(&author)), "{}", w.log());
    let merged = w.wait();
    w.events(&author, &[ev("pushed", 5)]);
    let pushed = w.watch_wait(&["--pr", "5"]);

    let report = reported(&w);

    assert_eq!(norow(&merged.out), ev("merged", 5));
    assert_eq!(norow(&pushed.out), ev("pushed", 5));
    assert_eq!(report, ["Merged", "New commits"]);
}

#[test]
fn watch_exits_0_at_once_and_writes_the_watch_with_the_session() {
    let w = Kamaji::with_real_wait();
    let started = Instant::now();

    let run = w.watch(&[]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(started.elapsed().as_secs() <= 10, "{:?}", started.elapsed());
    let watch = w.watch_of("app");
    assert_eq!(watch["session"], json!(w.session_id()), "{watch}");
    assert!(watch.get("session_pid").is_none(), "{watch}");
}

#[test]
fn watch_reset_deletes_the_forge_state() {
    let w = Kamaji::new();
    w.env.write_forge_state("app", r#"{"version": 6, "todos": []}"#);
    w.fake("app", "sleep", "5");

    let run = w.watch(&["--reset"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(!w.env.forge_state("app").exists());
}

#[test]
fn review_watch_has_the_theirs_role_with_no_worktree_role_and_the_mine_role_in_a_mine_worktree() {
    let w = Kamaji::new();
    let review = format!("{}-review-5", w.author_key());
    w.fake(&review, "sleep", "5");
    assert_eq!(w.watch(&["--review", "--pr", "5"]).code, 0);
    let no_role = w.watch_of(&review)["role"].clone();
    assert_eq!(w.client_in(&w.env.repo, &["role", "mine"]).code, 0);

    assert_eq!(w.watch(&["--review", "--pr", "5"]).code, 0);

    assert_eq!(no_role, "theirs");
    assert_eq!(w.watch_of(&review)["role"], "mine", "{}", w.state()["watches"]);
}

#[test]
fn watch_with_no_review_in_a_mine_worktree_has_the_mine_role() {
    let w = Kamaji::new();
    w.fake(&w.author_key(), "sleep", "5");
    assert_eq!(w.client_in(&w.env.repo, &["role", "mine"]).code, 0);

    assert_eq!(w.watch(&["--pr", "5"]).code, 0);

    assert_eq!(w.watch_of(&w.author_key())["role"], "mine", "{}", w.state()["watches"]);
}

#[test]
fn wait_gives_the_events_of_all_keys_of_the_session_with_key_and_role() {
    let w = Kamaji::new();
    let review = format!("{}-review-5", w.author_key());
    w.events("app", &[ev("todo", 6)]);
    w.events(&review, &[ev("comment", 5)]);
    assert_eq!(w.watch(&[]).code, 0);
    assert_eq!(w.watch(&["--review", "--pr", "5"]).code, 0);
    let filled = wait_for(10, || !w.inbox_of("app").is_empty() && !w.inbox_of(&review).is_empty());
    let role = w.state()["watches"][&review]["role"].clone();

    let run = w.wait();

    assert!(filled, "{}", w.state()["inbox"]);
    assert_eq!(role, json!("theirs"));
    let lines: Vec<&str> = run.out.lines().collect();
    assert_eq!((run.code, lines.len()), (0, 2), "{}\n{}", run.out, run.err);
    assert!(
        lines[0].starts_with(r#"{"key":"app","role":"hub","kind":"todo""#),
        "{}",
        lines[0]
    );
    let prefix = format!(r#"{{"key":"{review}","role":"theirs","kind":"comment""#);
    assert!(lines[1].starts_with(&prefix), "{}", lines[1]);
}

#[test]
fn wait_with_no_watch_exits_0_with_no_output_and_starts_no_daemon() {
    let w = Kamaji::new();
    let started = Instant::now();

    let run = w.run(w.as_session(w.wait_command(), "new-session", w.session_pid()));

    assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
    assert!(started.elapsed().as_secs() <= 10, "{:?}", started.elapsed());
    assert_eq!(w.daemon_pid(), None);
}

#[test]
fn wait_of_a_session_with_no_watch_writes_no_session_file() {
    let w = Kamaji::new();
    assert_eq!(w.watch(&[]).code, 0);

    let run = w.run(w.as_session(w.wait_command(), "new-session", w.session_pid()));

    assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
    assert!(!w.kamaji.join("sessions/new-session.json").exists(), "{}", w.state());
}

#[test]
fn wait_after_a_permanent_error_exits_1_with_the_error_text() {
    let w = Kamaji::new();
    w.fake("app", "exit", "5\n");
    w.fake("app", "err", "kamaji: HTTP 403 on todos\n");
    assert_eq!(w.watch(&[]).code, 0);

    let first = w.wait();
    let second = w.wait();

    assert_eq!(
        (first.code, first.err.as_str()),
        (1, "kamaji: hub watch app: HTTP 403 on todos")
    );
    assert_eq!((second.code, second.out.as_str(), second.err.as_str()), (0, "", ""));
}

#[test]
fn wait_after_an_error_with_events_in_the_inbox_gives_the_error_then_the_events() {
    let w = Kamaji::new();
    w.events("app", &[ev("todo", 5)]);
    assert_eq!(w.watch(&[]).code, 0);
    let filled = wait_for(10, || !w.inbox_of("app").is_empty());
    w.fake("app", "err", "kamaji: HTTP 403 on todos\n");
    w.fake("app", "exit", "5\n");
    let ended = wait_for(10, || !w.has_watch("app"));

    let first = w.wait();
    let second = w.wait();

    assert!(filled && ended, "{}", w.log());
    assert_eq!(
        (first.code, first.err.as_str()),
        (1, "kamaji: hub watch app: HTTP 403 on todos")
    );
    assert_eq!((second.code, norow(&second.out)), (0, ev("todo", 5)), "{}", second.err);
}

#[test]
fn wait_after_all_prs_merged_gives_the_merged_events() {
    let w = Kamaji::new();
    let author = w.author_key();
    w.events(&author, &[ev("merged", 5)]);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    let ended = wait_for(10, || !w.has_watch(&author));

    let first = w.wait();
    let second = w.wait();

    assert!(ended, "{}", w.log());
    assert_eq!((first.code, norow(&first.out)), (0, ev("merged", 5)), "{}", first.err);
    assert_eq!((second.code, second.out.as_str(), second.err.as_str()), (0, "", ""));
}

#[test]
fn wait_adds_no_repo() {
    let w = Kamaji::new();
    let other = w.env.dir.join("other");
    w.env.git_repo(&other, "https://gitlab.example.com/group/sub/other.git");
    let mut command = w.wait_command();
    command.current_dir(&other);

    let run = w.run(command);

    assert_eq!(run.code, 0, "{}", run.err);
    let repos = std::fs::read_to_string(w.kamaji.join("repos.json")).unwrap_or_default();
    assert!(!repos.contains(other.to_str().unwrap()), "{repos}");
}

#[test]
fn session_id_with_a_slash_is_an_error() {
    let w = Kamaji::new();

    let run = w.run(w.as_session(w.watch_command(&[]), "a/b", w.session_pid()));

    assert_eq!((run.code, run.err.as_str()), (1, "kamaji: --session needs an ID"));
}

#[test]
fn the_daemon_answers_a_request_with_a_bad_session_id_with_the_error() {
    let w = Kamaji::new();
    let follow = w.follower(&w.env.dir);
    let requests = [
        json!({"type": "wait", "session": "../x", "harness_pid": w.session_pid()}),
        json!({
            "type": "watch", "key": "app", "slug": "app", "repo": w.env.repo, "role": "hub", "prs": [],
            "interval": 1, "session": "../x", "reset": false,
        }),
        json!({"type": "unwatch", "key": "app", "slug": "app", "role": "hub", "session": ""}),
    ];

    let answers: Vec<Value> = requests.iter().map(|request| raw_request(&w, request)).collect();

    let error = json!({"type": "error", "text": "kamaji: --session needs an ID\n"});
    assert_eq!(answers, [error.clone(), error.clone(), error]);
    assert!(!w.kamaji.join("x.json").exists());
    assert!(!w.has_watch("app"));
    end(follow);
}

#[test]
fn subscribe_request_gets_the_error_text() {
    let w = Kamaji::new();
    let follow = w.follower(&w.env.dir);
    let line = json!({
        "type": "subscribe", "key": "app", "slug": "app", "repo": w.env.repo, "mode": "hub",
        "prs": [], "interval": 1, "session_pid": w.session_pid(), "client_pid": std::process::id(),
        "herdr_workspace": "w1", "once": false, "fresh": false, "again": false, "poke_token": "t",
    });

    let answer = raw_request(&w, &line);

    assert_eq!(
        answer,
        json!({"type": "error", "text": "kamaji: this watch client is older than the daemon. Start the watch again.\n"})
    );
    end(follow);
}

fn inherit_wait(w: &Kamaji, id: &str) -> Command {
    let mut command = w.as_session(w.wait_command(), id, w.session_pid());
    command.arg("--inherit-watches");
    command
}

#[test]
fn a_wait_with_a_new_id_and_the_same_harness_process_takes_the_watches_of_the_old_id() {
    let w = Kamaji::new();
    let old = w.session_id();
    assert_eq!(w.watch(&[]).code, 0);
    let first = w.start(w.wait_command());
    let connected = wait_for(10, || w.waiting(&old));

    let second = w.start(inherit_wait(&w, "cleared"));
    let first = first.wait(10).expect("the waiter of the old ID exits");
    let taken = wait_for(10, || w.watch_of("app")["session"] == json!("cleared"));
    w.events("app", &[ev("todo", 5)]);
    let second = second.wait(10).expect("the waiter of the new ID exits");

    assert!(connected, "{}", w.state());
    assert_eq!((first.code, first.out.as_str(), first.err.as_str()), (0, "", ""));
    assert!(taken, "{}", w.state());
    let sessions = w.state()["sessions"].clone();
    assert!(
        !sessions[&old].is_object() && sessions["cleared"].is_object(),
        "{sessions}"
    );
    assert_eq!((second.code, norow(&second.out)), (0, ev("todo", 5)), "{}", second.err);
}

#[test]
fn a_wait_with_a_new_id_and_the_same_harness_process_and_no_inherit_flag_makes_the_old_id_away() {
    let w = Kamaji::new();
    let old = w.session_id();
    assert_eq!(w.watch(&[]).code, 0);
    let first = w.start(w.wait_command());
    let connected = wait_for(10, || w.waiting(&old));

    let other = w.run(w.as_session(w.wait_command(), "resumed", w.session_pid()));
    let first = first.wait(10).expect("the waiter of the old ID exits");
    w.events("app", &[ev("todo", 5)]);
    let queued = wait_for(5, || !w.inbox_of("app").is_empty());

    assert!(connected, "{}", w.state());
    assert_eq!((other.code, other.out.as_str(), other.err.as_str()), (0, "", ""));
    assert_eq!((first.code, first.out.as_str(), first.err.as_str()), (0, "", ""));
    assert_eq!(w.watch_of("app")["session"], json!(old));
    assert!(
        !w.state()["sessions"][&old]["harness_gone_at"].is_null(),
        "{}",
        w.state()
    );
    assert!(queued, "{}", w.state());
}

#[test]
fn an_inherit_wait_after_a_resume_takes_the_resumed_id_and_not_the_old_id() {
    let w = Kamaji::new();
    let old = w.session_id();
    assert_eq!(w.watch(&[]).code, 0);
    let first = w.start(w.wait_command());
    let connected = wait_for(10, || w.waiting(&old));
    let resumed = w.run(w.as_session(w.wait_command(), "resumed", w.session_pid()));
    let first = first.wait(10).expect("the waiter of the old ID exits");

    let run = w.run(inherit_wait(&w, "cleared"));

    assert!(connected, "{}", w.state());
    assert_eq!((resumed.code, first.code, run.code, run.err.as_str()), (0, 0, 0, ""));
    assert_eq!(w.watch_of("app")["session"], json!(old));
    let sessions = w.state()["sessions"].clone();
    assert!(
        sessions[&old].is_object() && !sessions["resumed"].is_object() && !sessions["cleared"].is_object(),
        "{sessions}"
    );
}

#[test]
fn an_inherit_wait_takes_no_watch_of_an_away_session_with_the_same_harness_pid() {
    let w = Kamaji::new();
    let old = w.session_id();
    assert_eq!(w.watch(&[]).code, 0);
    let record = w.kamaji.join(format!("sessions/{old}.json"));
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_secs();
    let away =
        json!({"version": 6, "harness_pid": w.session_pid(), "harness_gone_at": now, "replaced": [], "ended": []});
    let temp = record.with_extension("tmp");
    std::fs::write(&temp, away.to_string()).unwrap();
    std::fs::rename(&temp, &record).unwrap();

    let run = w.run(inherit_wait(&w, "cleared"));

    assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
    assert_eq!(w.watch_of("app")["session"], json!(old));
    let sessions = w.state()["sessions"].clone();
    assert_eq!(sessions[&old]["harness_gone_at"], json!(now), "{sessions}");
}

#[test]
fn an_inherit_wait_takes_no_watch_of_an_ended_process_that_had_the_same_harness_pid() {
    let w = Kamaji::new();
    let old = w.session_id();
    // The next tick makes the old session away, and an away session keeps its watches anyway.
    let mut watch = w.watch_command(&[]);
    watch.env("KAMAJI_TICK", "600");
    assert_eq!(w.run(watch).code, 0);
    let ended = json!({"version": 6, "harness_pid": w.session_pid(), "harness_started_at_micros": 1,
        "harness_gone_at": null});
    w.write_state(&format!("sessions/{old}.json"), &ended.to_string());

    let run = w.run(inherit_wait(&w, "cleared"));

    assert_eq!((run.code, run.out.as_str(), run.err.as_str()), (0, "", ""));
    assert_eq!(w.watch_of("app")["session"], json!(old));
}

#[test]
fn a_second_session_takes_the_key_and_the_first_gets_one_replaced_event() {
    let w = Kamaji::new();
    assert_eq!(w.watch(&[]).code, 0);

    let second = w.run(w.as_session(w.watch_command(&[]), "second", w.session_pid()));
    let first = w.wait();
    let again = w.wait();

    assert_eq!(second.code, 0, "{}", second.err);
    assert_eq!(
        (first.code, first.out.as_str()),
        (0, r#"{"kind":"replaced","key":"app","role":"hub"}"#),
        "{}",
        first.err
    );
    assert_eq!((again.code, again.out.as_str(), again.err.as_str()), (0, "", ""));
}

#[test]
fn a_session_that_takes_its_key_back_gets_no_replaced_event() {
    let w = Kamaji::new();
    assert_eq!(w.watch(&[]).code, 0);
    let second = w.run(w.as_session(w.watch_command(&[]), "second", w.session_pid()));
    w.events("app", &[ev("todo", 5)]);

    let back = w.watch(&[]);
    let first = w.wait();
    let other = w.run(w.as_session(w.wait_command(), "second", w.session_pid()));

    assert_eq!((second.code, back.code), (0, 0), "{}\n{}", second.err, back.err);
    assert_eq!((first.code, norow(&first.out)), (0, ev("todo", 5)), "{}", first.err);
    assert_eq!(
        (other.code, other.out.as_str()),
        (0, r#"{"kind":"replaced","key":"app","role":"hub"}"#),
        "{}",
        other.err
    );
}

#[test]
fn watch_with_events_gets_only_those_kinds() {
    let w = Kamaji::new();
    let review = format!("{}-review-5", w.author_key());
    w.events(&review, &[ev("comment", 5), ev("pushed", 5)]);

    let run = w.watch_wait(&["--review", "--pr", "5", "--events", "pushed"]);

    assert_eq!((run.code, norow(&run.out)), (0, ev("pushed", 5)), "{}", run.err);
    assert_eq!(w.inbox_of("app"), "");
}

#[test]
fn watch_with_a_kind_outside_the_role_exits_1_with_no_watch() {
    let w = Kamaji::new();
    let review = format!("{}-review-5", w.author_key());

    let run = w.watch(&["--review", "--pr", "5", "--events", "todo"]);

    assert_eq!(run.code, 1);
    let prefix = "kamaji: --events todo: not a kind of the theirs role. Kinds: ";
    assert!(run.err.starts_with(prefix), "{}", run.err);
    assert!(!w.kamaji.join(format!("watches/{review}.json")).exists());
}

#[test]
fn watch_without_events_field_gets_the_role_list() {
    let w = Kamaji::new();
    let review = format!("{}-review-5", w.author_key());
    assert_eq!(w.watch(&["--review", "--pr", "5"]).code, 0);
    let path = w.kamaji.join(format!("watches/{review}.json"));
    let mut watch = support::read_json(&path);
    watch.as_object_mut().unwrap().remove("events");
    std::fs::write(&path, watch.to_string()).unwrap();
    w.events(&review, &[ev("comment", 5)]);

    let run = w.wait();

    assert_eq!((run.code, norow(&run.out)), (0, ev("comment", 5)), "{}", run.err);
}
