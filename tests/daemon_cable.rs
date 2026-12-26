mod support;

use serde_json::{Value, json};
use support::cable::FakeCable;
use support::daemon::{Kamaji, sleep, wait_for};

const STATUS: &str = "GraphqlChannel";
const NOTES: &str = "Noteable::NotesChannel";

/// The fake forge summary of the MRs, as pairs of `iid` and database id, in the project with the id 7.
fn summary(mrs: &[(u64, u64)]) -> String {
    let prs: serde_json::Map<String, Value> = mrs
        .iter()
        .map(|(iid, id)| {
            let base = json!({"iid": iid.to_string(), "title": "T", "webUrl": "u", "sourceBranch": "b",
                "state": "opened", "draft": false, "approvedBy": {"nodes": []}});
            let pr = json!({"base": base, "updated_at": "2026-12-01T10:00:00Z", "user_notes_count": 0, "id": id});
            (iid.to_string(), pr)
        })
        .collect();
    json!({"me": "me", "project_ref": "p", "prs": prs, "opened": null, "project_id": 7}).to_string()
}

/// The daemon of `w` uses the fake cable, the `glab` token `token-1`, and the id 1005 for MR 5.
fn with_cable(mut w: Kamaji) -> (Kamaji, FakeCable) {
    let cable = FakeCable::start();
    w.env.set_env("KAMAJI_FAKE_CABLE", &cable.url);
    std::fs::write(w.env.mock.join("token"), "token-1\n").unwrap();
    std::fs::write(w.events.join("summary.json"), summary(&[(5, 1005)])).unwrap();
    (w, cable)
}

fn subscribed(cable: &FakeCable, connection: usize, count: usize) -> bool {
    cable.identifiers(connection, "subscribe").len() == count
}

/// Waits for the subscriptions of MR 5 and the forge round of the `welcome`. Returns the rounds.
fn watch_pr_5(w: &Kamaji, cable: &FakeCable) -> u64 {
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    let key = w.author_key();
    let ready = wait_for(10, || subscribed(cable, 0, 2) && w.rounds_of(&key) >= 2);
    assert!(ready, "{}", w.log());
    sleep(1);
    w.rounds_of(&key)
}

#[test]
fn watched_mr_gets_both_subscriptions_with_its_database_ids() {
    let (w, cable) = with_cable(Kamaji::new());

    assert_eq!(w.watch(&["--pr", "5"]).code, 0);

    assert!(wait_for(10, || subscribed(&cable, 0, 2)), "{}", w.log());
    let identifiers = cable.identifiers(0, "subscribe");
    let status = identifiers
        .iter()
        .find(|identifier| identifier["channel"] == STATUS)
        .unwrap();
    assert_eq!(status["variables"]["issuableId"], "gid://gitlab/MergeRequest/1005");
    let query = status["query"].as_str().unwrap();
    assert!(
        query.contains("mergeRequestMergeStatusUpdated(issuableId: $issuableId)"),
        "{query}"
    );
    let notes = identifiers
        .iter()
        .find(|identifier| identifier["channel"] == NOTES)
        .unwrap();
    assert_eq!(
        (&notes["project_id"], &notes["noteable_type"], &notes["noteable_id"]),
        (&json!(7), &json!("merge_request"), &json!(1005))
    );
    let headers = cable.headers(0).map(Option::unwrap_or_default);
    assert_eq!(
        headers,
        ["Bearer token-1", "https://gitlab.example.com", "actioncable-v1-json"]
    );
    let confirmed = wait_for(5, || {
        w.log_count("cable gitlab.example.com: confirm_subscription !5") == 2
    });
    assert!(confirmed, "{}", w.log());
}

#[test]
fn welcome_starts_a_forge_round() {
    let (w, cable) = with_cable(Kamaji::with_real_wait());

    assert_eq!(w.watch(&["--pr", "5"]).code, 0);

    let key = w.author_key();
    assert!(wait_for(10, || w.rounds_of(&key) >= 2), "{}", w.log());
    let log = w.log();
    let welcome = log.find("cable gitlab.example.com: welcome").unwrap();
    assert!(log[welcome..].contains("round done"), "{log}");
    assert_eq!(cable.connection_count(), 1);
}

#[test]
fn event_on_a_subscription_starts_a_forge_round() {
    let (w, cable) = with_cable(Kamaji::with_real_wait());
    let rounds = watch_pr_5(&w, &cable);

    let identifier = cable.identifier_of(0, NOTES);
    cable.send(0, &json!({"identifier": identifier, "message": {"event": "updated"}}));

    let key = w.author_key();
    assert!(wait_for(10, || w.rounds_of(&key) > rounds), "{}", w.log());
}

#[test]
fn event_during_a_forge_round_starts_one_more_forge_round() {
    let (w, cable) = with_cable(Kamaji::with_real_wait());
    let rounds = watch_pr_5(&w, &cable);
    let key = w.author_key();
    let identifier = cable.identifier_of(0, NOTES);
    let event = json!({"identifier": identifier, "message": {"event": "updated"}});

    // The check waits after it read the forge.
    w.fake(&key, "sleep", "2");
    cable.send(0, &event);
    let checked = wait_for(10, || !w.events.join(format!("{key}.sleep")).exists());
    cable.send(0, &event);

    assert!(checked, "{}", w.log());
    assert!(wait_for(10, || w.rounds_of(&key) == rounds + 2), "{}", w.log());
}

#[test]
fn silent_socket_gives_a_reconnect_new_subscriptions_and_a_forge_round() {
    let (w, cable) = with_cable(Kamaji::with_real_wait());
    let rounds = watch_pr_5(&w, &cable);

    cable.silence(0);

    let key = w.author_key();
    let again = wait_for(15, || subscribed(&cable, 1, 2) && w.rounds_of(&key) > rounds);
    assert!(again, "{}", w.log());
    assert_eq!(
        w.log_count("drop: no message for 6 s. Reconnect in 1 s"),
        1,
        "{}",
        w.log()
    );
}

#[test]
fn short_lived_sockets_double_the_reconnect_wait() {
    let (w, cable) = with_cable(Kamaji::with_real_wait());
    watch_pr_5(&w, &cable);

    cable.silence(0);
    assert!(wait_for(15, || subscribed(&cable, 1, 2)), "{}", w.log());
    cable.silence(1);

    let doubled = wait_for(15, || w.log_count("drop: no message for 6 s. Reconnect in 2 s") == 1);
    assert!(doubled, "{}", w.log());
}

#[test]
fn disconnect_before_welcome_is_an_auth_failure_with_no_reconnect_loop() {
    let (w, cable) = with_cable(Kamaji::new());
    cable.deny();

    assert_eq!(w.watch(&["--pr", "5"]).code, 0);

    let denied = wait_for(10, || {
        w.log_count("auth failure: disconnect invalid_request. Retry in 300 s") == 1
    });
    assert!(denied, "{}", w.log());
    sleep(3);
    assert_eq!(cable.connection_count(), 1, "{}", w.log());
}

#[test]
fn rejected_subscription_is_logged_and_not_sent_again() {
    let (w, cable) = with_cable(Kamaji::new());
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    assert!(wait_for(10, || subscribed(&cable, 0, 2)), "{}", w.log());

    let notes = cable.identifier_of(0, NOTES);
    cable.send(0, &json!({"identifier": notes, "type": "reject_subscription"}));
    let status = cable.identifier_of(0, STATUS);
    let error = json!({"result": {"data": null, "errors": [{"message": "Unauthorized subscription"}]}, "more": true});
    cable.send(0, &json!({"identifier": status, "message": error}));

    let logged = wait_for(5, || {
        w.log_count("rejected subscription (reject_subscription): !5 notes") == 1
            && w.log_count("rejected subscription (Unauthorized subscription): !5 status") == 1
    });
    assert!(logged, "{}", w.log());
    let key = w.author_key();
    let rounds = w.rounds_of(&key);
    assert!(wait_for(10, || w.rounds_of(&key) >= rounds + 2), "{}", w.log());
    assert!(subscribed(&cable, 0, 2), "{:?}", cable.identifiers(0, "subscribe"));
}

#[test]
fn mr_that_leaves_the_watched_set_gets_unsubscribed() {
    let (w, cable) = with_cable(Kamaji::new());
    std::fs::write(w.events.join("summary.json"), summary(&[(5, 1005), (6, 1006)])).unwrap();
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    assert!(wait_for(10, || subscribed(&cable, 0, 4)), "{}", w.log());

    std::fs::write(w.events.join("summary.json"), summary(&[(5, 1005)])).unwrap();

    assert!(
        wait_for(10, || cable.identifiers(0, "unsubscribe").len() == 2),
        "{}",
        w.log()
    );
    for identifier in cable.identifiers(0, "unsubscribe") {
        let id = &identifier["noteable_id"];
        let gid = &identifier["variables"]["issuableId"];
        assert!(
            *id == json!(1006) || *gid == json!("gid://gitlab/MergeRequest/1006"),
            "{identifier}"
        );
    }
    assert_eq!(cable.connection_count(), 1);
}

#[test]
fn new_glab_token_gives_a_new_connection() {
    let (w, cable) = with_cable(Kamaji::new());
    assert_eq!(w.watch(&["--pr", "5"]).code, 0);
    assert!(wait_for(10, || subscribed(&cable, 0, 2)), "{}", w.log());

    std::fs::write(w.env.mock.join("token"), "token-2\n").unwrap();

    assert!(wait_for(10, || subscribed(&cable, 1, 2)), "{}", w.log());
    assert_eq!(cable.headers(1)[0].as_deref(), Some("Bearer token-2"));
    assert!(!w.log().contains("token-"), "{}", w.log());
}
