//! The forge sends one event set for each PR, and this table gives the part of it for each role.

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
    EventKind::Assigned,
    EventKind::Unassigned,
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
    EventKind::Assigned,
    EventKind::Unassigned,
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

/// The priority of the status values over all roles: a person who waits comes before a machine.
/// One worktree can have watches of several roles, and the sidebar sorts their values together.
pub const STATUS_ORDER: &[WorktreeStatus] = &[
    WorktreeStatus::Todo,
    WorktreeStatus::Unaddressed,
    WorktreeStatus::UnaddressedToYou,
    WorktreeStatus::ChangesRequested,
    WorktreeStatus::Conflict,
    WorktreeStatus::PipelineFailed,
    WorktreeStatus::NewCommits,
    WorktreeStatus::Mergeable,
    WorktreeStatus::Draft,
];

const AUTHOR_STATUS: &[WorktreeStatus] = &[
    WorktreeStatus::Unaddressed,
    WorktreeStatus::ChangesRequested,
    WorktreeStatus::Conflict,
    WorktreeStatus::PipelineFailed,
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
        EventKind::Assigned | EventKind::Unassigned => role != Role::Hub,
        EventKind::OwnComment => match role {
            Role::Mine | Role::Theirs | Role::Bot | Role::Hub => true,
        },
        EventKind::Pipeline => match role {
            Role::Mine => failed,
            Role::Bot | Role::Hub => true,
            Role::Theirs => false,
        },
        EventKind::Conflict | EventKind::Merged => match role {
            Role::Mine | Role::Bot | Role::Hub => true,
            Role::Theirs => false,
        },
        EventKind::NoPipeline => match role {
            Role::Mine | Role::Bot => true,
            Role::Theirs | Role::Hub => false,
        },
        EventKind::Resolved | EventKind::Description => match role {
            Role::Theirs | Role::Hub => true,
            Role::Mine | Role::Bot => false,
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
/// its thread share a row. An assignment is an Info row for a watch that starts as `mine`: it
/// switches no role there.
pub fn handled_rows(role: Role, first_role: Role, events: &[RowEvent]) -> Vec<u64> {
    let switches = first_role != Role::Mine;
    let waking: Vec<u64> = events
        .iter()
        .filter(|routed| match routed.event.kind {
            EventKind::Assigned | EventKind::Unassigned => switches && wakes(role, &routed.event),
            _ => wakes(role, &routed.event),
        })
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
        Role::Mine | Role::Bot => AUTHOR_KINDS,
        Role::Theirs => REVIEW_KINDS,
    }
}

fn holds(role: Role, event: &Event) -> bool {
    match role {
        Role::Hub => true,
        Role::Mine => event.kind != EventKind::Pushed || event.local != Some(true),
        Role::Theirs => event.kind != EventKind::Unaddressed || event.you_commented == Some(true),
        Role::Bot => holds(Role::Mine, event) && holds(Role::Theirs, event),
    }
}

/// An empty `chosen` means all kinds of the role. `merged` and `closed` always pass, because they
/// end the watch. The item of a dropped event does not open from a comment in the same thread.
pub fn filter(role: Role, chosen: &[EventKind], events: Vec<Event>) -> Vec<Event> {
    let allowed = match role {
        Role::Hub => return events,
        Role::Mine | Role::Theirs | Role::Bot => kinds(role),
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
    let values = match role {
        Role::Hub => return present.to_vec(),
        Role::Mine => AUTHOR_STATUS,
        Role::Theirs | Role::Bot => REVIEW_STATUS,
    };
    STATUS_ORDER
        .iter()
        .copied()
        .filter(|need| values.contains(need) && present.contains(need))
        .map(|need| match need {
            WorktreeStatus::UnaddressedToYou => WorktreeStatus::Unaddressed,
            WorktreeStatus::Todo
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
    fn assignment_wakes_every_role_but_the_hub() {
        for kind in [EventKind::Assigned, EventKind::Unassigned] {
            for role in [Role::Mine, Role::Theirs, Role::Bot] {
                assert!(wakes(role, &event(kind)), "{role:?} {kind:?}");
                assert!(kinds(role).contains(&kind), "{role:?} {kind:?}");
            }
            assert!(!wakes(Role::Hub, &event(kind)));
        }
    }

    #[test]
    fn notice_goes_to_the_hub_only() {
        let notice = event(EventKind::Notice);

        assert_eq!(filter(Role::Hub, &[], vec![notice.clone()]), vec![notice.clone()]);
        assert!(filter(Role::Mine, &[], vec![notice.clone()]).is_empty());
        assert!(filter(Role::Theirs, &[], vec![notice]).is_empty());
    }

    #[test]
    fn author_drops_resolved() {
        let events = filter(
            Role::Mine,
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
        let events = filter(Role::Mine, &[], vec![local, event(EventKind::Pushed)]);
        assert_eq!(events, vec![event(EventKind::Pushed)]);
    }

    #[test]
    fn review_keeps_pushed_and_resolved() {
        let events = filter(
            Role::Theirs,
            &[],
            vec![event(EventKind::Pushed), event(EventKind::Resolved)],
        );
        assert_eq!(kinds_of(&events), vec![EventKind::Pushed, EventKind::Resolved]);
    }

    #[test]
    fn review_drops_unaddressed_of_others() {
        let both = || vec![unaddressed(false), unaddressed(true)];
        assert_eq!(filter(Role::Theirs, &[], both()), vec![unaddressed(true)]);
        assert_eq!(filter(Role::Mine, &[], both()), both());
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

        let kept = filter(Role::Theirs, &[], events);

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
            Role::Theirs,
            &[EventKind::Pushed],
            vec![event(EventKind::Pushed), event(EventKind::Comment)],
        );
        assert_eq!(kinds_of(&events), vec![EventKind::Pushed]);
    }

    #[test]
    fn chosen_keeps_the_end_of_the_pr() {
        let events = filter(
            Role::Theirs,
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
            status(Role::Mine, &present),
            vec![
                WorktreeStatus::Unaddressed,
                WorktreeStatus::PipelineFailed,
                WorktreeStatus::Draft
            ]
        );
        assert_eq!(
            status(Role::Theirs, &present),
            vec![WorktreeStatus::Unaddressed, WorktreeStatus::NewCommits]
        );
    }

    #[test]
    fn author_status_puts_people_before_machines() {
        let present = [
            WorktreeStatus::Draft,
            WorktreeStatus::Mergeable,
            WorktreeStatus::PipelineFailed,
            WorktreeStatus::Conflict,
            WorktreeStatus::ChangesRequested,
            WorktreeStatus::Unaddressed,
        ];
        assert_eq!(
            status(Role::Mine, &present),
            vec![
                WorktreeStatus::Unaddressed,
                WorktreeStatus::ChangesRequested,
                WorktreeStatus::Conflict,
                WorktreeStatus::PipelineFailed,
                WorktreeStatus::Mergeable,
                WorktreeStatus::Draft
            ]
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
    fn bot_has_the_event_kinds_of_the_author_and_the_status_order_of_review() {
        let present = [
            WorktreeStatus::UnaddressedToYou,
            WorktreeStatus::NewCommits,
            WorktreeStatus::PipelineFailed,
        ];

        assert_eq!(kinds(Role::Bot), kinds(Role::Mine));
        assert_eq!(status(Role::Bot, &present), status(Role::Theirs, &present));
    }

    #[test]
    fn author_wakes_for_a_failed_pipeline_only() {
        assert!(wakes(Role::Mine, &pipeline(true)));
        assert!(!wakes(Role::Mine, &pipeline(false)));
        assert!(wakes(Role::Mine, &event(EventKind::Comment)));
        assert!(!wakes(Role::Mine, &event(EventKind::Approved)));
    }

    #[test]
    fn only_the_author_gets_and_wakes_for_a_missing_pipeline() {
        let missing = || vec![event(EventKind::NoPipeline)];

        assert_eq!(filter(Role::Mine, &[], missing()), missing());
        assert!(filter(Role::Theirs, &[], missing()).is_empty());
        assert!(wakes(Role::Mine, &event(EventKind::NoPipeline)));
        assert!(wakes(Role::Bot, &event(EventKind::NoPipeline)));
    }

    #[test]
    fn review_does_not_wake_for_an_approval() {
        assert!(!wakes(Role::Theirs, &event(EventKind::Approved)));
        assert!(wakes(Role::Theirs, &event(EventKind::Description)));
        assert!(!wakes(Role::Theirs, &pipeline(true)));
    }

    #[test]
    fn bot_wakes_like_the_author_and_also_for_a_passed_pipeline() {
        for kind in [
            EventKind::Conflict,
            EventKind::Merged,
            EventKind::NoPipeline,
            EventKind::OwnComment,
        ] {
            assert!(wakes(Role::Bot, &event(kind)));
        }
        assert!(wakes(Role::Bot, &pipeline(false)));
        assert!(wakes(Role::Bot, &pipeline(true)));
        assert!(!wakes(Role::Mine, &pipeline(false)));
    }

    #[test]
    fn bot_drops_its_own_push() {
        let local = Event {
            local: Some(true),
            ..event(EventKind::Pushed)
        };

        assert!(filter(Role::Bot, &[], vec![local.clone()]).is_empty());
        assert!(filter(Role::Mine, &[], vec![local]).is_empty());
    }

    #[test]
    fn bot_drops_unaddressed_of_others() {
        let both = || vec![unaddressed(false), unaddressed(true)];
        assert_eq!(filter(Role::Bot, &[], both()), vec![unaddressed(true)]);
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

        assert_eq!(handled_rows(Role::Mine, Role::Mine, &events), [2, 3]);
    }
}
