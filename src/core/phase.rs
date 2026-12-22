//! The phase of each work of a worktree, from facts on disk and from the forge.

use serde::{Deserialize, Serialize};

use crate::core::artifacts::{Dated, PLAN, PR_DRAFT, REPORT, REVIEW, SPEC};
use crate::core::kind::WorkKind;
use crate::core::role::Role;
use crate::core::watches::Watch;
use crate::core::worktrees::{ReviewLink, Stage, Work, WorktreeState};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Design,
    Diagnose,
    Probe,
    Spec,
    Plan,
    Implement,
    Review,
    PrDraft,
    Report,
    Watching,
    Stopped,
    Done,
}

/// `has_progress`: `progress.sh` printed the progress of a plan. `all_ended`: the work had PRs, and
/// none of its PRs and branches is open. `watch_stopped`: the last watch of the worktree ended
/// before all PRs ended. `branches_deleted`: the work has branches and no PR, and none of its
/// branches is a local branch or the branch of an ended PR. `branches_open`: a local branch of the
/// work has no ended PR.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhaseFacts {
    pub role: Option<Role>,
    pub work_kind: Option<WorkKind>,
    pub artifacts: ArtifactFacts,
    pub has_progress: bool,
    pub commits_after_spec: bool,
    pub prs_open: bool,
    pub all_ended: bool,
    pub branches_deleted: bool,
    pub branches_open: bool,
    pub watch_live: bool,
    pub watch_stopped: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ArtifactFacts {
    pub newest: Option<&'static str>,
    pub has_plan: bool,
    pub has_review: bool,
}

/// Other artifact kinds, like a handoff, do not change the phase.
const PHASE_KINDS: [&str; 5] = [SPEC, PLAN, REVIEW, PR_DRAFT, REPORT];

fn entry_phase(kind: WorkKind) -> Phase {
    match kind {
        WorkKind::Change => Phase::Design,
        WorkKind::Problem => Phase::Diagnose,
        WorkKind::Question => Phase::Probe,
    }
}

pub fn phase(facts: &PhaseFacts) -> Option<Phase> {
    if facts.role == Some(Role::Hub) || facts.branches_deleted {
        return None;
    }
    if let Some(phase) = phase_before_programs(facts) {
        return Some(phase);
    }
    if (facts.artifacts.has_plan && facts.has_progress) || facts.commits_after_spec {
        return Some(Phase::Implement);
    }
    match facts.artifacts.newest {
        Some(PLAN) => Some(Phase::Plan),
        Some(SPEC) => Some(Phase::Spec),
        _ => facts.work_kind.map(entry_phase),
    }
}

/// The rules before `has_progress` and `commits_after_spec`. With a phase here, the daemon runs no
/// program for these two facts.
pub fn phase_before_programs(facts: &PhaseFacts) -> Option<Phase> {
    if facts.all_ended {
        return Some(Phase::Done);
    }
    if facts.watch_stopped && !facts.watch_live && facts.prs_open {
        return Some(Phase::Stopped);
    }
    if facts.role == Some(Role::Theirs) && !facts.artifacts.has_review {
        return Some(Phase::Review);
    }
    if facts.watch_live {
        return Some(Phase::Watching);
    }
    match facts.artifacts.newest {
        Some(PR_DRAFT) => Some(Phase::PrDraft),
        Some(REVIEW) => Some(Phase::Review),
        Some(REPORT) => Some(Phase::Report),
        _ => None,
    }
}

/// An older work gets a phase only from its PRs and their watch: its artifacts and commits are of
/// the past. With no such phase, it keeps `stored`, but a `watching` with no live watch stops, and a
/// `done` with an open branch does not stay.
pub fn older_phase(facts: &PhaseFacts, stored: Option<Phase>) -> Option<Phase> {
    if facts.branches_deleted {
        return None;
    }
    if facts.all_ended {
        return Some(Phase::Done);
    }
    if facts.watch_stopped && !facts.watch_live && facts.prs_open {
        return Some(Phase::Stopped);
    }
    match (facts.watch_live, stored) {
        (true, _) => Some(Phase::Watching),
        (false, Some(Phase::Done)) if !facts.branches_open => stored,
        (false, Some(Phase::Watching | Phase::Done)) => facts.prs_open.then_some(Phase::Stopped),
        (false, stored) => stored,
    }
}

pub(crate) fn is_ended(state: &WorktreeState, number: u64) -> bool {
    state.ended.contains(&number) || state.ended_watches.iter().any(|ended| ended.number == number)
}

/// The open and ended PRs of the branches of `work`.
fn work_prs(state: &WorktreeState, work: &Work) -> Vec<u64> {
    let mut prs: Vec<u64> = Vec::new();
    for branch in &work.branches {
        let ended = state.ended_watches.iter().filter(|ended| ended.branch == *branch);
        let numbers = state
            .branch_prs
            .get(branch)
            .copied()
            .into_iter()
            .chain(ended.map(|ended| ended.number));
        for number in numbers {
            if !prs.contains(&number) {
                prs.push(number);
            }
        }
    }
    prs
}

pub(crate) fn open_prs(state: &WorktreeState, work: &Work) -> Vec<u64> {
    let mut prs = work_prs(state, work);
    prs.retain(|number| !is_ended(state, *number));
    prs
}

/// The work-scope artifacts of `work`, and the PR drafts of its branches that did not end. A PR
/// draft of a branch in no work is of the work of its record.
pub(crate) fn work_artifacts<'a>(state: &WorktreeState, work: &Work, dated: &'a [Dated]) -> Vec<&'a Dated> {
    dated
        .iter()
        .filter(|artifact| match &artifact.branch {
            None => artifact.work == work.id,
            Some(branch) => {
                let owner = state.work_of(branch).map_or(artifact.work, |owner| owner.id);
                owner == work.id && !state.ended_branches.contains(branch)
            }
        })
        .collect()
}

/// Of two artifacts with the same time, the later record is the newer one.
fn newest<'a>(artifacts: &[&'a Dated], kinds: &[&str]) -> Option<&'a Dated> {
    artifacts
        .iter()
        .copied()
        .filter(|artifact| kinds.contains(&artifact.kind.as_str()))
        .max_by_key(|artifact| artifact.modified)
}

pub fn newest_plan<'a>(state: &WorktreeState, work: &Work, dated: &'a [Dated]) -> Option<&'a str> {
    newest(&work_artifacts(state, work, dated), &[SPEC, PLAN])
        .filter(|artifact| artifact.kind == PLAN)
        .map(|artifact| artifact.target.as_str())
}

/// An own commit after this time starts `implement`. With a kind and no spec or plan, any own
/// commit counts.
pub fn design_time(state: &WorktreeState, work: &Work, dated: &[Dated]) -> Option<i64> {
    match newest(&work_artifacts(state, work, dated), &[SPEC, PLAN]) {
        Some(artifact) => Some(artifact.modified),
        None => work.kind.map(|_| 0),
    }
}

/// The facts of `work`. `watches` and `reviews` are of all worktrees, with paths from
/// `canonicalize`. `watches` has only the watches of live sessions. A watch is of the work of its
/// PRs. A watch with no PR list has all PRs of the worktree: it is of each work with an open PR. If
/// no work has one of its PRs, a watch is of the active work, and so is a review.
pub fn phase_facts(
    state: &WorktreeState,
    work: &Work,
    dated: &[Dated],
    watches: &[Watch],
    reviews: &[ReviewLink],
    has_progress: bool,
    commits_after_spec: bool,
) -> PhaseFacts {
    let active = state.active_work().is_some_and(|last| last.id == work.id);
    let prs = work_prs(state, work);
    let other_prs: Vec<u64> = state
        .works
        .iter()
        .filter(|other| other.id != work.id)
        .flat_map(|other| work_prs(state, other))
        .collect();
    let has_open_pr = |work: &Work| !open_prs(state, work).is_empty();
    let work_watches: Vec<&Watch> = watches
        .iter()
        .filter(|watch| watch.repo == state.path)
        .filter(|watch| match watch.role {
            Role::Hub => false,
            Role::Mine | Role::Theirs | Role::Bot => true,
        })
        .filter(|watch| match watch.prs.is_empty() {
            true => has_open_pr(work) || (active && !state.works.iter().any(has_open_pr)),
            false => {
                watch.prs.iter().any(|number| prs.contains(number))
                    || (active && !watch.prs.iter().any(|number| other_prs.contains(number)))
            }
        })
        .collect();
    let prs_open = has_open_pr(work)
        || (active && reviews.iter().any(|link| link.worktree == state.path))
        || work_watches
            .iter()
            .any(|watch| watch.prs.iter().any(|number| !watch.ended_prs.contains(number)));
    let had_prs = (active && state.stage == Some(Stage::Done)) || !prs.is_empty();
    let branches_open = state.has_open_branch(work);
    let artifacts = work_artifacts(state, work, dated);
    PhaseFacts {
        role: state.role,
        work_kind: work.kind,
        artifacts: ArtifactFacts {
            newest: newest(&artifacts, &PHASE_KINDS)
                .and_then(|artifact| PHASE_KINDS.into_iter().find(|kind| *kind == artifact.kind)),
            has_plan: artifacts.iter().any(|artifact| artifact.kind == PLAN),
            has_review: artifacts.iter().any(|artifact| artifact.kind == REVIEW),
        },
        has_progress,
        commits_after_spec,
        prs_open,
        all_ended: had_prs && !prs_open && !branches_open,
        branches_deleted: !had_prs
            && !work.branches.is_empty()
            && work
                .branches
                .iter()
                .all(|branch| state.deleted_branches.contains(branch) && !state.ended_branches.contains(branch)),
        branches_open,
        watch_live: !work_watches.is_empty(),
        watch_stopped: active && state.stage == Some(Stage::Stopped),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::watches::HubMode;
    use crate::core::worktrees::{EndedWatch, parse_spice_log, stack_branches, stack_ended, stack_trees};

    fn artifacts(list: &[(&str, u64)]) -> ArtifactFacts {
        ArtifactFacts {
            newest: list
                .iter()
                .filter_map(|(kind, time)| Some((PHASE_KINDS.into_iter().find(|known| known == kind)?, *time)))
                .max_by_key(|(_, time)| *time)
                .map(|(kind, _)| kind),
            has_plan: list.iter().any(|(kind, _)| *kind == PLAN),
            has_review: list.iter().any(|(kind, _)| *kind == REVIEW),
        }
    }

    fn mine() -> PhaseFacts {
        PhaseFacts {
            role: Some(Role::Mine),
            work_kind: Some(WorkKind::Change),
            ..PhaseFacts::default()
        }
    }

    #[test]
    fn phase_follows_the_first_matching_fact() {
        let cases = [
            (
                "all PRs ended",
                PhaseFacts {
                    all_ended: true,
                    watch_stopped: true,
                    artifacts: artifacts(&[("PR draft", 1)]),
                    ..mine()
                },
                Some(Phase::Done),
            ),
            (
                "the watch ended, PRs open",
                PhaseFacts {
                    watch_stopped: true,
                    prs_open: true,
                    artifacts: artifacts(&[("PR draft", 1)]),
                    ..mine()
                },
                Some(Phase::Stopped),
            ),
            (
                "the watch ended, no PR open",
                PhaseFacts {
                    watch_stopped: true,
                    artifacts: artifacts(&[("spec", 1)]),
                    ..mine()
                },
                Some(Phase::Spec),
            ),
            (
                "an ended watch of an earlier task, and a live watch",
                PhaseFacts {
                    watch_stopped: true,
                    watch_live: true,
                    prs_open: true,
                    ..mine()
                },
                Some(Phase::Watching),
            ),
            (
                "theirs, a live watch, no review artifact",
                PhaseFacts {
                    role: Some(Role::Theirs),
                    watch_live: true,
                    prs_open: true,
                    ..mine()
                },
                Some(Phase::Review),
            ),
            (
                "theirs, a live watch, a review artifact",
                PhaseFacts {
                    role: Some(Role::Theirs),
                    watch_live: true,
                    prs_open: true,
                    artifacts: artifacts(&[("review", 1)]),
                    ..mine()
                },
                Some(Phase::Watching),
            ),
            (
                "the watch runs",
                PhaseFacts {
                    watch_live: true,
                    prs_open: true,
                    artifacts: artifacts(&[("spec", 1), ("PR draft", 2)]),
                    ..mine()
                },
                Some(Phase::Watching),
            ),
            (
                "newest artifact is a PR draft",
                PhaseFacts {
                    artifacts: artifacts(&[("spec", 1), ("plan", 2), ("review", 3), ("PR draft", 4)]),
                    has_progress: true,
                    commits_after_spec: true,
                    ..mine()
                },
                Some(Phase::PrDraft),
            ),
            (
                "newest artifact is a review",
                PhaseFacts {
                    artifacts: artifacts(&[("PR draft", 1), ("review", 2)]),
                    commits_after_spec: true,
                    ..mine()
                },
                Some(Phase::Review),
            ),
            (
                "newest artifact is a report",
                PhaseFacts {
                    work_kind: Some(WorkKind::Question),
                    artifacts: artifacts(&[("spec", 1), ("report", 2)]),
                    ..mine()
                },
                Some(Phase::Report),
            ),
            (
                "a plan, and progress.sh prints N M",
                PhaseFacts {
                    artifacts: artifacts(&[("spec", 1), ("plan", 2)]),
                    has_progress: true,
                    ..mine()
                },
                Some(Phase::Implement),
            ),
            (
                "commits newer than the spec",
                PhaseFacts {
                    artifacts: artifacts(&[("spec", 1)]),
                    commits_after_spec: true,
                    ..mine()
                },
                Some(Phase::Implement),
            ),
            (
                "newest artifact is a plan",
                PhaseFacts {
                    artifacts: artifacts(&[("spec", 1), ("plan", 2)]),
                    ..mine()
                },
                Some(Phase::Plan),
            ),
            (
                "newest artifact is a spec",
                PhaseFacts {
                    artifacts: artifacts(&[("spec", 1)]),
                    ..mine()
                },
                Some(Phase::Spec),
            ),
            (
                "a handoff newer than the spec",
                PhaseFacts {
                    artifacts: artifacts(&[("spec", 1), ("handoff", 2), ("ticket draft", 3)]),
                    ..mine()
                },
                Some(Phase::Spec),
            ),
            ("kind change, no artifact", mine(), Some(Phase::Design)),
            (
                "kind problem, a handoff only",
                PhaseFacts {
                    work_kind: Some(WorkKind::Problem),
                    artifacts: artifacts(&[("handoff", 1)]),
                    ..mine()
                },
                Some(Phase::Diagnose),
            ),
            (
                "kind question, no artifact",
                PhaseFacts {
                    work_kind: Some(WorkKind::Question),
                    ..mine()
                },
                Some(Phase::Probe),
            ),
            (
                "bump PR open, no watch, kind change, no artifact",
                PhaseFacts {
                    role: Some(Role::Bot),
                    prs_open: true,
                    ..mine()
                },
                Some(Phase::Design),
            ),
            (
                "no kind",
                PhaseFacts {
                    work_kind: None,
                    prs_open: true,
                    ..mine()
                },
                None,
            ),
            (
                "a hub",
                PhaseFacts {
                    role: Some(Role::Hub),
                    watch_live: true,
                    artifacts: artifacts(&[("spec", 1)]),
                    ..mine()
                },
                None,
            ),
        ];

        for (name, facts, expected) in cases {
            assert_eq!(phase(&facts), expected, "{name}");
        }
    }

    fn work(id: u64, branches: &[&str], kind: Option<WorkKind>) -> Work {
        Work {
            id,
            started_at: 0,
            branches: branches.iter().map(|name| name.to_string()).collect(),
            ticket_title: None,
            kind,
            phase: None,
            stop_mark: false,
            watched: false,
        }
    }

    /// One work with branch `b`, which has the first PR if there is one. With an ended PR or with
    /// `Stage::Done`, `b` ended.
    fn state(prs: &[u64], ended: &[u64], stage: Option<Stage>) -> WorktreeState {
        WorktreeState {
            prs: prs.to_vec(),
            branch_prs: prs
                .first()
                .map(|number| ("b".to_string(), *number))
                .into_iter()
                .collect(),
            ended: ended.to_vec(),
            ended_branches: match ended.is_empty() && stage != Some(Stage::Done) {
                true => Vec::new(),
                false => vec!["b".to_string()],
            },
            stage,
            works: vec![work(1, &["b"], Some(WorkKind::Change))],
            ..WorktreeState::new("/r/a".into(), "/r".into(), Some("b".into()), "k".into(), &[])
        }
    }

    fn watch(role: Role, repo: &str, prs: &[u64], ended: &[u64]) -> Watch {
        Watch {
            key: "k".to_string(),
            slug: "app".to_string(),
            repo: repo.into(),
            role,
            first_role: role,
            prs: prs.to_vec(),
            max_interval_seconds: 600,
            session: "s".to_string(),
            ended_prs: ended.to_vec(),
            events: Vec::new(),
            hub_mode: HubMode::Auto,
        }
    }

    fn link(worktree: &str) -> ReviewLink {
        ReviewLink {
            worktree: worktree.into(),
            number: 20,
        }
    }

    /// `prs_open`, `all_ended`, `watch_live`, and `watch_stopped` of the work with `id`.
    fn work_facts(
        state: &WorktreeState,
        id: u64,
        watches: &[Watch],
        reviews: &[ReviewLink],
    ) -> (bool, bool, bool, bool) {
        let work = state.works.iter().find(|work| work.id == id).unwrap();
        let facts = phase_facts(state, work, &[], watches, reviews, false, false);
        (facts.prs_open, facts.all_ended, facts.watch_live, facts.watch_stopped)
    }

    fn pr_facts(state: &WorktreeState, watches: &[Watch], reviews: &[ReviewLink]) -> (bool, bool, bool, bool) {
        work_facts(state, 1, watches, reviews)
    }

    #[test]
    fn phase_facts_have_the_open_and_ended_prs_of_the_work() {
        let no_pr = state(&[], &[], None);
        let ended = state(&[12], &[12], None);
        let done = state(&[], &[], Some(Stage::Done));
        let stopped = state(&[12], &[], Some(Stage::Stopped));
        let hub = [watch(Role::Hub, "/r/a", &[], &[])];
        let other = [watch(Role::Mine, "/r/b", &[13], &[])];

        assert_eq!(pr_facts(&no_pr, &hub, &[link("/r/b")]), (false, false, false, false));
        assert_eq!(pr_facts(&ended, &[], &[]), (false, true, false, false));
        assert_eq!(pr_facts(&ended, &[], &[link("/r/a")]), (true, false, false, false));
        assert_eq!(pr_facts(&done, &other, &[]), (false, true, false, false));
        assert_eq!(pr_facts(&stopped, &[], &[]), (true, false, false, true));
        assert_eq!(
            pr_facts(&no_pr, &[watch(Role::Bot, "/r/a", &[20], &[])], &[]),
            (true, false, true, false)
        );
        assert_eq!(
            pr_facts(&no_pr, &[watch(Role::Mine, "/r/a", &[12], &[12])], &[]),
            (false, false, true, false)
        );
    }

    fn dated(kind: &str, target: &str, work: u64, branch: Option<&str>, modified: i64) -> Dated {
        Dated {
            kind: kind.to_string(),
            target: target.to_string(),
            work,
            branch: branch.map(str::to_string),
            modified,
        }
    }

    #[test]
    fn phase_inputs_come_from_the_newest_spec_or_plan_of_the_work() {
        let state = state(&[], &[], None);
        let work = &state.works[0];
        let recorded = [
            dated("plan", "/p1.md", 1, None, 5),
            dated("spec", "/s.md", 1, None, 3),
            dated("plan", "/p2.md", 1, None, 7),
            dated("review", "/r.md", 1, None, 9),
            dated("plan", "/other.md", 2, None, 10),
        ];

        assert_eq!(
            (
                newest_plan(&state, work, &recorded),
                design_time(&state, work, &recorded)
            ),
            (Some("/p2.md"), Some(7))
        );
        assert_eq!(design_time(&state, work, &[]), Some(0), "a kind and no spec or plan");
        assert_eq!(
            design_time(
                &state,
                &Work {
                    kind: None,
                    ..work.clone()
                },
                &[]
            ),
            None
        );
    }

    #[test]
    fn a_spec_newer_than_the_plan_gives_no_plan_for_progress() {
        let state = state(&[], &[], None);
        let respec = [dated("plan", "/p.md", 1, None, 5), dated("spec", "/s.md", 1, None, 8)];

        assert_eq!(
            (
                newest_plan(&state, &state.works[0], &respec),
                design_time(&state, &state.works[0], &respec)
            ),
            (None, Some(8))
        );
    }

    #[test]
    fn phase_facts_skip_the_artifacts_of_other_works_and_ended_branches() {
        let stacked = WorktreeState {
            stack: vec!["a".to_string(), "b".to_string(), "c".to_string()],
            ended_branches: vec!["a".to_string()],
            works: vec![work(1, &["a", "b"], None), work(2, &["c"], None)],
            ..state(&[], &[], None)
        };
        let recorded = [
            dated("spec", "/s.md", 1, None, 1),
            dated("PR draft", "/a.md", 1, Some("a"), 5),
            dated("PR draft", "/c.md", 1, Some("c"), 6),
            dated("plan", "/p.md", 2, None, 7),
            dated("review", "/r.md", 1, None, 4),
        ];

        let facts = |id: usize| phase_facts(&stacked, &stacked.works[id], &recorded, &[], &[], false, false).artifacts;

        assert_eq!(facts(0), artifacts(&[("spec", 1), ("review", 4)]));
        assert_eq!(facts(1), artifacts(&[("PR draft", 6), ("plan", 7)]));
    }

    /// Work 1 has `a` and `b`, work 2 has `c` and `d`. `a` has PR 11, `c` has PR 13.
    fn two_works(ended: &[&str]) -> WorktreeState {
        let ended_watch = |branch: &str, number: u64| EndedWatch {
            branch: branch.to_string(),
            number,
            title: None,
            url: "u".to_string(),
            state: "merged".to_string(),
            stack: Vec::new(),
        };
        let all = [("a", 11), ("c", 13)];
        WorktreeState {
            stack: ["a", "b", "c", "d"]
                .iter()
                .filter(|name| !ended.contains(name))
                .map(|name| name.to_string())
                .collect(),
            branch_prs: all
                .iter()
                .filter(|(name, _)| !ended.contains(name))
                .map(|(name, number)| (name.to_string(), *number))
                .collect(),
            ended_watches: all
                .iter()
                .filter(|(name, _)| ended.contains(name))
                .map(|(name, number)| ended_watch(name, *number))
                .collect(),
            ended_branches: ended.iter().map(|name| name.to_string()).collect(),
            works: vec![work(1, &["a", "b"], None), work(2, &["c", "d"], None)],
            ..state(&[], &[], None)
        }
    }

    #[test]
    fn a_watch_is_of_the_work_of_its_prs() {
        let state = two_works(&[]);
        let of_work_1 = [watch(Role::Mine, "/r/a", &[11], &[])];
        let of_work_2 = [watch(Role::Mine, "/r/a", &[13], &[])];
        let no_pr = [watch(Role::Mine, "/r/a", &[], &[])];

        assert!(work_facts(&state, 1, &of_work_1, &[]).2);
        assert!(!work_facts(&state, 2, &of_work_1, &[]).2);
        assert!(work_facts(&state, 2, &of_work_2, &[]).2);
        assert!(work_facts(&state, 1, &no_pr, &[]).2);
        assert!(work_facts(&state, 2, &no_pr, &[]).2);
        let merged = two_works(&["c", "d"]);
        assert!(work_facts(&merged, 1, &no_pr, &[]).2);
        assert!(!work_facts(&merged, 2, &no_pr, &[]).2, "no open PR in the active work");
        let no_open_pr = WorktreeState {
            branch_prs: Default::default(),
            ..two_works(&[])
        };
        assert!(!work_facts(&no_open_pr, 1, &no_pr, &[]).2);
        assert!(work_facts(&no_open_pr, 2, &no_pr, &[]).2, "the active work");
    }

    #[test]
    fn an_older_work_with_its_prs_merged_is_done_and_the_active_work_is_not() {
        let state = two_works(&["a", "b"]);

        assert_eq!(work_facts(&state, 1, &[], &[]), (false, true, false, false));
        assert_eq!(work_facts(&state, 2, &[], &[]), (true, false, false, false));
        assert_eq!(
            older_phase(
                &phase_facts(&state, &state.works[0], &[], &[], &[], false, false),
                Some(Phase::Plan)
            ),
            Some(Phase::Done)
        );
    }

    #[test]
    fn an_older_work_gets_watching_from_its_prs_else_its_stored_phase() {
        let state = two_works(&[]);
        let facts = |watches: &[Watch]| phase_facts(&state, &state.works[0], &[], watches, &[], false, false);
        let recorded = [dated("plan", "/p.md", 1, None, 7)];

        assert_eq!(
            older_phase(&facts(&[watch(Role::Mine, "/r/a", &[11], &[])]), Some(Phase::Plan)),
            Some(Phase::Watching)
        );
        assert_eq!(older_phase(&facts(&[]), Some(Phase::Implement)), Some(Phase::Implement));
        assert_eq!(older_phase(&facts(&[]), Some(Phase::Watching)), Some(Phase::Stopped));
        assert_eq!(
            older_phase(
                &phase_facts(&state, &state.works[0], &recorded, &[], &[], false, false),
                None
            ),
            None,
            "the artifacts of an older work do not change its phase"
        );
    }

    #[test]
    fn an_older_work_keeps_its_phase_when_the_watch_of_another_work_stops() {
        let state = WorktreeState {
            stage: Some(Stage::Stopped),
            ..two_works(&[])
        };

        assert_eq!(work_facts(&state, 1, &[], &[]), (true, false, false, false));
        assert_eq!(
            older_phase(
                &phase_facts(&state, &state.works[0], &[], &[], &[], false, false),
                Some(Phase::Plan)
            ),
            Some(Phase::Plan)
        );
    }

    #[test]
    fn a_work_with_a_merged_branch_and_a_branch_with_no_pr_is_not_done() {
        let partly = WorktreeState {
            stack: vec!["a".to_string(), "b".to_string()],
            ended_branches: vec!["a".to_string()],
            works: vec![work(1, &["a", "b"], None)],
            ..state(&[12], &[12], None)
        };
        let partly = WorktreeState {
            branch_prs: [("a".to_string(), 12)].into(),
            ..partly
        };
        let merged = WorktreeState {
            ended_branches: vec!["a".to_string(), "b".to_string()],
            branch_prs: [("a".to_string(), 12), ("b".to_string(), 13)].into(),
            ..state(&[12, 13], &[12, 13], None)
        };
        let merged = WorktreeState {
            stack: vec!["a".to_string(), "b".to_string()],
            works: vec![work(1, &["a", "b"], None)],
            ..merged
        };

        assert_eq!(pr_facts(&partly, &[], &[]), (false, false, false, false));
        assert_eq!(pr_facts(&merged, &[], &[]), (false, true, false, false));
    }

    /// Branches 1-2-3-4-5, and 3a on top of 3. PRs 1-5 merged, and 3a has PR 6.
    const FORK: &str = r#"{"name":"5","down":{"name":"4"},"change":{"id":"!5"}}
{"name":"4","down":{"name":"3"},"change":{"id":"!4"}}
{"name":"3a","down":{"name":"3"},"change":{"id":"!6"}}
{"name":"3","down":{"name":"2"},"change":{"id":"!3"}}
{"name":"2","down":{"name":"1"},"change":{"id":"!2"}}
{"name":"1","down":{"name":"main"},"change":{"id":"!1"}}
{"name":"main"}
"#;
    /// The fork after the merge of 1-3 and a sync.
    const FORK_AFTER_LOWER_MERGE: &str = r#"{"name":"5","down":{"name":"4"},"change":{"id":"!5"}}
{"name":"4","down":{"name":"main"},"change":{"id":"!4"}}
{"name":"3a","down":{"name":"main"},"change":{"id":"!6"}}
{"name":"main"}
"#;
    const FORK_AFTER_SYNC: &str = r#"{"name":"3a","down":{"name":"main"},"change":{"id":"!6"}}
{"name":"main"}
"#;

    /// The state after a local round with `branch` checked out, then the merge of PRs 1-5.
    fn merged_fork(branch: &str, works: Vec<Work>) -> WorktreeState {
        let read = local_read(FORK, Some(branch), &[branch.to_string()]);
        let mut state = WorktreeState {
            works,
            ..WorktreeState::new("/r/a".into(), "/r".into(), None, String::new(), &[])
        };
        state.set_local(read, Some("main"));
        end_prs(&mut state, &[("1", 1), ("2", 2), ("3", 3), ("4", 4), ("5", 5)]);
        state
    }

    fn local_read(log: &str, branch: Option<&str>, names: &[String]) -> WorktreeState {
        let stack = stack_trees(&parse_spice_log(log), names);
        WorktreeState::new(
            "/r/a".into(),
            "/r".into(),
            branch.map(str::to_string),
            "k".into(),
            &stack,
        )
    }

    fn end_prs(state: &mut WorktreeState, prs: &[(&str, u64)]) {
        for (branch, number) in prs {
            state.ended.push(*number);
            state.ended_branches.push(branch.to_string());
            state.ended_watches.push(EndedWatch {
                branch: branch.to_string(),
                number: *number,
                title: None,
                url: "u".to_string(),
                state: "merged".to_string(),
                stack: state.stack.clone(),
            });
        }
    }

    /// The phases after a phase round, and the phase of the sidebar.
    fn phases(state: &WorktreeState, watches: &[Watch]) -> (Vec<Option<Phase>>, Option<Phase>) {
        let mut state = state.clone();
        let phases: Vec<Option<Phase>> = state
            .works
            .iter()
            .enumerate()
            .map(|(index, work)| {
                let facts = phase_facts(&state, work, &[], watches, &[], false, false);
                match index + 1 == state.works.len() {
                    true => phase(&facts),
                    false => older_phase(&facts, work.phase),
                }
            })
            .collect();
        for (work, phase) in state.works.iter_mut().zip(&phases) {
            work.phase = *phase;
        }
        let shown = state.shown_work().and_then(|work| work.phase);
        (phases, shown)
    }

    #[test]
    fn a_merged_fork_is_done_only_after_its_open_branch_ends() {
        let live = [watch(Role::Mine, "/r/a", &[], &[1, 2, 3, 4, 5])];
        let mut state = merged_fork("5", vec![work(1, &["1"], None)]);

        assert_eq!(phases(&state, &live).1, Some(Phase::Watching));
        end_prs(&mut state, &[("3a", 6)]);
        assert_eq!(phases(&state, &[]).1, Some(Phase::Done));
    }

    #[test]
    fn a_merged_fork_with_a_detached_head_is_done_only_after_its_open_branch_ends() {
        let live = [watch(Role::Mine, "/r/a", &[], &[1, 2, 3, 4, 5])];
        let mut state = merged_fork("5", vec![work(1, &["1"], None)]);
        let names = stack_branches(Some(&state), None, Some("main"), &[]);
        let mut read = local_read(FORK_AFTER_SYNC, None, &names);
        read.ended_branches = state.ended_branches.clone();
        read.deleted_branches = ["1", "2", "3", "4", "5"].map(str::to_string).to_vec();
        state.set_local(read, Some("main"));

        assert_eq!(
            (state.stack.clone(), state.prs.clone()),
            (vec!["3a".to_string()], vec![6])
        );
        assert_eq!(state.ended_watches.len(), 5);
        assert_eq!(phases(&state, &live).1, Some(Phase::Watching));
        end_prs(&mut state, &[("3a", 6)]);
        assert_eq!(phases(&state, &[]).1, Some(Phase::Done));
    }

    #[test]
    fn a_fork_that_splits_after_the_merge_of_its_lower_branches_stays_one_stack() {
        let checkouts = ["5".to_string()];
        let mut state = WorktreeState {
            works: vec![work(1, &["1"], None)],
            ..WorktreeState::new("/r/a".into(), "/r".into(), None, String::new(), &[])
        };
        state.set_local(local_read(FORK, Some("5"), &checkouts), Some("main"));
        end_prs(&mut state, &[("1", 1), ("2", 2), ("3", 3)]);
        let names = stack_branches(Some(&state), Some("5"), Some("main"), &checkouts);
        let mut read = local_read(FORK_AFTER_LOWER_MERGE, Some("5"), &names);
        read.ended_branches = state.ended_branches.clone();
        read.deleted_branches = ["1", "2", "3"].map(str::to_string).to_vec();
        state.set_local(read, Some("main"));

        assert_eq!(
            (state.stack.join(" "), state.prs.clone()),
            ("4 5 3a".to_string(), vec![4, 5, 6])
        );
        assert_eq!(state.ended_watches.len(), 3);
        end_prs(&mut state, &[("4", 4), ("5", 5)]);
        assert_ne!(phases(&state, &[]).1, Some(Phase::Done));
        assert!(!stack_ended(&state));
        end_prs(&mut state, &[("3a", 6)]);
        assert_eq!(phases(&state, &[]).1, Some(Phase::Done));
        assert!(stack_ended(&state));
    }

    #[test]
    fn a_done_newer_work_does_not_hide_the_open_work_of_the_fork() {
        let live = [watch(Role::Mine, "/r/a", &[], &[1, 2, 3, 4, 5])];
        let works = vec![work(1, &["1", "2", "3", "3a"], None), work(2, &["4", "5"], None)];
        let mut state = merged_fork("3", works);

        assert_eq!(
            phases(&state, &live),
            (vec![Some(Phase::Watching), Some(Phase::Done)], Some(Phase::Watching))
        );
        end_prs(&mut state, &[("3a", 6)]);
        assert_eq!(phases(&state, &[]).1, Some(Phase::Done));
    }

    #[test]
    fn a_work_with_an_open_branch_outside_the_stack_is_not_done() {
        let mut state = merged_fork("5", vec![work(1, &["1", "x"], None)]);
        end_prs(&mut state, &[("3a", 6)]);

        assert_eq!(phases(&state, &[]).1, None);
        state.deleted_branches = vec!["x".to_string()];
        assert_eq!(phases(&state, &[]).1, Some(Phase::Done));
    }

    #[test]
    fn a_done_older_work_with_a_new_branch_does_not_stay_done() {
        let state = two_works(&["a", "b"]);
        let mut works = state.works.clone();
        works[0].branches.push("b2".to_string());
        works[0].phase = Some(Phase::Done);
        let state = WorktreeState { works, ..state };

        assert_eq!(phases(&state, &[]).0[0], None);
    }

    #[test]
    fn a_work_with_no_pr_and_no_local_branch_gets_no_phase() {
        let one_work = |branches: &[&str], deleted: &[&str]| WorktreeState {
            deleted_branches: deleted.iter().map(|name| name.to_string()).collect(),
            works: vec![work(1, branches, Some(WorkKind::Change))],
            ..state(&[], &[], None)
        };
        let review = [dated("review", "/r.md", 1, None, 4)];
        let cases = [
            ("branch a deleted", one_work(&["a"], &["a"]), None),
            ("branch a exists", one_work(&["a"], &[]), Some(Phase::Review)),
            (
                "branch a deleted, branch b exists",
                one_work(&["a", "b"], &["a"]),
                Some(Phase::Review),
            ),
            ("no branch", one_work(&[], &[]), Some(Phase::Review)),
        ];

        for (name, state, expected) in cases {
            let facts = phase_facts(&state, &state.works[0], &review, &[], &[], false, false);
            assert_eq!(phase(&facts), expected, "{name}");
        }
    }

    #[test]
    fn an_older_work_with_no_pr_and_no_local_branch_loses_its_phase() {
        let older = |works: Vec<Work>, ended: &[&str], deleted: &[&str]| {
            let state = WorktreeState {
                deleted_branches: deleted.iter().map(|name| name.to_string()).collect(),
                works,
                ..two_works(ended)
            };
            older_phase(
                &phase_facts(&state, &state.works[0], &[], &[], &[], false, false),
                Some(Phase::Review),
            )
        };
        let no_pr = || vec![work(1, &["e"], None), work(2, &["c", "d"], None)];
        let with_prs = || vec![work(1, &["a", "b"], None), work(2, &["c", "d"], None)];

        assert_eq!(older(no_pr(), &[], &["e"]), None);
        assert_eq!(older(no_pr(), &[], &[]), Some(Phase::Review));
        assert_eq!(
            older(with_prs(), &["a", "b"], &["a", "b"]),
            Some(Phase::Done),
            "its PRs merged"
        );
    }

    #[test]
    fn an_older_work_with_ended_prs_keeps_its_phase_after_its_branches_are_deleted() {
        let state = WorktreeState {
            deleted_branches: vec!["a".to_string(), "b".to_string()],
            ended_watches: Vec::new(),
            ..two_works(&["a", "b"])
        };

        let facts = phase_facts(&state, &state.works[0], &[], &[], &[], false, false);

        assert_eq!(older_phase(&facts, Some(Phase::Done)), Some(Phase::Done));
    }

    #[test]
    fn phase_uses_kebab_case_names() {
        assert_eq!(serde_json::to_string(&Phase::PrDraft).unwrap(), r#""pr-draft""#);
        assert_eq!(serde_json::from_str::<Phase>(r#""watching""#).unwrap(), Phase::Watching);
    }
}
