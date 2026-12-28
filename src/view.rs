//! The view of a watch key. `kamaji follow` sends it to clients.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::core::artifacts::{Dated, Scope};
use crate::core::phase::Phase;
use crate::core::ticket::Tickets;
use crate::core::worktrees::{EndedWatch, WorktreeState};
use crate::forge::ci::CiStatus;
use crate::forge::event::EventKind;
use crate::forge::kind::ForgeKind;
use crate::forge::state::{MergeStatus, PrStage, PrState, PrsState};
use crate::report::{Row, RowSection, sentence, without_anchor};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct View {
    pub key: String,
    pub path: PathBuf,
    pub hub: bool,
    /// The path is the main worktree of the repo.
    #[serde(default)]
    pub main: bool,
    #[serde(default)]
    pub forge: ForgeKind,
    /// `None` with no watch.
    #[serde(default)]
    pub session: Option<String>,
    /// The ticket that all branches of the view share.
    pub ticket: Option<Ticket>,
    pub stack_count: usize,
    /// Oldest first.
    pub works: Vec<ViewWork>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Ticket {
    pub id: String,
    pub title: Option<String>,
    pub url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ViewWork {
    /// 0 for a worktree with no work, and for the hub.
    pub id: u64,
    /// The ticket that all branches of the work share, if the view has no ticket.
    pub ticket: Option<Ticket>,
    /// Like `spec` or `implement 3/7`.
    pub phase: Option<String>,
    pub artifacts: Vec<Artifact>,
    pub branches: Vec<Branch>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Branch {
    pub name: Option<String>,
    pub title: String,
    pub number: Option<u64>,
    /// The height among the open branches from the trunk to this branch, from 1, for an open branch
    /// of a stack of 2 or more. The branches of a fork can have the same height.
    pub position: Option<usize>,
    /// `merged` or `closed`.
    pub ended: Option<String>,
    /// The ticket of the branch, if its work and the view have no ticket.
    pub ticket: Option<Ticket>,
    pub pr_status: Vec<String>,
    pub rows: Vec<ViewRow>,
    pub artifacts: Vec<Artifact>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ViewRow {
    pub id: u64,
    pub section: RowSection,
    pub kind: String,
    pub what: String,
    pub result: Option<String>,
    pub url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Artifact {
    pub kind: String,
    pub target: String,
}

/// The config gives the name from the folder.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StoredArtifact {
    pub target: String,
    pub work: u64,
    /// The checked-out branch at the time of the record.
    pub branch: Option<String>,
}

const SHOWN_APPROVERS: usize = 3;

fn ticket_text(ticket: &Ticket) -> String {
    match &ticket.title {
        Some(title) => format!("[{}] {title}", ticket.id),
        None => ticket.id.clone(),
    }
}

/// In the layout of the band. A row has its id, which the report takes.
pub fn view_text(view: &View) -> String {
    let artifact_line = |artifact: &Artifact| format!("  {}  {}", artifact.kind, artifact.target);
    let one_work = view.works.len() == 1;
    let prefix = view.forge.pr_prefix();
    let mut lines: Vec<String> = view.ticket.iter().map(ticket_text).collect();
    let stack = (view.stack_count > 1).then(|| format!("stack of {}", view.stack_count));
    let phase = view
        .works
        .first()
        .filter(|_| one_work)
        .and_then(|work| work.phase.clone());
    let second: Vec<String> = stack.into_iter().chain(phase).collect();
    if !second.is_empty() {
        lines.push(second.join(" · "));
    }
    for work in &view.works {
        if !one_work {
            let parts: Vec<String> = [format!("work {}", work.id)]
                .into_iter()
                .chain(work.ticket.iter().map(ticket_text))
                .chain(work.phase.clone())
                .collect();
            lines.push(parts.join(" · "));
        }
        lines.extend(work.artifacts.iter().map(artifact_line));
        for branch in &work.branches {
            if let Some(ended) = &branch.ended {
                let number = branch
                    .number
                    .map(|number| format!(" {prefix}{number}"))
                    .unwrap_or_default();
                lines.push(format!("  PR  {ended} {}{number}", branch.title));
                continue;
            }
            let title = match &branch.position {
                Some(position) => format!("{position} {}", branch.title),
                None => branch.title.clone(),
            };
            let parts: Vec<String> = [title]
                .into_iter()
                .chain(branch.ticket.iter().map(ticket_text))
                .chain(branch.number.map(|number| format!("{prefix}{number}")))
                .chain(branch.pr_status.iter().cloned())
                .collect();
            lines.push(format!("  {}", parts.join(" · ")));
            for row in &branch.rows {
                let result = row
                    .result
                    .as_ref()
                    .map(|result| format!(" -> {result}"))
                    .unwrap_or_default();
                let url = row.url.as_ref().map(|url| format!("  {url}")).unwrap_or_default();
                lines.push(format!("    {}  {}  {}{result}{url}", row.id, row.kind, row.what));
            }
            lines.extend(branch.artifacts.iter().map(artifact_line));
        }
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// The branches come in stack order, after the ended branches that left the stack. A checked-out
/// branch that git-spice does not track comes last. With no stack, the checked-out branch has the
/// first PR. A PR or a row of a PR that no branch has gets a branch with no name. A row with no PR
/// goes to the checked-out branch, else to the first open branch of the stack. An ended branch has
/// no rows. A branch is in its work, else in the active work. A file of a branch that is not in the
/// view does not show.
pub fn compose(
    key: &str,
    worktree: &WorktreeState,
    dated: &[Dated],
    forge: &PrsState,
    rows: &[Row],
    drafts: &BTreeMap<String, String>,
    tickets: &Tickets,
) -> View {
    let ended_of = |name: &str| worktree.ended_watches.iter().rev().find(|ended| ended.branch == name);
    let mut branches: Vec<Branch> = worktree
        .ended_watches
        .iter()
        .filter(|ended| !worktree.stack.contains(&ended.branch))
        .map(|ended| empty_branch(Some(ended.branch.clone()), Some(ended.number)))
        .collect();
    let in_stack = worktree.stack.iter().map(|name| {
        let number = worktree.branch_prs.get(name).copied();
        empty_branch(Some(name.clone()), number.or(ended_of(name).map(|ended| ended.number)))
    });
    branches.extend(in_stack);
    // With other branches in the stack, git-spice does not track this one.
    let untracked = worktree.branch.as_ref().filter(|name| {
        !worktree.stack.is_empty() && !worktree.stack.contains(name) && worktree.work_of(name).is_some()
    });
    if let Some(name) = untracked.filter(|name| branches.iter().all(|branch| branch.name.as_ref() != Some(*name))) {
        branches.push(empty_branch(Some(name.clone()), None));
    }
    if branches.is_empty() {
        let number = worktree
            .prs
            .iter()
            .copied()
            .chain(rows.iter().filter_map(|row| row.number))
            .next();
        branches.push(empty_branch(worktree.branch.clone(), number));
    }
    let extra_numbers = worktree
        .prs
        .iter()
        .copied()
        .chain(rows.iter().filter_map(|row| row.number));
    for number in extra_numbers {
        if branches.iter().all(|branch| branch.number != Some(number)) {
            branches.push(empty_branch(None, Some(number)));
        }
    }
    let is_open_in_stack = |branch: &Branch| {
        let name = branch.name.as_ref();
        name.is_some_and(|name| worktree.stack.contains(name) && !worktree.ended_branches.contains(name))
    };
    let checked_out = branches
        .iter()
        .position(|branch| branch.name.is_some() && branch.name == worktree.branch)
        .or_else(|| branches.iter().position(is_open_in_stack))
        .unwrap_or(0);
    for row in rows {
        let index = match row.number {
            Some(number) => branches
                .iter()
                .position(|branch| branch.number == Some(number))
                .unwrap_or(checked_out),
            None => checked_out,
        };
        branches[index].rows.push(view_row(row));
    }
    for branch in &mut branches {
        let pr = branch.number.and_then(|number| forge.prs.get(&number.to_string()));
        // A new PR of the branch of an ended PR is live.
        let ended_watch = worktree
            .ended_watches
            .iter()
            .find(|ended| branch.name.as_ref() == Some(&ended.branch) && branch.number == Some(ended.number));
        let name = branch.name.as_deref();
        branch.title = pr
            .and_then(|pr| pr.title.clone())
            .or_else(|| ended_watch.and_then(|ended| ended.title.clone()))
            .or_else(|| name.and_then(|name| drafts.get(name).cloned()))
            .or_else(|| name.map(str::to_string))
            .or_else(|| {
                let number = branch.number?;
                Some(format!("{}{number}", worktree.forge.pr_prefix()))
            })
            .unwrap_or_default();
        branch.ended = ended_watch
            .map(|ended| ended.state.clone())
            .or_else(|| pr.and_then(ended_state));
        match branch.ended.is_some() {
            true => end_branch(branch, ended_watch, pr),
            false => {
                let is_conflict =
                    |name: &String| worktree.stack.contains(name) && worktree.conflict_tips.contains(name);
                let conflict = branch.name.as_ref().is_some_and(is_conflict);
                branch.pr_status = pr_status_parts(pr.unwrap_or(&PrState::default()), conflict);
                branch.rows.sort_by_key(|row| urgency(row.section));
                branch.artifacts.extend(pr.map(pr_artifacts).unwrap_or_default());
                let files = dated.iter().filter(|file| {
                    file.branch.is_some() && file.branch.as_deref() == name && is_branch_file_shown(file, pr)
                });
                branch.artifacts.extend(files.map(file_artifact));
            }
        }
    }
    let open_stack: Vec<&String> = worktree
        .stack
        .iter()
        .filter(|name| {
            let branch = branches.iter().find(|branch| branch.name.as_ref() == Some(*name));
            branch.is_some_and(|branch| branch.ended.is_none())
        })
        .collect();
    if open_stack.len() > 1 {
        for branch in &mut branches {
            branch.position = branch
                .name
                .as_ref()
                .filter(|name| open_stack.contains(name))
                .map(|name| {
                    let open_below = worktree.below(name).filter(|lower| open_stack.contains(lower));
                    open_below.count() + 1
                });
        }
    }
    let mut works = view_works(worktree, dated, branches);
    let ticket = place_tickets(worktree, &mut works, tickets);
    View {
        key: key.to_string(),
        path: worktree.path.clone(),
        hub: false,
        main: worktree.path == worktree.repo,
        forge: worktree.forge,
        session: None,
        ticket,
        stack_count: open_stack.len(),
        works,
    }
}

/// An ended branch is one line: its PR. It has no rows and no other artifacts.
fn end_branch(branch: &mut Branch, ended_watch: Option<&EndedWatch>, pr: Option<&PrState>) {
    branch.rows.clear();
    let url = ended_watch
        .map(|ended| ended.url.clone())
        .or_else(|| pr.and_then(|pr| pr.url.clone()));
    branch.artifacts = url.iter().map(|url| artifact("PR", &without_anchor(url))).collect();
}

fn ended_state(pr: &PrState) -> Option<String> {
    match pr.state? {
        PrStage::Opened => None,
        ended @ (PrStage::Merged | PrStage::Closed) => Some(ended.as_str().to_string()),
    }
}

/// Puts each branch into its work, else into the active work. A work with no branch and no
/// artifact does not show, but the active work does. An ended work keeps only the files with
/// `keep_after_end`.
fn view_works(worktree: &WorktreeState, dated: &[Dated], branches: Vec<Branch>) -> Vec<ViewWork> {
    let active_id = worktree.active_work().map_or(0, |work| work.id);
    let mut works: Vec<ViewWork> = match worktree.works.is_empty() {
        true => vec![empty_work(0, None)],
        false => worktree
            .works
            .iter()
            .map(|work| {
                let progress = worktree.progress.filter(|_| work.id == active_id);
                empty_work(work.id, phase_text(work.phase.clone(), progress))
            })
            .collect(),
    };
    let index_of = |id: u64| works.iter().position(|work| work.id == id).unwrap_or(works.len() - 1);
    let mut placed: Vec<(usize, Branch)> = Vec::new();
    for branch in branches {
        let id = branch
            .name
            .as_deref()
            .and_then(|name| worktree.work_of(name))
            .map_or(active_id, |work| work.id);
        placed.push((index_of(id), branch));
    }
    let entries: Vec<(usize, &Dated)> = dated
        .iter()
        .map(|entry| {
            let owner = entry.branch.as_deref().and_then(|branch| worktree.work_of(branch));
            (index_of(owner.map_or(entry.work, |work| work.id)), entry)
        })
        .collect();
    for (index, branch) in placed {
        works[index].branches.push(branch);
    }
    for (index, entry) in entries {
        let work = &works[index];
        let stored = worktree.works.iter().find(|stored| stored.id == work.id);
        let waits_for_child = stored.is_some_and(|stored| stored.waits_for_child);
        let ended = stored.is_some_and(|stored| stored.phase == Some(Phase::Done))
            || (!waits_for_child
                && !work.branches.is_empty()
                && work.branches.iter().all(|branch| branch.ended.is_some()));
        let is_shown = match entry.folder.scope {
            Scope::Work => !ended || entry.folder.keep_after_end,
            // The open branches of the work have their files.
            Scope::Branch => ended && entry.folder.keep_after_end && entry.branch.is_some(),
        };
        if is_shown {
            works[index].artifacts.push(file_artifact(entry));
        }
    }
    works.retain(|work| work.id == active_id || !work.branches.is_empty() || !work.artifacts.is_empty());
    works
}

/// The ticket goes to the highest level that all branches below it share: the view, the work, or
/// the branch. A saved ticket counts also for a work with no branch. Returns the ticket of the view.
fn place_tickets(worktree: &WorktreeState, works: &mut [ViewWork], tickets: &Tickets) -> Option<Ticket> {
    let ticket_of = |id: String| {
        let title = worktree
            .works
            .iter()
            .rev()
            .filter(|work| tickets.title_id(work).as_ref() == Some(&id))
            .find_map(|work| work.ticket_title.clone());
        tickets.ticket(id, title)
    };
    let ids_of = |work: &ViewWork| -> Vec<Option<String>> {
        let stored = worktree.works.iter().find(|stored| stored.id == work.id);
        match work.branches.is_empty() {
            true => tickets.saved_id(stored).into_iter().map(Some).collect(),
            false => {
                let branches = work.branches.iter();
                branches
                    .map(|branch| tickets.id_of(stored, branch.name.as_deref()))
                    .collect()
            }
        }
    };
    let shared = |ids: &[Option<String>]| -> Option<String> {
        let first = ids.first()?.as_ref()?;
        ids.iter().all(|id| id.as_ref() == Some(first)).then(|| first.clone())
    };
    let ids: Vec<Vec<Option<String>>> = works.iter().map(ids_of).collect();
    if let Some(id) = shared(&ids.concat()) {
        return Some(ticket_of(id));
    }
    for (work, ids) in works.iter_mut().zip(ids) {
        match shared(&ids) {
            Some(id) => work.ticket = Some(ticket_of(id)),
            None => {
                for (branch, id) in work.branches.iter_mut().zip(ids) {
                    branch.ticket = id.map(ticket_of);
                }
            }
        }
    }
    None
}

/// `progress` is of the phase that it is stored with.
pub(crate) fn phase_text(phase: Option<Phase>, progress: Option<(u32, u32)>) -> Option<String> {
    let name = String::from(phase?);
    match progress {
        Some((done, total)) => Some(format!("{name} {done}/{total}")),
        None => Some(name),
    }
}

fn empty_work(id: u64, phase: Option<String>) -> ViewWork {
    ViewWork {
        id,
        ticket: None,
        phase,
        artifacts: Vec::new(),
        branches: Vec::new(),
    }
}

/// One branch for each PR and for each CI run of the trunk, in the order of their first row.
/// Only a PR of the user has a status.
pub fn compose_hub(key: &str, path: &Path, forge: ForgeKind, rows: &[Row], own: &PrsState) -> View {
    let mut branches: Vec<Branch> = Vec::new();
    for row in rows {
        let trunk = match (row.number, &row.event) {
            (None, Some(event)) if event.kind == EventKind::TrunkFailed => Some(event.branch.clone()),
            _ => None,
        };
        let found = branches
            .iter()
            .position(|branch| (branch.number, &branch.name) == (row.number, &trunk));
        let index = match found {
            Some(index) => index,
            None => {
                let pr = row.number.and_then(|number| own.prs.get(&number.to_string()));
                let pr_url = pr
                    .and_then(|pr| pr.url.clone())
                    .or_else(|| row.number.and(row.url.as_deref().map(without_anchor)));
                let artifacts = match (&trunk, row.number) {
                    (Some(_), _) => row.url.iter().map(|url| artifact("ci", url)).collect(),
                    (None, Some(_)) => pr_url.iter().map(|url| artifact("PR", url)).collect(),
                    (None, None) => Vec::new(),
                };
                let title = row
                    .title
                    .clone()
                    .or_else(|| pr.and_then(|pr| pr.title.clone()))
                    .or_else(|| trunk.clone())
                    .or_else(|| row.number.map(|number| format!("{}{number}", forge.pr_prefix())))
                    .unwrap_or_else(|| OTHER.to_string());
                branches.push(Branch {
                    name: trunk,
                    title,
                    number: row.number,
                    position: None,
                    ended: None,
                    ticket: None,
                    pr_status: pr.map(|pr| pr_status_parts(pr, false)).unwrap_or_default(),
                    rows: Vec::new(),
                    artifacts,
                });
                branches.len() - 1
            }
        };
        branches[index].rows.push(view_row(row));
    }
    for branch in &mut branches {
        branch.rows.sort_by_key(|row| urgency(row.section));
    }
    View {
        key: key.to_string(),
        path: path.to_path_buf(),
        hub: true,
        main: true,
        forge,
        session: None,
        ticket: None,
        stack_count: 0,
        works: vec![ViewWork {
            branches,
            ..empty_work(0, None)
        }],
    }
}

/// The title of the hub entry of the rows with no PR and no CI run of the trunk.
const OTHER: &str = "Other";

/// A merged or closed PR has only its state.
fn pr_status_parts(pr: &PrState, local_conflict: bool) -> Vec<String> {
    if let Some(state) = ended_state(pr) {
        return vec![state];
    }
    let approvers = pr.approved_by.as_deref().unwrap_or_default();
    let approvals = match approvers.len() {
        0 => None,
        count if count > SHOWN_APPROVERS => Some(format!(
            "approved by {} +{}",
            approvers[..SHOWN_APPROVERS].join(", "),
            count - SHOWN_APPROVERS
        )),
        _ => Some(format!("approved by {}", approvers.join(", "))),
    };
    let running = pr.ci.as_ref().is_some_and(|ci| ci.status == CiStatus::Running);
    [
        (pr.draft == Some(true)).then(|| "draft".to_string()),
        (pr.merge_status == Some(MergeStatus::Mergeable)).then(|| "ready to merge".to_string()),
        approvals,
        local_conflict.then(|| "local conflict".to_string()),
        running.then(|| "CI running".to_string()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// A file of a branch with an open PR shows only if it is newer than the last change of the PR text:
/// the user edits the file again.
fn is_branch_file_shown(file: &Dated, pr: Option<&PrState>) -> bool {
    match pr {
        Some(pr) => file.modified > pr.text_changed_at,
        None => true,
    }
}

fn file_artifact(file: &Dated) -> Artifact {
    artifact(&file.folder.name, &file.target)
}

fn artifact(kind: &str, target: &str) -> Artifact {
    Artifact {
        kind: kind.to_string(),
        target: target.to_string(),
    }
}

fn empty_branch(name: Option<String>, number: Option<u64>) -> Branch {
    Branch {
        name,
        title: String::new(),
        number,
        position: None,
        ended: None,
        ticket: None,
        pr_status: Vec::new(),
        rows: Vec::new(),
        artifacts: Vec::new(),
    }
}

fn pr_artifacts(pr: &PrState) -> Vec<Artifact> {
    let Some(url) = pr.url.as_deref().map(without_anchor).filter(|url| !url.is_empty()) else {
        return Vec::new();
    };
    let ci = pr
        .ci_url
        .as_deref()
        .filter(|_| ended_state(pr).is_none())
        .filter(|_| pr.ci.as_ref().is_some_and(|ci| ci.status != CiStatus::Passed))
        .map(|url| artifact("ci", url));
    [Some(artifact("PR", &url)), ci].into_iter().flatten().collect()
}

fn view_row(row: &Row) -> ViewRow {
    let what = match (&row.what, &row.event) {
        (Some(what), _) => what.clone(),
        (None, Some(event)) => sentence(event),
        (None, None) => String::new(),
    };
    ViewRow {
        id: row.n,
        section: row.section,
        kind: row
            .event
            .as_ref()
            .map_or("agent", |event| row_kind(event.kind))
            .to_string(),
        what,
        result: Some(row.result.clone()).filter(|result| !result.is_empty()),
        url: row.url.clone().filter(|url| !url.is_empty()),
    }
}

fn row_kind(kind: EventKind) -> &'static str {
    match kind {
        EventKind::Comment | EventKind::OwnComment | EventKind::Unaddressed => "comment",
        EventKind::Ci | EventKind::TrunkFailed | EventKind::NoCi => "ci",
        EventKind::Approved | EventKind::Unapproved | EventKind::Todo => "review",
        EventKind::Resolved => "thread",
        EventKind::Pushed => "commits",
        EventKind::Conflict => "conflict",
        EventKind::Opened => "PR",
        EventKind::Reaction => "reaction",
        EventKind::PullBlocked => "pull",
        EventKind::Notice => "notice",
        EventKind::Draft
        | EventKind::Ready
        | EventKind::Title
        | EventKind::Description
        | EventKind::Labels
        | EventKind::Mergeable
        | EventKind::Merged
        | EventKind::Closed
        | EventKind::Assigned
        | EventKind::Unassigned => "status",
    }
}

fn urgency(section: RowSection) -> u8 {
    match section {
        RowSection::NeedsYou => 0,
        RowSection::Agent => 1,
        RowSection::Info => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::core::worktrees::Work;
    use crate::forge::ci::{CiId, CiResult};
    use crate::forge::event::Event;

    const PR_URL: &str = "https://g/a/b/-/merge_requests/410";

    /// Each branch is on top of the branch before it.
    fn worktree(stack: &[&str], branch_prs: &[(&str, u64)]) -> WorktreeState {
        WorktreeState {
            stack: stack.iter().map(|name| name.to_string()).collect(),
            parents: stack
                .windows(2)
                .map(|pair| (pair[1].to_string(), pair[0].to_string()))
                .collect(),
            prs: branch_prs.iter().map(|(_, number)| *number).collect(),
            branch_prs: branch_prs
                .iter()
                .map(|(name, number)| (name.to_string(), *number))
                .collect(),
            works: vec![work(1, stack, None)],
            ..WorktreeState::new(
                "/r-wt".into(),
                "/r".into(),
                stack.last().map(|name| name.to_string()),
                "app".into(),
                &[],
            )
        }
    }

    fn work(id: u64, branches: &[&str], ticket_title: Option<&str>) -> Work {
        Work {
            id,
            branches: branches.iter().map(|name| name.to_string()).collect(),
            ticket_title: ticket_title.map(str::to_string),
            kind: Some("change".into()),
            ..Work::default()
        }
    }

    fn forge(number: u64, pr: PrState) -> PrsState {
        PrsState {
            prs: BTreeMap::from([(number.to_string(), pr)]),
            ..PrsState::default()
        }
    }

    fn open_pr(ci: Option<(u64, CiStatus)>) -> PrState {
        PrState {
            state: Some(PrStage::Opened),
            title: Some("Extract repo".into()),
            url: Some(PR_URL.into()),
            ci: ci.map(|(id, status)| CiResult {
                id: CiId::new(id),
                status,
            }),
            ci_url: ci.map(|(id, _)| format!("https://g/a/b/-/pipelines/{id}")),
            ..PrState::default()
        }
    }

    fn dated(target: &str, work: u64, branch: Option<&str>, modified: i64) -> Dated {
        let mut config = Config::with_workflow();
        config.artifacts.root = "/ai/{repo}".to_string();
        let folders = config.artifact_folders();
        Dated {
            folder: folders.find(target).unwrap().clone(),
            target: target.into(),
            work,
            branch: branch.map(str::to_string),
            modified,
        }
    }

    fn event(kind: EventKind, number: Option<u64>) -> Event {
        Event::new(
            kind,
            number,
            None,
            "https://g/a/b/-/pipelines/9",
            "bob",
            "fix it",
            "main",
        )
    }

    fn row(n: u64, section: RowSection, number: Option<u64>, event: Option<Event>) -> Row {
        Row {
            n,
            section,
            number,
            title: None,
            url: None,
            event,
            what: None,
            result: String::new(),
            since: None,
        }
    }

    fn kinds(artifacts: &[Artifact]) -> Vec<&str> {
        artifacts.iter().map(|artifact| artifact.kind.as_str()).collect()
    }

    fn no_drafts() -> BTreeMap<String, String> {
        BTreeMap::new()
    }

    fn tickets() -> Tickets {
        let mut config = Config::default();
        config.branch.format = serde_json::from_value("{ticket-id}-{slug}".into()).unwrap();
        config.ticket.url = Some("https://t/{id}".to_string());
        config.ticket.placeholder = Some("APP-0".to_string());
        config.tickets()
    }

    fn plain(worktree: &WorktreeState, forge: &PrsState, rows: &[Row]) -> View {
        compose("app", worktree, &[], forge, rows, &no_drafts(), &tickets())
    }

    fn branches(view: &View) -> Vec<&Branch> {
        view.works.iter().flat_map(|work| &work.branches).collect()
    }

    fn ticket(id: &str, title: Option<&str>) -> Option<Ticket> {
        Some(Ticket {
            id: id.to_string(),
            title: title.map(str::to_string),
            url: Some(format!("https://t/{id}")),
        })
    }

    #[test]
    fn view_phase_has_the_progress_of_the_active_work_only() {
        let at = |phase, progress| {
            let mut worktree = WorktreeState {
                progress,
                ..worktree(&["APP-1-x"], &[])
            };
            worktree.works[0].phase = phase;
            plain(&worktree, &PrsState::default(), &[]).works[0].phase.clone()
        };

        let implement = Some(Phase::Workflow("implement".into()));
        assert_eq!(at(implement.clone(), Some((3, 7))).as_deref(), Some("implement 3/7"));
        assert_eq!(at(implement, None).as_deref(), Some("implement"));
        assert_eq!(at(Some(Phase::Watching), None).as_deref(), Some("watching"));
        assert_eq!(at(None, Some((3, 7))), None);
    }

    #[test]
    fn one_work_has_its_artifacts_its_numbered_branches_and_the_shared_ticket() {
        let worktree = WorktreeState {
            works: vec![work(1, &["APP-1-x", "APP-1-y"], Some("Retry requests"))],
            ..worktree(&["APP-1-x", "APP-1-y"], &[("APP-1-x", 410)])
        };
        let forge = forge(410, open_pr(Some((7, CiStatus::Running))));
        let recorded = [
            dated("/ai/app/specs/spec.md", 1, None, 1),
            dated("/ai/app/reviews/review.md", 1, None, 2),
        ];

        let view = compose("app", &worktree, &recorded, &forge, &[], &no_drafts(), &tickets());

        assert_eq!(view.ticket, ticket("APP-1", Some("Retry requests")));
        assert_eq!(view.stack_count, 2);
        assert_eq!(view.works.len(), 1);
        let work = &view.works[0];
        assert_eq!(
            work.artifacts,
            [
                artifact("spec", "/ai/app/specs/spec.md"),
                artifact("review", "/ai/app/reviews/review.md")
            ]
        );
        let positions: Vec<Option<usize>> = work.branches.iter().map(|branch| branch.position).collect();
        assert_eq!(positions, [Some(1), Some(2)]);
        assert_eq!(
            work.branches[0].artifacts,
            [artifact("PR", PR_URL), artifact("ci", "https://g/a/b/-/pipelines/7")]
        );
        assert_eq!(work.branches[1].ticket, None);
    }

    /// Branches 1-2-3-4-5, and 3a on top of 3, with the checked-out branch 5.
    fn fork(ended: &[&str]) -> WorktreeState {
        let parents = [("2", "1"), ("3", "2"), ("3a", "3"), ("4", "3"), ("5", "4")];
        let mut worktree = worktree(&["1", "2", "3", "3a", "4", "5"], &[]);
        worktree.parents = parents
            .map(|(name, lower)| (name.to_string(), lower.to_string()))
            .into();
        worktree.ended_branches = ended.iter().map(|name| name.to_string()).collect();
        worktree.ended_watches = ended
            .iter()
            .zip(1..)
            .map(|(name, number)| self::ended(name, number))
            .collect();
        worktree
    }

    #[test]
    fn the_branches_on_both_sides_of_a_fork_have_the_same_place() {
        let positions = |ended: &[&str]| {
            let view = plain(&fork(ended), &PrsState::default(), &[]);
            let positions: Vec<Option<usize>> = branches(&view).iter().map(|branch| branch.position).collect();
            (positions, view.stack_count)
        };

        assert_eq!(
            positions(&[]),
            (vec![Some(1), Some(2), Some(3), Some(4), Some(4), Some(5)], 6)
        );
        assert_eq!(
            positions(&["1", "2"]),
            (vec![None, None, Some(1), Some(2), Some(2), Some(3)], 4)
        );
    }

    #[test]
    fn each_tree_of_the_stack_has_its_own_places() {
        let mut worktree = worktree(&["4", "5", "3a"], &[]);
        worktree.parents = [("5".to_string(), "4".to_string())].into();

        let view = plain(&worktree, &PrsState::default(), &[]);

        let positions: Vec<Option<usize>> = branches(&view).iter().map(|branch| branch.position).collect();
        assert_eq!((positions, view.stack_count), (vec![Some(1), Some(2), Some(1)], 3));
    }

    #[test]
    fn an_untracked_checked_out_branch_shows_next_to_the_stack_of_an_older_work() {
        let worktree = WorktreeState {
            branch: Some("loose".to_string()),
            works: vec![work(1, &["3a"], None), work(2, &["loose"], None)],
            ..worktree(&["3a"], &[("3a", 6)])
        };

        let view = plain(
            &worktree,
            &PrsState::default(),
            &[row(1, RowSection::NeedsYou, None, None)],
        );

        let shown: Vec<(Option<&str>, usize)> = branches(&view)
            .into_iter()
            .map(|branch| (branch.name.as_deref(), branch.rows.len()))
            .collect();
        assert_eq!(shown, [(Some("3a"), 0), (Some("loose"), 1)]);
    }

    #[test]
    fn a_local_conflict_shows_on_the_branch_whose_test_found_it() {
        let worktree = WorktreeState {
            conflict: vec!["f".to_string()],
            conflict_tips: vec!["3a".to_string()],
            ..fork(&[])
        };

        let view = plain(&worktree, &PrsState::default(), &[]);

        let with_conflict: Vec<Option<&str>> = branches(&view)
            .into_iter()
            .filter(|branch| branch.pr_status == ["local conflict"])
            .map(|branch| branch.name.as_deref())
            .collect();
        assert_eq!(with_conflict, [Some("3a")]);
    }

    #[test]
    fn a_row_with_no_pr_goes_to_the_first_open_branch_on_a_detached_head() {
        let worktree = WorktreeState {
            branch: None,
            ..fork(&["1", "2"])
        };

        let view = plain(
            &worktree,
            &PrsState::default(),
            &[row(1, RowSection::NeedsYou, None, None)],
        );

        let with_rows: Vec<Option<&str>> = branches(&view)
            .into_iter()
            .filter(|branch| !branch.rows.is_empty())
            .map(|branch| branch.name.as_deref())
            .collect();
        assert_eq!(with_rows, [Some("3")]);
    }

    #[test]
    fn two_works_have_their_own_artifacts_and_branches() {
        let worktree = WorktreeState {
            works: vec![work(1, &["APP-1-x"], None), work(2, &["APP-1-y", "APP-1-z"], None)],
            ..worktree(&["APP-1-x", "APP-1-y", "APP-1-z"], &[])
        };
        let recorded = [
            dated("/ai/app/specs/s.md", 1, None, 1),
            dated("/ai/app/plans/p.md", 2, None, 2),
            dated("/ai/app/prs/d.md", 1, Some("APP-1-y"), 3),
        ];

        let view = compose(
            "app",
            &worktree,
            &recorded,
            &PrsState::default(),
            &[],
            &no_drafts(),
            &tickets(),
        );

        let summary: Vec<(u64, Vec<&str>, Vec<&str>)> = view
            .works
            .iter()
            .map(|work| {
                let names = work
                    .branches
                    .iter()
                    .filter_map(|branch| branch.name.as_deref())
                    .collect();
                (work.id, kinds(&work.artifacts), names)
            })
            .collect();
        assert_eq!(
            summary,
            [
                (1, vec!["spec"], vec!["APP-1-x"]),
                (2, vec!["plan"], vec!["APP-1-y", "APP-1-z"])
            ]
        );
        assert_eq!(
            kinds(&view.works[1].branches[0].artifacts),
            ["pr-draft"],
            "the work of its branch"
        );
        assert_eq!(view.stack_count, 3);
    }

    #[test]
    fn a_ticket_goes_to_the_highest_level_that_all_branches_below_share() {
        let worktree = WorktreeState {
            works: vec![
                work(1, &["APP-1-x", "APP-1-y"], Some("Add login")),
                work(2, &["APP-2-z", "w"], None),
            ],
            ..worktree(&["APP-1-x", "APP-1-y", "APP-2-z", "w"], &[])
        };

        let view = compose(
            "app",
            &worktree,
            &[],
            &PrsState::default(),
            &[],
            &no_drafts(),
            &tickets(),
        );

        assert_eq!(view.ticket, None);
        assert_eq!(view.works[0].ticket, ticket("APP-1", Some("Add login")));
        assert_eq!(view.works[1].ticket, None);
        let tickets: Vec<&Option<Ticket>> = view.works[1].branches.iter().map(|branch| &branch.ticket).collect();
        assert_eq!(tickets, [&ticket("APP-2", None), &None]);
    }

    fn view_with_saved(first: Option<&str>, second: Option<&str>) -> View {
        let saved = |work: Work, id: Option<&str>| Work {
            ticket: id.map(str::to_string),
            ..work
        };
        let worktree = WorktreeState {
            works: vec![
                saved(work(1, &["APP-1-x"], Some("Add login")), first),
                saved(work(2, &["APP-2-y"], None), second),
            ],
            ..worktree(&["APP-1-x", "APP-2-y"], &[])
        };
        plain(&worktree, &PrsState::default(), &[])
    }

    #[test]
    fn a_saved_ticket_comes_before_the_id_in_the_branch() {
        let two = view_with_saved(Some("123"), None);
        let same = view_with_saved(None, Some("APP-1"));

        assert_eq!(two.ticket, None);
        assert_eq!(two.works[0].ticket, ticket("123", Some("Add login")));
        assert_eq!(two.works[1].ticket, ticket("APP-2", None));
        assert_eq!(
            same.ticket,
            ticket("APP-1", Some("Add login")),
            "the title of the first branch"
        );
    }

    #[test]
    fn the_newest_title_of_a_ticket_wins() {
        let saved = |id: u64, branch: &str, title: Option<&str>| Work {
            ticket: Some("7".to_string()),
            ..work(id, &[branch], title)
        };
        let worktree = WorktreeState {
            works: vec![
                saved(1, "x", Some("Old")),
                saved(2, "y", Some("New")),
                saved(3, "z", None),
            ],
            ..worktree(&["x", "y", "z"], &[])
        };

        let view = plain(&worktree, &PrsState::default(), &[]);

        assert_eq!(view.ticket, ticket("7", Some("New")));
    }

    #[test]
    fn a_saved_placeholder_id_is_no_ticket() {
        let view = view_with_saved(Some("APP-0"), None);

        assert_eq!(view.works[0].ticket, ticket("APP-1", None));
    }

    #[test]
    fn a_work_with_a_saved_ticket_and_no_branch_shows_it() {
        let saved = |id: u64, branches: &[&str], ticket: &str| Work {
            ticket: Some(ticket.to_string()),
            ..work(id, branches, None)
        };
        let new = WorktreeState {
            works: vec![saved(1, &[], "123")],
            ..worktree(&[], &[])
        };
        let second = WorktreeState {
            works: vec![saved(1, &["x"], "123"), saved(2, &[], "124")],
            ..worktree(&["x"], &[])
        };

        let new = plain(&new, &PrsState::default(), &[]);
        let second = plain(&second, &PrsState::default(), &[]);

        assert_eq!(new.ticket, ticket("123", None));
        assert_eq!(second.ticket, None);
        assert_eq!(second.works[0].ticket, ticket("123", None));
        assert_eq!(second.works[1].ticket, ticket("124", None));
    }

    #[test]
    fn a_work_of_an_older_state_file_has_the_ticket_of_its_branch() {
        let work = serde_json::json!({"id": 1, "started_at": 0, "branches": ["APP-1-x"], "ticket_title": "Add login"});
        let worktree = WorktreeState {
            works: vec![serde_json::from_value(work).unwrap()],
            ..worktree(&["APP-1-x"], &[])
        };

        let view = plain(&worktree, &PrsState::default(), &[]);

        assert_eq!(view.ticket, ticket("APP-1", Some("Add login")));
    }

    fn ended(branch: &str, number: u64) -> EndedWatch {
        EndedWatch {
            branch: branch.into(),
            number,
            title: Some("Extract repo".into()),
            url: format!("{PR_URL}#note_1"),
            state: "merged".into(),
            stack: vec![branch.into()],
        }
    }

    #[test]
    fn an_ended_work_keeps_its_kept_kinds_and_its_pr_line() {
        let worktree = WorktreeState {
            ended_watches: vec![ended("APP-1-x", 410)],
            works: vec![work(1, &["APP-1-x"], None), work(2, &["APP-2-y"], None)],
            ..worktree(&["APP-2-y"], &[])
        };
        let recorded = [
            dated("/ai/app/specs/spec.md", 1, None, 1),
            dated("/ai/app/reviews/review.md", 1, None, 2),
            dated("/ai/app/handoffs/handoff.md", 1, None, 3),
            dated("/ai/app/prs/draft.md", 1, Some("APP-1-x"), 4),
        ];
        let rows = [row(
            1,
            RowSection::Info,
            Some(410),
            Some(event(EventKind::Merged, Some(410))),
        )];

        let view = compose(
            "app",
            &worktree,
            &recorded,
            &PrsState::default(),
            &rows,
            &no_drafts(),
            &tickets(),
        );

        assert_eq!(view.stack_count, 1);
        let ended = &view.works[0];
        assert_eq!(ended.artifacts, [artifact("spec", "/ai/app/specs/spec.md")]);
        let branch = &ended.branches[0];
        assert_eq!(
            (
                branch.title.as_str(),
                branch.number,
                branch.ended.as_deref(),
                branch.position
            ),
            ("Extract repo", Some(410), Some("merged"), None)
        );
        assert!(branch.rows.is_empty());
        assert_eq!(branch.artifacts, [artifact("PR", PR_URL)]);
        assert_eq!(view.works[1].branches[0].name.as_deref(), Some("APP-2-y"));
    }

    #[test]
    fn a_merged_work_that_waits_for_a_child_shows_its_files() {
        let review = "/ai/app/reviews/review.md";
        let shown = |waits_for_child: bool| {
            let worktree = WorktreeState {
                ended_watches: vec![ended("APP-1-x", 410)],
                works: vec![Work {
                    waits_for_child,
                    ..work(1, &["APP-1-x"], None)
                }],
                ..worktree(&[], &[])
            };
            let files = [dated(review, 1, None, 1)];
            let prs = PrsState::default();
            let view = compose("app", &worktree, &files, &prs, &[], &no_drafts(), &tickets());
            view.works[0].artifacts.clone()
        };

        assert_eq!(shown(true), [artifact("review", review)]);
        assert_eq!(shown(false), []);
    }

    #[test]
    fn an_ended_work_shows_a_kept_file_of_its_branch() {
        let worktree = WorktreeState {
            ended_watches: vec![ended("APP-1-x", 410)],
            works: vec![work(1, &["APP-1-x"], None), work(2, &["APP-2-y"], None)],
            ..worktree(&["APP-2-y"], &[])
        };
        let mut kept = dated("/ai/app/prs/draft.md", 1, Some("APP-1-x"), 4);
        std::sync::Arc::make_mut(&mut kept.folder).keep_after_end = true;

        let view = compose(
            "app",
            &worktree,
            &[kept],
            &PrsState::default(),
            &[],
            &no_drafts(),
            &tickets(),
        );

        assert_eq!(view.works[0].artifacts, [artifact("pr-draft", "/ai/app/prs/draft.md")]);
    }

    #[test]
    fn a_done_work_with_no_branch_left_keeps_only_its_kept_kinds() {
        let worktree = WorktreeState {
            works: vec![
                Work {
                    phase: Some(Phase::Done),
                    ..work(1, &["APP-1-x"], None)
                },
                work(2, &["APP-2-y"], None),
            ],
            ..worktree(&["APP-2-y"], &[])
        };
        let recorded = [
            dated("/ai/app/specs/spec.md", 1, None, 1),
            dated("/ai/app/reviews/review.md", 1, None, 2),
        ];

        let view = compose(
            "app",
            &worktree,
            &recorded,
            &PrsState::default(),
            &[],
            &no_drafts(),
            &tickets(),
        );

        assert_eq!(view.works[0].artifacts, [artifact("spec", "/ai/app/specs/spec.md")]);
    }

    #[test]
    fn ended_branch_in_the_stack_takes_the_ended_watch_and_loses_its_number() {
        let worktree = WorktreeState {
            ended_watches: vec![ended("APP-1-x", 410)],
            ..worktree(&["APP-1-x", "APP-1-y"], &[("APP-1-x", 410)])
        };

        let view = plain(&worktree, &PrsState::default(), &[]);

        let all = branches(&view);
        assert_eq!(
            (all[0].title.as_str(), all[0].ended.as_deref(), all[0].position),
            ("Extract repo", Some("merged"), None)
        );
        assert_eq!(all[0].artifacts, [artifact("PR", PR_URL)]);
        assert_eq!((all[1].position, view.stack_count), (None, 1));
    }

    #[test]
    fn merged_pr_with_no_ended_watch_is_an_ended_branch_with_its_link() {
        let merged = PrState {
            state: Some(PrStage::Merged),
            ..open_pr(Some((7, CiStatus::Failed)))
        };

        let view = plain(&worktree(&["a/x"], &[("a/x", 410)]), &forge(410, merged), &[]);

        let branch = branches(&view)[0];
        assert_eq!(branch.ended.as_deref(), Some("merged"));
        assert_eq!(branch.artifacts, [artifact("PR", PR_URL)]);
    }

    #[test]
    fn new_pr_of_an_ended_branch_is_live() {
        let worktree = WorktreeState {
            ended_watches: vec![ended("a/x", 409)],
            ..worktree(&["a/x", "a/y"], &[("a/x", 410)])
        };

        let view = plain(&worktree, &forge(410, open_pr(None)), &[]);

        let branch = branches(&view)[0];
        assert_eq!((branch.number, branch.ended.is_none()), (Some(410), true));
    }

    #[test]
    fn pr_draft_shows_if_its_file_is_newer_than_the_pr_text() {
        let worktree = worktree(&["a/x"], &[("a/x", 410)]);
        let forge = forge(
            410,
            PrState {
                text_changed_at: 100,
                ..open_pr(None)
            },
        );
        let kinds_at = |modified: i64| {
            let recorded = [dated("/ai/app/prs/draft.md", 1, Some("a/x"), modified)];
            let view = compose("app", &worktree, &recorded, &forge, &[], &no_drafts(), &tickets());
            kinds(&branches(&view)[0].artifacts).join(" ")
        };
        let no_pr = super::tests::worktree(&["a/x"], &[]);
        let recorded = [dated("/ai/app/prs/draft.md", 1, Some("a/x"), 1)];

        let without_pr = compose(
            "app",
            &no_pr,
            &recorded,
            &PrsState::default(),
            &[],
            &no_drafts(),
            &tickets(),
        );

        assert_eq!(kinds(&branches(&without_pr)[0].artifacts), ["pr-draft"]);
        assert_eq!(kinds_at(50), "PR");
        assert_eq!(kinds_at(150), "PR pr-draft");
    }

    #[test]
    fn pr_draft_of_a_branch_that_is_not_in_the_view_is_hidden() {
        let worktree = worktree(&["a/x"], &[]);
        let recorded = [dated("/ai/app/prs/draft.md", 1, Some("a/gone"), 1)];

        let view = compose(
            "app",
            &worktree,
            &recorded,
            &PrsState::default(),
            &[],
            &no_drafts(),
            &tickets(),
        );

        assert!(view.works.iter().all(|work| work.artifacts.is_empty()));
        assert!(branches(&view).iter().all(|branch| branch.artifacts.is_empty()));
    }

    #[test]
    fn branch_with_no_pr_uses_the_branch_name() {
        let worktree = worktree(&["a/sync"], &[]);

        let plain_view = plain(&worktree, &PrsState::default(), &[]);
        let drafts = BTreeMap::from([("a/sync".to_string(), "Show sync".to_string())]);
        let drafted = compose("app", &worktree, &[], &PrsState::default(), &[], &drafts, &tickets());

        let branch = branches(&plain_view)[0];
        assert_eq!(
            (branch.title.as_str(), branch.number, branch.position),
            ("a/sync", None, None)
        );
        assert!(branch.artifacts.is_empty());
        assert_eq!(branches(&drafted)[0].title, "Show sync");
    }

    #[test]
    fn worktree_with_no_work_has_one_view_work() {
        let worktree = WorktreeState {
            branch: Some("main".into()),
            works: Vec::new(),
            ..worktree(&[], &[])
        };
        let rows = [row(
            1,
            RowSection::NeedsYou,
            Some(5),
            Some(event(EventKind::Comment, Some(5))),
        )];

        let view = plain(&worktree, &PrsState::default(), &rows);

        assert_eq!(view.works.len(), 1);
        assert_eq!(view.works[0].id, 0);
        let branch = branches(&view)[0];
        assert_eq!(
            (branch.name.as_deref(), branch.number, branch.rows.len()),
            (Some("main"), Some(5), 1)
        );
    }

    #[test]
    fn passed_ci_is_hidden() {
        let worktree = worktree(&["a/x"], &[("a/x", 410)]);
        let passed = plain(&worktree, &forge(410, open_pr(Some((7, CiStatus::Passed)))), &[]);
        let failed = plain(&worktree, &forge(410, open_pr(Some((7, CiStatus::Failed)))), &[]);

        assert_eq!(kinds(&branches(&passed)[0].artifacts), ["PR"]);
        assert_eq!(kinds(&branches(&failed)[0].artifacts), ["PR", "ci"]);
    }

    #[test]
    fn rows_go_to_their_branch_needs_you_first() {
        let worktree = worktree(&["a/x", "a/y"], &[("a/x", 410), ("a/y", 411)]);
        let agent = Row {
            what: Some("Fixed lint".into()),
            ..row(3, RowSection::Agent, Some(411), None)
        };
        let rows = [
            row(1, RowSection::Info, Some(410), Some(event(EventKind::Ci, Some(410)))),
            row(
                2,
                RowSection::NeedsYou,
                Some(410),
                Some(event(EventKind::Comment, Some(410))),
            ),
            agent,
        ];

        let view = plain(&worktree, &PrsState::default(), &rows);

        let all = branches(&view);
        let first: Vec<(u64, RowSection, &str)> = all[0]
            .rows
            .iter()
            .map(|row| (row.id, row.section, row.kind.as_str()))
            .collect();
        assert_eq!(
            first,
            [(2, RowSection::NeedsYou, "comment"), (1, RowSection::Info, "ci")]
        );
        assert_eq!(all[0].rows[0].what, "@bob: \"fix it\"");
        let second = &all[1].rows[0];
        assert_eq!((second.kind.as_str(), second.what.as_str()), ("agent", "Fixed lint"));
    }

    #[test]
    fn view_text_has_the_layout_of_the_band() {
        let mut worktree = WorktreeState {
            works: vec![work(1, &["APP-1-x"], Some("Add login")), work(2, &["APP-1-y"], None)],
            ended_watches: vec![ended("APP-1-x", 40)],
            ..worktree(&["APP-1-y", "APP-1-z"], &[])
        };
        worktree.works[1].phase = Some(Phase::Workflow("plan".into()));
        let recorded = [dated("/ai/app/plans/p.md", 2, None, 1)];

        let view = compose(
            "app",
            &worktree,
            &recorded,
            &PrsState::default(),
            &[],
            &no_drafts(),
            &tickets(),
        );

        assert_eq!(
            view_text(&view),
            "[APP-1] Add login\nstack of 2\nwork 1\n  PR  merged Extract repo !40\nwork 2 · plan\n  plan  /ai/app/plans/p.md\n  1 APP-1-y\n  2 APP-1-z\n"
        );
    }

    #[test]
    fn a_pr_of_github_has_a_hash_before_its_number() {
        let worktree = WorktreeState {
            forge: ForgeKind::Github,
            ..worktree(&["a", "b"], &[("a", 7)])
        };

        let view = compose(
            "app",
            &worktree,
            &[],
            &PrsState::default(),
            &[],
            &no_drafts(),
            &tickets(),
        );

        assert_eq!(view_text(&view), "stack of 2\n  1 a · #7\n  2 b\n");
    }

    #[test]
    fn status_parts_lists_the_parts() {
        let open = PrState {
            draft: Some(true),
            merge_status: Some(MergeStatus::Mergeable),
            approved_by: Some(["a", "b", "c", "d"].map(str::to_string).to_vec()),
            ci: Some(CiResult {
                id: CiId::new(7),
                status: CiStatus::Running,
            }),
            ..PrState::default()
        };
        let merged = PrState {
            state: Some(PrStage::Merged),
            ..open.clone()
        };

        assert_eq!(
            pr_status_parts(&open, true),
            [
                "draft",
                "ready to merge",
                "approved by a, b, c +1",
                "local conflict",
                "CI running"
            ]
        );
        assert_eq!(pr_status_parts(&merged, true), ["merged"]);
        assert!(pr_status_parts(&PrState::default(), false).is_empty());
    }

    #[test]
    fn hub_view_groups_rows_by_pr() {
        let failed = Row {
            url: Some("https://g/a/b/-/pipelines/9".into()),
            ..row(3, RowSection::NeedsYou, None, Some(event(EventKind::TrunkFailed, None)))
        };
        let rows = [
            row(
                1,
                RowSection::Info,
                Some(12),
                Some(event(EventKind::Approved, Some(12))),
            ),
            row(
                2,
                RowSection::NeedsYou,
                Some(14),
                Some(event(EventKind::Todo, Some(14))),
            ),
            failed,
        ];

        let view = compose_hub(
            "app-hub",
            Path::new("/r"),
            ForgeKind::Gitlab,
            &rows,
            &PrsState::default(),
        );

        assert!(view.hub);
        assert_eq!((view.works.len(), view.ticket.is_none()), (1, true));
        let all = branches(&view);
        let numbers: Vec<Option<u64>> = all.iter().map(|branch| branch.number).collect();
        assert_eq!(numbers, [Some(12), Some(14), None]);
        assert_eq!(all[2].title, "main");
        assert_eq!(all[2].artifacts, [artifact("ci", "https://g/a/b/-/pipelines/9")]);
    }
}
