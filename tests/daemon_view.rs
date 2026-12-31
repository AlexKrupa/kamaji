mod support;

use serde_json::Value;
use support::daemon::{Kamaji, ev, sleep, wait_for};

fn comment(number: u64) -> String {
    serde_json::json!({"kind": "comment", "number": number, "title": "Add foo", "url": "u", "actor": "anna",
        "detail": "Why?", "branch": "b", "item": "thread:d1"})
    .to_string()
}

fn views(output: &std::path::Path, key: &str) -> Vec<Value> {
    std::fs::read_to_string(output)
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|line| line["type"] == "view" && line["key"] == key)
        .collect()
}

fn branches(view: &Value) -> Vec<Value> {
    view["works"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|work| work["branches"].as_array().cloned().unwrap_or_default())
        .collect()
}

fn row_kinds(view: &Value) -> Vec<String> {
    branches(view)
        .iter()
        .flat_map(|branch| branch["rows"].as_array().cloned().unwrap_or_default())
        .map(|row| support::raw(&row["kind"]))
        .collect()
}

fn reported_comment(w: &Kamaji) -> String {
    let author = w.author_key();
    w.fake(&author, "state", r#"{"version": 6, "present": ["thread:d1"]}"#);
    w.events(&author, &[comment(5)]);
    assert_eq!(w.watch_wait(&["--pr", "5"]).code, 0);
    assert_eq!(w.report("{}", &["--pr", "5"]).code, 0);
    author
}

#[test]
fn follow_gets_a_view_after_an_event() {
    let w = Kamaji::new();
    let author = reported_comment(&w);

    let (_follower, output) = w.spawn_logged(follower(&w), "follow.out");
    let found = wait_for(10, || {
        views(&output, &author).iter().any(|view| !row_kinds(view).is_empty())
    });

    assert!(found, "{}", std::fs::read_to_string(&output).unwrap_or_default());
    let view = views(&output, &author).pop().unwrap();
    assert_eq!(branches(&view).len(), 1, "{view}");
    assert_eq!(row_kinds(&view), ["comment"]);
}

#[test]
fn follow_sends_a_changed_view_only_once() {
    let w = Kamaji::new();
    let author = reported_comment(&w);
    w.local_rounds(2);

    let (_follower, output) = w.spawn_logged(follower(&w), "follow.out");
    wait_for(10, || {
        views(&output, &author).iter().any(|view| !row_kinds(view).is_empty())
    });
    let before = views(&output, &author).len();
    sleep(2);

    assert!(before > 0, "{}", std::fs::read_to_string(&output).unwrap_or_default());
    assert_eq!(
        views(&output, &author).len(),
        before,
        "{}",
        std::fs::read_to_string(&output).unwrap_or_default()
    );
}

fn approved(number: u64) -> String {
    serde_json::json!({"kind": "approved", "number": number, "title": "Add foo", "url": "u", "actor": "bob",
        "detail": "approved", "branch": "b"})
    .to_string()
}

fn wait_limited(w: &Kamaji, seconds: u64) -> support::Run {
    support::daemon::run_limited(w.wait_command(), &w.env.dir, seconds)
}

fn view_with(output: &std::path::Path, key: &str, kinds: &[&str]) -> bool {
    wait_for(10, || {
        views(output, key)
            .last()
            .is_some_and(|view| kinds.iter().all(|kind| row_kinds(view).contains(&kind.to_string())))
    })
}

#[test]
fn an_approval_reaches_the_view_and_not_the_agent() {
    let w = Kamaji::new();
    let author = reported_comment(&w);
    let (_follower, output) = w.spawn_logged(follower(&w), "follow.out");

    w.events(&author, &[approved(5)]);
    let wait = wait_limited(&w, 2);
    let found = view_with(&output, &author, &["review"]);

    assert!(found, "{}", std::fs::read_to_string(&output).unwrap_or_default());
    assert_eq!(wait.code, 124, "wait got: {}", wait.out);
}

#[test]
fn a_comment_wakes_and_an_approval_waits_for_the_report() {
    let w = Kamaji::new();
    let author = w.author_key();
    w.fake(&author, "state", r#"{"version": 6, "present": ["thread:d1"]}"#);
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    let (_follower, output) = w.spawn_logged(follower(&w), "follow.out");

    w.events(&author, &[comment(5), approved(5)]);
    let wait = w.wait();
    assert_eq!(w.report("{}", &["--pr", "5"]).code, 0);

    assert_eq!(support::each(&wait.out, "kind"), "comment");
    assert!(
        view_with(&output, &author, &["comment", "review"]),
        "{}",
        std::fs::read_to_string(&output).unwrap_or_default()
    );
}

fn artifact(w: &Kamaji, args: &[&str]) -> support::Run {
    w.client_in(&w.env.repo, &[&["artifact"][..], args].concat())
}

#[test]
fn pr_draft_right_after_a_checkout_gets_the_new_branch() {
    let w = Kamaji::new();
    let author = reported_comment(&w);
    let (_follower, output) = w.spawn_logged(follower(&w), "follow.out");
    wait_for(10, || w.worktree_state(&w.env.repo)["branch"] == "main");
    w.env.git(&w.env.repo, &["checkout", "-q", "-b", "a/new"]);
    let draft = w.env.write_artifact("prs/draft.md", "# Show sync\n");

    let run = artifact(&w, &[&draft]);

    assert_eq!(run.code, 0, "{}", run.err);
    let state = w.worktree_state(&w.env.repo);
    assert_eq!(state["artifacts"][0]["branch"], "a/new", "{state}");
    let titled = wait_for(10, || {
        views(&output, &author)
            .last()
            .is_some_and(|view| branches(view).iter().any(|branch| branch["title"] == "Show sync"))
    });
    assert!(titled, "{}", std::fs::read_to_string(&output).unwrap_or_default());
}

#[test]
fn spec_shows_in_the_view_of_the_work() {
    let w = Kamaji::new();
    let author = reported_comment(&w);
    let (_follower, output) = w.spawn_logged(follower(&w), "follow.out");
    let spec = w.env.write_artifact("specs/spec.md", "# Spec\n");
    let target = spec.as_str();

    let run = artifact(&w, &[target]);
    let found = wait_for(10, || {
        views(&output, &author).last().is_some_and(|view| {
            view["works"][0]["artifacts"].as_array().is_some_and(|list| {
                list.iter()
                    .any(|item| item["kind"] == "spec" && item["target"] == target)
            })
        })
    });

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(found, "{}", std::fs::read_to_string(&output).unwrap_or_default());
}

#[test]
fn a_missing_file_leaves_the_view() {
    let w = Kamaji::new();
    let author = reported_comment(&w);
    let (_follower, output) = w.spawn_logged(follower(&w), "follow.out");
    let spec = w.env.write_artifact("specs/spec.md", "# Spec\n");
    let has_spec = |view: &Value| {
        view["works"][0]["artifacts"]
            .as_array()
            .is_some_and(|list| !list.is_empty())
    };

    assert_eq!(artifact(&w, &[&spec]).code, 0);
    let shown = wait_for(10, || views(&output, &author).last().is_some_and(has_spec));
    std::fs::remove_file(&spec).unwrap();
    let gone = wait_for(10, || {
        views(&output, &author).last().is_some_and(|view| !has_spec(view))
    });

    assert!(
        shown && gone,
        "{}",
        std::fs::read_to_string(&output).unwrap_or_default()
    );
}

#[test]
fn artifact_in_a_repo_with_no_worktree_fails_with_the_folder() {
    let w = Kamaji::new();
    let bare = w.env.dir.join("bare.git");
    w.env.git(&w.env.dir, &["init", "-q", "--bare", bare.to_str().unwrap()]);

    let spec = w.env.write_artifact("specs/spec.md", "# Spec\n");
    let run = w.client_in(&bare, &["artifact", &spec]);

    assert_eq!(run.code, 1);
    assert!(run.err.contains("not a git worktree"), "{}", run.err);
}

#[test]
fn a_file_in_no_known_folder_is_not_recorded() {
    let w = Kamaji::new();
    reported_comment(&w);
    let notes = w.env.write_artifact("notes/n.md", "# Notes\n");
    let outside = w.env.repo.join("specs/s.md");
    let spec = w.env.write_artifact("specs/spec.md", "# Spec\n");

    let codes = [notes.as_str(), outside.to_str().unwrap(), &spec].map(|path| artifact(&w, &[path]).code);

    assert_eq!(codes, [0, 0, 0]);
    let state = w.worktree_state(&w.env.repo);
    let targets: Vec<&Value> = state["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| &entry["target"])
        .collect();
    assert_eq!(targets, [&spec], "{state}");
}

#[test]
fn artifact_folders_lists_the_folders_of_the_config_and_the_handoffs() {
    let w = Kamaji::new();

    let all = artifact(&w, &["--folders"]);
    w.env
        .write_config_without_workflow("[artifacts.note]\nfolder = \"notes\"\n");
    let few = artifact(&w, &["--folders"]);

    let mut names: Vec<&str> = all.out.lines().collect();
    names.sort();
    assert_eq!(
        names,
        ["handoffs", "plans", "prs", "reports", "reviews", "specs", "tickets"]
    );
    assert_eq!(few.out, "notes\nhandoffs", "{}", few.err);
}

#[test]
fn rows_prints_the_view() {
    let w = Kamaji::new();
    reported_comment(&w);

    let run = w.client_in(&w.env.repo, &["rows", "--pr", "5"]);

    assert_eq!(run.code, 0, "{}", run.err);
    assert!(
        run.out
            .lines()
            .any(|line| line.starts_with("    1  comment  @anna: \"Why?\"")),
        "{}",
        run.out
    );
}

#[test]
fn rows_prints_nothing_with_no_view() {
    let w = Kamaji::new();
    let outside = w.env.dir.join("other");
    w.env
        .git_repo(&outside, "https://gitlab.example.com/group/sub/other.git");

    let run = w.client_in(&outside, &["rows"]);

    assert_eq!((run.code, run.out.as_str()), (0, ""), "{}", run.err);
}

#[test]
fn report_prints_nothing_without_print() {
    let w = Kamaji::new();
    let author = w.author_key();
    w.fake(&author, "state", r#"{"version": 6, "present": ["thread:d1"]}"#);
    w.events(&author, &[comment(5)]);
    assert_eq!(w.watch_wait(&["--pr", "5"]).code, 0);

    let quiet = w.report("{}", &["--pr", "5"]);
    let printed = w.report("{}", &["--pr", "5", "--print"]);

    assert_eq!((quiet.code, quiet.out.as_str()), (0, ""));
    assert!(printed.out.contains("Why?"), "{}", printed.out);
}

fn unaddressed(number: u64) -> String {
    serde_json::json!({"kind": "unaddressed", "number": number, "title": "Add foo", "url": "u", "actor": "anna",
        "detail": "Why?", "branch": "b", "item": "thread:d1"})
    .to_string()
}

#[test]
fn a_comment_wakes_after_a_round_that_handled_its_thread_row() {
    let w = Kamaji::new();
    let author = reported_comment(&w);
    let pushed =
        r#"{"kind":"pushed","number":5,"title":"Add foo","url":"u","actor":"","detail":"pushed","branch":"b"}"#;

    w.events(&author, &[pushed.to_string(), unaddressed(5)]);
    w.managed_rounds(2);
    w.events(&author, &[comment(5), unaddressed(5)]);
    w.managed_rounds(2);
    let wait = w.wait();

    assert!(support::each(&wait.out, "kind").contains("comment"), "{}", wait.out);
}

#[test]
fn a_handled_thread_row_keeps_its_comment_that_waits_in_the_inbox() {
    let w = Kamaji::new();
    let author = reported_comment(&w);
    let other = serde_json::json!({"kind": "comment", "number": 5, "title": "Add foo", "url": "u", "actor": "bob",
        "detail": "And this?", "branch": "b", "item": "thread:d2"})
    .to_string();

    w.events(&author, &[comment(5)]);
    w.managed_rounds(2);
    w.events(&author, &[unaddressed(5), other]);
    w.managed_rounds(2);
    let wait = w.wait();

    assert!(wait.out.contains("Why?"), "{}", wait.out);
    assert!(wait.out.contains("And this?"), "{}", wait.out);
}

#[test]
fn a_review_watch_has_a_review_view_in_place_of_the_author_view() {
    let w = Kamaji::new();
    let review = format!("{}-review-5", w.author_key());
    w.fake(&review, "state", r#"{"version": 6, "present": []}"#);
    assert_eq!(w.watch(&["--review", "--pr", "5"]).code, 0);

    let (_follower, output) = w.spawn_logged(follower(&w), "follow.out");
    let found = wait_for(10, || !views(&output, &review).is_empty());

    assert!(found, "{}", std::fs::read_to_string(&output).unwrap_or_default());
    assert!(views(&output, &w.author_key()).is_empty());
}

#[test]
fn a_hub_watch_has_a_hub_view() {
    let w = Kamaji::new();
    assert_eq!(w.watch(&[]).code, 0);

    let (_follower, output) = w.spawn_logged(follower(&w), "follow.out");
    let found = wait_for(10, || !views(&output, "app").is_empty());

    assert!(found, "{}", std::fs::read_to_string(&output).unwrap_or_default());
    assert_eq!(views(&output, "app")[0]["hub"], true);
}

#[test]
fn bot_watch_has_the_bot_role() {
    let w = Kamaji::new();
    let review = format!("{}-review-5", w.author_key());
    w.fake(&review, "state", r#"{"version": 6, "present": []}"#);
    assert_eq!(w.client_in(&w.env.repo, &["role", "bot"]).code, 0);
    w.events(&review, &[ev("ci", 5)]);

    assert_eq!(w.watch(&["--review", "--pr", "5"]).code, 0);
    let role = w.watch_of(&review)["role"].clone();
    let wait = w.wait();

    assert_eq!(role, "bot", "{}", w.state()["watches"]);
    assert_eq!(support::each(&wait.out, "kind"), "ci", "{}", wait.out);
}

#[test]
fn review_watch_in_a_mine_worktree_keeps_the_review_key() {
    let w = Kamaji::new();
    let review = format!("{}-review-20", w.author_key());
    w.fake(&review, "state", r#"{"version": 6, "present": []}"#);
    assert_eq!(w.client_in(&w.env.repo, &["role", "mine"]).code, 0);

    assert_eq!(w.watch(&["--review", "--pr", "20"]).code, 0);

    let watch = w.watch_of(&review);
    assert_eq!(watch["role"], "mine", "{}", w.state()["watches"]);
    assert_eq!(w.state()["watches"].as_object().unwrap().len(), 1);
}

fn follower(w: &Kamaji) -> std::process::Command {
    let mut command = w.command();
    command.current_dir(&w.env.repo).arg("follow");
    command
}

fn in_folder(w: &Kamaji, folder: &std::path::Path, args: &[&str]) -> (i32, String) {
    let run = w.client_in(folder, args);
    (run.code, format!("{}{}", run.out, run.err))
}

#[test]
fn a_ticket_is_saved_and_replaced_at_any_time() {
    let w = Kamaji::new();
    w.env.git(&w.env.repo, &["checkout", "-q", "-b", "login"]);
    let ticket = |args: &[&str]| in_folder(&w, &w.env.repo, &[&["ticket"], args].concat());
    let first_line = || {
        w.client_in(&w.env.repo, &["rows", "--pr", "5"])
            .out
            .lines()
            .next()
            .map(str::to_string)
    };
    let ok = |text: &str| (0, text.to_string());
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);

    assert_eq!(ticket(&[]), ok(""));
    assert_eq!(ticket(&["ABC-1", "--title", "Add login"]), ok(""));
    assert_eq!(ticket(&[]), ok("ABC-1"));
    assert_eq!(first_line().as_deref(), Some("[ABC-1] Add login"));
    assert_eq!(ticket(&["ABC-1"]), ok(""));
    assert_eq!(first_line().as_deref(), Some("[ABC-1] Add login"));
    assert_eq!(ticket(&["123"]), ok(""));
    assert_eq!(first_line().as_deref(), Some("123"));

    assert_eq!(
        in_folder(&w, &w.env.repo, &["work", "--ticket", "ABC-2", "--title", "Next"]),
        ok("")
    );
    assert_eq!(ticket(&[]), ok("ABC-2"));
    w.env
        .git(&w.env.repo, &["commit", "-q", "--allow-empty", "-m", "first"]);
    w.env.git(&w.env.repo, &["checkout", "-q", "--detach"]);
    assert_eq!(ticket(&[]), ok("ABC-2"), "the active work with no branch");
    let works = w.worktree_state(&w.env.repo)["works"].clone();
    assert_eq!(
        (works[1]["ticket"].as_str(), works[1]["ticket_title"].as_str()),
        (Some("ABC-2"), Some("Next"))
    );
}

#[test]
fn a_ticket_id_has_no_whitespace() {
    let w = Kamaji::new();

    for id in ["", "ABC 1", "ABC-1\n"] {
        assert_eq!(in_folder(&w, &w.env.repo, &["ticket", id]).0, 1, "{id:?}");
        assert_eq!(in_folder(&w, &w.env.repo, &["work", "--ticket", id]).0, 1, "{id:?}");
    }
    assert_eq!(in_folder(&w, &w.env.repo, &["ticket", "--title", "Add login"]).0, 1);
    assert_eq!(w.daemon_pid(), None);
}

#[test]
fn the_read_of_a_ticket_starts_no_daemon() {
    let w = Kamaji::new();
    w.env
        .write_config("[branch]\nformat = \"{ticket-id}/{slug}\"\n\n[ticket]\nplaceholder = \"ABC-0\"\n");
    let read = |branch: &str| {
        w.env.git(&w.env.repo, &["checkout", "-q", "-b", branch]);
        in_folder(&w, &w.env.repo, &["ticket"])
    };

    assert_eq!(read("ABC-1/login"), (0, "ABC-1".to_string()));
    assert_eq!(read("ABC-0/login"), (0, String::new()));
    assert_eq!(in_folder(&w, &w.env.dir, &["ticket"]), (0, String::new()));
    assert_eq!(w.daemon_pid(), None);
}

#[test]
fn a_ticket_outside_a_git_worktree_does_nothing() {
    let w = Kamaji::new();

    assert_eq!(in_folder(&w, &w.env.dir, &["ticket", "ABC-1"]), (0, String::new()));
    assert_eq!(w.state()["worktrees"], serde_json::json!({}));
}
