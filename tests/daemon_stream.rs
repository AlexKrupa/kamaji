//! The Event Streams of the GitHub PRs.

mod support;

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::json;
use support::daemon::{Kamaji, end, sleep, wait_for};
use support::{github_pr, hash12};

const LISTENING: &str = ": listening";

/// The managed loops use the real waits, so that each forge round after the first one is of a poke.
fn with_streams() -> Kamaji {
    let mut w = with_short_waits();
    w.env.remove_env("KAMAJI_MANAGED_SECONDS");
    w
}

fn with_short_waits() -> Kamaji {
    let w = Kamaji::with_real_forges();
    std::fs::create_dir_all(streams(&w)).unwrap();
    let repo = w.env.dir.join("hubapp");
    w.env.git_repo(&repo, "https://github.com/me/app.git");
    w.env.commit(&repo, "one");
    w
}

fn streams(w: &Kamaji) -> PathBuf {
    w.env.mock.join("gh/streams")
}

fn worktree(w: &Kamaji, branch: &str) -> PathBuf {
    let path = w.env.dir.join(format!("wt-{branch}"));
    let args = ["worktree", "add", "-q", "-b", branch, path.to_str().unwrap()];
    w.env.git(&w.env.dir.join("hubapp"), &args);
    path
}

fn save_pr(w: &Kamaji, number: u64, state: &str) {
    let mut answer = github_pr("approved");
    answer["Base"]["number"] = json!(number);
    answer["Base"]["url"] = json!(format!("https://github.com/me/app/pull/{number}"));
    answer["Base"]["state"] = json!(state);
    w.env.gh_answer(&format!("pr_{number}.json"), &answer.to_string());
}

fn watch_command(w: &Kamaji, program: &Path, folder: &Path, number: u64) -> Command {
    let mut command = w.command_of(program);
    command.current_dir(folder);
    command.args(["watch", "--session", &w.session_id(), "--pr", &number.to_string()]);
    command
}

/// Watches the open PR `number` in a new worktree. Returns the key.
fn watch_pr(w: &Kamaji, program: &Path, number: u64) -> String {
    save_pr(w, number, "OPEN");
    let folder = worktree(w, &format!("branch-{number}"));
    let run = w.run(watch_command(w, program, &folder, number));
    assert_eq!(run.code, 0, "{}", run.err);
    format!("hubapp-{}", hash12(&folder))
}

/// Watches PR 1 and waits for the forge round of its new stream. Returns the key and the rounds.
fn listen_to_pr_1(w: &Kamaji) -> (String, u64) {
    let key = watch_pr(w, support::kamaji_binary(), 1);
    let ready = wait_for(10, || w.log_count(LISTENING) == 1 && w.rounds_of(&key) == 2);
    assert!(ready, "{}", w.log());
    (key, 2)
}

/// The fake reads the file while it has the name, so the file gets the name with its full text.
fn give(w: &Kamaji, name: &str, text: &str) {
    let new = streams(w).join("new");
    std::fs::write(&new, text).unwrap();
    std::fs::rename(new, streams(w).join(name)).unwrap();
}

/// The PR number and the PID of each started process.
fn starts(w: &Kamaji) -> Vec<(u64, u32)> {
    let text = std::fs::read_to_string(streams(w).join("starts")).unwrap_or_default();
    let number_and_pid = |line: &str| {
        let (number, pid) = line.split_once(' ')?;
        Some((number.parse().ok()?, pid.parse().ok()?))
    };
    text.lines().filter_map(number_and_pid).collect()
}

/// The PRs with a process, which can also be the shell that ends `gh` with the daemon. Each start has
/// its own process group.
fn running(w: &Kamaji) -> Vec<u64> {
    let has_process = |pid: u32| unsafe { libc::kill(-(pid as i32), 0) == 0 };
    let live = starts(w).into_iter().filter(|(_, pid)| has_process(*pid));
    let mut numbers: Vec<u64> = live.map(|(number, _)| number).collect();
    numbers.sort_unstable();
    numbers
}

const EVENT: &str = "{\"type\":\"com.github.pull_request.comment.created.v1\"}\n";

#[test]
fn several_events_of_a_watched_pr_start_one_forge_round() {
    let w = with_streams();
    let (key, rounds) = listen_to_pr_1(&w);

    give(&w, "1.events", &EVENT.repeat(6));
    let checked = wait_for(10, || w.rounds_of(&key) > rounds);
    sleep(3);

    assert!(checked, "{}", w.log());
    assert_eq!(w.rounds_of(&key), rounds + 1, "{}", w.log());
    let types = [
        "check_suite.status.changed",
        "comment.created",
        "head.changed",
        "merge_conflict",
        "review.submitted",
        "state.changed",
    ]
    .map(|name| format!("com.github.pull_request.{name}.v1"));
    assert_eq!(
        w.env.calls_with("gh event"),
        format!(
            "gh event listen --follow --resource https://github.com/me/app/pull/1 --event {}",
            types.join(",")
        )
    );
}

#[test]
fn a_process_that_ends_starts_again_with_a_forge_round() {
    let w = with_streams();
    let (key, rounds) = listen_to_pr_1(&w);

    let limit = "access forbidden: HTTP 403: API rate limit exceeded for user ID 1";
    give(&w, "1.end", &format!("{limit}\n"));
    let again = wait_for(10, || starts(&w).len() == 2 && w.rounds_of(&key) == rounds + 1);
    let one_process = wait_for(10, || running(&w) == [1]);
    let deleted = "subscription sub_1 was deleted\nTo keep listening, run the command again.\n";
    give(&w, "1.end", deleted);
    let text = "end: subscription sub_1 was deleted To keep listening, run the command again.";
    let doubled = wait_for(10, || w.log_count(&format!("{text} Start again in 2 s")) == 1);

    assert!(again && doubled, "{}", w.log());
    assert_eq!(
        w.log_count(&format!("end: {limit}. Start again in 1 s")),
        1,
        "{}",
        w.log()
    );
    assert!(one_process, "{:?}", starts(&w));
}

fn a_refusal_changes_nothing_in_the_forge_rounds(refusal: &str) {
    let w = with_short_waits();
    give(&w, "refusal", refusal);
    let keys = [1, 2].map(|number| watch_pr(&w, support::kamaji_binary(), number));
    assert!(wait_for(10, || w.log_count("streams refused: ") == 1), "{}", w.log());
    w.managed_rounds(1);
    let started = starts(&w).len();

    w.managed_rounds(3);

    assert_eq!(starts(&w).len(), started, "{}", w.log());
    assert_eq!(w.log_count("streams refused: "), 1, "{}", w.log());
    assert!(keys.iter().all(|key| w.has_watch(key)), "{}", w.log());
}

#[test]
fn an_account_with_no_streams_gets_only_the_forge_rounds() {
    let text = "event subscriptions are in preview and not enabled for this account: HTTP 403: Forbidden";
    a_refusal_changes_nothing_in_the_forge_rounds(&format!("{text}\nTo join the preview waitlist, see: u\n"));
}

#[test]
fn an_old_gh_with_no_streams_gets_only_the_forge_rounds() {
    a_refusal_changes_nothing_in_the_forge_rounds("unknown command \"event\" for \"gh\"\n\nUSAGE\n  gh <command>\n");
}

#[test]
fn ten_prs_get_a_stream_and_the_pr_of_a_live_agent_comes_first() {
    let w = with_short_waits();
    let stacked = worktree(&w, "b11");
    let repo = w.env.dir.join("hubapp");
    w.env.git(&repo, &["update-ref", "refs/spice/data", "HEAD"]);
    let mut stack = String::from("{\"name\":\"main\"}\n");
    for number in 1..=11 {
        save_pr(&w, number, "OPEN");
        let down = match number {
            1 => "main".to_string(),
            _ => format!("b{}", number - 1),
        };
        let url = format!("https://github.com/me/app/pull/{number}");
        let branch = json!({"name": format!("b{number}"), "current": number == 11, "down": {"name": down},
            "change": {"id": format!("#{number}"), "url": url}});
        stack.push_str(&format!("{branch}\n"));
    }
    w.env.fake_spice(&stacked, &stack);
    let follow = w.follower(&w.env.dir);
    w.client_in(&stacked, &["status"]);
    let full = wait_for(15, || running(&w).len() == 10);
    w.managed_rounds(2);
    let without_agent = running(&w);

    watch_pr(&w, support::kamaji_binary(), 20);
    let agent_first = wait_for(10, || {
        let running = running(&w);
        running.len() == 10 && running.contains(&20)
    });
    end(follow);

    assert!(full, "{:?}: {}", starts(&w), w.log());
    assert_eq!(without_agent.len(), 10, "{without_agent:?}");
    assert!(agent_first, "{:?}: {}", running(&w), w.log());
    // The streams of the other PRs go on.
    assert_eq!(starts(&w).len(), 11, "{:?}", starts(&w));
}

#[test]
fn a_closed_pr_ends_its_process() {
    let w = with_streams();
    listen_to_pr_1(&w);

    save_pr(&w, 1, "CLOSED");
    give(&w, "1.events", EVENT);

    assert!(wait_for(10, || running(&w).is_empty()), "{}", w.log());
    assert_eq!(starts(&w).len(), 1);
}

#[test]
fn an_event_starts_no_forge_round_with_few_api_points_left() {
    let w = with_streams();
    let (key, rounds) = listen_to_pr_1(&w);
    w.env.gh_answer("remaining", "900");
    give(&w, "1.events", EVENT);
    assert!(wait_for(10, || w.rounds_of(&key) == rounds + 1), "{}", w.log());

    give(&w, "1.events", EVENT);
    sleep(4);

    assert_eq!(w.rounds_of(&key), rounds + 1, "{}", w.log());
}

fn kill_daemon(w: &Kamaji, signal: i32) {
    unsafe { libc::kill(w.daemon_pid().unwrap() as i32, signal) };
}

#[test]
fn a_daemon_stop_leaves_no_process() {
    let w = with_streams();
    listen_to_pr_1(&w);
    assert_eq!(running(&w), [1]);

    kill_daemon(&w, libc::SIGTERM);

    assert!(wait_for(10, || running(&w).is_empty()), "{:?}", starts(&w));
}

#[test]
fn a_crash_of_the_daemon_leaves_no_process() {
    let w = with_streams();
    listen_to_pr_1(&w);
    assert_eq!(running(&w), [1]);

    kill_daemon(&w, libc::SIGKILL);

    assert!(wait_for(10, || running(&w).is_empty()), "{:?}", starts(&w));
}

#[test]
fn a_restart_of_the_daemon_leaves_only_the_new_process() {
    let w = with_streams();
    let program = w.env.dir.join("bin/kamaji");
    std::fs::copy(support::kamaji_binary(), &program).unwrap();
    watch_pr(&w, &program, 1);
    assert!(wait_for(10, || running(&w) == [1]), "{}", w.log());

    // The rename gives the binary a new inode, as an install does.
    let new = program.with_extension("new");
    std::fs::copy(&program, &new).unwrap();
    std::fs::rename(&new, &program).unwrap();
    let restarted = wait_for(10, || starts(&w).len() == 2);

    assert!(restarted, "{}", w.log());
    assert!(wait_for(10, || running(&w) == [1]), "{:?}", starts(&w));
}
