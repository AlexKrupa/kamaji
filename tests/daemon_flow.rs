mod support;

use std::os::unix::process::CommandExt;
use std::sync::OnceLock;

use support::Checks;
use support::daemon::{Watchd, alive, end, ev, is_daemon, norow, session, wait_for};

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

fn hub_client() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Watchd::new();
        let mut c = Checks::default();
        w.events("app", &[ev("todo", 5)]);
        let run = w.watch_wait(&[]);
        c.check(
            "hub: event comes out of the client, exit 0",
            format!("0 {}", ev("todo", 5)),
            format!("{} {}", run.code, norow(&run.out)),
        );
        c.check("no daemon: client starts it", "yes", yes_no(is_daemon(w.daemon_pid())));
        let watch = w.watch_of("app");
        c.check(
            "watch: file",
            format!("app app hub [] 120 {}", w.session_id()),
            format!(
                "{} {} {} {} {} {}",
                watch["key"].as_str().unwrap_or_default(),
                watch["slug"].as_str().unwrap_or_default(),
                watch["role"].as_str().unwrap_or_default(),
                watch["prs"],
                watch["max_interval_seconds"],
                watch["session"].as_str().unwrap_or_default()
            ),
        );

        w.events("app", &[ev("todo", 6)]);
        wait_for(5, || !w.inbox_of("app").is_empty());
        w.local_rounds(2);
        let run = w.wait();
        c.check(
            "events with no client wait in the inbox",
            format!("0 {}", ev("todo", 6)),
            format!("{} {}", run.code, norow(&run.out)),
        );

        let status = w.client(&["status"]).out;
        c.check(
            "status: daemon",
            format!("daemon {}", w.daemon_pid().unwrap_or(0)),
            status.lines().next().unwrap_or_default(),
        );
        let round = status.lines().any(|line| {
            line.strip_prefix("app last round ").is_some_and(|time| {
                time.len() == 8
                    && time.bytes().enumerate().all(|(index, byte)| match index {
                        2 | 5 => byte == b':',
                        _ => byte.is_ascii_digit(),
                    })
            })
        });
        c.check("status: repo loop", "yes", yes_no(round));
        c.check(
            "status lists the watch",
            "app\thub\t-\tlive\t0",
            status
                .lines()
                .filter(|line| line.starts_with("app\t"))
                .collect::<Vec<_>>()
                .join("\n"),
        );

        let repo = w.env.repo.to_str().unwrap().to_string();
        c.check("unwatch: exit 0", 0, w.unwatch(&["--repo", &repo]).code);
        c.check("unwatch removes the watch", "yes", w.watch_gone("app"));
        c
    })
}

fn errors() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Watchd::new();
        let mut c = Checks::default();
        c.check(
            "no daemon: status",
            "no daemon",
            w.client(&["status"]).out.lines().next().unwrap_or_default().to_string(),
        );
        w.events(&w.author_key(), &[ev("pushed", 5)]);
        let other = "session-other";
        let harness = session();
        let one = w.start(w.watch_command(&[]));
        let two = w.start(w.as_session(w.watch_command(&["--pr", "5"]), other, harness.id()));
        one.wait(20);
        two.wait(20);
        let one = w.start(w.wait_command());
        let two = w.start(w.as_session(w.wait_command(), other, harness.id()));
        // A hub check with no hub watch keeps no events: the event comes after the watch.
        w.events("app", &[ev("todo", 5)]);
        let (one, two) = (one.wait(20).unwrap(), two.wait(20).unwrap());
        end(harness);
        let combined = |run: &support::Run| norow(&[run.out.as_str(), run.err.as_str()].concat());
        c.check(
            "two clients at once: both get events",
            format!("{} {}", ev("todo", 5), ev("pushed", 5)),
            format!("{} {}", combined(&one), combined(&two)),
        );
        c.check("two clients at once: one daemon", 1, w.log_count("daemon start"));
        // lsof on the lock file: pgrep also finds the daemon of a real session.
        let holders = std::process::Command::new("lsof")
            .arg("-t")
            .arg(w.watchd.join("daemon.lock"))
            .output()
            .unwrap();
        c.check(
            "two clients with no daemon: one daemon process",
            1,
            String::from_utf8_lossy(&holders.stdout).lines().count(),
        );

        w.fake("app", "exit", "4\n");
        w.events("app", &[ev("todo", 7)]);
        let run = w.watch_wait(&[]);
        c.check(
            "network error: no client error, event comes",
            format!("0 {}", ev("todo", 7)),
            format!("{} {}", run.code, norow(&run.out)),
        );
        c.check("network error: watch stays", "no", w.watch_gone("app"));
        c.check(
            "network error: logged, not counted",
            "1 0",
            format!("{} {}", w.log_count("network error"), w.log_count("error 1 of 5")),
        );

        w.fake("app", "exit", "5\n");
        w.fake("app", "err", "watchd: HTTP 403 on todos\n");
        let run = w.watch_wait(&[]);
        c.check(
            "HTTP 403: client exit 1 with the text",
            "1 watchd: hub watch app: HTTP 403 on todos",
            format!("{} {}", run.code, run.err),
        );
        c.check("HTTP 403: no watch", "yes", w.watch_gone("app"));

        w.events("app", &[ev("todo", 9)]);
        w.watch_wait(&[]);
        w.fake("app", "exit", "5\n");
        wait_for(5, || w.has_error("app"));
        let run = w.wait();
        c.check(
            "HTTP 403 with no client: next client exit 1, no watch",
            "1 watchd: hub watch app: HTTP 403 on todos yes",
            format!("{} {} {}", run.code, run.err, w.watch_gone("app")),
        );

        w.fake("app", "exit", "1\n1\n1\n1\n1\n");
        w.fake("app", "err", "watchd: boom\n");
        w.clear_args();
        let run = w.watch_wait(&[]);
        c.check(
            "5 other errors: exit 1",
            "1 watchd: hub watch app: boom",
            format!("{} {}", run.code, run.err),
        );
        let repo_args = format!("--repo {}", w.env.repo.display());
        c.check(
            "5 other errors: 5 tries",
            5,
            w.args().lines().filter(|line| line.ends_with(&repo_args)).count(),
        );
        c
    })
}

fn idle_stop() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Watchd::new();
        let mut c = Checks::default();
        w.events("app", &[ev("todo", 5)]);
        let mut command = w.watch_command(&[]);
        command.env("WATCHD_IDLE_SECONDS", "2");
        w.run(command);
        let pid = w.daemon_pid().unwrap_or(0);
        w.unwatch(&["--repo", w.env.repo.to_str().unwrap()]);
        wait_for(6, || !alive(pid));
        c.check(
            "idle stop: daemon gone",
            "no yes",
            format!(
                "{} {}",
                yes_no(alive(pid)),
                yes_no(!w.watchd.join("daemon.pid").exists())
            ),
        );
        c
    })
}

fn process_group() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Watchd::new();
        let mut c = Checks::default();
        // Claude Code TaskStop stops the process group of the client.
        assert_eq!(w.watch(&[]).code, 0);
        let mut command = w.wait_command();
        command
            .process_group(0)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        let mut client = command.spawn().unwrap();
        let group = client.id();
        wait_for(10, || w.waiting(&w.session_id()));
        let daemon = w.daemon_pid();
        unsafe { libc::kill(-(group as i32), libc::SIGTERM) };
        let _ = client.wait();
        w.local_rounds(2);
        c.check(
            "the process group of the client gets SIGTERM: the daemon stays",
            "yes yes",
            format!("{} {}", yes_no(is_daemon(daemon)), yes_no(!alive(group))),
        );
        c
    })
}

#[test]
fn hub_event_comes_out_of_the_client_exit_0() {
    hub_client().assert("hub: event comes out of the client, exit 0");
}

#[test]
fn no_daemon_client_starts_it() {
    hub_client().assert("no daemon: client starts it");
}

#[test]
fn watch_file() {
    hub_client().assert("watch: file");
}

#[test]
fn events_with_no_client_wait_in_the_inbox() {
    hub_client().assert("events with no client wait in the inbox");
}

#[test]
fn status_daemon() {
    hub_client().assert("status: daemon");
}

#[test]
fn status_repo_loop() {
    hub_client().assert("status: repo loop");
}

#[test]
fn status_lists_the_watch() {
    hub_client().assert("status lists the watch");
}

#[test]
fn unwatch_exit_0() {
    hub_client().assert("unwatch: exit 0");
}

#[test]
fn unwatch_removes_the_watch() {
    hub_client().assert("unwatch removes the watch");
}

#[test]
fn no_daemon_status() {
    errors().assert("no daemon: status");
}

#[test]
fn two_clients_at_once_both_get_events() {
    errors().assert("two clients at once: both get events");
}

#[test]
fn two_clients_at_once_one_daemon() {
    errors().assert("two clients at once: one daemon");
}

#[test]
fn two_clients_with_no_daemon_one_daemon_process() {
    errors().assert("two clients with no daemon: one daemon process");
}

#[test]
fn network_error_no_client_error_event_comes() {
    errors().assert("network error: no client error, event comes");
}

#[test]
fn network_error_watch_stays() {
    errors().assert("network error: watch stays");
}

#[test]
fn network_error_logged_not_counted() {
    errors().assert("network error: logged, not counted");
}

#[test]
fn http_403_client_exit_1_with_the_text() {
    errors().assert("HTTP 403: client exit 1 with the text");
}

#[test]
fn http_403_no_watch() {
    errors().assert("HTTP 403: no watch");
}

#[test]
fn http_403_with_no_client_next_client_exit_1_no_watch() {
    errors().assert("HTTP 403 with no client: next client exit 1, no watch");
}

#[test]
fn check_5_other_errors_exit_1() {
    errors().assert("5 other errors: exit 1");
}

#[test]
fn check_5_other_errors_5_tries() {
    errors().assert("5 other errors: 5 tries");
}

#[test]
fn six_network_errors_then_a_success_give_the_event() {
    let w = Watchd::new();
    w.fake("app", "exit", "4\n4\n4\n4\n4\n4\n");
    w.events("app", &[ev("todo", 7)]);

    let run = w.watch_wait(&[]);

    assert_eq!((run.code, norow(&run.out)), (0, ev("todo", 7)), "{}", run.err);
    assert!(w.has_watch("app"), "{}", w.log());
    assert_eq!(
        (w.log_count("network error"), w.log_count("error 1 of 5")),
        (6, 0),
        "{}",
        w.log()
    );
}

#[test]
fn permanent_error_with_the_host_unreachable_is_a_network_error() {
    let w = Watchd::new();
    std::fs::write(w.env.dir.join("bin/nc"), "#!/bin/sh\nexit 1\n").unwrap();
    w.fake("app", "exit", "5\n");
    w.fake(
        "app",
        "err",
        "watchd: glab is not authenticated, run: glab auth login\n",
    );

    let watch = w.watch(&[]);

    assert_eq!(watch.code, 0, "{}", watch.err);
    assert!(wait_for(10, || w.log_count("network error") == 1), "{}", w.log());
    assert!(w.has_watch("app"), "{}", w.log());
    assert_eq!(w.log_count("permanent error"), 0, "{}", w.log());
}

#[test]
fn idle_stop_daemon_gone() {
    idle_stop().assert("idle stop: daemon gone");
}

#[test]
fn the_process_group_of_the_client_gets_sigterm_the_daemon_stays() {
    process_group().assert("the process group of the client gets SIGTERM: the daemon stays");
}

const PULL_BLOCKED: &str = r#"{"kind":"pull-blocked","number":null,"title":null,"url":"","actor":"","detail":"changes in tracked files","branch":"main","item":"pull:main"}"#;
const TRUNK_FAILED: &str = r#"{"kind":"trunk-failed","number":null,"title":null,"url":"u/-/pipelines/88","actor":"","detail":"pipeline 88 failed","branch":"main","previous":"success","item":"trunk-failed:main"}"#;

/// A hub watch with no waiting client.
fn live_hub(w: &Watchd) {
    w.events("app", &[ev("todo", 5)]);
    assert_eq!(w.watch_wait(&[]).code, 0);
}

fn rows(w: &Watchd) -> String {
    std::fs::read_to_string(w.watchd.join("items/app.rows")).unwrap_or_default()
}

#[test]
fn handled_round_wakes_no_hub() {
    let w = Watchd::new();
    live_hub(&w);

    w.events("app", &[PULL_BLOCKED.to_string()]);
    let written = wait_for(10, || rows(&w).contains("changes in tracked files"));

    assert!(written, "{}", rows(&w));
    assert_eq!(w.inbox_of("app"), "");
    assert_eq!(w.watch(&[]).code, 0);
    w.managed_rounds(2);
    assert_eq!(w.inbox_of("app"), "");
}

#[test]
fn mixed_round_gives_the_model_only_its_events() {
    let w = Watchd::new();
    live_hub(&w);
    let hub = w.start(w.wait_command());
    wait_for(5, || w.waiting(&w.session_id()));

    w.events("app", &[PULL_BLOCKED.to_string(), TRUNK_FAILED.to_string()]);
    let run = hub.wait(10).expect("the hub client gets the events");
    let report = w.report("{}", &["--print"]);

    assert_eq!(support::each(&run.out, "kind"), "trunk-failed");
    assert!(
        report.out.contains("Pull blocked: changes in tracked files"),
        "{}",
        report.out
    );
    assert!(report.out.contains("Pipeline failed"), "{}", report.out);
}

/// A trunk failure with a job that the router does not retry.
const TRUNK_TEST_FAILED: &str = r#"{"kind":"trunk-failed","number":null,"title":null,"url":"u/-/pipelines/88","actor":"","detail":"pipeline 88 failed","branch":"main","previous":"success","item":"trunk-failed:main","jobs":["test"],"failed":[{"id":11,"name":"test","failure_reason":"script_failure"}]}"#;

#[test]
fn trunk_failure_asks_the_hub_with_the_debug_route() {
    let w = Watchd::new();
    w.env.write_config("[ticket]\nplaceholder = \"ABC-0\"\n");
    std::fs::write(w.workspaces().join("branches"), "ABC-0/debug-main-pipeline-80\n").unwrap();
    live_hub(&w);
    let hub = w.start(w.wait_command());
    wait_for(5, || w.waiting(&w.session_id()));

    w.events("app", &[TRUNK_TEST_FAILED.to_string()]);
    let run = hub.wait(10).expect("the hub client gets the event");

    let event: serde_json::Value = serde_json::from_str(run.out.lines().next().unwrap_or_default()).unwrap();
    assert_eq!(event["ask"]["route"], "debug", "{}", run.out);
    assert_eq!(
        event["ask"]["workspaces"],
        serde_json::json!(["ABC-0/debug-main-pipeline-80"])
    );
    assert_eq!(event["ask"].get("error"), None, "{}", run.out);
    let asks = std::fs::read_to_string(w.watchd.join("asks/app.json")).unwrap_or_default();
    assert!(asks.contains("debug main pipeline 88"), "{asks}");
    let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
    assert!(!calls.contains("start_new"), "{calls}");
}

/// A live hub with no waiting client, a placeholder id, and the config text.
fn hub_with_config(config: &str) -> Watchd {
    let w = Watchd::new();
    w.env
        .write_config(&format!("[ticket]\nplaceholder = \"ABC-0\"\n{config}"));
    live_hub(&w);
    w
}

fn trunk_failed_routes(w: &Watchd) -> Vec<String> {
    let text = std::fs::read_to_string(w.watchd.join("events.jsonl")).unwrap_or_default();
    text.lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|line| line["event"]["kind"] == "trunk-failed")
        .map(|line| line["route"].to_string())
        .collect()
}

#[test]
fn asked_row_has_no_route_in_the_event_log() {
    let w = hub_with_config("");
    std::fs::write(w.env.repo.join(".watchd.toml"), "[routes.debug]\nnotify = true\n").unwrap();

    w.events("app", &[TRUNK_TEST_FAILED.to_string()]);
    let asked = wait_for(10, || w.watchd.join("asks/app.json").exists());

    assert!(asked, "{}", w.log());
    assert!(wait_for(5, || !trunk_failed_routes(&w).is_empty()), "{}", w.log());
    assert_eq!(trunk_failed_routes(&w), ["null"]);
}

#[test]
fn pending_ask_reaches_a_new_hub_session() {
    let w = hub_with_config("");
    w.events("app", &[TRUNK_TEST_FAILED.to_string()]);
    let first = w.wait();
    assert!(first.out.contains(r#""ask""#), "{}", first.out);
    w.unwatch(&["--repo", w.env.repo.to_str().unwrap()]);

    let next = w.watch_wait(&[]);

    let event = next
        .out
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|event| event["kind"] == "trunk-failed")
        .unwrap_or_default();
    assert_eq!(event["ask"]["route"], "debug", "{}", next.out);
    assert_eq!(
        event["row"],
        serde_json::from_str::<serde_json::Value>(first.out.lines().next().unwrap()).unwrap()["row"]
    );
}

fn asked_row(w: &Watchd) -> String {
    let first = w.wait();
    let event: serde_json::Value = serde_json::from_str(first.out.lines().next().unwrap_or_default()).unwrap();
    assert_eq!(event["ask"]["route"], "debug", "{}", first.out);
    event["row"].to_string()
}

#[test]
fn answer_start_starts_the_debug_agent_with_the_note() {
    let w = hub_with_config("");
    w.events("app", &[TRUNK_TEST_FAILED.to_string()]);
    let row = asked_row(&w);

    let run = w.client(&["route", "--row", &row, "--action", "start", "--note", "flaky DB"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(run.out.trim(), "Route debug: agent started");
    let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
    let start = calls.split_once("start_new").map_or("", |(_, start)| start);
    assert!(start.contains("flaky DB"), "{calls}");
}

#[test]
fn answer_skip_removes_the_ask() {
    let w = hub_with_config("");
    w.events("app", &[TRUNK_TEST_FAILED.to_string()]);
    let row = asked_row(&w);

    let skipped = w.client(&["route", "--row", &row, "--action", "skip"]);
    let again = w.client(&["route", "--row", &row, "--action", "start"]);

    assert_eq!(skipped.code, 0, "{}", skipped.err);
    assert_eq!(skipped.out, "");
    assert_eq!(again.code, 1);
    assert!(again.err.contains(&format!("row {row}")), "{}", again.err);
    assert!(!w.watchd.join("asks/app.json").exists());
    let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
    assert!(!calls.contains("start_new"), "{calls}");
}

#[test]
fn answer_for_a_resolved_row_fails() {
    let w = hub_with_config("");
    w.events("app", &[TRUNK_TEST_FAILED.to_string()]);
    let row = asked_row(&w);
    std::fs::write(w.watchd.join("items/app.json"), r#"{"next":99,"items":[]}"#).unwrap();

    let run = w.client(&["route", "--row", &row, "--action", "start"]);

    assert_eq!(run.code, 1);
    assert!(run.err.contains(&format!("row {row}")), "{}", run.err);
    assert!(!w.watchd.join("asks/app.json").exists());
    let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
    assert!(!calls.contains("start_new"), "{calls}");
}

#[test]
fn answer_after_a_failed_start_can_start_again() {
    let w = hub_with_config("");
    w.events("app", &[TRUNK_TEST_FAILED.to_string()]);
    let row = asked_row(&w);
    std::fs::write(w.workspaces().join("start"), "busy").unwrap();

    let failed = w.client(&["route", "--row", &row, "--action", "start"]);
    std::fs::write(w.workspaces().join("start"), "ok").unwrap();
    let again = w.client(&["route", "--row", &row, "--action", "start"]);

    assert_eq!(failed.code, 1);
    assert!(!failed.err.starts_with("watchd:"), "{}", failed.err);
    assert!(!failed.err.trim().is_empty());
    assert_eq!(again.code, 0, "{}", again.err);
    let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
    assert_eq!(calls.matches("start_new").count(), 2, "{calls}");
}

#[test]
fn answer_with_no_placeholder_gives_the_cell_and_no_start_failed_line() {
    let w = hub_with_config("");
    w.events("app", &[TRUNK_TEST_FAILED.to_string()]);
    let row = asked_row(&w);
    w.env.write_config("");

    let run = w.client(&["route", "--row", &row, "--action", "start"]);

    assert_eq!(run.code, 1);
    assert!(
        run.err
            .contains("No placeholder id in the watchd config, no debug agent"),
        "{}",
        run.err
    );
    let log = std::fs::read_to_string(w.watchd.join("events.jsonl")).unwrap_or_default();
    assert!(!log.contains("start-failed"), "{log}");
    assert!(w.watchd.join("asks/app.json").exists());
}

#[test]
fn answer_skip_ignores_the_note() {
    let w = hub_with_config("");
    w.events("app", &[TRUNK_TEST_FAILED.to_string()]);
    let row = asked_row(&w);

    let run = w.client(&["route", "--row", &row, "--action", "skip", "--note", "x"]);

    assert_eq!(run.code, 0, "{}", run.err);
}

#[test]
fn answer_for_an_unknown_row_fails() {
    let w = hub_with_config("");

    let run = w.client(&["route", "--row", "99", "--action", "start"]);

    assert_eq!(run.code, 1);
    assert!(run.err.contains("row 99"), "{}", run.err);
}

#[test]
fn answer_after_a_daemon_restart_starts() {
    let w = hub_with_config("");
    w.events("app", &[TRUNK_TEST_FAILED.to_string()]);
    let row = asked_row(&w);
    unsafe { libc::kill(w.daemon_pid().unwrap_or(0) as i32, libc::SIGKILL) };

    let run = w.client(&["route", "--row", &row, "--action", "start"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(run.out.trim(), "Route debug: agent started");
}

/// A new bump PR of a bot. The user has no to-do item of it.
const BUMP_OPENED: &str = r#"{"kind":"opened","number":21,"title":"Update bar to v3","url":"u/21","actor":"renovate-bot","detail":"opened","branch":"renovate/bar-3.x","author":"renovate-bot"}"#;

const DIVERGED: &str = "work-start: cannot update renovate/bar-3.x: fetch-gitlab-mr: local renovate/bar-3.x \
and origin/renovate/bar-3.x diverged, reconcile them and re-run";

/// A live hub with a waiting client gets the bump PR, and the bump agent does not start. Returns
/// the first event of the client.
fn failed_bump_start(w: &Watchd) -> serde_json::Value {
    live_hub(w);
    std::fs::write(w.workspaces().join("start"), DIVERGED).unwrap();
    let hub = w.start(w.wait_command());
    wait_for(5, || w.waiting(&w.session_id()));

    w.events("app", &[BUMP_OPENED.to_string()]);
    let run = hub.wait(10).expect("the hub client gets the failed start");

    serde_json::from_str(run.out.lines().next().unwrap_or_default()).unwrap()
}

#[test]
fn failed_bump_start_wakes_the_hub_with_the_error_and_stays_in_needs_you() {
    let w = Watchd::new();

    let event = failed_bump_start(&w);
    let report = w.report("{}", &["--print"]);

    assert_eq!(event["kind"], "opened", "{event}");
    assert_eq!(event["ask"]["route"], "bump", "{event}");
    assert_eq!(event["ask"]["failed"], DIVERGED, "{event}");
    let row = report
        .out
        .lines()
        .find(|line| line.contains("Update bar to v3"))
        .unwrap_or_default();
    assert!(row.contains("Needs you") && row.contains("diverged"), "{}", report.out);
    let items = std::fs::read_to_string(w.watchd.join("items/app.json")).unwrap_or_default();
    assert!(items.contains("ask:bump:21"), "{items}");
}

#[test]
fn answer_start_with_reset_local_starts_the_bump_agent_with_no_placeholder() {
    let w = Watchd::new();
    let row = failed_bump_start(&w)["row"].to_string();
    std::fs::write(w.workspaces().join("start"), "ok").unwrap();

    let run = w.client(&["route", "--row", &row, "--action", "start", "--reset-local"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert_eq!(run.out.trim(), "Route bump: agent started");
    let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
    assert!(
        calls.contains("start_agent renovate/bar-3.x --reset-local bump u/21"),
        "{calls}"
    );
    let items = std::fs::read_to_string(w.watchd.join("items/app.json")).unwrap_or_default();
    assert!(!items.contains("ask:bump:21"), "{items}");
}

#[test]
fn answer_start_of_a_bump_reports_the_stale_bump_agent() {
    let w = Watchd::new();
    let row = failed_bump_start(&w)["row"].to_string();
    std::fs::write(w.workspaces().join("start"), "ok").unwrap();
    std::fs::write(w.workspaces().join("branches"), "renovate/bar-2.x\nrenovate/foo-1.x\n").unwrap();

    let run = w.client(&["route", "--row", &row, "--action", "start"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(
        rows(&w).contains("The bump agent of renovate/bar-2.x is stale"),
        "{}",
        rows(&w)
    );
    assert!(!rows(&w).contains("renovate/foo-1.x"), "{}", rows(&w));
}

/// A released review request of a PR of another author, which starts a review agent.
const REVIEW_REQUEST: &str = r#"{"kind":"todo","number":6,"title":"Add bar","url":"u/6","actor":"anna","detail":"review_requested","branch":"ABC-2/bar","item":"todo:12","author":"bob","waited":true}"#;

/// A second event of the row of the review request.
const UNADDRESSED: &str = r#"{"kind":"unaddressed","number":6,"title":"Add bar","url":"u/6","actor":"","detail":"d","branch":"ABC-2/bar","item":"todo:12"}"#;

/// The type and the route of each event log line of PR 6.
fn pr_6_lines(w: &Watchd) -> Vec<String> {
    let text = std::fs::read_to_string(w.watchd.join("events.jsonl")).unwrap_or_default();
    text.lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .filter(|line| line["event"]["number"] == 6 || line["number"] == 6)
        .map(|line| format!("{} {}", line["type"], line["route"]))
        .collect()
}

fn review_request_lines(w: &Watchd) -> Vec<String> {
    live_hub(w);
    w.events("app", &[REVIEW_REQUEST.to_string(), UNADDRESSED.to_string()]);
    let routed = wait_for(10, || pr_6_lines(w).iter().any(|line| line.starts_with(r#""route""#)));
    assert!(routed, "{:?}", pr_6_lines(w));
    pr_6_lines(w)
}

#[test]
fn review_request_event_line_has_route() {
    let w = Watchd::new();

    let lines = review_request_lines(&w);

    assert_eq!(
        lines,
        [
            r#""event" {"action":"review","notify":true}"#,
            r#""event" null"#,
            r#""route" null"#
        ]
    );
}

#[test]
fn review_request_of_a_pr_with_a_file_in_the_reviews_folder_starts_no_agent() {
    let w = Watchd::new();
    let reviews = w.env.dir.join("ai/app/reviews");
    std::fs::create_dir_all(&reviews).unwrap();
    std::fs::write(reviews.join("2026-10-01-pr-6-x.md"), "").unwrap();
    let folder = w.env.dir.join("ai/{repo}/reviews");
    w.env
        .write_config(&format!("[artifacts]\nreviews = \"{}\"\n", folder.display()));
    live_hub(&w);

    w.events("app", &[REVIEW_REQUEST.to_string()]);
    let written = wait_for(10, || rows(&w).contains("Already reviewed"));

    assert!(written, "{}", rows(&w));
    assert_eq!(pr_6_lines(&w), [r#""event" null"#]);
}

#[test]
fn review_request_event_line_has_the_notify_value_of_the_project_file() {
    let w = Watchd::new();
    std::fs::write(w.env.repo.join(".watchd.toml"), "[routes.review]\nnotify = false\n").unwrap();

    let lines = review_request_lines(&w);

    assert_eq!(lines[0], r#""event" {"action":"review","notify":false}"#);
}

#[test]
fn an_invalid_project_file_gives_one_log_line_with_its_path() {
    let w = Watchd::new();
    let file = w.env.repo.join(".watchd.toml");
    std::fs::write(&file, "[routes.review]\nskil = \"x\"\n").unwrap();

    let lines = review_request_lines(&w);

    assert_eq!(
        lines[0], r#""event" {"action":"review","notify":true}"#,
        "the user file gives the route"
    );
    assert_eq!(w.log_count(&format!("config: {}", file.display())), 1, "{}", w.log());
}

#[test]
fn the_daemon_creates_its_state_folder_and_log() {
    let w = Watchd::new();
    std::fs::remove_dir_all(&w.env.state).unwrap();
    w.events("app", &[ev("todo", 5)]);

    assert_eq!(w.watch(&[]).code, 0);

    assert!(w.watchd.is_dir());
    let pid = w.daemon_pid().expect("a daemon PID");
    let log = w.log();
    let first = log.lines().next().unwrap_or_default();
    assert!(first.ends_with(&format!(" - - daemon start {pid}")), "{log}");
}

#[test]
fn a_daemon_with_no_state_folder_gives_a_client_error_with_the_folder() {
    let w = Watchd::new();
    // A file in the place of the state home: the daemon cannot make its folder or its log.
    std::fs::remove_dir_all(&w.env.state).unwrap();
    std::fs::write(&w.env.state, "").unwrap();

    let run = w.watch(&[]);

    assert_eq!(run.code, 1, "{}", run.out);
    let error = format!(
        "watchd: the daemon did not start, and it has no log in {}",
        w.watchd.display()
    );
    assert_eq!(run.err, error);
}

#[test]
fn the_stderr_of_the_daemon_goes_to_its_log() {
    let w = Watchd::new();
    // A file in the place of a folder of the state: the daemon writes the error to stderr.
    w.write_state("watches", "");
    let mut command = w.command();
    command.arg("daemon");

    let run = w.run(command);

    assert_eq!(run.code, 1);
    assert_eq!(run.err, "");
    let error = format!("watchd: {}: File exists (os error 17)", w.watchd.display());
    assert!(w.log().lines().any(|line| line == error), "{}", w.log());
}

const FLAKY_ROUTE: &str =
    "\n[routes.flaky]\nmatch = { label = \"flaky-test\" }\nskill = \"fix-flaky\"\nargs = \"{url}\"\n";

fn flaky_label(number: u64) -> String {
    format!(
        r#"{{"kind":"labels","number":{number},"title":"Fix login","url":"u/{number}","actor":"bob","detail":"+flaky-test","branch":"ABC-3/login-{number}"}}"#
    )
}

fn new_starts(w: &Watchd) -> Vec<String> {
    let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
    calls
        .lines()
        .filter(|line| line.starts_with("start_new "))
        .map(str::to_string)
        .collect()
}

#[test]
fn started_pair_holds_after_a_restart() {
    let w = hub_with_config(FLAKY_ROUTE);
    w.events("app", &[flaky_label(12)]);
    assert!(wait_for(10, || new_starts(&w).len() == 1), "{}", w.log());
    let old = w.daemon_pid();
    unsafe { libc::kill(old.unwrap_or(0) as i32, libc::SIGKILL) };

    assert_eq!(w.watch(&[]).code, 0);
    assert_ne!(w.daemon_pid(), old);
    w.events("app", &[flaky_label(12)]);
    w.managed_rounds(2);

    assert_eq!(new_starts(&w), ["start_new route flaky mr 12 fix-flaky u/12"]);
}

#[test]
fn second_label_in_one_round_asks() {
    let w = hub_with_config(&format!("{FLAKY_ROUTE}ask = \"Same flaky test?\"\n"));
    let hub = w.start(w.wait_command());
    wait_for(5, || w.waiting(&w.session_id()));

    w.events("app", &[flaky_label(12), flaky_label(13)]);
    let run = hub.wait(10).expect("the hub client gets the ask");

    let event: serde_json::Value = serde_json::from_str(run.out.lines().next().unwrap_or_default()).unwrap();
    assert_eq!(event["number"], 13, "{}", run.out);
    assert_eq!(event["ask"]["route"], "flaky", "{}", run.out);
    assert_eq!(
        event["ask"]["workspaces"],
        serde_json::json!(["ABC-0/route-flaky-mr-12"])
    );
    assert_eq!(new_starts(&w).len(), 1, "{:?}", new_starts(&w));
    w.events("app", &[flaky_label(12), flaky_label(13)]);
    w.managed_rounds(2);
    assert_eq!(new_starts(&w).len(), 1, "{:?}", new_starts(&w));
}

/// A trunk failure with a `detekt` job for the route `lint` and a `test` job for `debug`.
const TRUNK_LINT_FAILED: &str = r#"{"kind":"trunk-failed","number":null,"title":null,"url":"u/-/pipelines/88","actor":"","detail":"pipeline 88 failed","branch":"main","previous":"success","item":"trunk-failed:main","jobs":["detekt","test"],"failed":[{"id":11,"name":"detekt","failure_reason":"script_failure"},{"id":12,"name":"test","failure_reason":"script_failure"}]}"#;

#[test]
fn trunk_pipeline_with_jobs_of_a_route_and_other_jobs_asks_for_debug_only() {
    let w = hub_with_config("\n[routes.lint]\nmatch = { trunk-job = \"detekt*\" }\nprompt = \"Fix lint {url}\"\n");
    w.events("app", &[TRUNK_LINT_FAILED.to_string()]);
    let row = asked_row(&w);

    let run = w.client(&["route", "--row", &row, "--action", "start"]);

    assert_eq!(run.code, 0, "{}", run.err);
    let starts = new_starts(&w);
    assert_eq!(starts.len(), 1, "{starts:?}");
    assert!(
        starts[0].starts_with("start_new debug main pipeline 88 prompt Run `watchd kind problem` first."),
        "{starts:?}"
    );
}

#[test]
fn trunk_pipeline_with_only_jobs_of_a_route_starts_the_route() {
    let w = hub_with_config("\n[routes.lint]\nmatch = { trunk-job = \"detekt*\" }\nprompt = \"Fix lint {url}\"\n");
    let detekt_only = TRUNK_LINT_FAILED
        .replace(r#","test"]"#, "]")
        .replace(r#",{"id":12,"name":"test","failure_reason":"script_failure"}"#, "");

    w.events("app", &[detekt_only]);

    assert!(wait_for(10, || new_starts(&w).len() == 1), "{}", w.log());
    assert_eq!(
        new_starts(&w),
        ["start_new route lint pipeline 88 prompt Fix lint u/-/pipelines/88"]
    );
}

#[test]
fn opened_pr_on_a_matching_branch_starts_the_route_and_no_bump() {
    let w = hub_with_config(
        "\n[routes.major]\nmatch = { branch = \"renovate/*\" }\nskill = \"major-bump\"\nargs = \"{url}\"\nrole = \"bot\"\n",
    );
    let starts = || -> Vec<String> {
        let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
        calls
            .lines()
            .filter(|line| line.starts_with("start_"))
            .map(str::to_string)
            .collect()
    };

    w.events("app", &[BUMP_OPENED.to_string()]);
    assert!(wait_for(10, || !starts().is_empty()), "{}", w.log());
    w.managed_rounds(2);

    assert_eq!(starts(), ["start_agent renovate/bar-3.x major-bump u/21"]);
}

fn hub_inbox(w: &Watchd) -> Vec<serde_json::Value> {
    w.state()["inbox"]["app"].as_array().cloned().unwrap_or_default()
}

/// A `mine` watch of PR 5 in a linked worktree. Returns the key and the worktree.
fn watched_worktree(w: &Watchd) -> (String, std::path::PathBuf) {
    let worktree = w.env.dir.join("wt");
    w.env.commit(&w.env.repo, "one");
    w.env.git(
        &w.env.repo,
        &["worktree", "add", "-q", "-b", "b", worktree.to_str().unwrap()],
    );
    let mut watch = w.watch_command(&["--pr", "5"]);
    watch.current_dir(&worktree);
    assert_eq!(w.run(watch).code, 0);
    (format!("app-{}", support::hash12(&worktree)), worktree)
}

#[test]
fn label_on_a_watched_mr_starts_the_route_and_does_not_wake_the_author() {
    let w = hub_with_config(FLAKY_ROUTE);
    let (author, worktree) = watched_worktree(&w);

    w.events(&author, &[flaky_label(5)]);
    assert!(wait_for(10, || new_starts(&w).len() == 1), "{}", w.log());
    w.managed_rounds(2);

    assert_eq!(new_starts(&w), ["start_new route flaky mr 5 fix-flaky u/5"]);
    assert_eq!(w.inbox_of(&author), "");
    w.events("app", &[flaky_label(5)]);
    w.managed_rounds(2);
    assert_eq!(new_starts(&w), ["start_new route flaky mr 5 fix-flaky u/5"]);
    let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
    assert!(
        calls.contains(&format!("agent_branches {}\n", w.env.repo.display())),
        "{calls}"
    );
    assert!(!calls.contains(&worktree.display().to_string()), "{calls}");
}

#[test]
fn hub_check_gets_the_labels_of_the_label_routes() {
    let w = hub_with_config(FLAKY_ROUTE);

    let checked = wait_for(10, || w.args().contains("--route-label flaky-test"));

    assert!(checked, "{}", w.args());
}

#[test]
fn own_comment_on_a_watched_mr_starts_the_route_and_does_not_wake_the_author() {
    let w = hub_with_config(
        "\n[routes.fix]\nmatch = { comment = \"^/agent fix\", author = \"me\" }\nskill = \"fix\"\nargs = \"{url}\"\n",
    );
    let (author, worktree) = watched_worktree(&w);
    let comment = r#"{"kind":"own-comment","number":5,"title":"Fix login","url":"u/5","actor":"me","detail":"/agent fix","branch":"b","body":"/agent fix"}"#;

    w.events(&author, &[comment.to_string()]);
    assert!(wait_for(10, || new_starts(&w).len() == 1), "{}", w.log());
    w.managed_rounds(2);

    assert_eq!(new_starts(&w), ["start_new route fix mr 5 fix u/5"]);
    assert_eq!(w.inbox_of(&author), "");
    let calls = std::fs::read_to_string(w.workspaces().join("calls")).unwrap_or_default();
    assert!(!calls.contains(&worktree.display().to_string()), "{calls}");
}

#[test]
fn label_on_a_watched_mr_and_on_the_hub_starts_one_agent() {
    let w = hub_with_config(FLAKY_ROUTE);
    let author = w.author_key();
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    std::fs::write(w.workspaces().join("start-sleep"), "2").unwrap();

    w.events(&author, &[flaky_label(5)]);
    w.events("app", &[flaky_label(5)]);
    assert!(wait_for(10, || !new_starts(&w).is_empty()), "{}", w.log());
    w.managed_rounds(2);

    assert_eq!(new_starts(&w), ["start_new route flaky mr 5 fix-flaky u/5"]);
}

#[test]
fn label_on_a_watched_mr_with_no_hub_waits_for_the_next_hub_session() {
    let w = Watchd::new();
    w.env
        .write_config(&format!("[ticket]\nplaceholder = \"ABC-0\"\n{FLAKY_ROUTE}"));
    let author = w.author_key();
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    let items = || std::fs::read_to_string(w.watchd.join("items/app.json")).unwrap_or_default();

    w.events(&author, &[flaky_label(5)]);
    let queued = wait_for(10, || items().contains("ask:flaky:5"));
    w.managed_rounds(2);
    let hub = w.watch_wait(&[]);
    let event = hub
        .out
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|event| event["kind"] == "labels")
        .unwrap_or_default();
    let answer = w.client(&["route", "--row", &event["row"].to_string(), "--action", "start"]);

    assert!(queued, "{}", w.log());
    assert_eq!(w.inbox_of(&author), "");
    assert_eq!(event["ask"]["route"], "flaky", "{}", hub.out);
    assert_eq!(answer.code, 0, "{}", answer.err);
    assert_eq!(new_starts(&w), ["start_new route flaky mr 5 fix-flaky u/5"]);
}

#[test]
fn ask_of_a_watched_mr_goes_to_the_hub_inbox() {
    let w = hub_with_config(&format!("{FLAKY_ROUTE}ask = \"Same flaky test?\"\n"));
    std::fs::write(w.workspaces().join("branches"), "ABC-0/route-flaky-mr-12\n").unwrap();
    let author = w.author_key();
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);

    w.events(&author, &[flaky_label(5)]);
    let asked = wait_for(10, || !hub_inbox(&w).is_empty());
    w.managed_rounds(2);

    assert!(asked, "{}", w.log());
    let inbox = hub_inbox(&w);
    assert_eq!(inbox.len(), 1, "{inbox:?}");
    assert_eq!(inbox[0]["number"], 5);
    assert_eq!(inbox[0]["ask"]["route"], "flaky");
    assert_eq!(
        inbox[0]["ask"]["workspaces"],
        serde_json::json!(["ABC-0/route-flaky-mr-12"])
    );
    let asks: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(w.watchd.join("asks/app.json")).unwrap_or_default())
            .unwrap_or_default();
    assert!(!asks[inbox[0]["row"].to_string()].is_null(), "{asks}");
    assert_eq!(w.inbox_of(&author), "");
    assert_eq!(new_starts(&w), Vec::<String>::new());
}

#[test]
fn pending_ask_of_a_watched_mr_reaches_a_new_hub_session_and_starts_at_the_answer() {
    let w = hub_with_config(&format!("{FLAKY_ROUTE}ask = \"Same flaky test?\"\n"));
    std::fs::write(w.workspaces().join("branches"), "ABC-0/route-flaky-mr-12\n").unwrap();
    let author = w.author_key();
    w.fake(&author, "state", r#"{"version": 5, "present": []}"#);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    w.events(&author, &[flaky_label(5)]);
    let first = w.wait();
    let row = serde_json::from_str::<serde_json::Value>(first.out.lines().next().unwrap_or_default()).unwrap()["row"]
        .to_string();
    w.managed_rounds(2);
    w.unwatch(&["--repo", w.env.repo.to_str().unwrap()]);

    let next = w.watch_wait(&[]);
    let answer = w.client(&["route", "--row", &row, "--action", "start"]);

    let event = next
        .out
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        .find(|event| event["kind"] == "labels")
        .unwrap_or_default();
    assert_eq!(event["ask"]["route"], "flaky", "{}", next.out);
    assert_eq!(event["row"].to_string(), row);
    assert_eq!(answer.code, 0, "{}", answer.err);
    assert_eq!(answer.out.trim(), "Route flaky: agent started");
    assert_eq!(new_starts(&w), ["start_new route flaky mr 5 fix-flaky u/5"]);
    let items = std::fs::read_to_string(w.watchd.join("items/app.json")).unwrap_or_default();
    assert!(!items.contains("ask:flaky:5"), "{items}");
}

/// The row of the ask of a label route on a hub event: PR 13, with PR 12 started.
fn hub_label_ask(w: &Watchd) -> String {
    let hub = w.start(w.wait_command());
    wait_for(5, || w.waiting(&w.session_id()));
    w.events("app", &[flaky_label(12), flaky_label(13)]);
    let run = hub.wait(10).expect("the hub client gets the ask");
    serde_json::from_str::<serde_json::Value>(run.out.lines().next().unwrap_or_default()).unwrap()["row"].to_string()
}

#[test]
fn label_ask_of_a_hub_event_starts_at_the_answer() {
    let w = hub_with_config(&format!("{FLAKY_ROUTE}ask = \"Same flaky test?\"\n"));
    let row = hub_label_ask(&w);

    let answer = w.client(&["route", "--row", &row, "--action", "start"]);

    assert_eq!(answer.code, 0, "{}", answer.err);
    assert_eq!(answer.out.trim(), "Route flaky: agent started");
    assert_eq!(new_starts(&w).len(), 2, "{:?}", new_starts(&w));
    let items = std::fs::read_to_string(w.watchd.join("items/app.json")).unwrap_or_default();
    assert!(!items.contains("ask:flaky:13"), "{items}");
}

#[test]
fn answer_skip_removes_the_ask_item() {
    let w = hub_with_config(&format!("{FLAKY_ROUTE}ask = \"Same flaky test?\"\n"));
    let row = hub_label_ask(&w);

    let answer = w.client(&["route", "--row", &row, "--action", "skip"]);

    assert_eq!(answer.code, 0, "{}", answer.err);
    let items = std::fs::read_to_string(w.watchd.join("items/app.json")).unwrap_or_default();
    assert!(!items.contains("ask:flaky:13"), "{items}");
}

#[test]
fn failed_start_keeps_the_ask_item_and_the_ask() {
    let w = hub_with_config(&format!("{FLAKY_ROUTE}ask = \"Same flaky test?\"\n"));
    let row = hub_label_ask(&w);
    std::fs::write(w.workspaces().join("start"), "busy").unwrap();

    let answer = w.client(&["route", "--row", &row, "--action", "start"]);

    assert_eq!(answer.code, 1);
    let items = std::fs::read_to_string(w.watchd.join("items/app.json")).unwrap_or_default();
    assert!(items.contains("ask:flaky:13"), "{items}");
    let asks = std::fs::read_to_string(w.watchd.join("asks/app.json")).unwrap_or_default();
    assert!(asks.contains("route flaky mr 13"), "{asks}");
}

/// A summary of the fake forge with no PRs, for the project `p`.
const SUMMARY_JSON: &str = r#"{"me":"me","project_ref":"p","prs":{},"opened":[]}"#;

/// The calls of each summary round: the summary line, then the lines of its checks.
fn summary_rounds(w: &Watchd) -> Vec<Vec<String>> {
    let mut rounds: Vec<Vec<String>> = Vec::new();
    for line in w.args().lines() {
        match (line.starts_with("summary"), rounds.last_mut()) {
            (true, _) => rounds.push(Vec::new()),
            (false, Some(round)) => round.push(line.to_string()),
            (false, None) => {}
        }
    }
    rounds
}

fn summary_lines(w: &Watchd) -> Vec<String> {
    w.args()
        .lines()
        .filter(|line| line.starts_with("summary"))
        .map(str::to_string)
        .collect()
}

#[test]
fn round_calls_summary_once() {
    let w = Watchd::new();
    live_hub(&w);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    w.managed_rounds(1);
    w.clear_args();
    let done = w.log_count("round done:");

    w.managed_rounds(3);

    let rounds = w.log_count("round done:") - done;
    let summaries = summary_lines(&w);
    assert!(summaries.len().abs_diff(rounds) <= 1, "{rounds} rounds: {}", w.args());
    assert_eq!(summaries[0], "summary 5", "{}", w.args());
}

#[test]
fn first_and_each_fifth_round_is_full() {
    let w = Watchd::new();
    live_hub(&w);

    w.managed_rounds(7);

    let full: Vec<bool> = summary_rounds(&w)
        .iter()
        .map(|round| round.first().is_some_and(|line| line == "full"))
        .collect();
    assert!(full.len() >= 7, "{}", w.args());
    assert_eq!(full[..6], [true, false, false, false, false, true], "{}", w.args());
}

#[test]
fn failed_summary_fails_the_round_and_the_next_round_tries_again() {
    let w = Watchd::new();
    live_hub(&w);
    w.managed_rounds(2);
    w.clear_args();
    std::fs::write(w.events.join("summary.err"), "network\nconnection refused\n").unwrap();
    assert!(
        wait_for(10, || w.log_count("network error: connection refused") > 0),
        "{}",
        w.log()
    );
    std::fs::remove_file(w.events.join("summary.err")).unwrap();

    w.managed_rounds(2);

    let rounds = summary_rounds(&w);
    let first_failed = rounds.iter().position(Vec::is_empty).unwrap_or(rounds.len());
    let failed = rounds[first_failed..]
        .iter()
        .take_while(|round| round.is_empty())
        .count();
    let good = &rounds[first_failed + failed..];
    assert!(failed > 0 && !good.is_empty(), "{}", w.args());
    assert!(good.iter().all(|round| !round.is_empty()), "{}", w.args());
    assert_eq!(good[0].first().map(String::as_str), Some("full"), "{}", w.args());
    assert_eq!(w.log_count("graphql off"), 0, "{}", w.log());
}

#[test]
fn pr_in_no_target_loses_its_detail_file() {
    let w = Watchd::new();
    std::fs::write(w.events.join("summary.json"), SUMMARY_JSON).unwrap();
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    let details = w.watchd.join("details");
    std::fs::create_dir_all(&details).unwrap();
    for name in ["p-5.json", "p-9.json", "q-9.json", "p-9.txt"] {
        std::fs::write(details.join(name), "{}").unwrap();
    }

    w.managed_rounds(2);

    let mut names: Vec<String> = std::fs::read_dir(&details)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["p-5.json", "p-9.txt", "q-9.json"]);
}

#[test]
fn notice_of_a_round_is_sent_once() {
    let w = Watchd::new();
    live_hub(&w);
    let notice = w.events.join("notice");
    std::fs::write(&notice, "No notes.\nNo notes.\n").unwrap();

    assert!(
        wait_for(10, || std::fs::read_to_string(&notice)
            .unwrap_or_default()
            .trim()
            .is_empty()),
        "{}",
        w.log()
    );
    w.managed_rounds(2);

    let log = std::fs::read_to_string(w.watchd.join("events.jsonl")).unwrap_or_default();
    let events = log.lines().filter(|line| line.contains(r#""kind":"notice""#)).count();
    assert_eq!(events, 1, "{log}");
    assert_eq!(w.log_count("notice: No notes."), 1, "{}", w.log());
}
