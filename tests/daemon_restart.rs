mod support;

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::OnceLock;

use kamaji::daemon::store::UPGRADE_TEXT;
use serde_json::json;
use support::Checks;
use support::daemon::{Kamaji, alive, end, ev, is_daemon, norow, wait_for};

fn yes_no(value: bool) -> &'static str {
    if value { "yes" } else { "no" }
}

/// A check installs a new binary over this copy under a live daemon and client.
fn copy_binary(w: &Kamaji) -> PathBuf {
    let copy = w.env.dir.join("bin/kamaji");
    std::fs::copy(support::kamaji_binary(), &copy).unwrap();
    copy
}

/// The rename gives the binary a new inode, as build.sh does.
fn install_copy(copy: &Path) {
    let new = copy.with_extension("new");
    std::fs::copy(copy, &new).unwrap();
    std::fs::rename(&new, copy).unwrap();
}

fn watch_copy(w: &Kamaji, copy: &Path, args: &[&str]) -> Command {
    let mut command = w.command_of(copy);
    command.args(["watch", "--session", &w.session_id()]).args(args);
    command
}

fn wait_copy(w: &Kamaji, copy: &Path) -> Command {
    let mut command = w.command_of(copy);
    let pid = w.session_pid().to_string();
    command.args(["wait", "--session", &w.session_id(), "--harness-pid", &pid]);
    command
}

fn starts_of(w: &Kamaji, pid: Option<u32>) -> usize {
    let line = format!("daemon start {}", pid.unwrap_or(0));
    w.log().lines().filter(|text| text.ends_with(&line)).count()
}

/// The fake forge writes `args` before it takes the events.
fn events_taken(w: &Kamaji) -> bool {
    std::fs::read_to_string(w.events.join("app.jsonl")).is_ok_and(|text| text.is_empty())
}

fn new_binary() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let copy = copy_binary(&w);
        w.events("app", &[ev("todo", 5)]);
        w.run(watch_copy(&w, &copy, &[]));
        w.run(wait_copy(&w, &copy));
        let old = w.daemon_pid();
        install_copy(&copy);
        wait_for(10, || starts_of(&w, old) == 2);
        w.events("app", &[ev("todo", 6)]);
        w.run(watch_copy(&w, &copy, &[]));
        let run = w.run(wait_copy(&w, &copy));
        c.check(
            "a new binary is installed: the daemon restarts with the same PID",
            format!("0 {} 2 yes", ev("todo", 6)),
            format!(
                "{} {} {} {}",
                run.code,
                norow(&run.out),
                starts_of(&w, old),
                yes_no(w.daemon_pid() == old && is_daemon(old))
            ),
        );
        c
    })
}

fn new_binary_client() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::with_real_wait();
        let mut c = Checks::default();
        let copy = copy_binary(&w);
        w.run(watch_copy(&w, &copy, &["--reset"]));
        let client = w.start(wait_copy(&w, &copy));
        wait_for(10, || w.rounds_of("app") >= 1 && w.waiting(&w.session_id()));
        let old = w.daemon_pid();
        w.env.write_forge_state("app", r#"{"version": 6, "todo": 1}"#);
        // The interval is long: the forge round of this event is the first forge round of the new
        // daemon.
        w.events("app", &[ev("todo", 5)]);
        install_copy(&copy);
        let run = client.wait(10).unwrap();
        c.check(
            "a new binary: the client connects again and gets the events once",
            format!("0 {} 2", ev("todo", 5)),
            format!("{} {} {}", run.code, norow(&run.out), starts_of(&w, old)),
        );
        let watch = w.watch_of("app");
        let fresh = w.state()["forge"]["app"]["todo"].is_null();
        c.check(
            "a new binary: the watch keeps its flags, and the forge state stays",
            "120 no",
            format!("{} {}", watch["max_interval_seconds"], yes_no(fresh)),
        );
        c
    })
}

fn daemon_killed() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        w.watch(&[]);
        let client = w.start(w.wait_command());
        wait_for(10, || w.waiting(&w.session_id()));
        let old = w.daemon_pid();
        w.kill_daemon();
        w.events("app", &[ev("todo", 7)]);
        let run = client.wait(10).unwrap();
        c.check(
            "daemon killed: client starts it, event not lost",
            format!("0 {}", ev("todo", 7)),
            format!("{} {}", run.code, norow(&run.out)),
        );
        c.check(
            "daemon killed: new daemon",
            "yes",
            yes_no(w.daemon_pid() != old && is_daemon(w.daemon_pid())),
        );
        c
    })
}

fn slow_check(w: &Kamaji) -> support::daemon::Background {
    w.events("app", &[ev("todo", 5)]);
    w.watch_wait(&[]);
    w.fake("app", "sleep", "3\n");
    w.events("app", &[ev("todo", 6)]);
    w.watch(&[]);
    let client = w.start(w.wait_command());
    wait_for(5, || events_taken(w));
    client
}

fn killed_during_check() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::with_real_wait();
        let mut c = Checks::default();
        let client = slow_check(&w);
        w.kill_daemon();
        w.events("app", &[ev("todo", 8)]);
        let run = client.wait(10).unwrap();
        c.check(
            "daemon killed during a check: client starts it, the next check gives the event",
            format!("0 {}", ev("todo", 8)),
            format!("{} {}", run.code, norow(&run.out)),
        );
        c
    })
}

fn leftover_socket() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        std::fs::create_dir_all(&w.kamaji).unwrap();
        std::fs::write(w.kamaji.join("daemon.sock"), "").unwrap();
        w.events("app", &[ev("todo", 5)]);
        let run = w.watch_wait(&[]);
        c.check(
            "leftover socket file with no daemon: client gets events",
            format!("0 {}", ev("todo", 5)),
            format!("{} {}", run.code, norow(&run.out)),
        );
        c
    })
}

fn log_size() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        std::fs::create_dir_all(&w.kamaji).unwrap();
        let lines: String = (1..=12000).map(|number| format!("{number}\n")).collect();
        std::fs::write(w.kamaji.join("kamaji.log"), lines).unwrap();
        w.events("app", &[ev("todo", 5)]);
        w.watch(&[]);
        c.check(
            "log over 10000 lines: the daemon keeps the last 5000",
            "7001",
            w.log().lines().next().unwrap_or_default().to_string(),
        );
        c
    })
}

fn sigterm_during_check() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::with_real_wait();
        let mut c = Checks::default();
        let client = slow_check(&w);
        let pid = w.daemon_pid();
        unsafe { libc::kill(pid.unwrap() as i32, libc::SIGTERM) };
        let run = client.wait(10).unwrap();
        c.check(
            "the daemon gets SIGTERM during a check: event not lost",
            format!("0 {}", ev("todo", 6)),
            format!("{} {}", run.code, norow(&run.out)),
        );
        c.check(
            "the daemon gets SIGTERM during a check: daemon gone",
            "yes",
            yes_no(pid.is_some_and(|pid| wait_for(10, || !alive(pid)))),
        );
        c
    })
}

fn network_down() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let nc = w.env.dir.join("bin/nc");
        w.events("app", &[ev("todo", 5)]);
        w.watch_wait(&[]);
        std::fs::write(&nc, "#!/bin/sh\nexit 1\n").unwrap();
        w.fake("app", "exit", "4\n");
        w.watch(&[]);
        let client = w.start(w.wait_command());
        wait_for(5, || w.log_count("network error") > 0);
        w.local_rounds(2);
        c.check(
            "network down: no client error, watch stays",
            "running no",
            format!(
                "{} {}",
                if client.running() { "running" } else { "stopped" },
                w.watch_gone("app")
            ),
        );
        w.unwatch(&["--repo", w.env.repo.to_str().unwrap()]);
        client.code();
        std::fs::write(&nc, "#!/bin/sh\nexit 0\n").unwrap();
        c
    })
}

/// The state folder of a daemon of an older format: a hub watch of the session, a watch of session
/// `s8` that the current format cannot read, an event in the inbox that the session did not get, a
/// session whose watch the user stopped, and the files that a format change keeps.
fn old_state(w: &Kamaji, format: Option<&str>) {
    for folder in ["watches", "sessions", "inbox"] {
        std::fs::create_dir_all(w.kamaji.join(folder)).unwrap();
    }
    if let Some(format) = format {
        std::fs::write(w.kamaji.join("format"), format!("{format}\n")).unwrap();
    }
    std::fs::write(w.kamaji.join("daemon.lock"), "").unwrap();
    std::fs::write(w.kamaji.join("kamaji.log"), "old line\n").unwrap();
    let id = w.session_id();
    // `role` and `first_role` make this version-5 watch readable.
    let watch = json!({
        "version": 5, "key": "app", "slug": "app", "repo": w.env.repo, "role": "hub",
        "first_role": "hub", "prs": [], "max_interval_seconds": 120, "session": id, "ended_prs": [],
    });
    // A readable file in `watches/` tests the later reset path, which keeps readable watches.
    std::fs::write(w.kamaji.join("watches/app.json"), watch.to_string()).unwrap();
    let old = json!({
        "version": 5, "key": "old", "slug": "app", "repo": w.env.repo, "mode": "hub", "prs": [],
        "session": "s8", "ended_prs": [],
    });
    std::fs::write(w.kamaji.join("watches/old.json"), old.to_string()).unwrap();
    let session = json!({"version": 5, "harness_pid": w.session_pid(), "harness_gone_at": null});
    std::fs::write(w.kamaji.join(format!("sessions/{id}.json")), session.to_string()).unwrap();
    std::fs::write(w.kamaji.join("sessions/stopped.json"), session.to_string()).unwrap();
    let other = json!({"version": 5, "harness_pid": std::process::id(), "harness_gone_at": null});
    std::fs::write(w.kamaji.join("sessions/s8.json"), other.to_string()).unwrap();
    let routed = ev("ci", 5).replacen('}', r#","row":1}"#, 1);
    std::fs::write(w.kamaji.join("inbox/app.jsonl"), format!("{routed}\n")).unwrap();
}

fn entry_count(folder: &Path) -> usize {
    std::fs::read_dir(folder).map_or(0, |entries| entries.count())
}

fn format_of(w: &Kamaji) -> String {
    std::fs::read_to_string(w.kamaji.join("format"))
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn format_change() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        old_state(&w, Some("5"));
        w.fake(
            "app",
            "state",
            r#"{"version": 6, "trunk_ci": {"id": "1", "status": "passed", "time_ms": 1000}}"#,
        );
        let unreadable = w.run(w.as_session(w.wait_command(), "s8", std::process::id()));
        c.check(
            "a format change keeps the readable watches, the lock, and the log",
            "1 6 1 old line yes",
            format!(
                "{} {} {} {} {}",
                entry_count(&w.kamaji.join("watches")),
                format_of(&w),
                w.log_count("state reset: format 5 to 6"),
                w.log().lines().next().unwrap_or_default(),
                yes_no(w.kamaji.join("daemon.lock").exists())
            ),
        );
        let again = w.run(w.as_session(w.wait_command(), "s8", std::process::id()));
        c.check(
            "a session with a watch that the new format cannot read gets the upgrade error",
            "1 yes 0 []",
            format!(
                "{} {} {} [{}]",
                unreadable.code,
                yes_no(unreadable.err.contains(UPGRADE_TEXT)),
                again.code,
                again.err
            ),
        );
        let other = w.run(w.as_session(w.wait_command(), "s9", std::process::id()));
        c.check(
            "a session with no watch gets no upgrade error",
            "0 [] []",
            format!("{} [{}] [{}]", other.code, other.out, other.err),
        );
        let stopped = w.run(w.as_session(w.wait_command(), "stopped", std::process::id()));
        c.check(
            "a session with a session file but no watch gets no upgrade error",
            "0 [] []",
            format!("{} [{}] [{}]", stopped.code, stopped.out, stopped.err),
        );
        wait_for(10, || w.rounds_of("app") >= 1);
        c.check(
            "the first check after a reset sends no event",
            "[]",
            format!("[{}]", w.inbox_of("app")),
        );
        w.events("app", &[ev("todo", 6)]);
        let run = w.wait();
        c.check(
            "a kept watch gets events after a format change with no new watch command",
            format!("0 {} []", ev("todo", 6)),
            format!("{} {} [{}]", run.code, norow(&run.out), run.err),
        );
        c
    })
}

#[test]
fn a_format_change_keeps_the_readable_watches_the_lock_and_the_log() {
    format_change().assert("a format change keeps the readable watches, the lock, and the log");
}

#[test]
fn a_session_with_a_session_file_but_no_watch_gets_no_upgrade_error() {
    format_change().assert("a session with a session file but no watch gets no upgrade error");
}

#[test]
fn a_session_with_an_unreadable_watch_gets_the_upgrade_error() {
    format_change().assert("a session with a watch that the new format cannot read gets the upgrade error");
}

#[test]
fn a_session_with_no_watch_gets_no_upgrade_error() {
    format_change().assert("a session with no watch gets no upgrade error");
}

#[test]
fn the_first_check_after_a_reset_sends_no_event() {
    format_change().assert("the first check after a reset sends no event");
}

#[test]
fn a_kept_watch_gets_events_after_a_format_change() {
    format_change().assert("a kept watch gets events after a format change with no new watch command");
}

#[test]
fn a_format_change_keeps_the_start_time_of_the_harness_process() {
    let w = Kamaji::new();
    old_state(&w, Some("5"));
    let id = w.session_id();
    let ended = json!({"version": 5, "harness_pid": w.session_pid(), "harness_started_at_micros": 1,
        "harness_gone_at": null});
    std::fs::write(w.kamaji.join(format!("sessions/{id}.json")), ended.to_string()).unwrap();

    let follow = w.follower(&w.env.dir);
    let away = wait_for(5, || w.state()["sessions"][&id]["harness_gone_at"].is_i64());
    end(follow);

    assert_eq!(w.log_count("state reset: format 5 to 6"), 1, "{}", w.log());
    assert!(away, "{}", w.state());
}

/// The state file of a worktree of an older format, with a value in `status` that no format has.
fn old_worktree(w: &Kamaji, path: &Path, facts: serde_json::Value) {
    let mut state = json!({
        "version": 5, "path": path, "repo": w.env.repo.canonicalize().unwrap(), "branch": "b", "key": "old",
        "stack": [], "prs": [7], "status": {"app": ["unknown"]},
    });
    state
        .as_object_mut()
        .unwrap()
        .extend(facts.as_object().unwrap().clone());
    let file = format!("worktrees/{}.json", support::hash12(path));
    w.write_state(&file, &state.to_string());
}

#[test]
fn a_format_change_keeps_the_worktree_facts_and_the_review_links_of_a_repo_with_no_watch() {
    let w = Kamaji::new();
    w.env.commit(&w.env.repo, "one");
    let linked = w.env.dir.join("wt");
    w.env.git(
        &w.env.repo,
        &["worktree", "add", "-q", "-b", "b", linked.to_str().unwrap()],
    );
    let (main, linked) = (w.env.repo.canonicalize().unwrap(), linked.canonicalize().unwrap());
    let artifacts = json!([{"target": "/plans/a.md", "work": 3, "branch": "b"}]);
    let work = json!({"id": 3, "started_at": 5, "branches": ["b"], "kind": "change", "phase": {"unknown": 1}});
    let merged = json!({"id": 1, "started_at": 3, "branches": ["gone"], "kind": "change", "phase": "done"});
    let report = json!({"id": 2, "started_at": 4, "branches": [], "kind": "question", "phase": "report"});
    old_worktree(
        &w,
        &linked,
        json!({
            "role": "mine", "first_role": "bot", "works": [merged, report, work], "artifacts": artifacts,
            "merged_branches": ["gone"], "stage": "stopped",
        }),
    );
    let hub = json!({"session": "s1", "mode": "manual"});
    old_worktree(
        &w,
        &main,
        json!({"role": "hub", "first_role": 3, "works": [], "hub": hub}),
    );
    w.write_state("worktrees/list.json", "[]");
    let reviews = json!([{"worktree": linked, "number": 20}]);
    w.write_state("reviews.json", &json!({"version": 5, "reviews": reviews}).to_string());
    std::fs::write(w.kamaji.join("format"), "5\n").unwrap();

    let follow = w.follower(&w.env.dir);
    wait_for(10, || w.log_count("local round end") > 0);
    w.local_rounds(2);
    end(follow);

    assert_eq!(w.log_count("state reset: format 5 to 6"), 1, "{}", w.log());
    let state = w.worktree_state(&linked);
    let work = &state["works"][2];
    assert_eq!(
        (&state["role"], &state["first_role"], &work["kind"], &state["artifacts"]),
        (&json!("mine"), &json!("bot"), &json!("change"), &artifacts),
        "{state}"
    );
    assert_eq!(
        (&state["merged_branches"], &state["stage"]),
        (&json!(["gone"]), &json!("stopped")),
        "{state}"
    );
    assert_eq!(
        (&state["works"][0]["phase"], &state["works"][1]["phase"]),
        (&json!("done"), &json!("report")),
        "{state}"
    );
    assert!(work["phase"].is_string(), "the rounds compute the phase: {state}");
    assert_eq!(state["prs"], json!([]), "the rounds compute the PRs");
    let state = w.worktree_state(&main);
    assert_eq!(
        (&state["role"], &state["first_role"], &state["hub"]),
        (&json!("hub"), &json!(null), &hub),
        "{state}"
    );
    assert_eq!(support::read_json(&w.kamaji.join("reviews.json"))["reviews"], reviews);
}

#[test]
fn a_hub_session_with_an_unreadable_watch_gets_the_upgrade_error_before_a_new_watch() {
    let w = Kamaji::new();
    old_state(&w, Some("5"));
    std::fs::remove_file(w.kamaji.join("watches/app.json")).unwrap();
    let main = w.env.repo.canonicalize().unwrap();
    old_worktree(&w, &main, json!({"role": "hub", "hub": {"session": "s8"}}));
    std::fs::write(w.kamaji.join("format"), "5\n").unwrap();
    let wait = || {
        let mut command = w.as_session(w.wait_command(), "s8", std::process::id());
        command.args(["--dir", w.env.repo.to_str().unwrap()]);
        w.run(command)
    };

    let first = wait();
    let second = wait();

    assert_eq!(first.code, 1, "{}", first.out);
    assert!(first.err.contains(UPGRADE_TEXT), "{}", first.err);
    assert_eq!(second.code, 0, "{}", second.err);
    assert!(second.out.contains("watch-started"), "{}", second.out);
}

fn inode_of(path: &Path) -> u64 {
    std::fs::metadata(path).map_or(0, |meta| std::os::unix::fs::MetadataExt::ino(&meta))
}

/// The inodes of the lock, the PID file, and the socket, and the first log line.
fn kept_entries(w: &Kamaji) -> String {
    let inodes: Vec<String> = ["daemon.lock", "daemon.pid", "daemon.sock"]
        .iter()
        .map(|name| inode_of(&w.kamaji.join(name)).to_string())
        .collect();
    format!("{} {}", inodes.join(" "), w.log().lines().next().unwrap_or_default())
}

/// A new binary with a new format, under a live daemon with a watch and a waiting client.
fn live_upgrade() -> &'static Checks {
    static CHECKS: OnceLock<Checks> = OnceLock::new();
    CHECKS.get_or_init(|| {
        let w = Kamaji::new();
        let mut c = Checks::default();
        let copy = copy_binary(&w);
        w.run(watch_copy(&w, &copy, &[]));
        let client = w.start(wait_copy(&w, &copy));
        wait_for(10, || w.rounds_of("app") >= 1 && w.waiting(&w.session_id()));
        let old = w.daemon_pid();
        let kept = kept_entries(&w);
        std::fs::write(w.kamaji.join("format"), "5\n").unwrap();
        install_copy(&copy);
        wait_for(10, || w.log_count("state reset: format 5 to 6") == 1);
        w.events("app", &[ev("todo", 7)]);
        let first = client.wait(10).unwrap();
        c.check(
            "a live upgrade: the waiting client keeps the watch and gets its events",
            format!("0 {} []", ev("todo", 7)),
            format!("{} {} [{}]", first.code, norow(&first.out), first.err),
        );
        c.check(
            "a live upgrade: the daemon keeps the lock, PID, socket, and log",
            format!("{kept} 2 1 yes"),
            format!(
                "{} {} {} {}",
                kept_entries(&w),
                starts_of(&w, old),
                w.log_count("state reset: format 5 to 6"),
                yes_no(w.daemon_pid() == old && is_daemon(old))
            ),
        );
        c
    })
}

#[test]
fn a_live_upgrade_the_waiting_client_keeps_the_watch_and_gets_its_events() {
    live_upgrade().assert("a live upgrade: the waiting client keeps the watch and gets its events");
}

#[test]
fn a_live_upgrade_the_daemon_keeps_the_lock_pid_socket_and_log() {
    live_upgrade().assert("a live upgrade: the daemon keeps the lock, PID, socket, and log");
}

#[test]
fn a_missing_format_file_is_a_format_change() {
    let w = Kamaji::new();
    old_state(&w, None);

    let run = w.run(w.as_session(w.wait_command(), "s8", std::process::id()));

    assert_eq!(run.code, 1, "{}", run.err);
    assert_eq!(entry_count(&w.kamaji.join("watches")), 1);
    assert_eq!(format_of(&w), "6");
    assert_eq!(w.log_count("state reset: format none to 6"), 1, "{}", w.log());
}

#[test]
fn a_new_state_folder_gets_the_format_file_and_no_reset() {
    let w = Kamaji::new();

    assert_eq!(w.watch(&[]).code, 0);

    assert_eq!(format_of(&w), "6");
    assert_eq!(w.log_count("state reset"), 0, "{}", w.log());
}

#[test]
fn a_new_binary_is_installed_the_daemon_restarts_with_the_same_pid() {
    new_binary().assert("a new binary is installed: the daemon restarts with the same PID");
}

#[test]
fn a_new_binary_the_client_connects_again_and_gets_the_events_once() {
    new_binary_client().assert("a new binary: the client connects again and gets the events once");
}

#[test]
fn a_new_binary_the_watch_keeps_its_flags_and_the_forge_state_stays() {
    new_binary_client().assert("a new binary: the watch keeps its flags, and the forge state stays");
}

#[test]
fn daemon_killed_client_starts_it_event_not_lost() {
    daemon_killed().assert("daemon killed: client starts it, event not lost");
}

#[test]
fn daemon_killed_new_daemon() {
    daemon_killed().assert("daemon killed: new daemon");
}

#[test]
fn daemon_killed_during_a_check_client_starts_it_the_next_check_gives_the_event() {
    killed_during_check().assert("daemon killed during a check: client starts it, the next check gives the event");
}

#[test]
fn leftover_socket_file_with_no_daemon_client_gets_events() {
    leftover_socket().assert("leftover socket file with no daemon: client gets events");
}

#[test]
fn log_over_10000_lines_the_daemon_keeps_the_last_5000() {
    log_size().assert("log over 10000 lines: the daemon keeps the last 5000");
}

#[test]
fn the_daemon_gets_sigterm_during_a_check_event_not_lost() {
    sigterm_during_check().assert("the daemon gets SIGTERM during a check: event not lost");
}

#[test]
fn the_daemon_gets_sigterm_during_a_check_daemon_gone() {
    sigterm_during_check().assert("the daemon gets SIGTERM during a check: daemon gone");
}

#[test]
fn network_down_no_client_error_watch_stays() {
    network_down().assert("network down: no client error, watch stays");
}

#[test]
fn a_new_session_id_of_the_same_harness_process_after_an_upgrade_gets_the_upgrade_error() {
    let w = Kamaji::new();
    old_state(&w, Some("5"));
    let mut command = w.as_session(w.wait_command(), "cleared", std::process::id());
    command.arg("--inherit-watches");

    let cleared = w.run(command);

    assert_eq!(cleared.code, 1, "{}", cleared.err);
    assert!(cleared.err.contains(UPGRADE_TEXT), "{}", cleared.err);
}

#[test]
fn a_watch_after_an_upgrade_removes_the_upgrade_error() {
    let w = Kamaji::new();
    old_state(&w, Some("5"));

    assert_eq!(w.watch(&[]).code, 0);
    w.events("app", &[ev("todo", 6)]);
    let run = w.wait();

    assert_eq!((run.code, norow(&run.out)), (0, ev("todo", 6)), "{}", run.err);
}

#[test]
fn the_daemon_start_removes_the_folders_of_unfinished_forge_rounds() {
    let w = Kamaji::new();
    w.watch(&[]);
    w.stop_daemon();
    let round = w.kamaji.join("rounds/app-1");
    std::fs::create_dir_all(&round).unwrap();

    w.watch(&[]);

    assert!(is_daemon(w.daemon_pid()));
    assert!(!round.exists());
}
