//! The phase of a work worktree, from facts on disk and from the forge.

use serde::{Deserialize, Serialize};

use crate::core::kind::WorkKind;
use crate::core::role::Role;
use crate::core::watches::Watch;
use crate::core::worktrees::{ReviewLink, Stage, WorktreeState};
use crate::view::StoredArtifact;

/// Where the work of a worktree is now.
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

/// `artifacts` has the kind and the record time of each artifact. `has_progress`: `progress.sh`
/// printed the progress of a plan. `all_ended`: the work had PRs, and none is open.
/// `watch_stopped`: the last watch of the worktree ended with no end of all PRs.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhaseFacts {
    pub role: Option<Role>,
    pub work_kind: Option<WorkKind>,
    pub artifacts: Vec<(String, u64)>,
    pub has_progress: bool,
    pub commits_after_spec: bool,
    pub prs_open: bool,
    pub all_ended: bool,
    pub watch_live: bool,
    pub watch_stopped: bool,
}

const SPEC: &str = "spec";
const PLAN: &str = "plan";
const REVIEW: &str = "review";
const PR_DRAFT: &str = "PR draft";
const REPORT: &str = "report";

/// The artifact kinds of the phase rules. Other kinds, as a handoff, tell nothing of the phase.
const PHASE_KINDS: [&str; 5] = [SPEC, PLAN, REVIEW, PR_DRAFT, REPORT];

/// The first phase of each kind.
fn entry_phase(kind: WorkKind) -> Phase {
    match kind {
        WorkKind::Change => Phase::Design,
        WorkKind::Problem => Phase::Diagnose,
        WorkKind::Question => Phase::Probe,
    }
}

/// The first matching rule gives the phase. A hub has no phase.
pub fn phase(facts: &PhaseFacts) -> Option<Phase> {
    if facts.role == Some(Role::Hub) {
        return None;
    }
    let has = |kind: &str| facts.artifacts.iter().any(|(name, _)| name == kind);
    // Of two artifacts with the same time, the later record is the newer one.
    let newest = facts
        .artifacts
        .iter()
        .filter(|(kind, _)| PHASE_KINDS.contains(&kind.as_str()))
        .max_by_key(|(_, time)| *time)
        .map(|(kind, _)| kind.as_str());
    if facts.all_ended {
        return Some(Phase::Done);
    }
    if facts.watch_stopped && !facts.watch_live && facts.prs_open {
        return Some(Phase::Stopped);
    }
    if facts.role == Some(Role::Theirs) && !has(REVIEW) {
        return Some(Phase::Review);
    }
    if facts.watch_live {
        return Some(Phase::Watching);
    }
    match newest {
        Some(PR_DRAFT) => return Some(Phase::PrDraft),
        Some(REVIEW) => return Some(Phase::Review),
        Some(REPORT) => return Some(Phase::Report),
        _ => {}
    }
    if (has(PLAN) && facts.has_progress) || facts.commits_after_spec {
        return Some(Phase::Implement);
    }
    match newest {
        Some(PLAN) => Some(Phase::Plan),
        Some(SPEC) => Some(Phase::Spec),
        _ => facts.work_kind.map(entry_phase),
    }
}

fn newest<'a>(state: &'a WorktreeState, kinds: &[&str]) -> Option<&'a StoredArtifact> {
    state
        .artifacts
        .iter()
        .filter(|artifact| kinds.contains(&artifact.kind.as_str()))
        .max_by_key(|artifact| artifact.written_at)
}

/// The plan for `progress.sh`.
pub fn newest_plan(state: &WorktreeState) -> Option<&str> {
    newest(state, &[PLAN]).map(|artifact| artifact.target.as_str())
}

/// A commit after this time starts the implementation.
pub fn design_time(state: &WorktreeState) -> Option<i64> {
    newest(state, &[SPEC, PLAN]).map(|artifact| artifact.written_at.unwrap_or(0))
}

/// The facts of a worktree from the stored state. `watches` and `reviews` are of all worktrees,
/// with canonical paths. The open PRs are the stack PRs that did not end, the linked PRs, and the
/// watched PRs that did not end.
pub fn phase_facts(
    state: &WorktreeState,
    watches: &[Watch],
    reviews: &[ReviewLink],
    has_progress: bool,
    commits_after_spec: bool,
) -> PhaseFacts {
    let work_watches: Vec<&Watch> = watches
        .iter()
        .filter(|watch| watch.repo == state.path)
        .filter(|watch| match watch.role {
            Role::Hub => false,
            Role::Mine | Role::Theirs | Role::Bump => true,
        })
        .collect();
    let prs_open = state.prs.iter().any(|number| !state.ended.contains(number))
        || reviews.iter().any(|link| link.worktree == state.path)
        || work_watches
            .iter()
            .any(|watch| watch.prs.iter().any(|number| !watch.ended_prs.contains(number)));
    let had_prs = state.stage == Some(Stage::Done) || !state.prs.is_empty();
    PhaseFacts {
        role: state.role,
        work_kind: state.work_kind,
        artifacts: state
            .artifacts
            .iter()
            .map(|artifact| (artifact.kind.clone(), artifact.written_at.unwrap_or(0) as u64))
            .collect(),
        has_progress,
        commits_after_spec,
        prs_open,
        all_ended: had_prs && !prs_open,
        watch_live: !work_watches.is_empty(),
        watch_stopped: state.stage == Some(Stage::Stopped),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::watches::HubMode;

    fn artifacts(list: &[(&str, u64)]) -> Vec<(String, u64)> {
        list.iter().map(|(kind, time)| (kind.to_string(), *time)).collect()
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
                    role: Some(Role::Bump),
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

    fn state(prs: &[u64], ended: &[u64], stage: Option<Stage>) -> WorktreeState {
        WorktreeState {
            prs: prs.to_vec(),
            ended: ended.to_vec(),
            stage,
            ..WorktreeState::new("/r/a".into(), "/r".into(), Some("b".into()), "k".into(), &[])
        }
    }

    fn watch(role: Role, repo: &str, prs: &[u64], ended: &[u64]) -> Watch {
        Watch {
            key: "k".to_string(),
            slug: "app".to_string(),
            repo: repo.into(),
            role,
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

    /// `prs_open`, `all_ended`, `watch_live`, and `watch_stopped`.
    fn pr_facts(state: &WorktreeState, watches: &[Watch], reviews: &[ReviewLink]) -> (bool, bool, bool, bool) {
        let facts = phase_facts(state, watches, reviews, false, false);
        (facts.prs_open, facts.all_ended, facts.watch_live, facts.watch_stopped)
    }

    #[test]
    fn phase_facts_have_the_open_and_ended_prs_of_the_worktree() {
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
            pr_facts(&no_pr, &[watch(Role::Bump, "/r/a", &[20], &[])], &[]),
            (true, false, true, false)
        );
        assert_eq!(
            pr_facts(&no_pr, &[watch(Role::Mine, "/r/a", &[12], &[12])], &[]),
            (false, false, true, false)
        );
    }

    #[test]
    fn phase_inputs_come_from_the_newest_spec_or_plan() {
        let stored = |kind: &str, target: &str, written_at: Option<i64>| StoredArtifact {
            kind: kind.to_string(),
            target: target.to_string(),
            branch: None,
            written_at,
        };
        let recorded = WorktreeState {
            artifacts: vec![
                stored("plan", "/p1.md", Some(5)),
                stored("spec", "/s.md", Some(3)),
                stored("plan", "/p2.md", Some(7)),
                stored("review", "/r.md", Some(9)),
            ],
            ..state(&[], &[], None)
        };
        let old = WorktreeState {
            artifacts: vec![stored("spec", "/s.md", None)],
            ..state(&[], &[], None)
        };

        assert_eq!(
            (newest_plan(&recorded), design_time(&recorded)),
            (Some("/p2.md"), Some(7))
        );
        assert_eq!((newest_plan(&old), design_time(&old)), (None, Some(0)));
        assert_eq!(
            phase_facts(&old, &[], &[], false, false).artifacts,
            [("spec".to_string(), 0)]
        );
    }

    #[test]
    fn phase_uses_kebab_case_names() {
        assert_eq!(serde_json::to_string(&Phase::PrDraft).unwrap(), r#""pr-draft""#);
        assert_eq!(serde_json::from_str::<Phase>(r#""watching""#).unwrap(), Phase::Watching);
    }
}
