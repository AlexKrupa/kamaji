mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use serde_json::{Value, json};
use support::daemon::{Kamaji, is_daemon, wait_for};

/// It matches one time each year, so that no time passes during a test.
const MINE_ROUTE: &str = "[routes.mine]\nskill = \"mine\"\nargs = \"all{note}\"\nmatch = { cron = \"0 0 1 1 *\" }\n";

/// The branch of an agent of an earlier time.
const OPEN_BRANCH: &str = "route-mine-at-2026-01-01-0000";

/// The state of a daemon that saw the route years ago.
fn long_ago(w: &Kamaji, routes: &[&str]) {
    let progress: Value = routes
        .iter()
        .map(|route| (route.to_string(), json!({"cron": "0 0 1 1 *", "done_until": 0})))
        .collect::<serde_json::Map<_, _>>()
        .into();
    w.write_state(&schedules_path(w), &progress.to_string());
}

fn schedules_path(w: &Kamaji) -> String {
    format!("schedules/{}.json", support::hash12(&w.env.repo))
}

fn due(config: &str) -> Kamaji {
    let w = Kamaji::new();
    w.env.write_config(config);
    long_ago(&w, &["mine"]);
    w
}

fn live_hub(w: &Kamaji) {
    assert_eq!(w.watch(&[]).code, 0);
}

fn starts(w: &Kamaji) -> Vec<String> {
    let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
    calls
        .lines()
        .filter(|line| line.starts_with("start_new "))
        .map(str::to_string)
        .collect()
}

fn rows(w: &Kamaji) -> Vec<Value> {
    let text = std::fs::read_to_string(w.kamaji.join("items/app.rows")).unwrap_or_default();
    serde_json::from_str(&text).unwrap_or_default()
}

fn has_row(w: &Kamaji, section: &str, result: &str) -> bool {
    rows(w)
        .iter()
        .any(|row| row["section"] == section && row["result"] == result)
}

fn open_agent(w: &Kamaji) {
    std::fs::write(w.workspaces().join("branches"), format!("{OPEN_BRANCH}\n")).unwrap();
}

/// The first event that the hub gets.
fn asked(w: &Kamaji) -> Value {
    let out = w.wait().out;
    let event: Value = serde_json::from_str(out.lines().next().unwrap_or_default()).unwrap_or_default();
    assert_eq!(
        (&event["kind"], &event["route"]),
        (&json!("scheduled"), &json!("mine")),
        "{out}"
    );
    event
}

fn state_text(w: &Kamaji, path: &str) -> String {
    std::fs::read_to_string(w.kamaji.join(path)).unwrap_or_default()
}

#[test]
fn several_missed_times_start_one_agent_also_after_a_restart() {
    let w = due(MINE_ROUTE);

    live_hub(&w);
    assert!(
        wait_for(10, || has_row(&w, "Agent", "Route mine: agent started")),
        "{}",
        w.log()
    );
    w.stop_daemon();
    live_hub(&w);
    w.local_rounds(4);

    let starts = starts(&w);
    assert_eq!(starts.len(), 1, "{starts:?}");
    assert!(starts[0].starts_with("start_new route mine at 20"), "{starts:?}");
    assert!(starts[0].ends_with("-01-01 0000 mine all"), "{starts:?}");
    assert_eq!(w.inbox_of("app"), "");
}

#[test]
fn a_due_route_waits_for_a_hub() {
    let w = due(MINE_ROUTE);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    w.local_rounds(4);
    let before = starts(&w);

    live_hub(&w);
    let started = wait_for(10, || !starts(&w).is_empty());

    assert_eq!(before, [""; 0]);
    assert!(started, "{}", w.log());
}

#[test]
fn a_due_route_waits_for_the_auto_mode_with_no_row() {
    let w = due(MINE_ROUTE);
    assert_eq!(w.watch(&["--manual"]).code, 0);
    w.local_rounds(4);
    let (starts_before, rows_before) = (starts(&w), rows(&w));

    live_hub(&w);
    let started = wait_for(10, || !starts(&w).is_empty());

    assert_eq!(starts_before, [""; 0]);
    assert_eq!(rows_before, Vec::<Value>::new());
    assert!(started, "{}", w.log());
}

/// A remote that answers, with the trunk of the repo.
fn local_remote(w: &Kamaji) -> PathBuf {
    let remote = w.env.dir.join("remote.git");
    let path = remote.to_str().unwrap().to_string();
    let repo = &w.env.repo;
    w.env.commit(repo, "one");
    w.env.git(repo, &["branch", "-M", "main"]);
    w.env.git(repo, &["init", "-q", "--bare", "-b", "main", &path]);
    w.env.git(repo, &["remote", "set-url", "origin", &path]);
    w.env.git(repo, &["push", "-q", "origin", "main"]);
    w.env.git(repo, &["fetch", "-q", "origin"]);
    w.env.git(repo, &["remote", "set-head", "origin", "main"]);
    remote
}

fn hold_starts(w: &Kamaji) -> PathBuf {
    let hold = w.workspaces().join("start-hold");
    std::fs::write(&hold, "").unwrap();
    hold
}

/// No host of this test answers on the HTTPS port.
#[test]
fn a_due_route_waits_until_the_remote_answers() {
    let w = due(MINE_ROUTE);
    std::fs::write(w.env.dir.join("bin/nc"), "#!/bin/sh\nexit 1\n").unwrap();
    let remote = local_remote(&w);
    let set_url = |url: &str| w.env.git(&w.env.repo, &["remote", "set-url", "origin", url]);
    set_url("http://127.0.0.1:1/app.git");
    live_hub(&w);
    w.local_rounds(4);
    let before = starts(&w);

    set_url(remote.to_str().unwrap());
    let started = wait_for(10, || !starts(&w).is_empty());

    assert_eq!(before, [""; 0]);
    assert!(started, "{}", w.log());
}

#[test]
fn the_trunk_does_not_move_during_a_start() {
    let w = due(MINE_ROUTE);
    let remote = local_remote(&w);
    let hold = hold_starts(&w);
    live_hub(&w);
    assert!(wait_for(10, || !starts(&w).is_empty()), "{}", w.log());
    let clone = w.env.dir.join("clone");
    w.env.git(
        &w.env.repo,
        &["clone", "-q", remote.to_str().unwrap(), clone.to_str().unwrap()],
    );
    w.env.commit(&clone, "two");
    w.env.git(&clone, &["push", "-q", "origin", "main"]);
    let trunk = || std::fs::read_to_string(w.env.repo.join(".git/refs/remotes/origin/main")).unwrap();
    let old = trunk();

    // The repo loop runs a round each second.
    std::thread::sleep(std::time::Duration::from_secs(3));
    let during = trunk();
    std::fs::remove_file(hold).unwrap();
    let moved = wait_for(10, || trunk() != old);

    assert_eq!(during, old);
    assert!(moved, "{}", w.log());
}

#[test]
fn a_due_route_stays_due_with_an_invalid_config_at_the_daemon_start() {
    let w = Kamaji::new();
    let project = w.env.repo.join(".kamaji.toml");
    std::fs::write(&project, "routes = 1\n").unwrap();
    long_ago(&w, &["mine"]);
    live_hub(&w);
    w.local_rounds(4);
    let before = starts(&w);

    std::fs::write(&project, MINE_ROUTE).unwrap();
    let started = wait_for(10, || !starts(&w).is_empty());

    assert_eq!(before, [""; 0]);
    assert!(started, "{}", w.log());
}

#[test]
fn another_repo_with_the_same_folder_name_keeps_the_due_time() {
    let w = Kamaji::new();
    std::fs::write(w.env.repo.join(".kamaji.toml"), MINE_ROUTE).unwrap();
    long_ago(&w, &["mine"]);
    let other = w.env.dir.join("other/app");
    std::fs::create_dir_all(&other).unwrap();
    w.env.git(&other, &["init", "-q"]);
    w.env.git(
        &other,
        &["remote", "add", "origin", "https://gitlab.example.com/other/app.git"],
    );
    let session = w.session_id();
    let watch = w.client_in(&other, &["watch", "--session", &session, "--pr", "5"]);
    assert_eq!(watch.code, 0, "{}", watch.err);
    w.local_rounds(4);

    live_hub(&w);

    assert!(wait_for(10, || starts(&w).len() == 1), "{}", w.log());
}

#[test]
fn a_time_that_is_not_saved_starts_no_agent() {
    let w = due(MINE_ROUTE);
    let folder = w.kamaji.join("schedules");
    let set_mode = |mode| std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(mode)).unwrap();
    set_mode(0o555);
    live_hub(&w);
    w.local_rounds(4);
    let before = starts(&w);

    set_mode(0o755);
    let started = wait_for(10, || !starts(&w).is_empty());

    assert_eq!(before, [""; 0]);
    assert!(started, "{}", w.log());
}

#[test]
fn a_new_route_does_not_start_for_earlier_times() {
    let w = Kamaji::new();
    w.env.write_config(MINE_ROUTE);

    live_hub(&w);
    let saved = wait_for(10, || state_text(&w, &schedules_path(&w)).contains("done_until"));
    w.local_rounds(3);

    assert!(saved, "{}", w.log());
    assert_eq!(starts(&w), [""; 0]);
}

#[test]
fn two_routes_start_at_the_same_time_with_no_forge() {
    let w = Kamaji::new();
    w.no_forge("codeberg.org");
    w.env
        .write_config(&format!("{MINE_ROUTE}{}", MINE_ROUTE.replace(".mine]", ".docs]")));
    long_ago(&w, &["docs", "mine"]);

    live_hub(&w);

    assert!(wait_for(10, || starts(&w).len() == 2), "{}", w.log());
}

#[test]
fn an_open_agent_skips_the_start_with_an_info_row() {
    let w = due(&format!("{MINE_ROUTE}notify = true\n"));
    open_agent(&w);

    live_hub(&w);
    let skipped = wait_for(10, || has_row(&w, "Info", "Route mine skipped: an agent is open"));
    std::fs::remove_file(w.workspaces().join("branches")).unwrap();
    w.local_rounds(4);

    assert!(skipped, "{:?} {}", rows(&w), w.log());
    assert_eq!(starts(&w), [""; 0]);
    assert_eq!(w.inbox_of("app"), "");
    let events = state_text(&w, "events.jsonl");
    let event: Value = serde_json::from_str(events.lines().next().unwrap()).unwrap();
    assert_eq!(event["event"]["kind"], "scheduled", "{events}");
    assert_eq!(event["route"], Value::Null, "{events}");
}

#[test]
fn an_agent_with_an_ended_work_does_not_count_as_open() {
    let w = due(MINE_ROUTE);
    open_agent(&w);
    w.env.commit(&w.env.repo, "one");
    let worktree = w.env.dir.join("wt");
    let add = ["worktree", "add", "-q", "-b", OPEN_BRANCH, worktree.to_str().unwrap()];
    w.env.git(&w.env.repo, &add);
    assert_eq!(w.client_in(&worktree, &["work", "--name", "mine"]).code, 0);
    assert_eq!(w.client_in(&worktree, &["role", "mine"]).code, 0);
    w.local_rounds(2);
    let done = w.client_in(&worktree, &["done", "report"]);
    assert_eq!(done.code, 0, "{}", done.err);

    live_hub(&w);

    assert!(wait_for(10, || starts(&w).len() == 1), "{:?} {}", rows(&w), w.log());
}

#[test]
fn an_ask_with_an_open_agent_stays_for_a_new_hub_and_starts_at_the_answer() {
    let w = due(&format!("{MINE_ROUTE}ask = \"Start a second one?\"\n"));
    open_agent(&w);
    w.fake("app", "state", r#"{"version": 6, "present": []}"#);
    live_hub(&w);
    let first = asked(&w);
    w.managed_rounds(2);
    w.unwatch(&["--repo", w.env.repo.to_str().unwrap()]);
    live_hub(&w);
    let second = asked(&w);
    let before = starts(&w);

    let row = second["row"].to_string();
    let answer = w.client(&["route", "--row", &row, "--action", "start", "--note", " of May"]);

    assert_eq!(first["ask"]["text"], "Start a second one?");
    assert_eq!(first["ask"]["workspaces"], json!([OPEN_BRANCH]));
    assert_eq!((&second["ask"], &second["row"]), (&first["ask"], &first["row"]));
    assert_eq!(before, [""; 0]);
    assert_eq!(
        (answer.code, answer.out.trim()),
        (0, "Route mine: agent started"),
        "{}",
        answer.err
    );
    assert!(starts(&w)[0].ends_with(" mine all of May"), "{:?}", starts(&w));
    assert!(!state_text(&w, "items/app.json").contains("ask:mine"));
}

#[test]
fn skip_ends_the_ask() {
    let w = due(&format!("{MINE_ROUTE}ask = \"Start a second one?\"\n"));
    open_agent(&w);
    live_hub(&w);
    let row = asked(&w)["row"].to_string();

    let answer = w.client(&["route", "--row", &row, "--action", "skip"]);
    w.local_rounds(3);

    assert_eq!(answer.code, 0, "{}", answer.err);
    assert_eq!(starts(&w), [""; 0]);
    assert!(!state_text(&w, "items/app.json").contains("ask:mine"));
    assert_eq!(state_text(&w, "asks/app.json"), "");
}

/// A failed start, then a stopped daemon with the next time of the route.
fn due_after_a_failed_start() -> (Kamaji, Value) {
    let w = due(MINE_ROUTE);
    std::fs::write(w.workspaces().join("start"), "work-start: no remote").unwrap();
    live_hub(&w);
    let failed = asked(&w);
    w.local_rounds(3);
    assert_eq!(starts(&w).len(), 1);
    w.stop_daemon();
    std::fs::write(w.workspaces().join("start"), "ok").unwrap();
    long_ago(&w, &["mine"]);
    (w, failed)
}

#[test]
fn a_failed_start_asks_until_the_next_time_starts_an_agent() {
    let (w, failed) = due_after_a_failed_start();

    live_hub(&w);
    let started = wait_for(10, || has_row(&w, "Agent", "Route mine: agent started"));
    let row = failed["row"].to_string();
    let answer = w.client(&["route", "--row", &row, "--action", "start"]);

    assert_eq!(failed["ask"]["failed"], "work-start: no remote");
    assert!(started, "{:?} {}", rows(&w), w.log());
    assert_eq!(answer.code, 1, "{}", answer.out);
    assert_eq!(starts(&w).len(), 2);
}

#[test]
fn an_answer_during_the_start_of_the_next_time_gives_no_second_agent() {
    let (w, failed) = due_after_a_failed_start();
    let hold = hold_starts(&w);
    live_hub(&w);
    assert!(wait_for(10, || starts(&w).len() == 2), "{}", w.log());
    let mut command = w.command();
    command.args(["route", "--row", &failed["row"].to_string(), "--action", "start"]);

    let answer = w.start(command);
    w.local_rounds(3);
    let waits = answer.running();
    std::fs::remove_file(hold).unwrap();
    let code = answer.code();

    assert!(waits);
    assert_eq!(code, "1");
    assert_eq!(starts(&w).len(), 2);
}

#[test]
fn a_skip_at_the_next_time_ends_the_ask_of_a_failed_start() {
    let (w, _) = due_after_a_failed_start();
    open_agent(&w);

    live_hub(&w);
    let skipped = wait_for(10, || has_row(&w, "Info", "Route mine skipped: an agent is open"));

    assert!(skipped, "{:?} {}", rows(&w), w.log());
    assert!(!state_text(&w, "items/app.json").contains("ask:mine"));
    assert_eq!(state_text(&w, "asks/app.json"), "");
}

#[test]
fn status_shows_the_next_time_and_a_due_route() {
    let w = Kamaji::new();
    let other = "[routes.docs]\nskill = \"docs\"\nmatch = { cron = \"0 0 2 1 *\" }\n";
    w.env.write_config(&format!("{other}{MINE_ROUTE}"));
    long_ago(&w, &["mine"]);
    assert_eq!(w.watch(&["--manual"]).code, 0);
    w.local_rounds(2);

    let status = w.client(&["status"]).out;
    w.stop_daemon();
    let status_with_no_daemon = w.client(&["status"]).out;

    let routes = |text: &str| -> Vec<String> {
        text.lines()
            .filter(|line| line.contains(" route "))
            .map(str::to_string)
            .collect()
    };
    let shown = routes(&status);
    assert_eq!(shown.len(), 2, "{status}");
    assert!(
        shown[0].starts_with("app route docs next 20") && shown[0].ends_with("-01-02 00:00"),
        "{status}"
    );
    assert_eq!(shown[1], "app route mine due");
    assert_eq!(routes(&status_with_no_daemon), shown, "{status_with_no_daemon}");
}

#[test]
fn a_start_does_not_block_the_main_loop_and_a_stop_waits_for_it() {
    let w = due(MINE_ROUTE);
    let hold = hold_starts(&w);
    live_hub(&w);
    assert!(wait_for(10, || !starts(&w).is_empty()), "{}", w.log());
    let started = || has_row(&w, "Agent", "Route mine: agent started");

    w.local_rounds(2);
    let pid = w.daemon_pid();
    unsafe { libc::kill(pid.unwrap() as i32, libc::SIGTERM) };
    let stopped_early = wait_for(2, || !is_daemon(pid));
    let started_early = started();
    std::fs::remove_file(hold).unwrap();
    let stopped = wait_for(10, || !is_daemon(pid));
    let started_after_stop = started();
    live_hub(&w);
    w.local_rounds(3);

    assert!(!stopped_early);
    assert!(!started_early);
    assert!(stopped);
    assert!(started_after_stop, "{:?} {}", rows(&w), w.log());
    assert_eq!(starts(&w).len(), 1);
}
