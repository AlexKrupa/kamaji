//! The forge sends one event set for each PR, and this table gives the part of it for each role.
//! A watch never has the role `Debug`: it gets the author values.

use crate::core::items::RowEvent;
use crate::core::role::Role;
use crate::forge::event::{Event, EventKind};
use crate::forge::state::WorktreeStatus;

const AUTHOR_KINDS: &[EventKind] = &[
    EventKind::Reaction,
    EventKind::Pipeline,
    EventKind::Comment,
    EventKind::OwnComment,
    EventKind::Approved,
    EventKind::Unapproved,
    EventKind::Draft,
    EventKind::Ready,
    EventKind::Title,
    EventKind::Description,
    EventKind::Labels,
    EventKind::Conflict,
    EventKind::Mergeable,
    EventKind::Merged,
    EventKind::Closed,
    EventKind::Unaddressed,
    EventKind::Pushed,
    EventKind::NoPipeline,
];

const REVIEW_KINDS: &[EventKind] = &[
    EventKind::Reaction,
    EventKind::Pipeline,
    EventKind::Comment,
    EventKind::OwnComment,
    EventKind::Approved,
    EventKind::Unapproved,
    EventKind::Draft,
    EventKind::Ready,
    EventKind::Title,
    EventKind::Description,
    EventKind::Labels,
    EventKind::Conflict,
    EventKind::Mergeable,
    EventKind::Merged,
    EventKind::Closed,
    EventKind::Unaddressed,
    EventKind::Pushed,
    EventKind::Resolved,
];

const AUTHOR_STATUS: &[WorktreeStatus] = &[
    WorktreeStatus::PipelineFailed,
    WorktreeStatus::Conflict,
    WorktreeStatus::Unaddressed,
    WorktreeStatus::ChangesRequested,
    WorktreeStatus::Mergeable,
    WorktreeStatus::Draft,
];

const REVIEW_STATUS: &[WorktreeStatus] = &[WorktreeStatus::UnaddressedToYou, WorktreeStatus::NewCommits];

/// The events with an action in the role file of the watch. The others are Info rows of the view.
/// The hub router decides for the hub. Only a failed pipeline has jobs.
pub fn wakes(role: Role, event: &Event) -> bool {
    let failed = event.jobs.is_some();
    match event.kind {
        EventKind::Comment | EventKind::Pushed => true,
        EventKind::OwnComment => match role {
            Role::Author | Role::Debug | Role::Review | Role::Hub => true,
            Role::Bump => false,
        },
        EventKind::Pipeline => match role {
            Role::Author | Role::Debug => failed,
            Role::Bump | Role::Hub => true,
            Role::Review => false,
        },
        EventKind::Conflict | EventKind::Merged => match role {
            Role::Author | Role::Debug | Role::Hub => true,
            Role::Review | Role::Bump => false,
        },
        EventKind::NoPipeline => match role {
            Role::Author | Role::Debug => true,
            Role::Review | Role::Bump | Role::Hub => false,
        },
        EventKind::Resolved | EventKind::Description => match role {
            Role::Review | Role::Hub => true,
            Role::Author | Role::Debug | Role::Bump => false,
        },
        EventKind::Todo
        | EventKind::Opened
        | EventKind::Note
        | EventKind::Reaction
        | EventKind::TrunkFailed
        | EventKind::Approved
        | EventKind::Unapproved
        | EventKind::Draft
        | EventKind::Ready
        | EventKind::Title
        | EventKind::Labels
        | EventKind::Mergeable
        | EventKind::Closed
        | EventKind::Unaddressed
        | EventKind::PullBlocked
        | EventKind::Notice => role == Role::Hub,
    }
}

/// The rows of `events` with no event that wakes the agent. A comment and the unaddressed line of
/// its thread share a row.
pub fn handled_rows(role: Role, events: &[RowEvent]) -> Vec<u64> {
    let waking: Vec<u64> = events
        .iter()
        .filter(|routed| wakes(role, &routed.event))
        .map(|routed| routed.row)
        .collect();
    let mut rows: Vec<u64> = events
        .iter()
        .map(|routed| routed.row)
        .filter(|row| !waking.contains(row))
        .collect();
    rows.sort();
    rows.dedup();
    rows
}

pub fn kinds(role: Role) -> &'static [EventKind] {
    match role {
        Role::Hub => &[],
        Role::Author | Role::Debug => AUTHOR_KINDS,
        Role::Review | Role::Bump => REVIEW_KINDS,
    }
}

fn holds(role: Role, event: &Event) -> bool {
    match role {
        Role::Hub => true,
        Role::Author | Role::Debug => event.kind != EventKind::Pushed || event.local != Some(true),
        Role::Review | Role::Bump => event.kind != EventKind::Unaddressed || event.you_commented == Some(true),
    }
}

/// An empty `chosen` means all kinds of the role. `merged` and `closed` always pass, because they
/// end the watch. The item of a dropped event does not open from a comment in the same thread.
pub fn filter(role: Role, chosen: &[EventKind], events: Vec<Event>) -> Vec<Event> {
    let allowed = match role {
        Role::Hub => return events,
        Role::Author | Role::Debug | Role::Review | Role::Bump => kinds(role),
    };
    let dropped: Vec<String> = events
        .iter()
        .filter(|event| !holds(role, event))
        .filter_map(|event| event.item.clone())
        .collect();
    events
        .into_iter()
        .filter(|event| allowed.contains(&event.kind))
        .filter(|event| {
            chosen.is_empty()
                || chosen.contains(&event.kind)
                || matches!(event.kind, EventKind::Merged | EventKind::Closed)
        })
        .filter(|event| holds(role, event))
        .map(
            |event| match event.item.as_ref().is_some_and(|item| dropped.contains(item)) {
                true => Event { item: None, ..event },
                false => event,
            },
        )
        .collect()
}

/// The worktree state has one unaddressed value for all roles.
pub fn status(role: Role, present: &[WorktreeStatus]) -> Vec<WorktreeStatus> {
    let order = match role {
        Role::Hub => return present.to_vec(),
        Role::Author | Role::Debug => AUTHOR_STATUS,
        Role::Review | Role::Bump => REVIEW_STATUS,
    };
    order
        .iter()
        .copied()
        .filter(|need| present.contains(need))
        .map(|need| match need {
            WorktreeStatus::UnaddressedToYou => WorktreeStatus::Unaddressed,
            WorktreeStatus::Todo
            | WorktreeStatus::TrunkFailed
            | WorktreeStatus::PipelineFailed
            | WorktreeStatus::Conflict
            | WorktreeStatus::Unaddressed
            | WorktreeStatus::ChangesRequested
            | WorktreeStatus::NewCommits
            | WorktreeStatus::Mergeable
            | WorktreeStatus::Draft => need,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: EventKind) -> Event {
        Event::new(kind, Some(5), Some("T"), "u", "anna", "", "b")
    }

    fn unaddressed(you_commented: bool) -> Event {
        Event {
            you_commented: Some(you_commented),
            ..event(EventKind::Unaddressed)
        }
    }

    fn kinds_of(events: &[Event]) -> Vec<EventKind> {
        events.iter().map(|event| event.kind).collect()
    }

    #[test]
    fn notice_goes_to_the_hub_only() {
        let notice = event(EventKind::Notice);

        assert_eq!(filter(Role::Hub, &[], vec![notice.clone()]), vec![notice.clone()]);
        assert!(filter(Role::Author, &[], vec![notice.clone()]).is_empty());
        assert!(filter(Role::Review, &[], vec![notice]).is_empty());
    }

    #[test]
    fn author_drops_resolved() {
        let events = filter(
            Role::Author,
            &[],
            vec![event(EventKind::Resolved), event(EventKind::Comment)],
        );
        assert_eq!(kinds_of(&events), vec![EventKind::Comment]);
    }

    #[test]
    fn author_keeps_only_pushes_from_elsewhere() {
        let local = Event {
            local: Some(true),
            ..event(EventKind::Pushed)
        };
        let events = filter(Role::Author, &[], vec![local, event(EventKind::Pushed)]);
        assert_eq!(events, vec![event(EventKind::Pushed)]);
    }

    #[test]
    fn review_keeps_pushed_and_resolved() {
        let events = filter(
            Role::Review,
            &[],
            vec![event(EventKind::Pushed), event(EventKind::Resolved)],
        );
        assert_eq!(kinds_of(&events), vec![EventKind::Pushed, EventKind::Resolved]);
    }

    #[test]
    fn review_drops_unaddressed_of_others() {
        let both = || vec![unaddressed(false), unaddressed(true)];
        assert_eq!(filter(Role::Review, &[], both()), vec![unaddressed(true)]);
        assert_eq!(filter(Role::Author, &[], both()), both());
    }

    #[test]
    fn review_drops_the_thread_item_of_others() {
        let item = |event: Event, id: &str| Event {
            item: Some(format!("thread:{id}")),
            ..event
        };
        let events = vec![
            item(event(EventKind::Comment), "d1"),
            item(event(EventKind::Comment), "d2"),
            item(unaddressed(false), "d1"),
            item(unaddressed(true), "d2"),
        ];

        let kept = filter(Role::Review, &[], events);

        assert_eq!(
            kept,
            vec![
                event(EventKind::Comment),
                item(event(EventKind::Comment), "d2"),
                item(unaddressed(true), "d2"),
            ]
        );
    }

    #[test]
    fn chosen_narrows_the_role_list() {
        let events = filter(
            Role::Review,
            &[EventKind::Pushed],
            vec![event(EventKind::Pushed), event(EventKind::Comment)],
        );
        assert_eq!(kinds_of(&events), vec![EventKind::Pushed]);
    }

    #[test]
    fn chosen_keeps_the_end_of_the_pr() {
        let events = filter(
            Role::Review,
            &[EventKind::Pushed],
            vec![event(EventKind::Merged), event(EventKind::Closed)],
        );
        assert_eq!(kinds_of(&events), vec![EventKind::Merged, EventKind::Closed]);
    }

    #[test]
    fn status_follows_the_role_order() {
        let present = [
            WorktreeStatus::Draft,
            WorktreeStatus::UnaddressedToYou,
            WorktreeStatus::Unaddressed,
            WorktreeStatus::PipelineFailed,
            WorktreeStatus::NewCommits,
        ];
        assert_eq!(
            status(Role::Author, &present),
            vec![
                WorktreeStatus::PipelineFailed,
                WorktreeStatus::Unaddressed,
                WorktreeStatus::Draft
            ]
        );
        assert_eq!(
            status(Role::Review, &present),
            vec![WorktreeStatus::Unaddressed, WorktreeStatus::NewCommits]
        );
    }

    #[test]
    fn hub_events_pass() {
        assert_eq!(
            kinds_of(&filter(Role::Hub, &[], vec![event(EventKind::Todo)])),
            vec![EventKind::Todo]
        );
    }

    fn pipeline(failed: bool) -> Event {
        Event {
            jobs: failed.then(|| vec!["build".to_string()]),
            ..event(EventKind::Pipeline)
        }
    }

    #[test]
    fn bump_has_the_event_kinds_and_status_order_of_review() {
        let present = [
            WorktreeStatus::UnaddressedToYou,
            WorktreeStatus::NewCommits,
            WorktreeStatus::PipelineFailed,
        ];

        assert_eq!(kinds(Role::Bump), kinds(Role::Review));
        assert_eq!(status(Role::Bump, &present), status(Role::Review, &present));
    }

    #[test]
    fn author_wakes_for_a_failed_pipeline_only() {
        assert!(wakes(Role::Author, &pipeline(true)));
        assert!(!wakes(Role::Author, &pipeline(false)));
        assert!(wakes(Role::Author, &event(EventKind::Comment)));
        assert!(!wakes(Role::Author, &event(EventKind::Approved)));
    }

    #[test]
    fn only_the_author_gets_and_wakes_for_a_missing_pipeline() {
        let missing = || vec![event(EventKind::NoPipeline)];

        assert_eq!(filter(Role::Author, &[], missing()), missing());
        assert!(filter(Role::Review, &[], missing()).is_empty());
        assert!(wakes(Role::Author, &event(EventKind::NoPipeline)));
        assert!(!wakes(Role::Bump, &event(EventKind::NoPipeline)));
    }

    #[test]
    fn review_does_not_wake_for_an_approval() {
        assert!(!wakes(Role::Review, &event(EventKind::Approved)));
        assert!(wakes(Role::Review, &event(EventKind::Description)));
        assert!(!wakes(Role::Review, &pipeline(true)));
    }

    #[test]
    fn bump_wakes_for_a_passed_pipeline() {
        assert!(wakes(Role::Bump, &pipeline(false)));
        assert!(wakes(Role::Bump, &pipeline(true)));
        assert!(!wakes(Role::Bump, &event(EventKind::OwnComment)));
    }

    #[test]
    fn hub_always_wakes() {
        assert!(wakes(Role::Hub, &event(EventKind::Approved)));
    }

    fn routed(row: u64, event: Event) -> RowEvent {
        RowEvent { event, row }
    }

    #[test]
    fn a_row_with_one_waking_event_is_not_handled() {
        let events = [
            routed(1, event(EventKind::Comment)),
            routed(1, unaddressed(false)),
            routed(2, event(EventKind::Approved)),
            routed(3, event(EventKind::Unapproved)),
        ];

        assert_eq!(handled_rows(Role::Author, &events), [2, 3]);
    }
}
