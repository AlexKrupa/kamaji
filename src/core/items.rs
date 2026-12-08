use serde::{Deserialize, Serialize};

use super::role::Role;
use std::collections::BTreeMap;

use crate::forge::event::{Event, EventKind};
use crate::forge::state::ENDED_KEEP_SECONDS;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Items {
    pub next: u64,
    pub items: Vec<Item>,
}

impl Default for Items {
    fn default() -> Items {
        Items {
            next: 1,
            items: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub n: u64,
    pub item: String,
    pub owner: Owner,
    pub number: Option<u64>,
    pub title: Option<String>,
    pub url: Option<String>,
    pub what: Option<String>,
    pub result: Option<String>,
    pub since: Option<i64>,
    pub event: Option<Event>,
}

/// The daemon removes its items by the present list of the forge, and the agent dismisses its
/// items in a report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Owner {
    Daemon,
    Agent,
}

/// `row`: the number of the pending item of the event, or a new number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RowEvent {
    #[serde(flatten)]
    pub event: Event,
    pub row: u64,
}

/// An unaddressed line keeps the event of its item: the item shows the comment that opened it.
pub fn assign_rows(items: &mut Items, events: Vec<Event>, now: i64) -> Vec<RowEvent> {
    let mut routed = Vec::new();
    for event in events {
        let Some(key) = event.item.clone() else {
            routed.push(RowEvent { event, row: items.next });
            items.next += 1;
            continue;
        };
        match items.items.iter_mut().find(|item| item.item == key) {
            Some(item) => {
                let row = item.n;
                match event.kind {
                    EventKind::Unaddressed => {}
                    _ => item.event = Some(event.clone()),
                }
                routed.push(RowEvent { event, row });
            }
            None => {
                let row = items.next;
                items.items.push(daemon_item(row, key, &event, now));
                items.next += 1;
                routed.push(RowEvent { event, row });
            }
        }
    }
    routed
}

pub fn daemon_item(n: u64, key: String, event: &Event, now: i64) -> Item {
    Item {
        n,
        item: key,
        owner: Owner::Daemon,
        number: event.number,
        title: event.title.clone(),
        url: Some(event.url.clone()),
        what: None,
        result: None,
        since: Some(now),
        event: Some(event.clone()),
    }
}

/// The item of an asked row that has no item of the forge. `watchd route --row` and the next hub
/// session find the ask by its row, and only an item keeps a row.
pub fn ask_item(route: &str, number: u64) -> String {
    format!("ask:{route}:{number}")
}

fn is_ask_item(key: &str) -> bool {
    key.starts_with("ask:")
}

pub fn is_pull_item(key: &str) -> bool {
    key.starts_with("pull:")
}

fn is_hub_item(key: &str) -> bool {
    ["todo:", "note:", "trunk-failed:"]
        .iter()
        .any(|prefix| key.starts_with(prefix))
}

pub fn prune_items(items: &mut Items, present: &[String], hub_present: Option<&[String]>, role: Role) {
    items.items.retain(|item| {
        let is_worktree = match role {
            Role::Hub => false,
            Role::Author | Role::Review | Role::Bump | Role::Debug => true,
        };
        match item.owner {
            Owner::Agent => true,
            Owner::Daemon if is_pull_item(&item.item) => true,
            // An item of a worktree with no agent: the check of the worktree removes it.
            Owner::Daemon if !is_worktree && !is_hub_item(&item.item) => true,
            Owner::Daemon if is_worktree && is_hub_item(&item.item) => {
                hub_present.is_none_or(|hub| hub.contains(&item.item))
            }
            Owner::Daemon => present.contains(&item.item),
        }
    });
}

/// Removes the items of the PRs that ended `ENDED_KEEP_SECONDS` ago or earlier, also the agent
/// items: nobody dismisses an item of an ended PR.
pub fn prune_ended(items: &mut Items, ended: &BTreeMap<u64, i64>, now: i64) {
    items.items.retain(|item| {
        let expired = item
            .number
            .and_then(|number| ended.get(&number))
            .is_some_and(|at| now - at >= ENDED_KEEP_SECONDS);
        !expired || is_pull_item(&item.item)
    });
}

pub fn prune_moved(items: &mut Items, prs: &[u64], present: &[String]) {
    items.items.retain(|item| {
        let moved = item.owner == Owner::Daemon
            && !is_hub_item(&item.item)
            && !is_pull_item(&item.item)
            && !is_ask_item(&item.item);
        !(moved && item.number.is_some_and(|number| prs.contains(&number))) || present.contains(&item.item)
    });
}

pub fn move_items(source: &mut Items, target: &mut Items, number: Option<u64>) -> usize {
    let (moved, kept): (Vec<Item>, Vec<Item>) = std::mem::take(&mut source.items)
        .into_iter()
        .partition(|item| number.is_none() || item.number == number);
    source.items = kept;
    let count = moved.len();
    for item in moved {
        match target.items.iter_mut().find(|pending| pending.item == item.item) {
            Some(pending) => pending.event = item.event.or(pending.event.take()),
            None => {
                target.items.push(Item { n: target.next, ..item });
                target.next += 1;
            }
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventKind, item: Option<&str>) -> Event {
        Event {
            item: item.map(str::to_string),
            ..Event::new(kind, Some(5), Some("T"), "u", "anna", "d", "b")
        }
    }

    fn rows(routed: &[RowEvent]) -> Vec<u64> {
        routed.iter().map(|event| event.row).collect()
    }

    #[test]
    fn prune_of_the_hub_keeps_the_items_of_a_worktree() {
        let mut items = Items::default();
        assign_rows(
            &mut items,
            vec![
                event(EventKind::Comment, Some("comment:1")),
                event(EventKind::Todo, Some("todo:1")),
            ],
            100,
        );

        prune_items(&mut items, &[], None, Role::Hub);

        let keys: Vec<&str> = items.items.iter().map(|item| item.item.as_str()).collect();
        assert_eq!(keys, ["comment:1"]);
    }

    #[test]
    fn prune_moved_keeps_the_ask_items() {
        let mut items = Items::default();
        let key = ask_item("flaky", 5);
        assign_rows(&mut items, vec![event(EventKind::Labels, Some(&key))], 100);

        prune_moved(&mut items, &[5], &[]);

        let keys: Vec<&str> = items.items.iter().map(|item| item.item.as_str()).collect();
        assert_eq!(keys, [key.as_str()]);
    }

    #[test]
    fn prune_moved_removes_the_items_that_the_worktree_check_does_not_have() {
        let mut items = Items::default();
        let other_pr = Event {
            number: Some(6),
            ..event(EventKind::Comment, Some("comment:3"))
        };
        assign_rows(
            &mut items,
            vec![
                event(EventKind::Comment, Some("comment:1")),
                event(EventKind::Comment, Some("comment:2")),
                event(EventKind::Todo, Some("todo:1")),
                other_pr,
            ],
            100,
        );

        prune_moved(&mut items, &[5], &["comment:2".to_string()]);

        let keys: Vec<&str> = items.items.iter().map(|item| item.item.as_str()).collect();
        assert_eq!(keys, ["comment:2", "todo:1", "comment:3"]);
    }

    #[test]
    fn prune_items_keeps_pull_items() {
        let mut items = Items::default();
        assign_rows(
            &mut items,
            vec![
                event(EventKind::PullBlocked, Some("pull:main")),
                event(EventKind::Todo, Some("todo:1")),
            ],
            100,
        );

        prune_items(&mut items, &[], None, Role::Hub);

        let keys: Vec<&str> = items.items.iter().map(|item| item.item.as_str()).collect();
        assert_eq!(keys, ["pull:main"]);
    }

    #[test]
    fn assign_rows_reuses_the_number_of_a_pending_item() {
        let mut items = Items::default();
        assign_rows(&mut items, vec![event(EventKind::Conflict, Some("conflict:5"))], 100);
        let routed = assign_rows(&mut items, vec![event(EventKind::Conflict, Some("conflict:5"))], 200);
        assert_eq!(rows(&routed), vec![1]);
        assert_eq!(items.next, 2);
        assert_eq!(items.items.len(), 1);
        assert_eq!(items.items[0].since, Some(100));
        assert_eq!(items.items[0].owner, Owner::Daemon);
    }

    #[test]
    fn assign_rows_keeps_the_event_of_an_item_for_an_unaddressed_line() {
        let mut items = Items::default();
        let comment = Event {
            detail: "Why?".to_string(),
            ..event(EventKind::Comment, Some("thread:d1"))
        };
        assign_rows(
            &mut items,
            vec![comment, event(EventKind::Unaddressed, Some("thread:d1"))],
            100,
        );
        let routed = assign_rows(&mut items, vec![event(EventKind::Unaddressed, Some("thread:d1"))], 200);
        assert_eq!(rows(&routed), vec![1]);
        assert_eq!(
            items.items[0].event.as_ref().map(|event| event.kind),
            Some(EventKind::Comment)
        );
        assert_eq!(
            serde_json::to_string(&routed[0]).unwrap(),
            r#"{"kind":"unaddressed","number":5,"title":"T","url":"u","actor":"anna","detail":"d","branch":"b","item":"thread:d1","row":1}"#
        );
    }

    #[test]
    fn event_without_item_gets_a_new_number_and_opens_nothing() {
        let mut items = Items::default();
        let routed = assign_rows(
            &mut items,
            vec![event(EventKind::Approved, None), event(EventKind::Approved, None)],
            100,
        );
        assert_eq!(rows(&routed), vec![1, 2]);
        assert_eq!(items.next, 3);
        assert!(items.items.is_empty());
    }

    #[test]
    fn prune_keeps_agent_items_and_uses_the_hub_present_list_for_review_hub_items() {
        let item = |n: u64, key: &str, owner: Owner| Item {
            n,
            item: key.to_string(),
            owner,
            number: Some(5),
            title: None,
            url: None,
            what: None,
            result: None,
            since: None,
            event: None,
        };
        let mut items = Items {
            next: 5,
            items: vec![
                item(1, "agent:1", Owner::Agent),
                item(2, "todo:11", Owner::Daemon),
                item(3, "note:12", Owner::Daemon),
                item(4, "thread:d1", Owner::Daemon),
            ],
        };
        let hub = vec!["todo:11".to_string()];
        prune_items(&mut items, &["note:12".to_string()], Some(&hub), Role::Review);
        let left: Vec<u64> = items.items.iter().map(|item| item.n).collect();
        assert_eq!(left, vec![1, 2]);

        let mut no_hub = Items {
            next: 3,
            items: vec![item(1, "todo:11", Owner::Daemon), item(2, "thread:d1", Owner::Daemon)],
        };
        prune_items(&mut no_hub, &[], None, Role::Review);
        assert_eq!(no_hub.items.len(), 1);
        let mut hub_mode = Items {
            next: 2,
            items: vec![item(1, "todo:11", Owner::Daemon)],
        };
        prune_items(&mut hub_mode, &[], None, Role::Hub);
        assert!(hub_mode.items.is_empty());
    }

    #[test]
    fn prune_ended_removes_the_items_of_a_pr_a_day_after_its_end() {
        let now = 1_000_000;
        let item = |n: u64, key: &str, owner: Owner, number: u64| Item {
            n,
            item: key.to_string(),
            owner,
            number: Some(number),
            title: None,
            url: None,
            what: None,
            result: None,
            since: None,
            event: None,
        };
        let mut items = Items {
            next: 6,
            items: vec![
                item(1, "thread:d1", Owner::Daemon, 9),
                item(2, "pipeline:10", Owner::Daemon, 10),
                item(3, "agent:3", Owner::Agent, 9),
                item(4, "conflict:11", Owner::Daemon, 11),
                item(5, "pull:b", Owner::Daemon, 9),
            ],
        };
        let ended = BTreeMap::from([(9, now - ENDED_KEEP_SECONDS), (10, now - 3600)]);

        prune_ended(&mut items, &ended, now);

        let left: Vec<u64> = items.items.iter().map(|item| item.n).collect();
        assert_eq!(left, vec![2, 4, 5]);
    }

    #[test]
    fn move_items_renumbers_in_the_target() {
        let mut source = Items::default();
        assign_rows(&mut source, vec![event(EventKind::Todo, Some("todo:1"))], 1);
        let other = Event {
            number: Some(6),
            ..event(EventKind::Todo, Some("todo:2"))
        };
        assign_rows(&mut source, vec![other], 1);
        let mut target = Items {
            next: 7,
            items: Vec::new(),
        };
        assert_eq!(move_items(&mut source, &mut target, Some(5)), 1);
        assert_eq!(target.next, 8);
        assert_eq!(target.items[0].n, 7);
        assert_eq!(target.items[0].item, "todo:1");
        assert_eq!(source.items.len(), 1);
        assert_eq!(move_items(&mut source, &mut target, None), 1);
        assert!(source.items.is_empty());
        assert_eq!(target.items[1].n, 8);
    }

    #[test]
    fn move_items_updates_the_target_item_with_the_same_key() {
        let mut target = Items::default();
        assign_rows(&mut target, vec![event(EventKind::Comment, Some("thread:1"))], 1);
        let mut source = Items::default();
        let newer = Event {
            detail: "newer".to_string(),
            ..event(EventKind::Comment, Some("thread:1"))
        };
        assign_rows(&mut source, vec![newer], 2);

        move_items(&mut source, &mut target, None);

        assert_eq!((target.items.len(), target.next), (1, 2));
        assert_eq!(target.items[0].n, 1);
        assert_eq!(
            target.items[0].event.as_ref().map(|event| event.detail.as_str()),
            Some("newer")
        );
    }
}
