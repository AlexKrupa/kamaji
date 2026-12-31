//! The managed repos and the state of their worktrees, with no input or output.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::core::artifacts::Dated;
use crate::core::conflicts::WorkTip;
use crate::core::phase::{Phase, is_ended};
use crate::core::role::Role;
use crate::core::ticket::Tickets;
use crate::core::watches::{HubMode, Watch};
use crate::core::works::{EndState, WorkEnd, WorkId, WorkLine};
use crate::forge::kind::ForgeKind;
use crate::forge::state::{OwnPr, WorktreeStatus};
use crate::key::review_key;
use crate::view::StoredArtifact;

/// The main worktrees, with no symlinks in the path.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Repos {
    pub repos: Vec<PathBuf>,
}

/// `key` is the git state at the last read of git-spice. `stack` has the branches above the trunk,
/// each branch after the branch below it.
/// `ended` has the merged or closed PRs, and `ended_branches` has their source branches.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct WorktreeState {
    pub path: PathBuf,
    pub repo: PathBuf,
    pub branch: Option<String>,
    pub key: String,
    pub stack: Vec<String>,
    /// The branch below each branch of `stack`, none for a branch on the trunk.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parents: BTreeMap<String, String>,
    pub prs: Vec<u64>,
    #[serde(default)]
    pub forge: ForgeKind,
    #[serde(default)]
    pub branch_prs: BTreeMap<String, u64>,
    #[serde(default)]
    pub conflict: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub conflict_tips: Vec<String>,
    #[serde(default)]
    pub ended: Vec<u64>,
    #[serde(default)]
    pub ended_branches: Vec<String>,
    /// The branches of works that had no local branch at the last read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub deleted_branches: Vec<String>,
    /// The branches of works that are merged into the trunk of `origin` with an own commit. The PR
    /// of a branch comes before it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merged_branches: Vec<String>,
    /// The branches whose last PR was closed without a merge.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub closed_branches: Vec<String>,
    #[serde(default)]
    pub lookup_branch: Option<String>,
    /// From `kamaji role` or the first agent.
    #[serde(default)]
    pub role: Option<Role>,
    /// From `kamaji role`. An assignment changes `role` but not this role: a new watch after a
    /// switch to `mine` gets the role to go back to.
    #[serde(default)]
    pub first_role: Option<Role>,
    /// Oldest first. The last one is the active work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub works: Vec<Work>,
    #[serde(default)]
    pub stage: Option<Stage>,
    /// The done and total tasks of the active work, only in the phase that commits start.
    #[serde(default)]
    pub progress: Option<(u32, u32)>,
    /// The status values of the last check of each author or review key, for the sidebar with no
    /// live agent.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub status: BTreeMap<String, Vec<WorktreeStatus>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub artifacts: Vec<StoredArtifact>,
    /// The ended PRs of the work, in end order. They stay until the worktree has other work.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ended_watches: Vec<EndedWatch>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hub: Option<HubSession>,
    /// The lines that wait for the next delivery to a session of the worktree.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lines: Vec<WorkLine>,
}

/// Stack branches of a worktree. A branch is in one work and stays in it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Work {
    /// 1, 2, ... in each worktree.
    pub id: u64,
    /// Unique in the repo. The store sets it at the first write of the work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_id: Option<WorkId>,
    /// From `kamaji work --name`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    pub started_at: i64,
    /// The first branch is first.
    #[serde(default)]
    pub branches: Vec<String>,
    /// From `kamaji ticket` or `kamaji work --ticket`. With none, the branch names can have an id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ticket: Option<String>,
    /// The title of `ticket`, else of the ticket id of the first branch.
    #[serde(default)]
    pub ticket_title: Option<String>,
    /// A kind of the config at the time of `kamaji kind`.
    #[serde(default)]
    pub kind: Option<String>,
    #[serde(default)]
    pub phase: Option<Phase>,
    /// The user stopped the watch of the work. The daemon starts no watch for the work until a
    /// `kamaji watch` removes the mark.
    #[serde(default, skip_serializing_if = "is_false")]
    pub stop_mark: bool,
    /// A watch of the work started: a later start keeps the forge state of its key.
    #[serde(default, skip_serializing_if = "is_false")]
    pub watched: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<WorkEnd>,
    /// Its branches all ended while a child work is open. The facts of their PRs can be gone before
    /// the child ends.
    #[serde(default, skip_serializing_if = "is_false")]
    pub waits_for_child: bool,
    /// The works of `kamaji after` that have not ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<WorkId>,
}

impl Work {
    pub fn shown_title(&self) -> Option<String> {
        self.title.clone().or_else(|| self.branches.first().cloned())
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PhaseSource {
    pub role: Option<Role>,
    pub kind: Option<String>,
}

/// The session of the last `kamaji role hub --session`, the only session that gets the hub watch
/// of the worktree.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HubSession {
    pub session: String,
    #[serde(default)]
    pub mode: HubMode,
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
    /// The git-spice stack of the worktree when the PR ended.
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
    match !state.has_pr_in_tree_of(branch) && !linked && !done && trunk != Some(branch) {
        true => Some(branch),
        false => None,
    }
}

/// A PR of an author or own target is in no other target. A PR in the stacks of several worktrees
/// goes to the worktree with its branch in line with the checked-out branch, else to one with a watch.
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
    let owner_of = |number: u64| {
        let with_pr = worktrees
            .iter()
            .filter(|state| state.prs.contains(&number) && !state.ended.contains(&number));
        with_pr.min_by_key(|state| {
            let key = key_of(&state.path);
            let has_watch = watches.iter().any(|watch| watch.key == key);
            (!state.has_in_line(number), !has_watch)
        })
    };
    let mut authors: Vec<(String, PathBuf, Vec<u64>)> = worktrees
        .iter()
        .map(|state| {
            let mut prs = open(&state.prs, &state.ended);
            prs.retain(|number| owner_of(*number).is_some_and(|owner| owner.path == state.path));
            (key_of(&state.path), state.path.clone(), prs)
        })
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
        let in_stack = |name: &String| stack.clone().any(|branch| branch.name == *name);
        WorktreeState {
            path,
            repo,
            branch,
            key,
            stack: stack.clone().map(|branch| branch.name.clone()).collect(),
            parents: stack
                .clone()
                .filter_map(|branch| Some((branch.name.clone(), branch.down.clone().filter(in_stack)?)))
                .collect(),
            prs: stack.clone().filter_map(|branch| branch.pr).collect(),
            branch_prs: stack
                .filter_map(|branch| Some((branch.name.clone(), branch.pr?)))
                .collect(),
            ..WorktreeState::default()
        }
    }

    /// Only the facts that the daemon cannot compute again, from the raw state file of any format.
    /// A fact that this format cannot read stays empty. None with no readable path or repo.
    pub fn from_facts(mut raw: Value) -> Option<WorktreeState> {
        fn fact<T: DeserializeOwned>(raw: &Value, name: &str) -> Option<T> {
            serde_json::from_value(raw[name].clone()).ok()
        }
        let works = raw.get_mut("works").and_then(Value::as_array_mut).into_iter().flatten();
        for work in works.filter_map(Value::as_object_mut) {
            // The rounds compute the phase of the active work, but an older work keeps its last phase.
            // An unreadable phase must not drop the work.
            if work
                .get("phase")
                .is_some_and(|phase| Phase::deserialize(phase).is_err())
            {
                work.remove("phase");
            }
        }
        let state = WorktreeState::new(fact(&raw, "path")?, fact(&raw, "repo")?, None, String::new(), &[]);
        Some(WorktreeState {
            role: fact(&raw, "role"),
            first_role: fact(&raw, "first_role"),
            works: fact(&raw, "works").unwrap_or_default(),
            artifacts: fact(&raw, "artifacts").unwrap_or_default(),
            // The forge gives no second event for an ended PR.
            ended: fact(&raw, "ended").unwrap_or_default(),
            ended_branches: fact(&raw, "ended_branches").unwrap_or_default(),
            ended_watches: fact(&raw, "ended_watches").unwrap_or_default(),
            // A deleted branch has no reflog that shows its merge.
            merged_branches: fact(&raw, "merged_branches").unwrap_or_default(),
            closed_branches: fact(&raw, "closed_branches").unwrap_or_default(),
            stage: fact(&raw, "stage"),
            hub: fact(&raw, "hub"),
            lines: fact(&raw, "lines").unwrap_or_default(),
            ..state
        })
    }

    pub fn active_work(&self) -> Option<&Work> {
        self.works.last()
    }

    /// The work of the agent of the worktree. A hub has none.
    pub fn agent_work(&self) -> Option<&Work> {
        self.active_work().filter(|_| self.role != Some(Role::Hub))
    }

    /// The open work that a new work on `first` continues. Another ticket is another work.
    pub fn continued_work(&self, first: &str, ticket: Option<&str>) -> Option<&Work> {
        let has_other_ticket =
            |work: &Work| ticket.is_some() && work.ticket.is_some() && work.ticket.as_deref() != ticket;
        self.agent_work()
            .filter(|work| work.end.is_none() && work.branches == [first] && !has_other_ticket(work))
    }

    /// An older work with no open branch is open only while it waits for a child work, because
    /// nothing else can end it.
    pub fn is_open_work(&self, work: &Work) -> bool {
        let is_newest = self.agent_work().is_some_and(|newest| newest.id == work.id);
        let can_end = is_newest || work.waits_for_child || self.has_open_branch(work);
        work.end.is_none() && self.role != Some(Role::Hub) && can_end
    }

    /// An open child work opens only the active work again, because the agent of a replaced work is
    /// gone and cannot run `kamaji done` again.
    pub fn is_finished(&self, work: &Work, has_open_child: bool) -> bool {
        let is_active = self.active_work().is_some_and(|active| active.id == work.id);
        let has_no_phase = is_active && self.role == Some(Role::Hub);
        let is_open_again = is_active && has_open_child;
        work.end.as_ref().is_some_and(|end| end.result.is_some()) && !has_no_phase && !is_open_again
    }

    /// The end of each work, from its phase. An end stays until the work has an open branch again,
    /// and the end of `kamaji done` stays until `kamaji kind`.
    pub fn ends(&self) -> Vec<Option<WorkEnd>> {
        let is_done = |work: &Work| work.phase == Some(Phase::Done);
        let end = |work: &Work| match &work.end {
            Some(end) if end.result.is_some() || is_done(work) || !self.has_open_branch(work) => Some(end.clone()),
            Some(_) => None,
            None => is_done(work).then(|| self.branches_end(work)),
        };
        self.works.iter().map(end).collect()
    }

    /// The end of a work whose branches all ended.
    pub fn branches_end(&self, work: &Work) -> WorkEnd {
        WorkEnd {
            state: match work.branches.iter().any(|name| self.closed_branches.contains(name)) {
                true => EndState::Closed,
                false => EndState::Done,
            },
            result: None,
        }
    }

    /// Adds the end of a work if it is a child of a work of this worktree, or if a work of this
    /// worktree waits for it.
    pub fn tell_end(&mut self, id: &WorkId, line: &WorkLine) -> bool {
        let parent = id.parent();
        let is_told = |work: &Work| work.after.contains(id) || (parent.is_some() && work.work_id == parent);
        if !self.works.iter().any(is_told) {
            return false;
        }
        for work in &mut self.works {
            work.after.retain(|waited| waited != id);
        }
        self.add_line(line.clone());
        true
    }

    pub fn add_line(&mut self, line: WorkLine) {
        if !self.lines.contains(&line) {
            self.lines.push(line);
        }
    }

    /// The last ended PR of a branch decides.
    pub fn set_closed(&mut self, branch: &str, is_closed: bool) {
        self.closed_branches.retain(|closed| closed != branch);
        if is_closed {
            self.closed_branches.push(branch.to_string());
        }
    }

    pub fn work_of(&self, branch: &str) -> Option<&Work> {
        self.works
            .iter()
            .find(|work| work.branches.iter().any(|known| known == branch))
    }

    /// The id of the work that has `file`. A file of a branch in no work is of the work of its record.
    pub fn work_id_of(&self, file: &Dated) -> u64 {
        let owner = file.branch.as_ref().and_then(|branch| self.work_of(branch));
        owner.map_or(file.work, |owner| owner.id)
    }

    /// The nearest first.
    pub fn below(&self, branch: &str) -> impl Iterator<Item = &String> {
        std::iter::successors(self.parents.get(branch), |lower| self.parents.get(*lower))
    }

    /// True if the branch of the PR is the checked-out branch, or is below or above it.
    fn has_in_line(&self, number: u64) -> bool {
        let Some(current) = &self.branch else {
            return false;
        };
        let is_above = |upper: &str, lower: &str| self.below(upper).any(|name| name == lower);
        self.branch_prs
            .iter()
            .filter(|(_, pr)| **pr == number)
            .any(|(name, _)| name == current || is_above(name, current) || is_above(current, name))
    }

    /// A branch with no local branch cannot get a commit or a new PR: it does not keep the work
    /// open.
    fn is_open(&self, branch: &String) -> bool {
        // A branch can get a new PR after its PR ended.
        let has_ended = match self.branch_prs.get(branch) {
            Some(number) => is_ended(self, *number),
            None => self.ended_branches.contains(branch) || self.is_merged(branch),
        };
        !has_ended && !self.deleted_branches.contains(branch)
    }

    /// If the branch has a PR, the PR decides.
    pub fn is_merged(&self, branch: &String) -> bool {
        self.merged_branches.contains(branch) && !self.branch_prs.contains_key(branch)
    }

    pub fn has_open_branch(&self, work: &Work) -> bool {
        work.branches.iter().any(|branch| self.is_open(branch))
    }

    /// `checkouts` has the checked-out branches of the other worktrees: they belong to the works there.
    /// `heads` has the commit of each local branch.
    pub fn tips(&self, work: &Work, checkouts: &[&String], heads: &BTreeMap<String, String>) -> Vec<WorkTip> {
        let branches = work.branches.iter();
        let open: Vec<&String> = branches
            .filter(|branch| self.is_open(branch) && !checkouts.contains(branch))
            .collect();
        let has_upper = |branch: &String| open.iter().any(|upper| self.parents.get(*upper) == Some(branch));
        let tip = |branch: &&String| {
            let base = self.below(branch).find(|lower| !open.contains(lower));
            Some(WorkTip {
                branch: branch.to_string(),
                head: heads.get(*branch)?.clone(),
                base: base.and_then(|base| heads.get(base)).cloned(),
            })
        };
        open.iter()
            .filter(|branch| !has_upper(branch))
            .filter_map(tip)
            .collect()
    }

    fn open_work_branches(&self, checkouts: &[String]) -> Vec<String> {
        if self.role == Some(Role::Hub) {
            return Vec::new();
        }
        self.works
            .iter()
            .flat_map(|work| &work.branches)
            .filter(|branch| self.is_open(branch) && !checkouts.contains(branch))
            .cloned()
            .collect()
    }

    /// An older work with no branch is not open, because nothing can end it.
    pub fn shown_work(&self) -> Option<&Work> {
        let active = self.active_work()?;
        let is_new = |work: &Work| work.id == active.id && work.branches.is_empty();
        self.works
            .iter()
            .rfind(|work| work.phase != Some(Phase::Done) && (is_new(work) || self.has_open_branch(work)))
            .or(Some(active))
    }

    /// `first` leaves the work that has it: a branch is in one work. Its merge was of that work.
    pub fn start_work(&mut self, first: Option<String>, ticket_title: Option<String>, now: i64) -> &mut Work {
        if let Some(first) = &first {
            for work in &mut self.works {
                work.branches.retain(|branch| branch != first);
            }
            self.merged_branches.retain(|branch| branch != first);
            self.closed_branches.retain(|branch| branch != first);
        }
        let id = self.works.last().map_or(1, |work| work.id + 1);
        self.works.push(Work {
            id,
            started_at: now,
            branches: first.into_iter().collect(),
            ticket_title,
            ..Work::default()
        });
        self.works.last_mut().expect("a work was started")
    }

    /// With no `ticket`, a work that starts again on its first branch keeps the saved ticket.
    pub fn start_work_with_ticket(
        &mut self,
        first: Option<String>,
        ticket: Option<String>,
        title: Option<String>,
        now: i64,
    ) -> &mut Work {
        let old = first.as_ref().and_then(|first| {
            self.works
                .iter()
                .find(|work| work.ticket.is_some() && work.branches.first() == Some(first))
        });
        let (ticket, title) = match (ticket, old) {
            (None, Some(old)) => (old.ticket.clone(), title.or_else(|| old.ticket_title.clone())),
            (ticket, _) => (ticket, title),
        };
        let work = self.start_work(first, title, now);
        work.ticket = ticket;
        work
    }

    /// Saves the ticket on the work of `branch`, else on the active work. A title stays only with
    /// its id.
    pub fn set_ticket(
        &mut self,
        id: String,
        title: Option<String>,
        branch: Option<String>,
        tickets: &Tickets,
        now: i64,
    ) {
        let known = self.work_of_checkout(branch.as_deref()).map(|work| work.id);
        let work = match self.works.iter_mut().find(|work| Some(work.id) == known) {
            Some(work) => work,
            None => self.start_work(branch, None, now),
        };
        if title.is_some() || tickets.title_id(work).as_ref() != Some(&id) {
            work.ticket_title = title;
        }
        work.ticket = Some(id);
    }

    /// The work of the checked-out branch, else the active work.
    pub fn work_of_checkout(&self, branch: Option<&str>) -> Option<&Work> {
        branch.and_then(|branch| self.work_of(branch)).or(self.active_work())
    }

    pub fn set_kind(&mut self, kind: String, first: Option<String>, now: i64) {
        let work = self.active_work_mut(first, now);
        work.kind = Some(kind);
        // After `kamaji done`, the work continues. With the old phase, a round would end it again.
        if work.end.take_if(|end| end.result.is_some()).is_some() {
            work.phase = None;
        }
    }

    /// The same file again adds nothing: the file time gives the change. Returns the active work,
    /// and with `only_new`, none for the same file again.
    pub fn add_artifact(
        &mut self,
        target: String,
        branch: Option<String>,
        only_new: bool,
        now: i64,
    ) -> Option<PhaseSource> {
        if self.artifacts.iter().any(|old| old.target == target) {
            return self.phase_source().filter(|_| !only_new);
        }
        let work = self.active_work_mut(branch.clone(), now).id;
        self.artifacts.push(StoredArtifact { target, work, branch });
        self.phase_source()
    }

    /// With no work, it starts one with the stack branches: a watch or a role gives a phase also to
    /// a worktree that `kamaji work` did not start.
    pub fn ensure_work(&mut self, now: i64) -> &mut Work {
        if self.works.is_empty() {
            self.start_work(None, None, now);
            let stack = self.stack.clone();
            self.assign_branches(&stack);
        }
        self.works.last_mut().expect("a work was started")
    }

    pub fn phase_source(&self) -> Option<PhaseSource> {
        let work = self.active_work()?;
        Some(PhaseSource {
            role: self.role,
            kind: work.kind.clone(),
        })
    }

    /// With no work, it starts one with `first`.
    pub fn active_work_mut(&mut self, first: Option<String>, now: i64) -> &mut Work {
        if self.works.is_empty() {
            self.start_work(first, None, now);
        }
        self.works.last_mut().expect("a work was started")
    }

    /// Puts each branch of `branches`, bottom first, that is in no work into the work of the
    /// nearest branch below it in the stack that has a work, else of the nearest branch above it,
    /// else into the active work. With no work, the branches stay in no work.
    pub fn assign_branches(&mut self, branches: &[String]) {
        if self.works.is_empty() {
            return;
        }
        for branch in branches {
            if self.work_of(branch).is_some() {
                continue;
            }
            let below = self.below(branch).find_map(|other| self.work_of(other));
            let work_above = |other: &String| {
                let distance = self.below(other).position(|lower| lower == branch)?;
                Some((distance, self.work_of(other)?))
            };
            let above = || {
                let works = branches.iter().filter_map(work_above);
                works.min_by_key(|(distance, _)| *distance).map(|(_, work)| work)
            };
            let id = below.or_else(above).or(self.works.last()).map(|work| work.id);
            if let Some(work) = self.works.iter_mut().find(|work| Some(work.id) == id) {
                work.branches.push(branch.clone());
            }
        }
    }

    /// The other fields have other writers. `read.ended_branches` has the ended branches of the
    /// conflict test. The stack branches and the checked-out branch, if it is not `trunk`, go to
    /// works.
    pub fn set_local(&mut self, read: WorktreeState, trunk: Option<&str>) {
        self.repo = read.repo;
        self.forge = read.forge;
        self.branch = read.branch;
        // A PR that ended during the git calls makes the next local round test again.
        self.key = match self.ended_branches == read.ended_branches {
            true => read.key,
            false => String::new(),
        };
        self.stack = read.stack;
        self.parents = read.parents;
        self.prs = read.prs;
        self.branch_prs = read.branch_prs;
        self.conflict = read.conflict;
        self.conflict_tips = read.conflict_tips;
        self.deleted_branches = read.deleted_branches;
        let work_branches: Vec<String> = self
            .own_branches()
            .into_iter()
            .filter(|branch| Some(branch.as_str()) != trunk)
            .collect();
        self.assign_branches(&work_branches);
        if self.has_other_work() {
            self.ended_watches.clear();
        }
    }

    /// `commit_times` has the result of `merged_commit_time` for each merged local branch. A deleted
    /// branch has no reflog: it keeps its last result.
    pub fn set_merged(&mut self, commit_times: &BTreeMap<String, i64>) {
        let is_merged = |work: &Work, branch: &String| match commit_times.get(branch) {
            Some(time) => *time >= work.started_at,
            None => self.deleted_branches.contains(branch) && self.merged_branches.contains(branch),
        };
        let merged = |work: &Work| -> Vec<String> {
            let branches = work.branches.iter().filter(|branch| is_merged(work, branch));
            branches.cloned().collect()
        };
        self.merged_branches = self.works.iter().flat_map(merged).collect();
    }

    pub fn own_branches(&self) -> Vec<String> {
        let untracked = self.branch.iter().filter(|branch| !self.stack.contains(branch));
        self.stack.iter().chain(untracked).cloned().collect()
    }

    /// A PR of a different tree of the stack does not count.
    fn has_pr_in_tree_of(&self, branch: &str) -> bool {
        let lowest = |name: &str| self.below(name).last().cloned().unwrap_or_else(|| name.to_string());
        self.branch_prs.keys().any(|name| lowest(name) == lowest(branch))
    }

    /// A detached HEAD is not other work: a rebase or a sync can detach it.
    fn has_other_work(&self) -> bool {
        let branches = self.own_branches();
        let is_known = |branch: &String| {
            self.ended_watches
                .iter()
                .any(|ended| ended.branch == *branch || ended.stack.contains(branch))
        };
        self.branch.is_some() && !branches.iter().any(is_known)
    }
}

impl WorktreeState {
    /// A `hub` stop takes the hub session away. Another role marks the active work, and with no
    /// work it starts one with the stack branches.
    pub fn set_stop_mark(&mut self, role: Role, now: i64) {
        match role {
            Role::Hub => self.hub = None,
            Role::Mine | Role::Theirs | Role::Bot => self.ensure_work(now).stop_mark = true,
        }
    }

    pub fn set_watched(&mut self, now: i64) {
        self.ensure_work(now).watched = true;
    }

    /// A hub watch makes `session` the hub session.
    pub fn remove_stop_mark(&mut self, role: Role, session: &str, mode: HubMode) {
        match role {
            Role::Hub => {
                self.hub = Some(HubSession {
                    session: session.to_string(),
                    mode,
                })
            }
            Role::Mine | Role::Theirs | Role::Bot => {
                if let Some(work) = self.works.last_mut() {
                    work.stop_mark = false;
                }
            }
        }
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
    url: String,
}

#[derive(Deserialize)]
struct SpiceLine {
    name: String,
    down: Option<Named>,
    #[serde(default)]
    ups: Vec<Named>,
    change: Option<Change>,
}

/// The PR of a change has its number from `pr_of_url`, because git-spice can also have changes of
/// another project.
pub fn parse_spice_log(text: &str, pr_of_url: &dyn Fn(&str) -> Option<u64>) -> Vec<SpiceBranch> {
    text.lines()
        .filter_map(|line| serde_json::from_str::<SpiceLine>(line).ok())
        .map(|line| SpiceBranch {
            name: line.name,
            down: line.down.map(|down| down.name),
            ups: line.ups.into_iter().map(|up| up.name).collect(),
            pr: line.change.and_then(|change| pr_of_url(&change.url)),
        })
        .collect()
}

/// `branches` has all tracked branches of the repo, also those of other authors. The result has the
/// full tree of each branch of `names`, from the lowest branch above the trunk, with each branch
/// after the branch below it. The trunk and an unknown branch have no tree.
pub fn stack_trees(branches: &[SpiceBranch], names: &[String]) -> Vec<SpiceBranch> {
    let above_trunk = |name: &str| {
        branches
            .iter()
            .find(|branch| branch.name == name && branch.down.is_some())
    };
    let mut trees: Vec<SpiceBranch> = Vec::new();
    for name in names {
        let below = std::iter::successors(above_trunk(name), |branch| branch.down.as_deref().and_then(above_trunk));
        let Some(lowest) = below.last() else {
            continue;
        };
        if trees.iter().any(|known| known.name == lowest.name) {
            continue;
        }
        let mut left = vec![lowest];
        while let Some(branch) = left.pop() {
            let mut above: Vec<&SpiceBranch> = branches
                .iter()
                .filter(|other| other.down.as_ref() == Some(&branch.name))
                .collect();
            // git-spice gives no fixed order.
            above.sort_by(|first, second| second.name.cmp(&first.name));
            left.extend(above);
            trees.push(branch.clone());
        }
    }
    trees
}

/// The branches whose trees are the stack of a worktree with `branch` checked out: `branch`, then
/// the open branches of its works. `known` is the last state of the worktree, and `checkouts` has
/// the checked-out branch of each worktree of the repo.
pub fn stack_branches(
    known: Option<&WorktreeState>,
    branch: Option<&str>,
    trunk: Option<&str>,
    checkouts: &[String],
) -> Vec<String> {
    let own = branch.filter(|name| Some(*name) != trunk).map(str::to_string);
    let of_works = known.map_or_else(Vec::new, |state| state.open_work_branches(checkouts));
    own.into_iter().chain(of_works).collect()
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
/// in the trunk, or are not for it: they leave the test. `branch` gets a test of its own if git-spice
/// does not track it.
pub fn conflict_tests(
    branch: Option<&str>,
    trunk: &str,
    branches: &[SpiceBranch],
    ended: &[String],
) -> Vec<ConflictTest> {
    let is_ended = |name: &str| ended.iter().any(|known| known == name);
    let stack: Vec<&SpiceBranch> = branches.iter().filter(|branch| branch.down.is_some()).collect();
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
    let untracked = branch.filter(|name| *name != trunk && !is_ended(name) && named(name).is_none());
    tests.extend(untracked.map(|tip| ConflictTest {
        base: None,
        tip: tip.to_string(),
    }));
    tests
}

#[cfg(test)]
pub(crate) fn spice_branches(text: &str) -> Vec<SpiceBranch> {
    parse_spice_log(text, &|url| ForgeKind::Gitlab.pr_of_url(url, "group/sub/app"))
}

/// The work of a session outside git. `state` has one work and no branch. Its `path`
/// and its `repo` are the folder.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FolderWork {
    /// The time when the session went away, none while it is live.
    pub away_since: Option<i64>,
    pub state: WorktreeState,
}

impl FolderWork {
    pub fn new(state: WorktreeState) -> FolderWork {
        FolderWork {
            away_since: None,
            state,
        }
    }

    pub fn in_folder(folder: &Path) -> FolderWork {
        FolderWork::new(WorktreeState {
            path: folder.to_path_buf(),
            repo: folder.to_path_buf(),
            role: Some(Role::Mine),
            ..WorktreeState::default()
        })
    }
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
                state.set_local(read(*branch, stack), None);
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

    #[test]
    fn an_end_goes_away_only_for_an_open_branch_or_a_kind_after_done() {
        let end = |state: EndState, result: Option<&str>| WorkEnd {
            state,
            result: result.map(str::to_string),
        };
        let ends_of = |phase: Phase, old: Option<WorkEnd>, ended: &[&str], closed: &[&str]| {
            let mut state = worktree("/w", &[], &[]);
            let work = state.start_work(Some("a".into()), None, 1);
            work.phase = Some(phase);
            work.end = old;
            state.ended_branches = ended.iter().map(|name| name.to_string()).collect();
            state.closed_branches = closed.iter().map(|name| name.to_string()).collect();
            state.ends().remove(0)
        };
        let plan = || Phase::Workflow("plan".into());
        let done = end(EndState::Done, None);
        let closed = end(EndState::Closed, None);
        let marked = end(EndState::Done, Some("Report"));

        assert_eq!(ends_of(plan(), None, &[], &[]), None);
        assert_eq!(ends_of(Phase::Done, None, &["a"], &[]), Some(done.clone()));
        assert_eq!(ends_of(Phase::Done, None, &["a"], &["a"]), Some(closed.clone()));
        assert_eq!(ends_of(Phase::Done, None, &["a"], &["b"]), Some(done.clone()));
        assert_eq!(
            ends_of(plan(), Some(done.clone()), &["a"], &[]),
            Some(done.clone()),
            "the phase of an ended work can change with a checkout of another branch"
        );
        assert_eq!(ends_of(plan(), Some(done), &[], &[]), None, "a new commit");
        assert_eq!(ends_of(plan(), Some(marked.clone()), &[], &[]), Some(marked.clone()));

        let mut state = worktree("/w", &[], &[]);
        let work = state.start_work(None, None, 1);
        (work.end, work.phase) = (Some(marked), Some(Phase::Done));
        state.set_kind("change".into(), None, 2);
        assert_eq!((&state.works[0].end, &state.works[0].phase), (&None, &None));
        assert_eq!(state.ends(), [None], "the next round does not end it again");
        state.works[0].end = Some(closed.clone());
        state.set_kind("change".into(), None, 2);
        assert_eq!(state.works[0].end, Some(closed), "only the end of `kamaji done`");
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
    fn a_pr_in_the_stacks_of_two_worktrees_goes_to_the_worktree_that_has_its_branch() {
        let in_worktree = |path: &str, branch: Option<&str>| {
            let stack = stack_trees(&spice_branches(FORK_AFTER_LOWER_MERGE), &strings(&["5", "3a"]));
            WorktreeState::new(path.into(), "/r".into(), branch.map(str::to_string), "k".into(), &stack)
        };
        let prs = |worktrees: &[WorktreeState], watches: &[Watch]| {
            let targets = targets(Path::new("/r"), "app", worktrees, &[], &[], watches, &key_of);
            targets
                .into_iter()
                .map(|target| (target.key, target.prs))
                .collect::<Vec<_>>()
        };
        let row = |key: &str, prs: &[u64]| (key.to_string(), prs.to_vec());
        let watch_of_b = [Watch {
            ended_prs: Vec::new(),
            ..watch("app-/r/b", Role::Mine, "/r/b", &[])
        }];

        let both = [in_worktree("/r/a", Some("5")), in_worktree("/r/b", Some("3a"))];
        assert_eq!(prs(&both, &[]), [row("app-/r/a", &[4, 5]), row("app-/r/b", &[6])]);
        let rebase_in_b = [in_worktree("/r/a", None), in_worktree("/r/b", None)];
        assert_eq!(prs(&rebase_in_b, &watch_of_b), [row("app-/r/b", &[4, 5, 6])]);
        assert_eq!(prs(&rebase_in_b, &[]), [row("app-/r/a", &[4, 5, 6])]);
    }

    #[test]
    fn a_new_pr_of_the_branch_of_an_ended_pr_keeps_the_branch_open() {
        let stack = stack_trees(&spice_branches(FORK_AFTER_LOWER_MERGE), &strings(&["3a"]));
        let mut state = WorktreeState::new("/w".into(), "/r".into(), None, "k".into(), &stack);
        state.start_work(Some("3a".into()), None, 1);
        state.ended_branches = strings(&["3a"]);
        state.ended = vec![2];

        assert_eq!(state.open_work_branches(&[]), ["3a"]);
        state.ended.push(6);
        assert_eq!(state.open_work_branches(&[]), Vec::<String>::new());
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
        let with_pr = WorktreeState {
            branch_prs: [("b".to_string(), 12)].into(),
            ..worktree("/r/a", &[12], &[])
        };
        assert_eq!(lookup_branch(&with_pr, None, &[]), None, "a git-spice PR");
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
{"name":"a","down":{"name":"main"},"ups":[{"name":"b"}],"change":{"id":"!12","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/12"}}
{"name":"b","current":true,"down":{"name":"a"}}
"#;

    #[test]
    fn parse_spice_log_reads_stack_and_change() {
        let branches = spice_branches(STACK);

        assert_eq!(top_branches(&branches), ["b"]);
        let prs: Vec<Option<u64>> = branches.iter().map(|branch| branch.pr).collect();
        assert_eq!(prs, [None, Some(12), None]);
        assert_eq!(branches[1].ups, ["b"]);
    }

    #[test]
    fn parse_spice_log_with_one_branch_has_one_top_branch() {
        let branches = spice_branches(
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
        let branches = spice_branches(STACK);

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
        let branches = spice_branches(STACK);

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
    fn stack_trees_leaves_out_the_other_stacks_of_the_trunk() {
        let log = r#"{"name":"a","current":true,"down":{"name":"main"}}
{"name":"b","down":{"name":"main"},"ups":[{"name":"c"}]}
{"name":"c","down":{"name":"b"}}
{"name":"main","ups":[{"name":"a"},{"name":"b"}]}
"#;

        let stack = stack_trees(&spice_branches(log), &strings(&["a"]));

        assert_eq!(names(&stack), ["a"]);
        assert_eq!(top_branches(&stack), ["a"]);
    }

    #[test]
    fn stack_trees_has_the_branches_below_and_above_the_current_branch() {
        let log = r#"{"name":"main","ups":[{"name":"a"},{"name":"x"}]}
{"name":"a","down":{"name":"main"},"ups":[{"name":"b"}]}
{"name":"b","current":true,"down":{"name":"a"},"ups":[{"name":"c"}]}
{"name":"c","down":{"name":"b"}}
{"name":"x","down":{"name":"main"}}
"#;

        assert_eq!(
            names(&stack_trees(&spice_branches(log), &strings(&["b"]))),
            ["a", "b", "c"]
        );
    }

    /// Branches 1-2-3-4-5, and 3a on top of 3. `x` is a different stack.
    const FORK: &str = r#"{"name":"5","down":{"name":"4"}}
{"name":"x","down":{"name":"main"}}
{"name":"4","down":{"name":"3"},"ups":[{"name":"5"}]}
{"name":"3a","down":{"name":"3"}}
{"name":"main","ups":[{"name":"1"},{"name":"x"}]}
{"name":"3","down":{"name":"2"},"ups":[{"name":"4"},{"name":"3a"}]}
{"name":"2","down":{"name":"1"},"ups":[{"name":"3"}]}
{"name":"1","down":{"name":"main"},"ups":[{"name":"2"}]}
"#;

    /// The fork after the merge of 1-3 and a sync.
    const FORK_AFTER_LOWER_MERGE: &str = r#"{"name":"5","down":{"name":"4"},"change":{"id":"!5","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/5"}}
{"name":"4","down":{"name":"main"},"ups":[{"name":"5"}],"change":{"id":"!4","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/4"}}
{"name":"3a","down":{"name":"main"},"change":{"id":"!6","url":"https://gitlab.example.com/group/sub/app/-/merge_requests/6"}}
{"name":"main","ups":[{"name":"4"},{"name":"3a"}]}
"#;

    #[test]
    fn stack_trees_have_both_sides_of_a_fork_from_each_branch() {
        let branches = spice_branches(FORK);

        for name in ["1", "3", "3a", "5"] {
            let stack = stack_trees(&branches, &strings(&[name]));
            assert_eq!(names(&stack), ["1", "2", "3", "3a", "4", "5"], "from {name}");
        }
        assert_eq!(
            names(&stack_trees(&branches, &strings(&["x", "5", "3a", "gone"]))),
            ["x", "1", "2", "3", "3a", "4", "5"],
            "each tree one time"
        );
    }

    #[test]
    fn a_new_branch_goes_to_the_work_of_its_parent_in_a_fork() {
        let log = format!("{FORK}{}\n", r#"{"name":"3b","down":{"name":"3a"}}"#);
        let stack = stack_trees(&spice_branches(&log), &strings(&["5"]));
        let read = WorktreeState::new("/w".into(), "/r".into(), Some("5".into()), "k".into(), &stack);
        let mut state = worktree("/w", &[], &[]);
        state.start_work(Some("1".into()), None, 1);
        state.start_work(Some("3a".into()), None, 2);

        state.set_local(read, Some("main"));

        assert_eq!(
            work_branches(&state),
            [(1, strings(&["1", "2", "3", "4", "5"])), (2, strings(&["3a", "3b"]))]
        );
    }

    #[test]
    fn open_work_branches_give_the_stack_with_no_checked_out_branch() {
        let mut state = worktree("/w", &[], &[]);
        state.start_work(Some("5".into()), None, 1);
        state.start_work(Some("3a".into()), None, 2);
        state.start_work(Some("x".into()), None, 3);
        state.start_work(Some("gone".into()), None, 4);
        state.start_work(Some("merged".into()), None, 5);
        state.merged_branches = strings(&["merged"]);
        state.ended_branches = strings(&["5"]);
        state.deleted_branches = strings(&["gone"]);

        assert_eq!(state.open_work_branches(&[]), ["3a", "x"]);
        assert_eq!(state.open_work_branches(&strings(&["x"])), ["3a"]);
        state.role = Some(Role::Hub);
        assert_eq!(state.open_work_branches(&[]), Vec::<String>::new());
    }

    #[test]
    fn stack_branches_start_with_the_checked_out_branch() {
        let mut state = worktree("/w", &[], &[]);
        state.start_work(Some("3a".into()), None, 1);
        state.start_work(Some("5".into()), None, 2);
        let names = |state: &WorktreeState, branch: Option<&str>, checkouts: &[&str]| {
            stack_branches(Some(state), branch, Some("main"), &strings(checkouts))
        };

        assert_eq!(names(&state, Some("5"), &["main", "5"]), ["5", "3a"]);
        assert_eq!(
            names(&state, Some("5"), &["main", "5", "3a"]),
            ["5"],
            "another worktree has 3a"
        );
        assert_eq!(names(&state, Some("main"), &["main"]), ["3a", "5"]);
        assert_eq!(names(&state, None, &["main"]), ["3a", "5"]);
        assert_eq!(stack_branches(None, Some("5"), Some("main"), &strings(&["5"])), ["5"]);
        state.role = Some(Role::Hub);
        assert_eq!(names(&state, Some("main"), &["main"]), Vec::<String>::new());
    }

    #[test]
    fn an_untracked_branch_next_to_the_tree_of_an_older_work_keeps_its_work_and_its_tests() {
        let mut state = worktree("/w", &[], &[]);
        state.start_work(Some("3a".into()), None, 1);
        state.start_work(None, None, 2);
        let stack = stack_trees(&spice_branches(FORK_AFTER_LOWER_MERGE), &strings(&["loose", "3a"]));
        let read = WorktreeState::new("/w".into(), "/r".into(), Some("loose".into()), "k".into(), &stack);

        state.set_local(read, Some("main"));

        assert_eq!(work_branches(&state), [(1, strings(&["3a"])), (2, strings(&["loose"]))]);
        assert_eq!(lookup_branch(&state, Some("main"), &[]), Some("loose"), "3a has the PR");
        assert_eq!(
            conflict_tests(Some("loose"), "main", &stack, &[]),
            [conflict_test(None, "3a"), conflict_test(None, "loose")]
        );
    }

    #[test]
    fn the_shown_work_is_the_newest_open_work() {
        let shown = |works: &[(&str, Option<&str>)]| {
            let mut state = worktree("/w", &[], &[]);
            for (branch, phase) in works {
                let first = Some(branch.to_string()).filter(|name| !name.is_empty());
                state.start_work(first, None, 1);
                state.works.last_mut().unwrap().phase = phase.map(|name| Phase::from(name.to_string()));
            }
            state.deleted_branches = strings(&["gone"]);
            state.shown_work().map(|work| work.id)
        };
        let (done, watching) = (Some("done"), Some("watching"));

        assert_eq!(shown(&[]), None);
        assert_eq!(shown(&[("a", watching), ("b", done)]), Some(1));
        assert_eq!(shown(&[("a", watching), ("b", Some("plan"))]), Some(2));
        assert_eq!(shown(&[("a", watching), ("", None)]), Some(2), "a new work");
        assert_eq!(shown(&[("a", watching), ("gone", None)]), Some(1), "no branch left");
        assert_eq!(shown(&[("a", done), ("b", done)]), Some(2));
        assert_eq!(shown(&[("", Some("spec")), ("b", done)]), Some(2));
    }

    #[test]
    fn worktree_on_the_trunk_has_no_stack() {
        let state = WorktreeState::new(
            "/r".into(),
            "/r".into(),
            Some("main".into()),
            "k".into(),
            &stack_trees(&spice_branches(STACK), &strings(&["main"])),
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
            &stack_trees(&spice_branches(STACK), &strings(&["b"])),
        );

        assert_eq!(
            (state.stack, state.prs),
            (vec!["a".to_string(), "b".to_string()], vec![12])
        );
        assert_eq!(state.branch_prs, BTreeMap::from([("a".to_string(), 12)]));
    }

    #[test]
    fn parse_spice_log_skips_bad_lines() {
        let text = format!("not json\n{STACK}");

        let names: Vec<String> = spice_branches(&text).into_iter().map(|branch| branch.name).collect();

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

    fn strings(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    fn work_branches(state: &WorktreeState) -> Vec<(u64, Vec<String>)> {
        state
            .works
            .iter()
            .map(|work| (work.id, work.branches.clone()))
            .collect()
    }

    /// Each branch of `names` is on top of the branch before it.
    fn assign_line(state: &mut WorktreeState, names: &[&str]) {
        state.stack = strings(names);
        state.parents = names
            .windows(2)
            .map(|pair| (pair[1].to_string(), pair[0].to_string()))
            .collect();
        state.assign_branches(&strings(names));
    }

    #[test]
    fn a_new_work_takes_its_first_branch_from_an_older_work() {
        let mut state = worktree("/w", &[], &[]);

        state.start_work(Some("a".into()), Some("Add login".into()), 1);
        state.start_work(None, None, 2);
        state.start_work(Some("a".into()), None, 3);

        assert_eq!(
            work_branches(&state),
            [(1, strings(&[])), (2, strings(&[])), (3, strings(&["a"]))]
        );
        assert_eq!(state.works[0].ticket_title.as_deref(), Some("Add login"));
    }

    #[test]
    fn a_work_that_starts_again_on_its_first_branch_keeps_the_saved_ticket() {
        let restarted = |first: Option<&str>, ticket: Option<&str>| {
            let mut state = worktree("/w", &[], &[]);
            state.start_work_with_ticket(Some("a".into()), Some("123".into()), Some("Add login".into()), 1);
            state.works[0].branches.push("b".into());
            state.start_work_with_ticket(first.map(str::to_string), ticket.map(str::to_string), None, 2);
            let work = &state.works[1];
            (work.ticket.clone(), work.ticket_title.clone())
        };

        assert_eq!(
            restarted(Some("a"), None),
            (Some("123".into()), Some("Add login".into()))
        );
        assert_eq!(restarted(Some("a"), Some("124")), (Some("124".into()), None));
        assert_eq!(
            restarted(Some("b"), None),
            (None, None),
            "a branch on top of the first one"
        );
        assert_eq!(restarted(None, None), (None, None));
    }

    #[test]
    fn a_ticket_goes_to_the_work_of_the_branch_and_keeps_only_its_own_title() {
        let mut config = crate::config::Config::default();
        config.branch.format = serde_json::from_value("{ticket-id}/{slug}".into()).unwrap();
        let tickets = config.tickets();
        let mut state = worktree("/w", &[], &[]);
        let ticket = |state: &WorktreeState, index: usize| {
            let work = &state.works[index];
            (
                work.ticket.clone().unwrap_or_default(),
                work.ticket_title.clone().unwrap_or_default(),
            )
        };
        let set = |state: &mut WorktreeState, id: &str, title: Option<&str>, branch: Option<&str>| {
            state.set_ticket(
                id.into(),
                title.map(str::to_string),
                branch.map(str::to_string),
                &tickets,
                1,
            )
        };

        set(&mut state, "123", None, Some("ABC-1/a"));
        assert_eq!(
            work_branches(&state),
            [(1, strings(&["ABC-1/a"]))],
            "with no work, one starts"
        );

        state.start_work(Some("ABC-2/b".into()), Some("Add login".into()), 1);
        set(&mut state, "ABC-2", None, Some("ABC-2/b"));
        assert_eq!(
            ticket(&state, 1),
            ("ABC-2".into(), "Add login".into()),
            "the title of the branch id"
        );
        set(&mut state, "7", Some("Seven"), Some("ABC-1/a"));
        set(&mut state, "7", None, Some("ABC-1/a"));
        assert_eq!(
            ticket(&state, 0),
            ("7".into(), "Seven".into()),
            "the same id keeps the title"
        );
        set(&mut state, "8", None, None);
        assert_eq!(ticket(&state, 1), ("8".into(), "".into()), "the active work, a new id");
        assert_eq!(state.works.len(), 2);
    }

    #[test]
    fn a_merged_branch_has_an_own_commit_after_the_start_of_its_work() {
        let mut state = worktree("/w", &[], &[]);
        state.start_work(Some("a".into()), None, 5);
        state.start_work(Some("b".into()), None, 9);
        let times = |list: &[(&str, i64)]| list.iter().map(|(name, time)| (name.to_string(), *time)).collect();

        state.set_merged(&times(&[("a", 5), ("b", 8), ("in-no-work", 20)]));
        assert_eq!(state.merged_branches, ["a"]);
        state.set_merged(&times(&[("b", 9)]));
        assert_eq!(state.merged_branches, ["b"], "a has a new commit");
    }

    #[test]
    fn a_deleted_branch_stays_merged_only_if_it_was_merged() {
        let mut state = worktree("/w", &[], &[]);
        state.start_work(Some("a".into()), None, 1);
        state.start_work(Some("b".into()), None, 1);
        state.merged_branches = strings(&["a"]);
        state.deleted_branches = strings(&["a", "b"]);

        state.set_merged(&BTreeMap::new());

        assert_eq!(state.merged_branches, ["a"]);
    }

    #[test]
    fn a_new_work_on_a_merged_branch_has_no_merged_branch() {
        let mut state = worktree("/w", &[], &[]);
        state.start_work(Some("a".into()), None, 1);
        state.merged_branches = strings(&["a", "b"]);

        state.start_work(Some("a".into()), None, 5);

        assert_eq!(state.merged_branches, ["b"]);
    }

    #[test]
    fn kind_with_no_work_starts_one_and_else_sets_the_active_work() {
        let mut state = worktree("/w", &[], &[]);

        state.set_kind("problem".into(), Some("a".into()), 1);
        state.start_work(Some("b".into()), None, 2);
        state.set_kind("change".into(), Some("b".into()), 3);

        let kinds: Vec<Option<&str>> = state.works.iter().map(|work| work.kind.as_deref()).collect();
        assert_eq!(kinds, [Some("problem"), Some("change")]);
        assert_eq!(work_branches(&state), [(1, strings(&["a"])), (2, strings(&["b"]))]);
    }

    #[test]
    fn stack_branches_go_to_the_work_of_their_range() {
        let mut state = worktree("/w", &[], &[]);
        state.start_work(Some("b".into()), None, 1);
        state.start_work(Some("d".into()), None, 2);

        assign_line(&mut state, &["a", "b", "c", "d", "e"]);

        assert_eq!(
            work_branches(&state),
            [(1, strings(&["b", "a", "c"])), (2, strings(&["d", "e"]))]
        );
    }

    #[test]
    fn branches_stay_in_their_work_after_the_bottom_branches_merge() {
        let mut state = worktree("/w", &[], &[]);
        state.start_work(Some("a".into()), None, 1);
        assign_line(&mut state, &["a", "b"]);
        state.start_work(Some("c".into()), None, 2);
        assign_line(&mut state, &["a", "b", "c"]);

        assign_line(&mut state, &["b", "c", "x"]);
        assign_line(&mut state, &["y", "c", "x"]);

        assert_eq!(
            work_branches(&state),
            [(1, strings(&["a", "b"])), (2, strings(&["c", "x", "y"]))]
        );
    }

    #[test]
    fn local_round_puts_a_branch_with_no_stack_into_the_active_work_but_not_the_trunk() {
        let read = |branch: &str| WorktreeState {
            branch: Some(branch.to_string()),
            ..worktree("/w", &[], &[])
        };
        let mut state = worktree("/w", &[], &[]);
        state.set_local(read("x"), Some("main"));
        assert!(state.works.is_empty(), "no work: the branch stays in no work");

        state.start_work(None, None, 1);
        state.set_local(read("main"), Some("main"));
        state.set_local(read("x"), Some("main"));

        assert_eq!(work_branches(&state), [(1, strings(&["x"]))]);
    }
}
