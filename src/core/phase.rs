//! The phase of each work of a worktree, from facts on disk and from the forge.

use serde::{Deserialize, Serialize};

use crate::core::artifacts::{Dated, TaskCounter};
use crate::core::kind::PhaseList;
use crate::core::role::Role;
use crate::core::watches::Watch;
use crate::core::worktrees::{ReviewLink, Stage, Work, WorktreeState};

/// The PR phases, and the workflow phases that the config defines. The state files have the name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum Phase {
    Watching,
    Stopped,
    Done,
    Workflow(String),
}

impl From<String> for Phase {
    fn from(name: String) -> Phase {
        match name.as_str() {
            "watching" => Phase::Watching,
            "stopped" => Phase::Stopped,
            "done" => Phase::Done,
            _ => Phase::Workflow(name),
        }
    }
}

impl From<Phase> for String {
    fn from(phase: Phase) -> String {
        match phase {
            Phase::Watching => "watching".to_string(),
            Phase::Stopped => "stopped".to_string(),
            Phase::Done => "done".to_string(),
            Phase::Workflow(name) => name,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PhaseFacts {
    pub role: Option<Role>,
    pub list: PhaseList,
    pub newest: Option<String>,
    pub has_tasks: bool,
    /// The work is `theirs`, and the last phase of its list has no file.
    pub needs_feedback: bool,
    pub prs_open: bool,
    /// The work had PRs or has a merged branch, and none of its PRs and branches is open.
    pub all_ended: bool,
    /// The work has branches and no PR, and none of its branches is a local branch, a merged branch,
    /// or the branch of an ended PR.
    pub branches_deleted: bool,
    /// A local branch of the work has no ended PR and is not merged.
    pub branches_open: bool,
    pub watch_live: bool,
    /// The last watch of the worktree ended before all PRs ended.
    pub watch_stopped: bool,
}

/// `has_commits`: the work has an own commit after `commit_time`.
pub fn phase(facts: &PhaseFacts, has_commits: bool) -> Option<Phase> {
    if has_no_phase(facts) {
        return None;
    }
    pr_phase(facts).or_else(|| workflow_phase(facts, has_commits).map(Phase::Workflow))
}

/// The commits can change the phase: the daemon runs git for them.
pub fn needs_commits(facts: &PhaseFacts) -> bool {
    !has_no_phase(facts) && pr_phase(facts).is_none() && workflow_phase(facts, true) != workflow_phase(facts, false)
}

fn has_no_phase(facts: &PhaseFacts) -> bool {
    facts.role == Some(Role::Hub) || facts.branches_deleted
}

fn pr_phase(facts: &PhaseFacts) -> Option<Phase> {
    ended_phase(facts).or((facts.watch_live && !facts.needs_feedback).then_some(Phase::Watching))
}

fn ended_phase(facts: &PhaseFacts) -> Option<Phase> {
    if facts.all_ended {
        return Some(Phase::Done);
    }
    (facts.watch_stopped && !facts.watch_live && facts.prs_open).then_some(Phase::Stopped)
}

fn workflow_phase(facts: &PhaseFacts, has_commits: bool) -> Option<String> {
    let list = &facts.list;
    match &facts.newest {
        Some(newest) if list.is_before_commits(newest) && (has_commits || facts.has_tasks) => list.on_commit.clone(),
        Some(newest) => Some(newest.clone()),
        None => {
            let on_commit = list.on_commit.as_ref().filter(|_| has_commits);
            on_commit.or(list.phases.first()).cloned()
        }
    }
}

/// An older work gets a phase only from its PRs, their watch, and its merged branches: its artifacts
/// and commits are of the past. With no such phase, it keeps `stored`, but a `watching` with no live
/// watch stops, and a `done` with an open branch does not stay.
pub fn older_phase(facts: &PhaseFacts, stored: Option<Phase>) -> Option<Phase> {
    if facts.branches_deleted {
        return None;
    }
    ended_phase(facts).or_else(|| match stored {
        _ if facts.watch_live => Some(Phase::Watching),
        Some(Phase::Done) if !facts.branches_open => stored,
        Some(Phase::Watching | Phase::Done) => facts.prs_open.then_some(Phase::Stopped),
        Some(Phase::Stopped | Phase::Workflow(_)) | None => stored,
    })
}

pub(crate) fn is_ended(state: &WorktreeState, number: u64) -> bool {
    state.ended.contains(&number) || state.ended_watches.iter().any(|ended| ended.number == number)
}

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

/// The files of `work`, and the files of its branches that did not end. A file of a branch in no
/// work is of the work of its record.
pub(crate) fn work_artifacts<'a>(state: &WorktreeState, work: &Work, dated: &'a [Dated]) -> Vec<&'a Dated> {
    dated
        .iter()
        .filter(|artifact| match &artifact.branch {
            None => artifact.work == work.id,
            Some(branch) => {
                let owner = state.work_of(branch).map_or(artifact.work, |owner| owner.id);
                owner == work.id && !state.ended_branches.contains(branch) && !state.is_merged(branch)
            }
        })
        .collect()
}

/// Of two files with the same time, the later record is the newer one.
fn newest_file<'a>(
    state: &WorktreeState,
    work: &Work,
    dated: &'a [Dated],
    is_match: impl Fn(&Dated) -> bool,
) -> Option<&'a Dated> {
    work_artifacts(state, work, dated)
        .into_iter()
        .filter(|file| file.folder.is_phase && is_match(file))
        .max_by_key(|file| file.modified)
}

/// The phase of a work whose branches all ended while it still has an open child work. The files of
/// its ended branches count.
pub fn phase_before_end(state: &WorktreeState, work: &Work, dated: &[Dated]) -> Option<Phase> {
    if let Some(Phase::Workflow(_)) = &work.phase {
        return work.phase.clone();
    }
    let owner = |file: &Dated| {
        let owner = file.branch.as_ref().and_then(|branch| state.work_of(branch));
        owner.map_or(file.work, |owner| owner.id)
    };
    let files = dated
        .iter()
        .filter(|file| file.folder.is_phase && owner(file) == work.id);
    let newest = files.max_by_key(|file| file.modified)?;
    Some(Phase::Workflow(newest.folder.name.clone()))
}

pub fn counted_file<'a>(state: &WorktreeState, work: &Work, dated: &'a [Dated]) -> Option<(&'a str, &'a TaskCounter)> {
    let file = newest_file(state, work, dated, |file| file.folder.counter.is_some())?;
    Some((&file.target, file.folder.counter.as_ref()?))
}

/// With no file, any own commit counts.
pub fn commit_time(state: &WorktreeState, work: &Work, dated: &[Dated]) -> i64 {
    newest_file(state, work, dated, |_| true).map_or(0, |file| file.modified)
}

/// The facts of `work`. `watches` and `reviews` are of all worktrees, with paths from
/// `canonicalize`. `watches` has only the watches of live sessions. A watch is of the work of its
/// PRs. A watch with no PR list has all PRs of the worktree: it is of each work with an open PR. If
/// no work has one of its PRs, a watch is of the active work, and so is a review. `has_tasks`: the
/// file of `counted_file` has a task.
pub fn phase_facts(
    state: &WorktreeState,
    work: &Work,
    dated: &[Dated],
    watches: &[Watch],
    reviews: &[ReviewLink],
    list: PhaseList,
    has_tasks: bool,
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
    let has_merged = work.branches.iter().any(|branch| state.is_merged(branch));
    let branches_open = state.has_open_branch(work);
    let newest = newest_file(state, work, dated, |_| true);
    let needs_feedback = state.role == Some(Role::Theirs)
        && list
            .phases
            .last()
            .is_some_and(|last| newest_file(state, work, dated, |file| file.folder.name == *last).is_none());
    PhaseFacts {
        role: state.role,
        list,
        has_tasks: has_tasks && newest.is_some_and(|file| file.folder.counter.is_some()),
        newest: newest.map(|file| file.folder.name.clone()),
        needs_feedback,
        prs_open,
        all_ended: (had_prs || has_merged) && !prs_open && !branches_open,
        branches_deleted: !had_prs
            && !has_merged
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
    use crate::config::Config;
    use crate::core::watches::HubMode;
    use crate::core::worktrees::{EndedWatch, spice_branches, stack_branches, stack_ended, stack_trees};

    fn workflow(name: &str) -> Option<Phase> {
        Some(Phase::Workflow(name.to_string()))
    }

    fn list(role: Role, kind: &str) -> PhaseList {
        Config::with_workflow().phase_list(Some(role), Some(kind))
    }

    fn mine(kind: &str, newest: Option<&str>) -> PhaseFacts {
        PhaseFacts {
            role: Some(Role::Mine),
            list: list(Role::Mine, kind),
            newest: newest.map(str::to_string),
            ..PhaseFacts::default()
        }
    }

    #[test]
    fn the_state_of_the_prs_comes_before_the_files() {
        let open = |newest: Option<&str>| PhaseFacts {
            prs_open: true,
            ..mine("change", newest)
        };
        let theirs = |newest: Option<&str>| PhaseFacts {
            role: Some(Role::Theirs),
            list: list(Role::Theirs, ""),
            needs_feedback: newest != Some("review"),
            watch_live: true,
            ..open(newest)
        };
        let cases = [
            (
                "all PRs ended",
                PhaseFacts {
                    all_ended: true,
                    watch_stopped: true,
                    ..mine("change", Some("pr-draft"))
                },
                Some(Phase::Done),
            ),
            (
                "the watch ended, PRs open",
                PhaseFacts {
                    watch_stopped: true,
                    ..open(Some("pr-draft"))
                },
                Some(Phase::Stopped),
            ),
            (
                "the watch ended, no PR open",
                PhaseFacts {
                    watch_stopped: true,
                    ..mine("change", Some("spec"))
                },
                workflow("spec"),
            ),
            (
                "an ended watch of an earlier task, and a live watch",
                PhaseFacts {
                    watch_stopped: true,
                    watch_live: true,
                    ..open(None)
                },
                Some(Phase::Watching),
            ),
            ("theirs, a live watch, no review", theirs(None), workflow("review")),
            (
                "theirs, a live watch, a file of a phase that is not in the list",
                theirs(Some("spec")),
                workflow("spec"),
            ),
            (
                "theirs, a live watch, a review",
                theirs(Some("review")),
                Some(Phase::Watching),
            ),
            (
                "the watch runs",
                PhaseFacts {
                    watch_live: true,
                    ..open(Some("pr-draft"))
                },
                Some(Phase::Watching),
            ),
            (
                "bump PR open, no watch, kind change, no file",
                PhaseFacts {
                    role: Some(Role::Bot),
                    ..open(None)
                },
                workflow("design"),
            ),
            (
                "a hub",
                PhaseFacts {
                    role: Some(Role::Hub),
                    watch_live: true,
                    ..mine("change", Some("spec"))
                },
                None,
            ),
            (
                "all branches deleted",
                PhaseFacts {
                    branches_deleted: true,
                    ..mine("change", Some("review"))
                },
                None,
            ),
        ];

        for (name, facts, expected) in cases {
            assert_eq!(phase(&facts, false), expected, "{name}");
        }
    }

    #[test]
    fn a_workflow_phase_comes_from_the_newest_file_the_commits_and_the_tasks() {
        // The kind, the newest file, own commits, tasks in the newest file, and the phase.
        let cases = [
            ("change", None, false, false, Some("design")),
            ("problem", None, false, false, Some("diagnose")),
            ("question", None, false, false, Some("probe")),
            ("change", None, true, false, Some("implement")),
            ("question", None, true, false, Some("implement")),
            ("change", Some("spec"), false, false, Some("spec")),
            ("change", Some("spec"), true, false, Some("implement")),
            ("change", Some("plan"), false, false, Some("plan")),
            ("change", Some("plan"), false, true, Some("implement")),
            ("change", Some("review"), true, false, Some("review")),
            ("change", Some("pr-draft"), true, false, Some("pr-draft")),
            ("question", Some("report"), true, false, Some("report")),
            // A phase that is not in the list of the kind.
            ("change", Some("report"), true, false, Some("report")),
            ("question", Some("spec"), true, false, Some("spec")),
            ("question", Some("plan"), false, true, Some("plan")),
            // No kind, or a kind that is not in the config.
            ("removed", None, true, false, None),
            ("removed", Some("spec"), true, false, Some("spec")),
            ("removed", Some("plan"), false, true, Some("plan")),
        ];

        for (kind, newest, has_commits, has_tasks, expected) in cases {
            let facts = PhaseFacts {
                has_tasks,
                ..mine(kind, newest)
            };
            assert_eq!(
                phase(&facts, has_commits),
                expected.and_then(workflow),
                "{kind}, {newest:?}, commits {has_commits}, tasks {has_tasks}"
            );
        }
    }

    #[test]
    fn the_daemon_reads_the_commits_only_if_they_can_change_the_phase() {
        let needs = |facts: PhaseFacts| needs_commits(&facts);

        assert!(needs(mine("change", None)));
        assert!(needs(mine("change", Some("plan"))));
        assert!(!needs(mine("change", Some("review"))));
        assert!(!needs(mine("removed", None)));
        assert!(!needs(PhaseFacts {
            watch_live: true,
            ..mine("change", None)
        }));
        assert!(!needs(PhaseFacts {
            branches_deleted: true,
            ..mine("change", None)
        }));
    }

    fn work(id: u64, branches: &[&str], kind: Option<&str>) -> Work {
        Work {
            id,
            branches: branches.iter().map(|name| name.to_string()).collect(),
            kind: kind.map(str::to_string),
            ..Work::default()
        }
    }

    fn facts_of(
        state: &WorktreeState,
        work: &Work,
        dated: &[Dated],
        watches: &[Watch],
        reviews: &[ReviewLink],
    ) -> PhaseFacts {
        let list = Config::with_workflow().phase_list(state.role, work.kind.as_deref());
        phase_facts(state, work, dated, watches, reviews, list, false)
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
            works: vec![work(1, &["b"], Some("change"))],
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

    fn work_facts(
        state: &WorktreeState,
        id: u64,
        watches: &[Watch],
        reviews: &[ReviewLink],
    ) -> (bool, bool, bool, bool) {
        let work = state.works.iter().find(|work| work.id == id).unwrap();
        let facts = facts_of(state, work, &[], watches, reviews);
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

    fn dated(path: &str, work: u64, branch: Option<&str>, modified: i64) -> Dated {
        let folders = Config::with_workflow().artifact_folders();
        let target = format!("{}/.ai/app/{path}", crate::paths::home().display());
        Dated {
            folder: folders.find(&target).unwrap().clone(),
            target,
            work,
            branch: branch.map(str::to_string),
            modified,
        }
    }

    #[test]
    fn commits_and_tasks_come_from_the_newest_file_of_the_work() {
        let state = state(&[], &[], None);
        let work = &state.works[0];
        let recorded = [
            dated("plans/1.md", 1, None, 5),
            dated("specs/s.md", 1, None, 3),
            dated("plans/2.md", 1, None, 7),
            dated("handoffs/h.md", 1, None, 9),
            dated("plans/other.md", 2, None, 10),
        ];

        let counted = counted_file(&state, work, &recorded).map(|(path, _)| path);
        let after_respec = [dated("plans/1.md", 1, None, 5), dated("specs/s.md", 1, None, 8)];
        let has_tasks =
            |files: &[Dated]| phase_facts(&state, work, files, &[], &[], PhaseList::default(), true).has_tasks;

        assert_eq!(counted, Some(recorded[2].target.as_str()));
        assert_eq!(commit_time(&state, work, &recorded), 7);
        assert_eq!(commit_time(&state, work, &[]), 0, "no file");
        assert!(has_tasks(&recorded));
        assert!(!has_tasks(&after_respec), "the newest file has no counter");
    }

    #[test]
    fn theirs_work_needs_feedback_until_the_last_phase_has_a_file() {
        let theirs = WorktreeState {
            role: Some(Role::Theirs),
            ..state(&[], &[], None)
        };
        let review = [dated("reviews/r.md", 1, None, 4)];
        let needs = |list: PhaseList, files: &[Dated]| {
            phase_facts(&theirs, &theirs.works[0], files, &[], &[], list, false).needs_feedback
        };

        assert!(needs(list(Role::Theirs, ""), &[]));
        assert!(!needs(list(Role::Theirs, ""), &review));
        assert!(!needs(PhaseList::default(), &[]), "no phases for theirs in the config");
    }

    #[test]
    fn phase_facts_skip_the_files_of_other_works_and_ended_branches() {
        let stacked = WorktreeState {
            stack: vec!["a".to_string(), "b".to_string(), "c".to_string()],
            ended_branches: vec!["a".to_string()],
            merged_branches: vec!["m".to_string()],
            works: vec![work(1, &["a", "b", "m"], None), work(2, &["c"], None)],
            ..state(&[], &[], None)
        };
        let recorded = [
            dated("specs/s.md", 1, None, 1),
            dated("prs/a.md", 1, Some("a"), 5),
            dated("prs/m.md", 1, Some("m"), 6),
            dated("prs/c.md", 1, Some("c"), 8),
            dated("plans/p.md", 2, None, 7),
            dated("reviews/r.md", 1, None, 4),
        ];

        let newest = |index: usize| facts_of(&stacked, &stacked.works[index], &recorded, &[], &[]).newest;

        assert_eq!(newest(0).as_deref(), Some("review"));
        assert_eq!(newest(1).as_deref(), Some("pr-draft"));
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
            older_phase(&facts_of(&state, &state.works[0], &[], &[], &[]), workflow("plan")),
            Some(Phase::Done)
        );
    }

    #[test]
    fn the_phase_before_the_end_is_the_stored_one_else_that_of_the_newest_file() {
        let mut state = two_works(&["a", "b"]);
        let recorded = [
            dated("plans/p.md", 1, None, 7),
            dated("reviews/r.md", 1, Some("a"), 8),
            dated("prs/c.md", 1, Some("c"), 9),
        ];
        let mut before_end = |stored: Option<Phase>, files: &[Dated]| {
            state.works[0].phase = stored;
            phase_before_end(&state, &state.works[0], files)
        };

        assert_eq!(before_end(workflow("implement"), &recorded), workflow("implement"));
        assert_eq!(before_end(Some(Phase::Watching), &recorded), workflow("review"));
        assert_eq!(before_end(Some(Phase::Done), &recorded), workflow("review"));
        assert_eq!(before_end(Some(Phase::Done), &[]), None);
    }

    #[test]
    fn an_older_work_gets_watching_from_its_prs_else_its_stored_phase() {
        let state = two_works(&[]);
        let facts = |watches: &[Watch]| facts_of(&state, &state.works[0], &[], watches, &[]);
        let recorded = [dated("plans/p.md", 1, None, 7)];

        assert_eq!(
            older_phase(&facts(&[watch(Role::Mine, "/r/a", &[11], &[])]), workflow("plan")),
            Some(Phase::Watching)
        );
        assert_eq!(older_phase(&facts(&[]), workflow("implement")), workflow("implement"));
        assert_eq!(older_phase(&facts(&[]), Some(Phase::Watching)), Some(Phase::Stopped));
        assert_eq!(
            older_phase(&facts_of(&state, &state.works[0], &recorded, &[], &[]), None),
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
            older_phase(&facts_of(&state, &state.works[0], &[], &[], &[]), workflow("plan")),
            workflow("plan")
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
    const FORK: &str = r#"{"name":"5","down":{"name":"4"},"change":{"id":"!5","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/5"}}
{"name":"4","down":{"name":"3"},"change":{"id":"!4","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/4"}}
{"name":"3a","down":{"name":"3"},"change":{"id":"!6","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/6"}}
{"name":"3","down":{"name":"2"},"change":{"id":"!3","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/3"}}
{"name":"2","down":{"name":"1"},"change":{"id":"!2","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/2"}}
{"name":"1","down":{"name":"main"},"change":{"id":"!1","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/1"}}
{"name":"main"}
"#;
    /// The fork after the merge of 1-3 and a sync.
    const FORK_AFTER_LOWER_MERGE: &str = r#"{"name":"5","down":{"name":"4"},"change":{"id":"!5","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/5"}}
{"name":"4","down":{"name":"main"},"change":{"id":"!4","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/4"}}
{"name":"3a","down":{"name":"main"},"change":{"id":"!6","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/6"}}
{"name":"main"}
"#;
    const FORK_AFTER_SYNC: &str = r#"{"name":"3a","down":{"name":"main"},"change":{"id":"!6","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/6"}}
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
        let stack = stack_trees(&spice_branches(log), names);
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

    fn phases(state: &WorktreeState, watches: &[Watch]) -> (Vec<Option<Phase>>, Option<Phase>) {
        let mut state = state.clone();
        let phases: Vec<Option<Phase>> = state
            .works
            .iter()
            .enumerate()
            .map(|(index, work)| {
                let facts = facts_of(&state, work, &[], watches, &[]);
                match index + 1 == state.works.len() {
                    true => phase(&facts, false),
                    false => older_phase(&facts, work.phase.clone()),
                }
            })
            .collect();
        for (work, phase) in state.works.iter_mut().zip(&phases) {
            work.phase = phase.clone();
        }
        let shown = state.shown_work().and_then(|work| work.phase.clone());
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
            works: vec![work(1, branches, Some("change"))],
            ..state(&[], &[], None)
        };
        let review = [dated("reviews/r.md", 1, None, 4)];
        let cases = [
            ("branch a deleted", one_work(&["a"], &["a"]), None),
            ("branch a exists", one_work(&["a"], &[]), workflow("review")),
            (
                "branch a deleted, branch b exists",
                one_work(&["a", "b"], &["a"]),
                workflow("review"),
            ),
            ("no branch", one_work(&[], &[]), workflow("review")),
        ];

        for (name, state, expected) in cases {
            let facts = facts_of(&state, &state.works[0], &review, &[], &[]);
            assert_eq!(phase(&facts, false), expected, "{name}");
        }
    }

    #[test]
    fn a_work_with_merged_branches_is_done_after_all_its_branches_ended() {
        let review = [dated("reviews/r.md", 1, None, 4)];
        // The branches of the work, the merged ones, the deleted ones, the open PR, the ended PR,
        // and the phase.
        type Case<'a> = (
            &'a [&'a str],
            &'a [&'a str],
            &'a [&'a str],
            Option<&'a str>,
            Option<&'a str>,
            &'a str,
        );
        let cases: [Case; 9] = [
            (&["a"], &["a"], &[], None, None, "done"),
            (&["a"], &["a"], &["a"], None, None, "done"),
            (&["a", "b"], &["a", "b"], &[], None, None, "done"),
            (&["a", "b"], &["a"], &[], None, None, "review"),
            (&["a", "b"], &["a"], &["b"], None, None, "done"),
            (&["a", "b"], &["a"], &[], None, Some("b"), "done"),
            (&["a"], &["a"], &[], Some("a"), None, "review"),
            (&["a", "b"], &["a"], &[], Some("b"), None, "review"),
            (&["a"], &["a"], &[], None, Some("a"), "done"),
        ];

        for (branches, merged, deleted, open_pr, ended_pr, expected) in cases {
            let strings = |names: &[&str]| names.iter().map(|name| name.to_string()).collect::<Vec<_>>();
            let mut state = WorktreeState {
                merged_branches: strings(merged),
                deleted_branches: strings(deleted),
                branch_prs: open_pr.map(|branch| (branch.to_string(), 12)).into_iter().collect(),
                works: vec![work(1, branches, Some("change"))],
                ..state(&[], &[], None)
            };
            end_prs(
                &mut state,
                &ended_pr.map(|branch| (branch, 13)).into_iter().collect::<Vec<_>>(),
            );
            let facts = facts_of(&state, &state.works[0], &review, &[], &[]);
            let name = format!("{branches:?}, merged {merged:?}, deleted {deleted:?}, PRs {open_pr:?} {ended_pr:?}");
            let expected = Phase::from(expected.to_string());
            let is_done = expected == Phase::Done;

            assert_eq!(phase(&facts, false), Some(expected), "{name}");
            assert_eq!(
                older_phase(&facts, workflow("plan")),
                if is_done { Some(Phase::Done) } else { workflow("plan") },
                "older work: {name}"
            );
        }
    }

    #[test]
    fn a_done_older_work_with_a_new_commit_on_its_merged_branch_does_not_stay_done() {
        let state = WorktreeState {
            works: vec![work(1, &["e"], None), work(2, &["c", "d"], None)],
            ..two_works(&[])
        };

        let facts = facts_of(&state, &state.works[0], &[], &[], &[]);

        assert_eq!(older_phase(&facts, Some(Phase::Done)), None);
    }

    #[test]
    fn an_older_work_with_no_pr_and_no_local_branch_loses_its_phase() {
        let older = |works: Vec<Work>, ended: &[&str], deleted: &[&str]| {
            let state = WorktreeState {
                deleted_branches: deleted.iter().map(|name| name.to_string()).collect(),
                works,
                ..two_works(ended)
            };
            older_phase(&facts_of(&state, &state.works[0], &[], &[], &[]), workflow("review"))
        };
        let no_pr = || vec![work(1, &["e"], None), work(2, &["c", "d"], None)];
        let with_prs = || vec![work(1, &["a", "b"], None), work(2, &["c", "d"], None)];

        assert_eq!(older(no_pr(), &[], &["e"]), None);
        assert_eq!(older(no_pr(), &[], &[]), workflow("review"));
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

        let facts = facts_of(&state, &state.works[0], &[], &[], &[]);

        assert_eq!(older_phase(&facts, Some(Phase::Done)), Some(Phase::Done));
    }

    #[test]
    fn a_phase_is_its_name_in_the_state_files() {
        for name in ["watching", "stopped", "done", "pr-draft"] {
            let text = format!("\"{name}\"");
            let phase: Phase = serde_json::from_str(&text).unwrap();

            assert_eq!(matches!(phase, Phase::Workflow(_)), name == "pr-draft");
            assert_eq!(serde_json::to_string(&phase).unwrap(), text);
        }
    }
}
