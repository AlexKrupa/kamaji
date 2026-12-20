//! The start rule: the watch that the daemon starts for a session in a worktree, from the state of
//! the work.

use crate::core::artifacts::{Dated, REVIEW};
use crate::core::phase::{is_ended, work_artifacts, work_prs};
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
/// applies. `dated` has the artifacts of the worktree whose files exist.
pub fn start_rule(state: &WorktreeState, dated: &[Dated], reviews: &[ReviewLink], session: &str) -> Option<Start> {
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
    // A worktree that `watchd work` did not start has its stack branches as its work.
    let mut state = state.clone();
    state.ensure_work(0);
    let work = state.active_work()?;
    if work.stop_mark {
        return None;
    }
    let open: Vec<u64> = work_prs(&state, work)
        .into_iter()
        .filter(|number| !is_ended(&state, *number))
        .collect();
    let linked = reviews
        .iter()
        .filter(|link| link.worktree == state.path)
        .map(|link| link.number)
        .find(|number| !is_ended(&state, *number));
    let review = linked.or(open.first().copied());
    match role {
        Role::Hub => None,
        // A branch with no git-spice PR is checked through its review link, with the review key.
        Role::Mine if !open.is_empty() => Some(start(Role::Mine, None, false)),
        Role::Mine => linked.map(|number| start(Role::Mine, Some(number), false)),
        Role::Bot => review.map(|number| start(Role::Bot, Some(number), false)),
        Role::Theirs => {
            let reviewed = work_artifacts(&state, work, dated)
                .iter()
                .any(|artifact| artifact.kind == REVIEW);
            let reset = !work.watched;
            review
                .filter(|_| reviewed)
                .map(|number| start(Role::Theirs, Some(number), reset))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::worktrees::{HubSession, SpiceBranch};

    fn branch(name: &str, down: &str, pr: Option<u64>) -> SpiceBranch {
        SpiceBranch {
            name: name.to_string(),
            current: false,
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

    fn review_artifact() -> Dated {
        Dated {
            kind: REVIEW.to_string(),
            target: "/review.md".to_string(),
            work: 1,
            branch: None,
            modified: 2,
        }
    }

    fn link(number: u64) -> ReviewLink {
        ReviewLink {
            worktree: "/w".into(),
            number,
        }
    }

    fn rule(state: &WorktreeState, dated: &[Dated], reviews: &[ReviewLink]) -> Option<(Role, Option<u64>, bool)> {
        start_rule(state, dated, reviews, "s").map(|start| (start.role, start.review, start.reset))
    }

    #[test]
    fn mine_and_bot_start_at_an_open_pr_of_the_active_work() {
        assert_eq!(rule(&state(Role::Mine, None), &[], &[]), None);
        assert_eq!(
            rule(&state(Role::Mine, Some(5)), &[], &[]),
            Some((Role::Mine, None, false))
        );
        assert_eq!(rule(&state(Role::Bot, None), &[], &[]), None);
        assert_eq!(
            rule(&state(Role::Bot, Some(5)), &[], &[]),
            Some((Role::Bot, Some(5), false))
        );
        assert_eq!(
            rule(&state(Role::Bot, None), &[], &[link(7)]),
            Some((Role::Bot, Some(7), false))
        );
        assert_eq!(
            rule(&state(Role::Mine, None), &[], &[link(7)]),
            Some((Role::Mine, Some(7), false)),
            "a PR with no git-spice tracking"
        );
    }

    #[test]
    fn an_ended_pr_or_a_stop_mark_gives_no_start() {
        let mut ended = state(Role::Mine, Some(5));
        ended.ended.push(5);
        let mut stopped = state(Role::Mine, Some(5));
        stopped.set_stop_mark(Role::Mine, 1);

        assert_eq!(rule(&ended, &[], &[]), None);
        assert_eq!(rule(&stopped, &[], &[]), None);
        stopped.remove_stop_mark(Role::Mine, "s", HubMode::Auto);
        assert_eq!(rule(&stopped, &[], &[]), Some((Role::Mine, None, false)));
    }

    #[test]
    fn theirs_starts_after_the_review_artifact_and_resets_only_at_the_first_start() {
        let mut theirs = state(Role::Theirs, None);

        assert_eq!(rule(&theirs, &[], &[link(7)]), None);
        assert_eq!(rule(&theirs, &[review_artifact()], &[]), None, "no PR");
        assert_eq!(
            rule(&theirs, &[review_artifact()], &[link(7)]),
            Some((Role::Theirs, Some(7), true))
        );
        theirs.works[0].watched = true;
        assert_eq!(
            rule(&theirs, &[review_artifact()], &[link(7)]),
            Some((Role::Theirs, Some(7), false))
        );
    }

    #[test]
    fn hub_starts_only_for_its_session_with_its_mode() {
        let mut hub = state(Role::Hub, None);
        assert_eq!(start_rule(&hub, &[], &[], "s"), None);
        hub.hub = Some(HubSession {
            session: "s".to_string(),
            mode: HubMode::Manual,
        });

        let start = start_rule(&hub, &[], &[], "s");

        assert_eq!(
            start.map(|start| (start.role, start.hub_mode)),
            Some((Role::Hub, HubMode::Manual))
        );
        assert_eq!(start_rule(&hub, &[], &[], "other"), None);
        hub.set_stop_mark(Role::Hub, 1);
        assert_eq!(start_rule(&hub, &[], &[], "s"), None);
    }
}
