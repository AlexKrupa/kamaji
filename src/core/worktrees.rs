//! The managed repos and the state of their worktrees, with no input or output.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::kind::WorkKind;
use crate::core::phase::Phase;
use crate::core::role::Role;
use crate::core::watches::Watch;
use crate::forge::state::{OwnPr, WorktreeStatus};
use crate::key::review_key;
use crate::view::StoredArtifact;

/// The main worktree of each repo that a client used, with no symlinks in the path.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Repos {
    pub repos: Vec<PathBuf>,
}

/// `key` is the git state at the last read of git-spice. `stack` has the branches above the trunk.
/// `ended` has the merged or closed PRs, and `ended_branches` has their source branches.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WorktreeState {
    pub path: PathBuf,
    pub repo: PathBuf,
    pub branch: Option<String>,
    pub key: String,
    pub stack: Vec<String>,
    pub prs: Vec<u64>,
    /// The PR of each branch of `stack` that has one.
    #[serde(default)]
    pub branch_prs: BTreeMap<String, u64>,
    #[serde(default)]
    pub conflict: Vec<String>,
    #[serde(default)]
    pub ended: Vec<u64>,
    #[serde(default)]
    pub ended_branches: Vec<String>,
    #[serde(default)]
    pub lookup_branch: Option<String>,
    /// From `watchd role` or the first agent.
    #[serde(default)]
    pub role: Option<Role>,
    /// From `watchd role`. An assignment changes `role` but not this role: a new watch after a
    /// switch to `mine` gets the role to go back to.
    #[serde(default)]
    pub first_role: Option<Role>,
    /// From `watchd kind`.
    #[serde(default)]
    pub work_kind: Option<WorkKind>,
    /// The end of the last agent.
    #[serde(default)]
    pub stage: Option<Stage>,
    /// From the facts of the last local round.
    #[serde(default)]
    pub phase: Option<Phase>,
    /// The done and total tasks of the plan, from the `progress.sh` of the workflow adapter.
    #[serde(default)]
    pub progress: Option<(u32, u32)>,
    /// The status values of the last check of each author or review key, for the sidebar with no
    /// live agent.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub status: BTreeMap<String, Vec<WorktreeStatus>>,
    /// The files and URLs of the work that clients recorded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<StoredArtifact>,
    /// The ended PRs of the work, in end order. They stay until the worktree has other work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended_watches: Vec<EndedWatch>,
}

/// A merged or closed PR. The view takes the branch, title, and URL from here: the forge drops
/// the state of an ended PR, and `git-spice repo sync` deletes its branch.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct EndedWatch {
    pub branch: String,
    pub number: u64,
    pub title: Option<String>,
    pub url: String,
    /// `merged` or `closed`.
    pub state: String,
    /// The branches of the work when the PR ended.
    #[serde(default)]
    pub stack: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    Done,
    Stopped,
}

/// `repo` is the folder of the check: the main worktree for the hub and the own PRs, else the
/// worktree.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub key: String,
    pub slug: String,
    pub role: Role,
    pub repo: PathBuf,
    pub prs: Vec<u64>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ReviewLink {
    pub worktree: PathBuf,
    pub number: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Reviews {
    pub reviews: Vec<ReviewLink>,
}

pub fn lookup_branch<'a>(state: &'a WorktreeState, trunk: Option<&str>, reviews: &[ReviewLink]) -> Option<&'a str> {
    let branch = state.branch.as_deref()?;
    let linked = reviews.iter().any(|link| link.worktree == state.path);
    let done = state.lookup_branch.as_deref() == Some(branch);
    match state.prs.is_empty() && !linked && !done && trunk != Some(branch) {
        true => Some(branch),
        false => None,
    }
}

/// A PR of an author or own target is in no other target.
pub fn targets(
    repo: &Path,
    slug: &str,
    worktrees: &[WorktreeState],
    own_prs: &[OwnPr],
    reviews: &[ReviewLink],
    watches: &[Watch],
    key_of: &dyn Fn(&Path) -> String,
) -> Vec<Target> {
    let target = |key: String, role: Role, folder: &Path, prs: Vec<u64>| Target {
        key,
        slug: slug.to_string(),
        role,
        repo: folder.to_path_buf(),
        prs,
    };
    let hub = watches.iter().any(|watch| watch.role == Role::Hub);
    let mut list = match hub {
        true => vec![target(slug.to_string(), Role::Hub, repo, Vec::new())],
        false => Vec::new(),
    };
    let mut taken: Vec<u64> = Vec::new();
    // A watch keeps its review key when an assignment changes its role.
    let watch_reviews = watches.iter().filter_map(|watch| {
        let number = *watch.prs.first()?;
        (watch.key == review_key(&key_of(&watch.repo), number)).then(|| (watch.repo.clone(), number))
    });
    let links = reviews.iter().map(|link| (link.worktree.clone(), link.number));
    // Two worktrees can review the same PR: the PR cache gives it one fetch in a forge round.
    for (worktree, number) in links.chain(watch_reviews) {
        let key = review_key(&key_of(&worktree), number);
        if list.iter().any(|known| known.key == key) {
            continue;
        }
        // The watch of the key gives the wake set. A link with no watch has no agent to wake.
        let role = watches
            .iter()
            .find(|watch| watch.key == key)
            .map_or(Role::Theirs, |watch| watch.role);
        taken.push(number);
        list.push(target(key, role, &worktree, vec![number]));
    }
    let open = |prs: &[u64], ended: &[u64]| -> Vec<u64> {
        prs.iter().copied().filter(|number| !ended.contains(number)).collect()
    };
    let mut authors: Vec<(String, PathBuf, Vec<u64>)> = worktrees
        .iter()
        .map(|state| (key_of(&state.path), state.path.clone(), open(&state.prs, &state.ended)))
        .collect();
    for watch in watches.iter().filter(|watch| watch.role == Role::Mine) {
        let prs = open(&watch.prs, &watch.ended_prs);
        match authors.iter_mut().find(|(key, ..)| *key == watch.key) {
            Some((.., known)) => known.extend(prs),
            None => authors.push((watch.key.clone(), watch.repo.clone(), prs)),
        }
    }
    for (key, folder, prs) in authors {
        let mut left: Vec<u64> = Vec::new();
        for number in prs {
            if !taken.contains(&number) {
                taken.push(number);
                left.push(number);
            }
        }
        if !left.is_empty() {
            list.push(target(key, Role::Mine, &folder, left));
        }
    }
    let own: Vec<u64> = own_prs
        .iter()
        .map(|pr| pr.number)
        .filter(|number| !taken.contains(number))
        .collect();
    if hub && !own.is_empty() {
        list.push(target(format!("{slug}-own"), Role::Mine, repo, own));
    }
    list
}

impl WorktreeState {
    pub fn new(
        path: PathBuf,
        repo: PathBuf,
        branch: Option<String>,
        key: String,
        branches: &[SpiceBranch],
    ) -> WorktreeState {
        let stack = branches.iter().filter(|branch| branch.down.is_some());
        WorktreeState {
            path,
            repo,
            branch,
            key,
            stack: stack.clone().map(|branch| branch.name.clone()).collect(),
            prs: stack.clone().filter_map(|branch| branch.pr).collect(),
            branch_prs: stack
                .filter_map(|branch| Some((branch.name.clone(), branch.pr?)))
                .collect(),
            conflict: Vec::new(),
            ended: Vec::new(),
            ended_branches: Vec::new(),
            lookup_branch: None,
            role: None,
            first_role: None,
            work_kind: None,
            stage: None,
            phase: None,
            progress: None,
            status: BTreeMap::new(),
            artifacts: Vec::new(),
            ended_watches: Vec::new(),
        }
    }

    /// The local state of `key` is read. A state from before `branch_prs` has PRs and no
    /// `branch_prs`, and it is read again.
    pub fn is_read_with(&self, key: &str) -> bool {
        self.key == key && (self.prs.is_empty() || !self.branch_prs.is_empty())
    }

    /// The stack, or the checked-out branch with no stack.
    pub fn work_branches(&self) -> &[String] {
        match self.stack.is_empty() {
            true => self.branch.as_slice(),
            false => &self.stack,
        }
    }

    /// The other fields have other writers. `read.ended_branches` has the ended branches of the
    /// conflict test.
    pub fn set_local(&mut self, read: WorktreeState) {
        self.repo = read.repo;
        self.branch = read.branch;
        // A PR that ended during the git calls makes the next local round test again.
        self.key = match self.ended_branches == read.ended_branches {
            true => read.key,
            false => String::new(),
        };
        self.stack = read.stack;
        self.prs = read.prs;
        self.branch_prs = read.branch_prs;
        self.conflict = read.conflict;
        if self.has_other_work() {
            self.ended_watches.clear();
        }
    }

    /// No branch was in the work of an ended PR. A detached HEAD has no branch: a rebase or
    /// `git-spice repo sync` runs, and the work is the same.
    fn has_other_work(&self) -> bool {
        let branches = self.work_branches();
        !branches.is_empty()
            && !self
                .ended_watches
                .iter()
                .any(|ended| branches.iter().any(|branch| ended.stack.contains(branch)))
    }
}

/// With no live watch, a new task starts, and the end stage of an earlier watch does not apply to it.
pub fn set_role(state: &mut WorktreeState, role: Role, live_watch: bool) {
    state.role = Some(role);
    if !live_watch {
        state.stage = None;
    }
}

/// A branch with no PR keeps the stack open: a watch does not see it.
pub fn stack_ended(state: &WorktreeState) -> bool {
    state.stack.iter().all(|branch| state.ended_branches.contains(branch))
}

/// `down` is the branch below, none for the trunk.
#[derive(Clone, Debug, PartialEq)]
pub struct SpiceBranch {
    pub name: String,
    pub current: bool,
    pub down: Option<String>,
    pub ups: Vec<String>,
    pub pr: Option<u64>,
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

#[derive(Deserialize)]
struct Change {
    id: String,
}

#[derive(Deserialize)]
struct SpiceLine {
    name: String,
    #[serde(default)]
    current: bool,
    down: Option<Named>,
    #[serde(default)]
    ups: Vec<Named>,
    change: Option<Change>,
}

pub fn parse_spice_log(text: &str) -> Vec<SpiceBranch> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<SpiceLine>(line).ok())
        .map(|line| SpiceBranch {
            name: line.name,
            current: line.current,
            down: line.down.map(|down| down.name),
            ups: line.ups.into_iter().map(|up| up.name).collect(),
            pr: line.change.and_then(|change| change.id.strip_prefix('!')?.parse().ok()),
        })
        .collect()
}

/// git-spice lists all branches on the trunk, also the other authors. The stack of the current
/// branch is the branches below it down to the trunk, and all branches above it. On the trunk, it is
/// empty.
pub fn current_stack(branches: &[SpiceBranch]) -> Vec<SpiceBranch> {
    let named = |name: &str| branches.iter().find(|branch| branch.name == name);
    let Some(current) = branches.iter().find(|branch| branch.current && branch.down.is_some()) else {
        return Vec::new();
    };
    let mut names = vec![current.name.clone()];
    let mut below = current.down.as_deref().and_then(named);
    while let Some(branch) = below.filter(|branch| branch.down.is_some()) {
        names.push(branch.name.clone());
        below = branch.down.as_deref().and_then(named);
    }
    let mut above = current.ups.clone();
    while let Some(name) = above.pop() {
        if let Some(branch) = named(&name) {
            above.extend(branch.ups.iter().cloned());
        }
        names.push(name);
    }
    branches
        .iter()
        .filter(|branch| names.contains(&branch.name))
        .cloned()
        .collect()
}

pub fn top_branches(branches: &[SpiceBranch]) -> Vec<String> {
    branches
        .iter()
        .filter(|branch| branch.down.is_some() && branch.ups.is_empty())
        .map(|branch| branch.name.clone())
        .collect()
}

/// One conflict test: the commits of `tip` that are not in `base`, against the trunk.
#[derive(Clone, Debug, PartialEq)]
pub struct ConflictTest {
    pub base: Option<String>,
    pub tip: String,
}

/// The top branch has the commits of all branches below it. The commits of an ended branch are
/// in the trunk, or are not for it: they leave the test.
pub fn conflict_tests(
    branch: Option<&str>,
    trunk: &str,
    branches: &[SpiceBranch],
    ended: &[String],
) -> Vec<ConflictTest> {
    let is_ended = |name: &str| ended.iter().any(|known| known == name);
    let stack: Vec<&SpiceBranch> = branches.iter().filter(|branch| branch.down.is_some()).collect();
    if stack.is_empty() {
        return branch
            .filter(|name| *name != trunk && !is_ended(name))
            .map(|tip| ConflictTest {
                base: None,
                tip: tip.to_string(),
            })
            .into_iter()
            .collect();
    }
    let named = |name: &str| stack.iter().find(|branch| branch.name == name);
    let mut tests = Vec::new();
    for top in top_branches(branches) {
        let below = std::iter::successors(named(&top), |branch| branch.down.as_deref().and_then(named));
        let mut down = below
            .map(|branch| branch.name.as_str())
            .skip_while(|name| is_ended(name));
        let Some(tip) = down.next() else {
            continue;
        };
        let test = ConflictTest {
            base: down.find(|name| is_ended(name)).map(str::to_string),
            tip: tip.to_string(),
        };
        if !tests.contains(&test) {
            tests.push(test);
        }
    }
    tests
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::watches::{HubMode, Watch};
    use crate::forge::state::OwnPr;

    fn worktree(path: &str, prs: &[u64], ended: &[u64]) -> WorktreeState {
        WorktreeState {
            prs: prs.to_vec(),
            ended: ended.to_vec(),
            ..WorktreeState::new(path.into(), "/r".into(), Some("b".into()), "k".into(), &[])
        }
    }

    #[test]
    fn ended_watches_stay_until_the_worktree_has_other_work() {
        let read = |branch: Option<&str>, stack: &[&str]| WorktreeState {
            branch: branch.map(str::to_string),
            stack: stack.iter().map(|name| name.to_string()).collect(),
            ..worktree("/w", &[], &[])
        };
        let kept_after = |ended_stack: &[&str], reads: &[(Option<&str>, &[&str])]| {
            let mut state = WorktreeState {
                ended_branches: vec!["a".into()],
                ended_watches: vec![EndedWatch {
                    branch: "a".into(),
                    number: 1,
                    title: None,
                    url: "u".into(),
                    state: "merged".into(),
                    stack: ended_stack.iter().map(|name| name.to_string()).collect(),
                }],
                ..worktree("/w", &[], &[1])
            };
            for (branch, stack) in reads {
                state.set_local(read(*branch, stack));
            }
            !state.ended_watches.is_empty()
        };

        assert!(kept_after(&["a"], &[(Some("a"), &["a"])]), "the last PR ended");
        assert!(kept_after(&["a"], &[(None, &[])]), "a sync deleted the branch");
        assert!(
            kept_after(&["a", "b"], &[(Some("b"), &["b"])]),
            "a branch above is open"
        );
        assert!(
            kept_after(&["a", "b"], &[(None, &[]), (Some("b"), &["b"])]),
            "a rebase detached HEAD"
        );
        assert!(!kept_after(&["a"], &[(Some("c"), &["c"])]), "a new stack");
        assert!(
            !kept_after(&["a"], &[(None, &[]), (Some("c"), &["c"])]),
            "a new stack after a sync"
        );
        assert!(
            !kept_after(&["a"], &[(Some("c"), &[])]),
            "a new branch with no git-spice stack"
        );
    }

    fn own(numbers: &[u64]) -> Vec<OwnPr> {
        numbers.iter().map(|number| OwnPr { number: *number }).collect()
    }

    fn key_of(path: &Path) -> String {
        format!("app-{}", path.display())
    }

    fn summary(targets: &[Target]) -> Vec<(String, Role, String, Vec<u64>)> {
        targets
            .iter()
            .map(|target| {
                let repo = target.repo.display().to_string();
                (target.key.clone(), target.role, repo, target.prs.clone())
            })
            .collect()
    }

    fn row(key: &str, role: Role, repo: &str, prs: &[u64]) -> (String, Role, String, Vec<u64>) {
        (key.to_string(), role, repo.to_string(), prs.to_vec())
    }

    fn hub_watch() -> Watch {
        watch("app", Role::Hub, "/r", &[])
    }

    #[test]
    fn targets_have_no_hub_and_no_own_prs_with_no_hub_watch() {
        let worktrees = [worktree("/r/a", &[12], &[])];
        let watches = [watch("app-/r/b", Role::Mine, "/r/b", &[13])];

        let targets = targets(Path::new("/r"), "app", &worktrees, &own(&[14]), &[], &watches, &key_of);

        assert_eq!(
            summary(&targets),
            [
                row("app-/r/a", Role::Mine, "/r/a", &[12]),
                row("app-/r/b", Role::Mine, "/r/b", &[13]),
            ]
        );
    }

    #[test]
    fn targets_have_one_hub_and_one_author_per_worktree_with_prs() {
        let worktrees = [
            worktree("/r", &[], &[]),
            worktree("/r/a", &[12], &[]),
            worktree("/r/b", &[13, 14], &[]),
        ];

        let targets = targets(Path::new("/r"), "app", &worktrees, &[], &[], &[hub_watch()], &key_of);

        assert_eq!(
            summary(&targets),
            [
                row("app", Role::Hub, "/r", &[]),
                row("app-/r/a", Role::Mine, "/r/a", &[12]),
                row("app-/r/b", Role::Mine, "/r/b", &[13, 14]),
            ]
        );
        assert!(targets.iter().all(|target| target.slug == "app"));
    }

    #[test]
    fn targets_skip_a_worktree_with_all_prs_ended() {
        let worktrees = [worktree("/r/a", &[12], &[12]), worktree("/r/b", &[13, 14], &[13])];

        let targets = targets(Path::new("/r"), "app", &worktrees, &[], &[], &[hub_watch()], &key_of);

        assert_eq!(
            summary(&targets),
            [
                row("app", Role::Hub, "/r", &[]),
                row("app-/r/b", Role::Mine, "/r/b", &[14])
            ]
        );
    }

    #[test]
    fn targets_put_own_prs_without_worktree_in_the_own_key() {
        let worktrees = [worktree("/r/a", &[12], &[])];

        let targets = targets(
            Path::new("/r"),
            "app",
            &worktrees,
            &own(&[12, 14]),
            &[],
            &[hub_watch()],
            &key_of,
        );

        assert_eq!(
            targets.last().map(|target| (target.key.as_str(), target.prs.clone())),
            Some(("app-own", vec![14]))
        );
        assert_eq!(
            targets.last().map(|target| target.repo.clone()),
            Some(PathBuf::from("/r"))
        );
    }

    #[test]
    fn targets_have_each_pr_one_time() {
        let worktrees = [worktree("/r/a", &[12, 20], &[])];
        let reviews = [ReviewLink {
            worktree: "/r/c".into(),
            number: 20,
        }];

        let targets = targets(
            Path::new("/r"),
            "app",
            &worktrees,
            &own(&[12, 20, 30]),
            &reviews,
            &[hub_watch()],
            &key_of,
        );

        assert_eq!(
            summary(&targets),
            [
                row("app", Role::Hub, "/r", &[]),
                row("app-/r/c-review-20", Role::Theirs, "/r/c", &[20]),
                row("app-/r/a", Role::Mine, "/r/a", &[12]),
                row("app-own", Role::Mine, "/r", &[30]),
            ]
        );
    }

    #[test]
    fn targets_have_a_review_of_the_same_pr_in_each_worktree() {
        let reviews = [
            ReviewLink {
                worktree: "/r/c".into(),
                number: 20,
            },
            ReviewLink {
                worktree: "/r/d".into(),
                number: 20,
            },
        ];

        let targets = targets(Path::new("/r"), "app", &[], &[], &reviews, &[], &key_of);

        let keys: Vec<&str> = targets.iter().map(|target| target.key.as_str()).collect();
        assert_eq!(keys, ["app-/r/c-review-20", "app-/r/d-review-20"]);
    }

    #[test]
    fn lookup_branch_needs_a_branch_with_no_pr_no_link_and_no_lookup() {
        let plain = worktree("/r/a", &[], &[]);
        let link = [ReviewLink {
            worktree: "/r/a".into(),
            number: 20,
        }];
        let looked_up = WorktreeState {
            lookup_branch: Some("b".into()),
            ..plain.clone()
        };
        let detached = WorktreeState {
            branch: None,
            ..plain.clone()
        };

        assert_eq!(lookup_branch(&plain, Some("main"), &[]), Some("b"));
        assert_eq!(lookup_branch(&plain, Some("b"), &[]), None, "the trunk");
        assert_eq!(
            lookup_branch(&worktree("/r/a", &[12], &[]), None, &[]),
            None,
            "a git-spice PR"
        );
        assert_eq!(lookup_branch(&plain, None, &link), None, "a review link");
        assert_eq!(lookup_branch(&looked_up, None, &[]), None, "the same branch again");
        assert_eq!(lookup_branch(&detached, None, &[]), None, "no branch");
    }

    fn watch(key: &str, role: Role, repo: &str, prs: &[u64]) -> Watch {
        Watch {
            key: key.to_string(),
            slug: "app".to_string(),
            repo: repo.into(),
            role,
            first_role: role,
            prs: prs.to_vec(),
            max_interval_seconds: 600,
            session: "s".to_string(),
            ended_prs: vec![9],
            events: Vec::new(),
            hub_mode: HubMode::Auto,
        }
    }

    #[test]
    fn targets_have_the_prs_of_a_live_agent() {
        let worktrees = [worktree("/r/a", &[12], &[])];
        let watches = [
            watch("app-/r/a", Role::Mine, "/r/a", &[12, 13, 9]),
            watch("app-/r", Role::Mine, "/r", &[5]),
            watch("app-/r/c-review-20", Role::Theirs, "/r/c", &[20]),
            watch("app", Role::Hub, "/r", &[]),
        ];

        let targets = targets(Path::new("/r"), "app", &worktrees, &[], &[], &watches, &key_of);

        assert_eq!(
            summary(&targets),
            [
                row("app", Role::Hub, "/r", &[]),
                row("app-/r/c-review-20", Role::Theirs, "/r/c", &[20]),
                row("app-/r/a", Role::Mine, "/r/a", &[12, 13]),
                row("app-/r", Role::Mine, "/r", &[5]),
            ]
        );
    }

    #[test]
    fn a_review_link_with_a_bot_watch_gives_a_bot_target() {
        let reviews = [
            ReviewLink {
                worktree: "/r/c".into(),
                number: 20,
            },
            ReviewLink {
                worktree: "/r/d".into(),
                number: 21,
            },
        ];
        let watches = [watch("app-/r/c-review-20", Role::Bot, "/r/c", &[20])];

        let targets = targets(Path::new("/r"), "app", &[], &[], &reviews, &watches, &key_of);

        assert_eq!(
            summary(&targets),
            [
                row("app-/r/c-review-20", Role::Bot, "/r/c", &[20]),
                row("app-/r/d-review-21", Role::Theirs, "/r/d", &[21]),
            ]
        );
    }

    #[test]
    fn a_mine_watch_with_a_review_key_gives_a_review_target() {
        let worktrees = [worktree("/r/c", &[20], &[])];
        let watches = [watch("app-/r/c-review-20", Role::Mine, "/r/c", &[20])];

        let targets = targets(Path::new("/r"), "app", &worktrees, &[], &[], &watches, &key_of);

        assert_eq!(
            summary(&targets),
            [row("app-/r/c-review-20", Role::Mine, "/r/c", &[20])]
        );
    }

    const STACK: &str = r#"{"name":"main","ups":[{"name":"a"}]}
{"name":"a","down":{"name":"main"},"ups":[{"name":"b"}],"change":{"id":"!12","url":"u"}}
{"name":"b","current":true,"down":{"name":"a"}}
"#;

    #[test]
    fn parse_spice_log_reads_stack_and_change() {
        let branches = parse_spice_log(STACK);

        assert_eq!(top_branches(&branches), ["b"]);
        let prs: Vec<Option<u64>> = branches.iter().map(|branch| branch.pr).collect();
        assert_eq!(prs, [None, Some(12), None]);
        assert_eq!(branches[1].ups, ["b"]);
    }

    #[test]
    fn parse_spice_log_with_one_branch_has_one_top_branch() {
        let branches = parse_spice_log(
            "{\"name\":\"main\",\"ups\":[{\"name\":\"a\"}]}\n{\"name\":\"a\",\"current\":true,\"down\":{\"name\":\"main\"}}\n",
        );

        assert_eq!(top_branches(&branches), ["a"]);
    }

    fn conflict_test(base: Option<&str>, tip: &str) -> ConflictTest {
        ConflictTest {
            base: base.map(str::to_string),
            tip: tip.to_string(),
        }
    }

    #[test]
    fn conflict_tests_start_above_the_highest_ended_branch() {
        let branches = parse_spice_log(STACK);

        assert_eq!(
            conflict_tests(Some("b"), "main", &branches, &[]),
            [conflict_test(None, "b")]
        );
        assert_eq!(
            conflict_tests(Some("b"), "main", &branches, &["a".to_string()]),
            [conflict_test(Some("a"), "b")]
        );
    }

    #[test]
    fn conflict_tests_end_at_the_highest_open_branch() {
        let branches = parse_spice_log(STACK);

        assert_eq!(
            conflict_tests(Some("b"), "main", &branches, &["b".to_string()]),
            [conflict_test(None, "a")]
        );
        assert_eq!(
            conflict_tests(Some("b"), "main", &branches, &["a".to_string(), "b".to_string()]),
            []
        );
    }

    #[test]
    fn conflict_tests_with_no_stack_test_the_open_branch() {
        assert_eq!(conflict_tests(Some("b"), "main", &[], &[]), [conflict_test(None, "b")]);
        assert_eq!(conflict_tests(Some("b"), "main", &[], &["b".to_string()]), []);
        assert_eq!(conflict_tests(None, "main", &[], &[]), []);
    }

    #[test]
    fn conflict_tests_skip_the_trunk() {
        assert_eq!(conflict_tests(Some("main"), "main", &[], &[]), []);
    }

    fn names(branches: &[SpiceBranch]) -> Vec<String> {
        branches.iter().map(|branch| branch.name.clone()).collect()
    }

    #[test]
    fn current_stack_leaves_out_the_other_stacks_of_the_trunk() {
        let log = r#"{"name":"a","current":true,"down":{"name":"main"}}
{"name":"b","down":{"name":"main"},"ups":[{"name":"c"}]}
{"name":"c","down":{"name":"b"}}
{"name":"main","ups":[{"name":"a"},{"name":"b"}]}
"#;

        let stack = current_stack(&parse_spice_log(log));

        assert_eq!(names(&stack), ["a"]);
        assert_eq!(top_branches(&stack), ["a"]);
    }

    #[test]
    fn current_stack_has_the_branches_below_and_above_the_current_branch() {
        let log = r#"{"name":"main","ups":[{"name":"a"},{"name":"x"}]}
{"name":"a","down":{"name":"main"},"ups":[{"name":"b"}]}
{"name":"b","current":true,"down":{"name":"a"},"ups":[{"name":"c"}]}
{"name":"c","down":{"name":"b"}}
{"name":"x","down":{"name":"main"}}
"#;

        assert_eq!(names(&current_stack(&parse_spice_log(log))), ["a", "b", "c"]);
    }

    #[test]
    fn worktree_on_the_trunk_has_no_stack() {
        let trunk = STACK
            .replace(r#""name":"b","current":true,"#, r#""name":"b","#)
            .replacen(r#"{"name":"main","#, r#"{"name":"main","current":true,"#, 1);

        let state = WorktreeState::new(
            "/r".into(),
            "/r".into(),
            Some("main".into()),
            "k".into(),
            &current_stack(&parse_spice_log(&trunk)),
        );

        assert_eq!((state.stack, state.prs), (Vec::<String>::new(), Vec::<u64>::new()));
    }

    #[test]
    fn worktree_on_a_stack_has_the_pr_of_each_branch() {
        let state = WorktreeState::new(
            "/r".into(),
            "/r".into(),
            Some("b".into()),
            "k".into(),
            &current_stack(&parse_spice_log(STACK)),
        );

        assert_eq!(
            (state.stack, state.prs),
            (vec!["a".to_string(), "b".to_string()], vec![12])
        );
        assert_eq!(state.branch_prs, BTreeMap::from([("a".to_string(), 12)]));
    }

    #[test]
    fn state_with_prs_and_no_branch_prs_is_read_again() {
        let read = WorktreeState::new(
            "/r".into(),
            "/r".into(),
            Some("b".into()),
            "k".into(),
            &current_stack(&parse_spice_log(STACK)),
        );
        let old = WorktreeState {
            branch_prs: BTreeMap::new(),
            ..read.clone()
        };

        assert!(read.is_read_with("k"));
        assert!(!read.is_read_with("other"));
        assert!(!old.is_read_with("k"));
    }

    #[test]
    fn parse_spice_log_skips_bad_lines() {
        let text = format!("not json\n{STACK}");

        let names: Vec<String> = parse_spice_log(&text).into_iter().map(|branch| branch.name).collect();

        assert_eq!(names, ["main", "a", "b"]);
    }

    #[test]
    fn role_without_live_watch_clears_the_stage() {
        let mut state = WorktreeState {
            role: Some(Role::Mine),
            stage: Some(Stage::Done),
            ..WorktreeState::new("/r".into(), "/r".into(), None, String::new(), &[])
        };
        set_role(&mut state, Role::Theirs, true);
        assert_eq!((state.role, state.stage), (Some(Role::Theirs), Some(Stage::Done)));
        set_role(&mut state, Role::Bot, false);
        assert_eq!((state.role, state.stage), (Some(Role::Bot), None));
    }

    #[test]
    fn state_file_with_an_old_role_reads_with_the_new_role() {
        let read = |role: &str| {
            let text = format!(
                r#"{{"path":"/r/a","repo":"/r","branch":"b","key":"k","stack":[],"prs":[],"role":"{role}","stage":"stopped"}}"#
            );
            let state: WorktreeState = serde_json::from_str(&text).unwrap();
            let written = serde_json::to_value(&state).unwrap();
            (state.role, state.stage, written["role"].clone(), state.phase)
        };

        assert_eq!(
            read("author"),
            (Some(Role::Mine), Some(Stage::Stopped), "mine".into(), None)
        );
        assert_eq!(
            read("review"),
            (Some(Role::Theirs), Some(Stage::Stopped), "theirs".into(), None)
        );
        assert_eq!(
            read("debug"),
            (Some(Role::Mine), Some(Stage::Stopped), "mine".into(), None)
        );
    }
}
