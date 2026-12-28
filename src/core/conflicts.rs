//! The tests of the open works of a repo against each other.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::role::Role;
use crate::core::works::{WorkId, WorkLine};
use crate::core::worktrees::WorktreeState;
use crate::platform::shasum12;

/// The last test of two works. The agents already know about a conflict in it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorkPair {
    pub works: [WorkId; 2],
    /// A hash of the tested commits.
    pub key: String,
    pub has_conflict: bool,
}

/// An open branch of a work with no open branch of the work directly above it.
#[derive(Clone, Debug, PartialEq)]
pub struct WorkTip {
    pub branch: String,
    pub head: String,
    /// The head of the nearest branch below that is ended or belongs to another work.
    pub base: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct OpenWork {
    pub id: WorkId,
    pub title: Option<String>,
    pub worktree: PathBuf,
    pub tips: Vec<WorkTip>,
}

impl OpenWork {
    pub fn conflict_line(&self, files: &[String]) -> WorkLine {
        WorkLine::WorkConflict {
            work: self.id.clone(),
            title: self.title.clone(),
            files: files.to_vec(),
        }
    }
}

#[derive(Debug)]
pub struct PairTest<'a> {
    pub works: [&'a OpenWork; 2],
    pub tips: Vec<[&'a WorkTip; 2]>,
}

impl PairTest<'_> {
    pub fn ids(&self) -> [WorkId; 2] {
        self.works.map(|work| work.id.clone())
    }

    pub fn key(&self) -> String {
        let commits = |tip: &WorkTip| format!("{} {}", tip.head, tip.base.as_deref().unwrap_or_default());
        let tests: Vec<String> = self.tips.iter().map(|tips| tips.map(commits).join(" ")).collect();
        shasum12(&tests.join("\n"))
    }
}

/// The open works of the user in `repo`, in the order of their ids. `heads` has the commit of each
/// local branch.
pub fn open_works(states: &[WorktreeState], repo: &Path, heads: &BTreeMap<String, String>) -> Vec<OpenWork> {
    let states: Vec<&WorktreeState> = states.iter().filter(|state| state.repo == repo).collect();
    let mut open = Vec::new();
    for state in states.iter().filter(|state| state.role == Some(Role::Mine)) {
        let others = states.iter().filter(|other| other.path != state.path);
        let checkouts: Vec<&String> = others.filter_map(|other| other.branch.as_ref()).collect();
        let works = state.works.iter().filter(|work| state.is_open_work(work));
        open.extend(works.filter_map(|work| {
            Some(OpenWork {
                id: work.work_id.clone()?,
                title: work.shown_title(),
                worktree: state.path.clone(),
                tips: state.tips(work, &checkouts, heads),
            })
        }));
    }
    open.sort_by(|first, second| first.id.cmp(&second.id));
    open
}

/// Two worktrees on one stack can both have a tip that neither has checked out. Such a tip is not
/// tested between them.
pub fn pair_tests(works: &[OpenWork]) -> Vec<PairTest<'_>> {
    let has = |work: &OpenWork, tip: &WorkTip| work.tips.iter().any(|own| own.branch == tip.branch);
    let mut tests = Vec::new();
    for (index, first) in works.iter().enumerate() {
        let others = works[index + 1..].iter();
        for second in others.filter(|second| second.worktree != first.worktree) {
            let own_tips = first.tips.iter().filter(|tip| !has(second, tip));
            let tips: Vec<[&WorkTip; 2]> = own_tips
                .flat_map(|own| {
                    let other_tips = second.tips.iter().filter(|tip| !has(first, tip));
                    other_tips.map(move |other| [own, other])
                })
                .collect();
            if !tips.is_empty() {
                tests.push(PairTest {
                    works: [first, second],
                    tips,
                });
            }
        }
    }
    tests
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::worktrees::{SpiceBranch, Work};

    /// `stack` has each branch with the branch below it.
    fn worktree(id: &str, branch: &str, stack: &[(&str, &str)]) -> WorktreeState {
        let spice: Vec<SpiceBranch> = stack
            .iter()
            .map(|(name, down)| SpiceBranch {
                name: name.to_string(),
                down: Some(down.to_string()),
                ups: Vec::new(),
                pr: None,
            })
            .collect();
        let path = PathBuf::from(format!("/{id}"));
        WorktreeState {
            role: Some(Role::Mine),
            works: vec![Work {
                work_id: WorkId::parse(id),
                branches: stack.iter().map(|(name, _)| name.to_string()).collect(),
                ..Work::default()
            }],
            ..WorktreeState::new(path, "/r".into(), Some(branch.to_string()), String::new(), &spice)
        }
    }

    /// The head of the branch `a` is `a-head`.
    fn works(states: &[WorktreeState]) -> Vec<OpenWork> {
        let names = states.iter().flat_map(|state| &state.stack);
        let heads = names.map(|name| (name.clone(), format!("{name}-head"))).collect();
        open_works(states, Path::new("/r"), &heads)
    }

    fn tips(work: &OpenWork) -> Vec<(&str, Option<&str>)> {
        work.tips
            .iter()
            .map(|tip| (tip.branch.as_str(), tip.base.as_deref()))
            .collect()
    }

    fn tests(works: &[OpenWork]) -> Vec<String> {
        let name = |[first, second]: &[&WorkTip; 2]| format!("{}-{}", first.branch, second.branch);
        let tests = pair_tests(works);
        tests.iter().flat_map(|test| test.tips.iter().map(name)).collect()
    }

    #[test]
    fn a_work_has_a_tip_for_each_side_of_a_fork_above_the_ended_branch() {
        let stack = [("a", "main"), ("b", "a"), ("c", "b"), ("d", "b")];
        let mut state = worktree("w1", "c", &stack);
        state.ended_branches = vec!["a".to_string()];

        let works = works(&[state]);

        assert_eq!(tips(&works[0]), [("c", Some("a-head")), ("d", Some("a-head"))]);
    }

    #[test]
    fn a_stack_in_two_worktrees_gives_each_work_its_own_branches() {
        let stack = [("a", "main"), ("b", "a"), ("c", "b")];

        let works = works(&[worktree("w1", "a", &stack), worktree("w2", "b", &stack)]);

        assert_eq!(tips(&works[0]), [("a", None), ("c", Some("b-head"))]);
        assert_eq!(tips(&works[1]), [("c", Some("a-head"))]);
        assert_eq!(tests(&works), Vec::<String>::new());
    }

    #[test]
    fn two_worktrees_on_one_branch_below_are_tested() {
        let stack = [("a", "main"), ("b", "a"), ("c", "a")];

        let works = works(&[worktree("w1", "b", &stack), worktree("w2", "c", &stack)]);

        assert_eq!(tests(&works), ["b-c"]);
    }
}
