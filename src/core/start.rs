//! The start rule: the watch that the daemon starts for a session in a worktree, from the state of
//! the work.

use crate::core::phase::{is_ended, open_prs};
use crate::core::role::Role;
use crate::core::watches::HubMode;
use crate::core::worktrees::{ReviewLink, WorktreeState};

/// `review` is the PR of a watch with a review key. `reset` deletes the forge state of the key
/// first.
#[derive(Clone, Debug, PartialEq)]
pub struct Start {
    pub role: Role,
    pub review: Option<u64>,
    pub reset: bool,
    pub hub_mode: HubMode,
}

/// The watch of `session` in the worktree of `state`, if the start rule of the worktree role
/// applies.
pub fn start_rule(state: &WorktreeState, reviews: &[ReviewLink], session: &str) -> Option<Start> {
    let start = |role: Role, review: Option<u64>, reset: bool| Start {
        role,
        review,
        reset,
        hub_mode: HubMode::Auto,
    };
    let role = state.role?;
    if role == Role::Hub {
        let hub = state.hub.as_ref().filter(|hub| hub.session == session)?;
        return Some(Start {
            hub_mode: hub.mode,
            ..start(Role::Hub, None, false)
        });
    }
    // A worktree that `kamaji work` did not start has its stack branches as its work.
    let mut state = state.clone();
    state.ensure_work(0);
    let work = state.active_work()?;
    if work.stop_mark {
        return None;
    }
    let linked = reviews
        .iter()
        .filter(|link| link.worktree == state.path)
        .map(|link| link.number)
        .find(|number| !is_ended(&state, *number));
    let open = open_prs(&state, work);
    let review = linked.or(open.first().copied());
    let has_open_work = || {
        let mut works = state.works.iter();
        works.any(|work| !work.stop_mark && !open_prs(&state, work).is_empty())
    };
    match role {
        Role::Hub => None,
        // This watch gets the events of the git-spice PRs of all works. A PR with only a review link
        // needs the review key, so an older work does not come before it.
        Role::Mine if !open.is_empty() || (linked.is_none() && has_open_work()) => Some(start(Role::Mine, None, false)),
        Role::Mine => linked.map(|number| start(Role::Mine, Some(number), false)),
        Role::Bot => review.map(|number| start(Role::Bot, Some(number), false)),
        Role::Theirs => review.map(|number| start(Role::Theirs, Some(number), !work.watched)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::worktrees::{HubSession, SpiceBranch};

    fn branch(name: &str, down: &str, pr: Option<u64>) -> SpiceBranch {
        SpiceBranch {
            name: name.to_string(),
            down: Some(down.to_string()),
            ups: Vec::new(),
            pr,
        }
    }

    fn state(role: Role, pr: Option<u64>) -> WorktreeState {
        let mut state = WorktreeState::new(
            "/w".into(),
            "/r".into(),
            Some("b".into()),
            "k".into(),
            &[branch("b", "main", pr)],
        );
        state.role = Some(role);
        state.start_work(Some("b".into()), None, 1);
        state
    }

    fn link(number: u64) -> ReviewLink {
        ReviewLink {
            worktree: "/w".into(),
            number,
        }
    }

    fn rule(state: &WorktreeState, reviews: &[ReviewLink]) -> Option<(Role, Option<u64>, bool)> {
        start_rule(state, reviews, "s").map(|start| (start.role, start.review, start.reset))
    }

    #[test]
    fn mine_and_bot_start_at_an_open_pr_of_the_active_work() {
        assert_eq!(rule(&state(Role::Mine, None), &[]), None);
        assert_eq!(rule(&state(Role::Mine, Some(5)), &[]), Some((Role::Mine, None, false)));
        assert_eq!(rule(&state(Role::Bot, None), &[]), None);
        assert_eq!(rule(&state(Role::Bot, Some(5)), &[]), Some((Role::Bot, Some(5), false)));
        assert_eq!(
            rule(&state(Role::Bot, None), &[link(7)]),
            Some((Role::Bot, Some(7), false))
        );
        assert_eq!(
            rule(&state(Role::Mine, None), &[link(7)]),
            Some((Role::Mine, Some(7), false)),
            "a PR with no git-spice tracking"
        );
    }

    #[test]
    fn mine_starts_at_an_open_pr_of_an_older_work() {
        let with_new_work = |role: Role| {
            let mut state = state(role, Some(5));
            state.start_work(None, None, 2);
            state
        };
        let mut stopped = with_new_work(Role::Mine);
        stopped.works[0].stop_mark = true;

        assert_eq!(rule(&with_new_work(Role::Mine), &[]), Some((Role::Mine, None, false)));
        assert_eq!(
            rule(&stopped, &[]),
            None,
            "the user stopped the watch of the older work"
        );
        assert_eq!(rule(&with_new_work(Role::Bot), &[]), None);
        assert_eq!(
            rule(&with_new_work(Role::Mine), &[link(7)]),
            Some((Role::Mine, Some(7), false)),
            "the PR of the active work comes first"
        );
    }

    #[test]
    fn an_ended_pr_or_a_stop_mark_gives_no_start() {
        let mut ended = state(Role::Mine, Some(5));
        ended.ended.push(5);
        let mut stopped = state(Role::Mine, Some(5));
        stopped.set_stop_mark(Role::Mine, 1);

        assert_eq!(rule(&ended, &[]), None);
        assert_eq!(rule(&stopped, &[]), None);
        stopped.remove_stop_mark(Role::Mine, "s", HubMode::Auto);
        assert_eq!(rule(&stopped, &[]), Some((Role::Mine, None, false)));
    }

    #[test]
    fn theirs_starts_at_an_open_pr_and_resets_only_at_the_first_start() {
        let mut theirs = state(Role::Theirs, None);

        assert_eq!(rule(&theirs, &[]), None, "no PR");
        assert_eq!(rule(&theirs, &[link(7)]), Some((Role::Theirs, Some(7), true)));
        theirs.works[0].watched = true;
        assert_eq!(rule(&theirs, &[link(7)]), Some((Role::Theirs, Some(7), false)));
    }

    #[test]
    fn hub_starts_only_for_its_session_with_its_mode() {
        let mut hub = state(Role::Hub, None);
        assert_eq!(start_rule(&hub, &[], "s"), None);
        hub.hub = Some(HubSession {
            session: "s".to_string(),
            mode: HubMode::Manual,
        });

        let start = start_rule(&hub, &[], "s");

        assert_eq!(
            start.map(|start| (start.role, start.hub_mode)),
            Some((Role::Hub, HubMode::Manual))
        );
        assert_eq!(start_rule(&hub, &[], "other"), None);
        hub.set_stop_mark(Role::Hub, 1);
        assert_eq!(start_rule(&hub, &[], "s"), None);
    }
}
