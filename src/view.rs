//! The view of a watch key: its branches, their rows, and the artifacts of the work. `watchd
//! follow` sends it to clients.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::config::fill;
use crate::core::phase::Phase;
use crate::core::worktrees::{EndedWatch, WorktreeState};
use crate::forge::event::EventKind;
use crate::forge::state::{PrState, PrsState};
use crate::report::{Row, RowSection, sentence, without_anchor};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct View {
    pub key: String,
    pub path: PathBuf,
    pub hub: bool,
    /// The path is the main worktree of the repo.
    #[serde(default)]
    pub main: bool,
    /// The session of the watch of `key`. `None` with no watch.
    #[serde(default)]
    pub session: Option<String>,
    pub heading: Option<String>,
    /// The phase of the work, like `spec` or `implement 3/7`.
    #[serde(default)]
    pub phase: Option<String>,
    pub artifacts: Vec<Artifact>,
    pub branches: Vec<Branch>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Branch {
    pub name: Option<String>,
    pub title: String,
    pub number: Option<u64>,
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

/// An artifact that a client recorded for a worktree. `branch: None` puts it in the common list.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct StoredArtifact {
    pub kind: String,
    pub target: String,
    pub branch: Option<String>,
    /// The time of the last record, as Unix time. `None` in a state from before this field.
    #[serde(default)]
    pub written_at: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ArtifactBranch {
    CheckedOut,
    Named(String),
    Common,
}

const SHOWN_APPROVERS: usize = 3;

/// The view as text: the heading, the common artifacts, then each branch with its rows and
/// artifacts. A row has its id, which the report takes.
pub fn view_text(view: &View) -> String {
    let artifact_line = |artifact: &Artifact| format!("  {}  {}", artifact.kind, artifact.target);
    let mut lines: Vec<String> = view.heading.iter().cloned().collect();
    lines.extend(view.artifacts.iter().map(artifact_line));
    for branch in &view.branches {
        let number = branch.number.map(|number| format!("!{number}"));
        let parts: Vec<String> = [branch.title.clone()]
            .into_iter()
            .chain(number)
            .chain(branch.pr_status.iter().cloned())
            .collect();
        lines.push(parts.join(" · "));
        for row in &branch.rows {
            let result = row
                .result
                .as_ref()
                .map(|result| format!(" -> {result}"))
                .unwrap_or_default();
            let url = row.url.as_ref().map(|url| format!("  {url}")).unwrap_or_default();
            lines.push(format!("  {}  {}  {}{result}{url}", row.id, row.kind, row.what));
        }
        lines.extend(branch.artifacts.iter().map(artifact_line));
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
}

/// The branches come in stack order, after the ended branches that left the stack. With no stack,
/// the checked-out branch has the first PR. A PR or a row of a PR that no branch has gets a
/// branch with no name. A row with no PR goes to the checked-out branch. An ended branch has no
/// rows.
pub fn compose(
    key: &str,
    worktree: &WorktreeState,
    forge: &PrsState,
    rows: &[Row],
    drafts: &BTreeMap<String, String>,
    ticket_url: Option<&str>,
) -> View {
    let ended_of = |name: &str| worktree.ended_watches.iter().rev().find(|ended| ended.branch == name);
    let mut branches: Vec<Branch> = worktree
        .ended_watches
        .iter()
        .filter(|ended| !worktree.stack.contains(&ended.branch))
        .map(|ended| empty_branch(Some(ended.branch.clone()), Some(ended.number)))
        .collect();
    let stack_start = branches.len();
    let in_stack = worktree.stack.iter().map(|name| {
        let number = worktree.branch_prs.get(name).copied();
        empty_branch(Some(name.clone()), number.or(ended_of(name).map(|ended| ended.number)))
    });
    branches.extend(in_stack);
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
    let checked_out = branches
        .iter()
        .position(|branch| branch.name.is_some() && branch.name == worktree.branch)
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
    let ended_watches: Vec<Option<&EndedWatch>> = branches
        .iter()
        .map(|branch| {
            // A new PR of the branch of an ended PR is live.
            worktree
                .ended_watches
                .iter()
                .find(|ended| branch.name.as_ref() == Some(&ended.branch) && branch.number == Some(ended.number))
        })
        .collect();
    // The local conflict test is of the top branch of the stack.
    let top = worktree
        .stack
        .len()
        .checked_sub(1)
        .map(|top| stack_start + top)
        .filter(|_| !worktree.conflict.is_empty());
    let mut common: Vec<Artifact> = Vec::new();
    for (index, branch) in branches.iter_mut().enumerate() {
        let pr = branch.number.and_then(|number| forge.prs.get(&number.to_string()));
        let ended = ended_watches[index];
        let name = branch.name.as_deref();
        branch.title = pr
            .and_then(|pr| pr.title.clone())
            .or_else(|| ended.and_then(|ended| ended.title.clone()))
            .or_else(|| name.and_then(|name| drafts.get(name).cloned()))
            .or_else(|| name.map(str::to_string))
            .or_else(|| branch.number.map(|number| format!("!{number}")))
            .unwrap_or_default();
        let ticket = ticket_url.zip(name.and_then(ticket_key));
        branch
            .artifacts
            .extend(ticket.and_then(|(url, id)| Some(artifact("ticket", &fill(url, &[("id", &id)]).ok()?))));
        match ended {
            Some(ended) => {
                branch.pr_status = vec![ended.state.clone()];
                branch.rows.clear();
                branch.artifacts.push(artifact("PR", &without_anchor(&ended.url)));
            }
            None => {
                branch.pr_status = pr_status_parts(pr.unwrap_or(&PrState::default()), top == Some(index));
                branch.rows.sort_by_key(|row| urgency(row.section));
                branch.artifacts.extend(pr.map(pr_artifacts).unwrap_or_default());
            }
        }
    }
    for stored in &worktree.artifacts {
        let index = stored
            .branch
            .as_ref()
            .and_then(|name| branches.iter().position(|branch| branch.name.as_ref() == Some(name)));
        let list = match index {
            Some(index) => {
                let pr = branches[index]
                    .number
                    .and_then(|number| forge.prs.get(&number.to_string()));
                if !is_shown(stored, ended_watches[index].is_some(), pr) {
                    continue;
                }
                &mut branches[index].artifacts
            }
            None => &mut common,
        };
        list.retain(|other| (&other.kind, &other.target) != (&stored.kind, &stored.target));
        list.push(artifact(&stored.kind, &stored.target));
    }
    if branches.len() > 1 {
        let shared: Vec<Artifact> = branches[0]
            .artifacts
            .iter()
            .filter(|artifact| branches.iter().all(|branch| branch.artifacts.contains(artifact)))
            .cloned()
            .collect();
        for branch in &mut branches {
            branch.artifacts.retain(|artifact| !shared.contains(artifact));
        }
        common.retain(|artifact| !shared.contains(artifact));
        common.splice(0..0, shared);
    }
    common.sort_by_key(|artifact| artifact.kind != "ticket");
    let keys: Vec<Option<String>> = branches
        .iter()
        .map(|branch| branch.name.as_deref().and_then(ticket_key))
        .collect();
    let key_of_all = keys[0].clone().filter(|_| keys.iter().all(|key| *key == keys[0]));
    let heading = match (branches.len(), key_of_all) {
        (0 | 1, key_of_all) => key_of_all,
        (count, Some(key_of_all)) => Some(format!("{key_of_all} · stack of {count}")),
        (count, None) => Some(format!("Stack of {count}")),
    };
    View {
        key: key.to_string(),
        path: worktree.path.clone(),
        hub: false,
        main: worktree.path == worktree.repo,
        session: None,
        heading,
        phase: phase_text(worktree),
        artifacts: common,
        branches,
    }
}

/// Only `implement` shows the progress: the state keeps it after the plan ends.
fn phase_text(worktree: &WorktreeState) -> Option<String> {
    let phase = worktree.phase?;
    let name = serde_json::to_value(phase).ok()?.as_str()?.to_string();
    match (phase, worktree.progress) {
        (Phase::Implement, Some((done, total))) => Some(format!("{name} {done}/{total}")),
        _ => Some(name),
    }
}

/// One branch for each PR and for each trunk pipeline, in the order of their first row.
/// Only a PR of the user has a status.
pub fn compose_hub(key: &str, path: &Path, rows: &[Row], own: &PrsState) -> View {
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
                    (Some(_), _) => row.url.iter().map(|url| artifact("pipeline", url)).collect(),
                    (None, Some(_)) => pr_url.iter().map(|url| artifact("PR", url)).collect(),
                    (None, None) => Vec::new(),
                };
                let title = row
                    .title
                    .clone()
                    .or_else(|| pr.and_then(|pr| pr.title.clone()))
                    .or_else(|| trunk.clone())
                    .or_else(|| row.number.map(|number| format!("!{number}")))
                    .unwrap_or_else(|| OTHER.to_string());
                branches.push(Branch {
                    name: trunk,
                    title,
                    number: row.number,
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
        session: None,
        heading: None,
        phase: None,
        artifacts: Vec::new(),
        branches,
    }
}

/// The title of the hub entry of the rows with no PR and no trunk pipeline.
const OTHER: &str = "Other";

/// The parts of the status of a PR. A merged or closed PR has only that part.
fn pr_status_parts(pr: &PrState, local_conflict: bool) -> Vec<String> {
    if let Some(state) = pr
        .state
        .as_deref()
        .filter(|state| matches!(*state, "merged" | "closed"))
    {
        return vec![state.to_string()];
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
    let running = pr
        .pipeline
        .as_ref()
        .is_some_and(|pipeline| matches!(pipeline.status.as_str(), "running" | "pending"));
    [
        (pr.draft == Some(true)).then(|| "draft".to_string()),
        (pr.merge_status.as_deref() == Some("mergeable")).then(|| "ready to merge".to_string()),
        approvals,
        local_conflict.then(|| "local conflict".to_string()),
        running.then(|| "pipeline running".to_string()),
    ]
    .into_iter()
    .flatten()
    .collect()
}

/// A merged or closed branch keeps only the kinds that tell what the work was.
fn is_kept_after_end(kind: &str) -> bool {
    matches!(kind, "ticket" | "PR" | "spec" | "plan")
}

/// A new artifact of these kinds replaces the old one of the same kind on its branch.
pub fn is_one_per_branch(kind: &str) -> bool {
    matches!(kind, "review" | "handoff")
}

/// A PR draft of an open PR shows only after a write that is newer than the last change of the PR
/// text: the user edits the draft again.
fn is_shown(stored: &StoredArtifact, ended: bool, pr: Option<&PrState>) -> bool {
    if ended {
        return is_kept_after_end(&stored.kind);
    }
    match (stored.kind.as_str(), pr) {
        ("PR draft", Some(pr)) => stored.written_at > pr.text_changed_at,
        _ => true,
    }
}

/// The first match of `[A-Z][A-Z0-9]+-[0-9]+`.
fn ticket_key(branch: &str) -> Option<String> {
    let bytes = branch.as_bytes();
    let in_class = |index: usize| {
        bytes
            .get(index)
            .is_some_and(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit())
    };
    let digit = |index: usize| bytes.get(index).is_some_and(u8::is_ascii_digit);
    (0..bytes.len())
        .filter(|start| bytes[*start].is_ascii_uppercase())
        .find_map(|start| {
            let dash = (start + 1..=bytes.len()).find(|index| !in_class(*index))?;
            let end = (dash + 1..=bytes.len()).find(|index| !digit(*index))?;
            let matches = dash > start + 1 && bytes.get(dash) == Some(&b'-') && end > dash + 1;
            matches.then(|| branch[start..end].to_string())
        })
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
        pr_status: Vec::new(),
        rows: Vec::new(),
        artifacts: Vec::new(),
    }
}

/// The PR, and the pipeline of an open PR while it runs or after it fails.
fn pr_artifacts(pr: &PrState) -> Vec<Artifact> {
    let open = !matches!(pr.state.as_deref(), Some("merged" | "closed"));
    let Some(url) = pr.url.as_deref().map(without_anchor).filter(|url| !url.is_empty()) else {
        return Vec::new();
    };
    let pipeline = pr
        .pipeline
        .as_ref()
        .filter(|pipeline| open && pipeline.status != "success")
        .and_then(|pipeline| {
            let project = url.split_once("/-/merge_requests/")?.0;
            Some(artifact("pipeline", &format!("{project}/-/pipelines/{}", pipeline.id)))
        });
    [Some(artifact("PR", &url)), pipeline].into_iter().flatten().collect()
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
        EventKind::Comment | EventKind::OwnComment | EventKind::Note | EventKind::Unaddressed => "comment",
        EventKind::Pipeline | EventKind::TrunkFailed | EventKind::NoPipeline => "pipeline",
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
    use crate::forge::event::Event;
    use crate::forge::state::PipelineState;

    const PR_URL: &str = "https://g/a/b/-/merge_requests/410";

    fn worktree(stack: &[&str], branch_prs: &[(&str, u64)]) -> WorktreeState {
        WorktreeState {
            stack: stack.iter().map(|name| name.to_string()).collect(),
            prs: branch_prs.iter().map(|(_, number)| *number).collect(),
            branch_prs: branch_prs
                .iter()
                .map(|(name, number)| (name.to_string(), *number))
                .collect(),
            ..WorktreeState::new(
                "/r-wt".into(),
                "/r".into(),
                stack.last().map(|name| name.to_string()),
                "app".into(),
                &[],
            )
        }
    }

    fn forge(number: u64, pr: PrState) -> PrsState {
        PrsState {
            prs: BTreeMap::from([(number.to_string(), pr)]),
            ..PrsState::default()
        }
    }

    fn open_pr(pipeline: Option<(u64, &str)>) -> PrState {
        PrState {
            state: Some("opened".into()),
            title: Some("Extract repo".into()),
            url: Some(PR_URL.into()),
            pipeline: pipeline.map(|(id, status)| PipelineState {
                id,
                status: status.into(),
            }),
            ..PrState::default()
        }
    }

    fn stored(kind: &str, target: &str, branch: Option<&str>) -> StoredArtifact {
        StoredArtifact {
            kind: kind.into(),
            target: target.into(),
            branch: branch.map(str::to_string),
            written_at: None,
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

    #[test]
    fn view_phase_has_the_progress_of_implement_only() {
        let at = |phase, progress| {
            let worktree = WorktreeState {
                phase,
                progress,
                ..worktree(&["a/APP-1-x"], &[])
            };
            compose("app", &worktree, &PrsState::default(), &[], &no_drafts(), None).phase
        };

        assert_eq!(
            at(Some(Phase::Implement), Some((3, 7))).as_deref(),
            Some("implement 3/7")
        );
        assert_eq!(at(Some(Phase::Implement), None).as_deref(), Some("implement"));
        assert_eq!(at(Some(Phase::PrDraft), Some((7, 7))).as_deref(), Some("pr-draft"));
        assert_eq!(at(None, Some((3, 7))), None);
    }

    #[test]
    fn stack_view_has_common_and_branch_artifacts() {
        let worktree = WorktreeState {
            artifacts: vec![
                stored("spec", "/s/spec.md", None),
                stored("review", "/s/review.md", Some("a/APP-1-y")),
            ],
            ..worktree(&["a/APP-1-x", "a/APP-1-y"], &[("a/APP-1-x", 410)])
        };
        let forge = forge(410, open_pr(Some((7, "running"))));

        let view = compose("app", &worktree, &forge, &[], &no_drafts(), Some("https://t/{id}"));

        assert_eq!(view.heading.as_deref(), Some("APP-1 · stack of 2"));
        assert_eq!(
            view.artifacts,
            [artifact("ticket", "https://t/APP-1"), artifact("spec", "/s/spec.md")]
        );
        assert_eq!(view.branches[0].number, Some(410));
        assert_eq!(
            view.branches[0].artifacts,
            [
                artifact("PR", PR_URL),
                artifact("pipeline", "https://g/a/b/-/pipelines/7")
            ]
        );
        assert_eq!(view.branches[1].artifacts, [artifact("review", "/s/review.md")]);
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
    fn ended_branch_that_left_the_stack_keeps_what_the_work_was() {
        let worktree = WorktreeState {
            ended_watches: vec![ended("APP-1-x", 410)],
            artifacts: vec![
                stored("spec", "/s/spec.md", Some("APP-1-x")),
                stored("review", "/s/review.md", Some("APP-1-x")),
                stored("PR draft", "/s/draft.md", Some("APP-1-x")),
            ],
            ..worktree(&["APP-2-y"], &[])
        };
        let rows = [row(
            1,
            RowSection::Info,
            Some(410),
            Some(event(EventKind::Merged, Some(410))),
        )];

        let view = compose(
            "app",
            &worktree,
            &PrsState::default(),
            &rows,
            &no_drafts(),
            Some("https://t/{id}"),
        );

        assert_eq!(view.heading.as_deref(), Some("Stack of 2"));
        assert!(view.artifacts.is_empty());
        let ended = &view.branches[0];
        assert_eq!(
            (ended.title.as_str(), ended.number, ended.pr_status.as_slice()),
            ("Extract repo", Some(410), ["merged".to_string()].as_slice())
        );
        assert!(ended.rows.is_empty());
        assert_eq!(
            ended.artifacts,
            [
                artifact("ticket", "https://t/APP-1"),
                artifact("PR", PR_URL),
                artifact("spec", "/s/spec.md")
            ]
        );
        assert_eq!(view.branches[1].name.as_deref(), Some("APP-2-y"));
    }

    #[test]
    fn ended_branch_in_the_stack_takes_the_ended_watch() {
        let worktree = WorktreeState {
            ended_watches: vec![ended("APP-1-x", 410)],
            ..worktree(&["APP-1-x", "APP-1-y"], &[("APP-1-x", 410)])
        };

        let view = compose(
            "app",
            &worktree,
            &PrsState::default(),
            &[],
            &no_drafts(),
            Some("https://t/{id}"),
        );

        assert_eq!(view.heading.as_deref(), Some("APP-1 · stack of 2"));
        assert_eq!(view.artifacts, [artifact("ticket", "https://t/APP-1")]);
        let ended = &view.branches[0];
        assert_eq!(
            (ended.title.as_str(), ended.pr_status.as_slice()),
            ("Extract repo", ["merged".to_string()].as_slice())
        );
        assert_eq!(ended.artifacts, [artifact("PR", PR_URL)]);
    }

    #[test]
    fn merged_pr_with_no_ended_watch_keeps_its_link() {
        let merged = PrState {
            state: Some("merged".into()),
            ..open_pr(Some((7, "failed")))
        };

        let view = compose(
            "app",
            &worktree(&["a/x"], &[("a/x", 410)]),
            &forge(410, merged),
            &[],
            &no_drafts(),
            None,
        );

        assert_eq!(view.branches[0].artifacts, [artifact("PR", PR_URL)]);
    }

    #[test]
    fn new_pr_of_an_ended_branch_is_live() {
        let worktree = WorktreeState {
            ended_watches: vec![ended("a/x", 409)],
            ..worktree(&["a/x", "a/y"], &[("a/x", 410)])
        };

        let view = compose("app", &worktree, &forge(410, open_pr(None)), &[], &no_drafts(), None);

        let branch = &view.branches[0];
        assert_eq!((branch.number, branch.pr_status.is_empty()), (Some(410), true));
    }

    #[test]
    fn pr_draft_shows_after_a_write_that_is_newer_than_the_pr_text() {
        let draft = |written_at: i64| WorktreeState {
            artifacts: vec![StoredArtifact {
                written_at: Some(written_at),
                ..stored("PR draft", "/s/draft.md", Some("a/x"))
            }],
            ..worktree(&["a/x"], &[("a/x", 410)])
        };
        let forge = forge(
            410,
            PrState {
                text_changed_at: Some(100),
                ..open_pr(None)
            },
        );
        let kinds_at = |written_at: i64| {
            let view = compose("app", &draft(written_at), &forge, &[], &no_drafts(), None);
            kinds(&view.branches[0].artifacts).join(" ")
        };
        let no_pr = WorktreeState {
            artifacts: vec![stored("PR draft", "/s/draft.md", Some("a/x"))],
            ..worktree(&["a/x"], &[])
        };

        let without_pr = compose("app", &no_pr, &PrsState::default(), &[], &no_drafts(), None);

        assert_eq!(kinds(&without_pr.branches[0].artifacts), ["PR draft"]);
        assert_eq!(kinds_at(50), "PR");
        assert_eq!(kinds_at(150), "PR PR draft");
    }

    #[test]
    fn different_ticket_keys_stay_with_their_branches() {
        let worktree = worktree(&["APP-1-x", "APP-2-y"], &[]);

        let view = compose(
            "app",
            &worktree,
            &PrsState::default(),
            &[],
            &no_drafts(),
            Some("https://t/{id}"),
        );

        assert_eq!(view.heading.as_deref(), Some("Stack of 2"));
        assert!(view.artifacts.is_empty());
        assert_eq!(view.branches[0].artifacts, [artifact("ticket", "https://t/APP-1")]);
        assert_eq!(view.branches[1].artifacts, [artifact("ticket", "https://t/APP-2")]);
    }

    #[test]
    fn branch_with_no_pr_uses_the_branch_name() {
        let worktree = worktree(&["a/sync"], &[]);

        let plain = compose("app", &worktree, &PrsState::default(), &[], &no_drafts(), None);
        let drafts = BTreeMap::from([("a/sync".to_string(), "Show sync".to_string())]);
        let drafted = compose("app", &worktree, &PrsState::default(), &[], &drafts, None);

        let branch = &plain.branches[0];
        assert_eq!((branch.title.as_str(), branch.number), ("a/sync", None));
        assert!(branch.artifacts.is_empty());
        assert!(plain.artifacts.is_empty());
        assert_eq!(drafted.branches[0].title, "Show sync");
    }

    #[test]
    fn worktree_with_no_stack_puts_its_first_pr_on_the_checked_out_branch() {
        let worktree = WorktreeState {
            branch: Some("main".into()),
            ..worktree(&[], &[])
        };
        let rows = [row(
            1,
            RowSection::NeedsYou,
            Some(5),
            Some(event(EventKind::Comment, Some(5))),
        )];

        let view = compose("app", &worktree, &PrsState::default(), &rows, &no_drafts(), None);

        assert_eq!(view.branches.len(), 1);
        let branch = &view.branches[0];
        assert_eq!(
            (branch.name.as_deref(), branch.number, branch.rows.len()),
            (Some("main"), Some(5), 1)
        );
    }

    #[test]
    fn passed_pipeline_is_hidden() {
        let worktree = worktree(&["a/x"], &[("a/x", 410)]);
        let passed = compose(
            "app",
            &worktree,
            &forge(410, open_pr(Some((7, "success")))),
            &[],
            &no_drafts(),
            None,
        );
        let failed = compose(
            "app",
            &worktree,
            &forge(410, open_pr(Some((7, "failed")))),
            &[],
            &no_drafts(),
            None,
        );

        assert_eq!(kinds(&passed.branches[0].artifacts), ["PR"]);
        assert_eq!(kinds(&failed.branches[0].artifacts), ["PR", "pipeline"]);
    }

    #[test]
    fn rows_go_to_their_branch_needs_you_first() {
        let worktree = worktree(&["a/x", "a/y"], &[("a/x", 410), ("a/y", 411)]);
        let agent = Row {
            what: Some("Fixed lint".into()),
            ..row(3, RowSection::Agent, Some(411), None)
        };
        let rows = [
            row(
                1,
                RowSection::Info,
                Some(410),
                Some(event(EventKind::Pipeline, Some(410))),
            ),
            row(
                2,
                RowSection::NeedsYou,
                Some(410),
                Some(event(EventKind::Comment, Some(410))),
            ),
            agent,
        ];

        let view = compose("app", &worktree, &PrsState::default(), &rows, &no_drafts(), None);

        let first: Vec<(u64, RowSection, &str)> = view.branches[0]
            .rows
            .iter()
            .map(|row| (row.id, row.section, row.kind.as_str()))
            .collect();
        assert_eq!(
            first,
            [(2, RowSection::NeedsYou, "comment"), (1, RowSection::Info, "pipeline")]
        );
        assert_eq!(view.branches[0].rows[0].what, "@bob: \"fix it\"");
        let second = &view.branches[1].rows[0];
        assert_eq!((second.kind.as_str(), second.what.as_str()), ("agent", "Fixed lint"));
    }

    #[test]
    fn status_parts_lists_the_parts() {
        let open = PrState {
            draft: Some(true),
            merge_status: Some("mergeable".into()),
            approved_by: Some(["a", "b", "c", "d"].map(str::to_string).to_vec()),
            pipeline: Some(PipelineState {
                id: 7,
                status: "running".into(),
            }),
            ..PrState::default()
        };
        let merged = PrState {
            state: Some("merged".into()),
            ..open.clone()
        };

        assert_eq!(
            pr_status_parts(&open, true),
            [
                "draft",
                "ready to merge",
                "approved by a, b, c +1",
                "local conflict",
                "pipeline running"
            ]
        );
        assert_eq!(pr_status_parts(&merged, true), ["merged"]);
        assert!(pr_status_parts(&PrState::default(), false).is_empty());
    }

    #[test]
    fn ticket_key_takes_the_first_match() {
        assert_eq!(ticket_key("alex/APP-12-sync").as_deref(), Some("APP-12"));
        assert_eq!(ticket_key("A-1/X2Y-3").as_deref(), Some("X2Y-3"));
        assert_eq!(ticket_key("app-1"), None);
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

        let view = compose_hub("app-hub", Path::new("/r"), &rows, &PrsState::default());

        assert!(view.hub);
        let numbers: Vec<Option<u64>> = view.branches.iter().map(|branch| branch.number).collect();
        assert_eq!(numbers, [Some(12), Some(14), None]);
        assert_eq!(view.branches[2].title, "main");
        assert_eq!(
            view.branches[2].artifacts,
            [artifact("pipeline", "https://g/a/b/-/pipelines/9")]
        );
    }
}
