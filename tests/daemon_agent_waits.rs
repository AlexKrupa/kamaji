mod support;

use serde_json::{Value, json};
use support::daemon::{Attached, Kamaji, end, ev, session, wait_for};

/// A live session with a watch of PR 5, and the key of the watch.
fn review_watch() -> (Kamaji, String) {
    let w = Kamaji::new();
    assert_eq!(w.watch(&["--review", "--pr", "5"]).code, 0);
    w.start(w.wait_command());
    assert!(wait_for(10, || w.waiting(&w.session_id())));
    let key = format!("{}-review-5", w.author_key());
    (w, key)
}

/// The `agent_waits` fields of the event lines of a new forge round with these events.
fn agent_waits(w: &Kamaji, key: &str, events: &[String]) -> Vec<Value> {
    let lines = || -> Vec<Value> {
        let text = std::fs::read_to_string(w.kamaji.join("events.jsonl")).unwrap_or_default();
        let lines = text.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
        lines.filter(|line| line["type"] == "event").collect()
    };
    let before = lines().len();
    w.events(key, events);
    assert!(wait_for(10, || lines().len() == before + events.len()));
    lines()[before..]
        .iter()
        .map(|line| line["agent_waits"].clone())
        .collect()
}

#[test]
fn an_event_line_shows_that_the_agent_of_the_watch_waits() {
    let (w, key) = review_watch();
    let mut attached = Attached::new(&w, w.session_pid());
    let before = agent_waits(&w, &key, &[ev("comment", 5)]);

    attached.send_waits(&w, true);
    let during = agent_waits(&w, &key, &[ev("comment", 5), ev("pushed", 5)]);
    attached.send_waits(&w, false);
    let after = agent_waits(&w, &key, &[ev("comment", 5)]);

    assert_eq!(before, [Value::Null]);
    assert_eq!(during, [json!(true), json!(true)]);
    assert_eq!(after, [Value::Null]);
}

#[test]
fn a_closed_connection_ends_the_waiting_of_the_agent() {
    let (w, key) = review_watch();
    let mut attached = Attached::new(&w, w.session_pid());
    attached.send_waits(&w, true);

    drop(attached);

    assert!(wait_for(10, || w.state()["waiting_agents"] == json!([])));
    assert_eq!(agent_waits(&w, &key, &[ev("comment", 5)]), [Value::Null]);
}

#[test]
fn a_new_connection_of_the_harness_process_ends_the_waiting_of_the_agent() {
    let (w, key) = review_watch();
    let mut old = Attached::new(&w, w.session_pid());
    old.send_waits(&w, true);

    let _new = Attached::new(&w, w.session_pid());

    assert!(wait_for(10, || w.state()["waiting_agents"] == json!([])));
    assert_eq!(agent_waits(&w, &key, &[ev("comment", 5)]), [Value::Null]);
}

#[test]
fn an_agent_of_a_different_harness_process_does_not_change_the_event_line() {
    let (w, key) = review_watch();
    let other = session();
    let mut attached = Attached::new(&w, other.id());

    attached.send_waits(&w, true);

    assert_eq!(agent_waits(&w, &key, &[ev("comment", 5)]), [Value::Null]);
    end(other);
}

#[test]
fn a_different_session_of_the_same_harness_process_does_not_change_the_event_line() {
    let (w, key) = review_watch();
    let mut attached = Attached::new(&w, w.session_pid());
    attached.send_waits(&w, true);
    // The wait of the resumed session makes the old session away.
    let resumed = w.as_session(w.wait_command(), "resumed", w.session_pid());
    w.start(resumed);
    let session = w.session_id();
    assert!(wait_for(10, || {
        !w.state()["sessions"][&session]["harness_gone_at"].is_null()
    }));

    assert_eq!(agent_waits(&w, &key, &[ev("comment", 5)]), [Value::Null]);
}

#[test]
fn an_event_line_shows_the_waiting_hub_only_for_an_event_that_goes_to_the_hub() {
    let (w, key) = review_watch();
    assert_eq!(w.unwatch(&["--review", "--pr", "5"]).code, 0);
    assert_eq!(w.watch(&[]).code, 0);
    let mut attached = Attached::new(&w, w.session_pid());
    attached.send_waits(&w, true);
    let mut with_item: Value = serde_json::from_str(&ev("comment", 5)).unwrap();
    with_item["item"] = json!("note:1");

    let waits = agent_waits(&w, &key, &[with_item.to_string(), ev("pushed", 5)]);

    assert_eq!(waits, [json!(true), Value::Null]);
}
