mod support;

use serde_json::{Value, json};
use support::daemon::{Watchd, ev};

/// A `--review` watch of PR 20 in a worktree with the role, if any. Returns the review key.
fn review_watch(w: &Watchd, role: Option<&str>) -> String {
    let review = format!("{}-review-20", w.author_key());
    w.fake(&review, "state", r#"{"version": 5, "present": []}"#);
    if let Some(role) = role {
        assert_eq!(w.client_in(&w.env.repo, &["role", role]).code, 0);
    }
    assert_eq!(w.watch(&["--review", "--pr", "20"]).code, 0);
    review
}

/// The forge check of the key has the event in the next round.
fn round_with(w: &Watchd, key: &str, kind: &str) {
    w.events(key, &[ev(kind, 20)]);
    w.managed_rounds(2);
}

fn roles(w: &Watchd, key: &str) -> (Value, Value, Value) {
    let watch = w.watch_of(key);
    let worktree = w.worktree_state(&w.env.repo)["role"].clone();
    (watch["role"].clone(), watch["first_role"].clone(), worktree)
}

fn inbox_kinds(w: &Watchd, key: &str) -> String {
    support::each(&w.inbox_of(key), "kind")
}

#[test]
fn assigned_bot_watch_becomes_mine() {
    let w = Watchd::new();
    let review = review_watch(&w, Some("bot"));

    round_with(&w, &review, "assigned");

    assert_eq!(roles(&w, &review), (json!("mine"), json!("bot"), json!("mine")));
    assert_eq!(w.state()["watches"].as_object().unwrap().len(), 1, "the same key");
    assert_eq!(inbox_kinds(&w, &review), "assigned");
    assert_eq!(w.log_count("role: bot -> mine"), 1, "{}", w.log());
}

#[test]
fn round_of_the_switch_filters_with_the_new_role() {
    let w = Watchd::new();
    let review = review_watch(&w, Some("bot"));

    w.events(&review, &[ev("assigned", 20), ev("pipeline", 20)]);
    let wait = w.wait();

    assert_eq!(
        support::each(&wait.out, "kind"),
        "assigned",
        "a passed pipeline does not wake `mine`"
    );
}

#[test]
fn unassigned_returns_to_first_role() {
    let w = Watchd::new();
    let review = review_watch(&w, Some("bot"));
    round_with(&w, &review, "assigned");

    round_with(&w, &review, "unassigned");

    assert_eq!(roles(&w, &review), (json!("bot"), json!("bot"), json!("bot")));
    assert_eq!(inbox_kinds(&w, &review), "assigned unassigned");
}

#[test]
fn assigned_theirs_watch_becomes_mine_and_back() {
    let w = Watchd::new();
    let review = review_watch(&w, None);

    round_with(&w, &review, "assigned");
    let assigned = roles(&w, &review);
    round_with(&w, &review, "unassigned");

    assert_eq!(assigned, (json!("mine"), json!("theirs"), json!("mine")));
    assert_eq!(roles(&w, &review), (json!("theirs"), json!("theirs"), json!("theirs")));
}

#[test]
fn assigned_mine_watch_keeps_mine() {
    let w = Watchd::new();
    let author = w.author_key();
    assert_eq!(w.client_in(&w.env.repo, &["role", "mine"]).code, 0);
    assert_eq!(w.watch(&["--pr", "20"]).code, 0);

    w.events(&author, &[ev("assigned", 20), ev("pushed", 20)]);
    let wait = w.wait();

    assert_eq!(roles(&w, &author), (json!("mine"), json!("mine"), json!("mine")));
    assert_eq!(
        support::each(&wait.out, "kind"),
        "pushed",
        "the assignment is an Info row"
    );
    assert_eq!(w.log_count("role: "), 0, "{}", w.log());
}

#[test]
fn old_watch_file_reads_first_role_from_role() {
    let w = Watchd::new();
    let review = format!("{}-review-20", w.author_key());
    let watch = json!({
        "version": 5, "key": review, "slug": "app", "repo": w.env.repo, "role": "theirs", "prs": [20],
        "max_interval_seconds": 120, "session": w.session_id(),
    });
    w.write_state(&format!("watches/{review}.json"), &watch.to_string());

    let first_role = w.watch_of(&review)["first_role"].clone();

    assert_eq!(first_role, "theirs", "{}", w.state()["watches"]);
}

#[test]
fn watch_again_keeps_first_role() {
    let w = Watchd::new();
    let review = review_watch(&w, Some("bot"));
    round_with(&w, &review, "assigned");

    assert_eq!(w.watch(&["--review", "--pr", "20"]).code, 0);

    assert_eq!(roles(&w, &review), (json!("mine"), json!("bot"), json!("mine")));
}

#[test]
fn new_watch_after_the_switch_keeps_first_role() {
    let w = Watchd::new();
    let review = review_watch(&w, Some("bot"));
    round_with(&w, &review, "assigned");
    assert_eq!(w.unwatch(&["--review", "--pr", "20"]).code, 0);

    assert_eq!(w.watch(&["--review", "--pr", "20"]).code, 0);
    round_with(&w, &review, "unassigned");

    assert_eq!(roles(&w, &review), (json!("bot"), json!("bot"), json!("bot")));
}

#[test]
fn switched_watch_checks_with_the_review_key() {
    let w = Watchd::new();
    let review = review_watch(&w, Some("bot"));
    round_with(&w, &review, "assigned");

    w.clear_args();
    w.managed_rounds(2);

    let repo = w.env.repo.display();
    let (review_line, author_line) = (
        format!("--repo {repo} --review --pr 20"),
        format!("--repo {repo} --pr 20"),
    );
    assert!(w.args().lines().any(|args| args == review_line), "{}", w.args());
    assert!(!w.args().lines().any(|args| args == author_line), "{}", w.args());
}
