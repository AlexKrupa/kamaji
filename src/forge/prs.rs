//! The compare of the PRs of a watch with their saved state.

use std::collections::BTreeMap;

use super::ci::{CiId, CiResult, CiStatus};
use super::event::{Event, EventKind, short};
use super::state::{MergeStatus, PrStage, PrState, PrsState, WorktreeStatus};

#[derive(Clone, Debug, PartialEq)]
pub struct Position {
    pub path: String,
    pub line: Option<u64>,
}

#[derive(Clone, Debug)]
pub struct NormComment {
    pub id: String,
    /// Grows with the time of the comment.
    pub order: i64,
    pub body: String,
    pub url: String,
    pub author: String,
    pub position: Option<Position>,
    /// The id of its thread.
    pub thread: String,
}

#[derive(Clone, Debug)]
pub struct NormReaction {
    pub key: String,
    pub name: String,
    pub user: String,
    /// The author of the comment, or `None` for a reaction on the PR.
    pub on: Option<String>,
    pub url: Option<String>,
    pub position: Option<Position>,
}

#[derive(Clone, Debug)]
pub struct ResolvedThread {
    pub id: String,
    pub by: String,
    pub first: NormComment,
}

#[derive(Clone, Debug)]
pub struct Unaddressed {
    pub last: NormComment,
    pub position: Option<Position>,
    pub thread: String,
    pub you_commented: bool,
}

/// The CI of the head.
#[derive(Clone, Debug)]
pub struct NormCi {
    pub id: CiId,
    pub status: CiStatus,
    /// The result of the last `ci` event is still true, also while other CI of the head runs.
    pub is_reported: bool,
    /// The argument of `failed-logs`.
    pub logs: String,
    pub url: String,
}

impl NormCi {
    fn result(&self) -> CiResult {
        CiResult {
            id: self.id.clone(),
            status: self.status,
        }
    }
}

/// Why the open PR has no usable CI, by the rule of the forge.
#[derive(Clone, Debug, PartialEq)]
pub struct MissingCi {
    pub detail: String,
    /// Of the CI run that waits for a person, else None.
    pub url: Option<String>,
}

/// When the PR can get a `no-ci` event again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoCiRepeat {
    /// Each head can get one event.
    EachHead,
    /// Only after a head had CI that finished: a push that starts no CI must not make a loop.
    AfterFinishedCi,
}

#[derive(Clone, Debug)]
pub struct NormPr {
    pub number: u64,
    pub assignees: Vec<String>,
    pub title: String,
    pub url: String,
    pub branch: String,
    pub target_branch: String,
    pub state: PrStage,
    pub merge_user: String,
    pub draft: bool,
    pub draft_user: String,
    pub close_user: String,
    pub description: String,
    pub labels: Vec<String>,
    pub title_user: String,
    pub description_user: String,
    pub labels_user: String,
    pub base: Option<String>,
    pub head: Option<String>,
    pub resolved_mine: Vec<ResolvedThread>,
    pub ci: Option<NormCi>,
    pub missing_ci: Option<MissingCi>,
    /// A required check has no result. A conflict, and CI that runs or failed, hide it in `missing_ci`.
    pub required_ci_missing: bool,
    pub no_ci_repeat: NoCiRepeat,
    pub approved_by: Vec<String>,
    /// `None` while the forge computes it. The last known values then stay.
    pub merge_status: Option<MergeStatus>,
    pub conflicts: Option<bool>,
    pub mergeable: Option<bool>,
    pub threads_block_merge: bool,
    pub comments: Vec<NormComment>,
    pub reactions: Vec<NormReaction>,
    pub open_threads: usize,
    pub unaddressed: Vec<Unaddressed>,
}

fn at(event: Event, position: &Option<Position>) -> Event {
    match position {
        Some(position) => Event {
            path: Some(position.path.clone()),
            line: Some(position.line),
            ..event
        },
        None => event,
    }
}

fn event(kind: EventKind, pr: &NormPr, actor: &str, detail: &str, url: Option<&str>) -> Event {
    Event::new(
        kind,
        Some(pr.number),
        Some(&pr.title),
        url.unwrap_or(&pr.url),
        actor,
        detail,
        &pr.branch,
    )
}

fn with_item(event: Event, item: String) -> Event {
    Event {
        item: Some(item),
        ..event
    }
}

fn minus(left: &[String], right: &[String]) -> Vec<String> {
    left.iter().filter(|value| !right.contains(value)).cloned().collect()
}

fn new_state(pr: &NormPr, old: &PrState, me: &str, now: i64) -> PrState {
    let transient = pr.merge_status.is_none();
    let old_approved = old.approved_by.clone().unwrap_or_default();
    let seen = old.seen_head.is_none()
        || pr
            .comments
            .iter()
            .any(|comment| comment.author == me && old.comments.is_new(&comment.id, comment.order))
        || (pr.approved_by.iter().any(|user| user == me) && !old_approved.iter().any(|user| user == me));
    let same_text = old.title.as_ref() == Some(&pr.title) && old.description.as_ref() == Some(&pr.description);
    PrState {
        state: Some(pr.state),
        draft: Some(pr.draft),
        ci: pr.ci.as_ref().map(NormCi::result),
        reported_ci: match &pr.ci {
            Some(ci) if matches!(ci.status, CiStatus::Passed | CiStatus::Failed) => Some(ci.result()),
            _ => old.reported_ci.clone(),
        },
        ci_url: pr.ci.as_ref().map(|ci| ci.url.clone()),
        had_ci: old.had_ci || pr.ci.is_some(),
        approved_by: Some(pr.approved_by.clone()),
        assignees: Some(pr.assignees.clone()),
        title: Some(pr.title.clone()),
        description: Some(pr.description.clone()),
        labels: Some(pr.labels.clone()),
        conflicts: if transient { old.conflicts } else { pr.conflicts },
        mergeable: if transient { old.mergeable } else { pr.mergeable },
        merge_status: pr.merge_status.or(old.merge_status),
        seen_head: if seen { pr.head.clone() } else { old.seen_head.clone() },
        comments: old
            .comments
            .with(pr.comments.iter().map(|comment| (comment.id.clone(), comment.order))),
        reactions: Some(pr.reactions.iter().map(|reaction| reaction.key.clone()).collect()),
        base: pr.base.clone(),
        head: pr.head.clone(),
        resolved: Some(pr.resolved_mine.iter().map(|thread| thread.id.clone()).collect()),
        url: Some(pr.url.clone()),
        text_changed_at: if same_text { old.text_changed_at } else { now },
        no_ci_head: no_ci_head(pr, old),
    }
}

/// The head of the last `no-ci` event.
fn no_ci_head(pr: &NormPr, old: &PrState) -> Option<String> {
    let has_finished_ci = pr.ci.as_ref().is_some_and(|ci| match ci.status {
        CiStatus::Passed | CiStatus::Failed | CiStatus::Skipped => true,
        CiStatus::Running | CiStatus::Held | CiStatus::Canceled => false,
    });
    // A push gets one check interval, because the forge starts the CI after the push.
    let is_missing = pr.missing_ci.is_some() && old.head == pr.head;
    match pr.no_ci_repeat {
        NoCiRepeat::EachHead if is_missing => pr.head.clone(),
        NoCiRepeat::AfterFinishedCi if is_missing && old.no_ci_head.is_none() => pr.head.clone(),
        NoCiRepeat::AfterFinishedCi if pr.missing_ci.is_none() && !pr.required_ci_missing && has_finished_ci => None,
        NoCiRepeat::EachHead | NoCiRepeat::AfterFinishedCi => old.no_ci_head.clone(),
    }
}

fn pr_events(pr: &NormPr, old: &PrState, new: &PrState, me: &str) -> Vec<Event> {
    let mut events = Vec::new();
    let new_comments = pr
        .comments
        .iter()
        .filter(|comment| old.comments.is_new(&comment.id, comment.order));
    for comment in new_comments {
        let kind = if comment.author == me {
            EventKind::OwnComment
        } else {
            EventKind::Comment
        };
        let commented = at(
            Event {
                body: Some(comment.body.clone()),
                ..event(kind, pr, &comment.author, &short(&comment.body), Some(&comment.url))
            },
            &comment.position,
        );
        let unaddressed = pr.unaddressed.iter().any(|open| open.thread == comment.thread);
        events.push(match unaddressed {
            true => with_item(commented, format!("thread:{}", comment.thread)),
            false => commented,
        });
    }
    for reaction in pr.reactions.iter().filter(|reaction| reaction.user != me) {
        if old.reactions.as_ref().is_some_and(|keys| keys.contains(&reaction.key)) {
            continue;
        }
        let on = match &reaction.on {
            None => "the PR".to_string(),
            Some(author) if author == me => "your comment".to_string(),
            Some(author) => format!("a comment of @{author}"),
        };
        let detail = format!(":{}: on {on}", reaction.name);
        let reacted = event(
            EventKind::Reaction,
            pr,
            &reaction.user,
            &detail,
            reaction.url.as_deref(),
        );
        events.push(at(reacted, &reaction.position));
    }
    if let Some(ci) = &pr.ci
        && new.ci != old.ci
        && !ci.is_reported
    {
        let finished = |result: &str| Event {
            ci: Some(ci.logs.clone()),
            ..event(EventKind::Ci, pr, "", &format!("CI {} {result}", ci.logs), None)
        };
        match ci.status {
            CiStatus::Failed => events.push(Event {
                jobs: Some(Vec::new()),
                item: Some(format!("ci:{}", pr.number)),
                ..finished("failed")
            }),
            CiStatus::Passed => events.push(finished("passed")),
            CiStatus::Running | CiStatus::Held | CiStatus::Canceled | CiStatus::Skipped => {}
        }
    }
    let now_approved = new.approved_by.clone().unwrap_or_default();
    let old_approved = old.approved_by.clone().unwrap_or_default();
    for user in minus(&now_approved, &old_approved).iter().filter(|user| *user != me) {
        events.push(event(EventKind::Approved, pr, user, "approved", None));
    }
    for user in minus(&old_approved, &now_approved).iter().filter(|user| *user != me) {
        events.push(event(EventKind::Unapproved, pr, user, "approval removed", None));
    }
    if let Some(old_assignees) = &old.assignees {
        let was = old_assignees.iter().any(|user| user == me);
        let is = pr.assignees.iter().any(|user| user == me);
        if is && !was {
            events.push(event(EventKind::Assigned, pr, "", "you are an assignee", None));
        }
        if was && !is {
            events.push(event(EventKind::Unassigned, pr, "", "you are not an assignee", None));
        }
    }
    if old.draft.is_some() && new.draft != old.draft && pr.draft_user != me {
        events.push(match pr.draft {
            true => event(EventKind::Draft, pr, &pr.draft_user, "marked as draft", None),
            false => event(EventKind::Ready, pr, &pr.draft_user, "marked as ready", None),
        });
    }
    if old.title.is_some() && new.title != old.title && pr.title_user != me {
        events.push(event(EventKind::Title, pr, &pr.title_user, &short(&pr.title), None));
    }
    if old.description.is_some() && new.description != old.description && pr.description_user != me {
        events.push(event(
            EventKind::Description,
            pr,
            &pr.description_user,
            "description changed",
            None,
        ));
    }
    if let Some(old_labels) = &old.labels
        && new.labels.as_ref() != Some(old_labels)
        && pr.labels_user != me
    {
        let added = minus(&pr.labels, old_labels)
            .into_iter()
            .map(|label| format!("+{label}"));
        let removed = minus(old_labels, &pr.labels)
            .into_iter()
            .map(|label| format!("-{label}"));
        let detail = added.chain(removed).collect::<Vec<_>>().join(", ");
        events.push(event(EventKind::Labels, pr, &pr.labels_user, &detail, None));
    }
    if new.conflicts == Some(true) && old.conflicts != Some(true) {
        let conflict = event(EventKind::Conflict, pr, "", "merge conflict", None);
        events.push(with_item(conflict, format!("conflict:{}", pr.number)));
    }
    if new.mergeable == Some(true) && old.mergeable != Some(true) {
        let threads = match pr.open_threads {
            1 => "1 open thread".to_string(),
            count => format!("{count} open threads"),
        };
        let detail = match (pr.open_threads, pr.threads_block_merge) {
            (0, _) => String::new(),
            (_, true) => format!("resolve {threads} first"),
            (_, false) => threads,
        };
        events.push(event(EventKind::Mergeable, pr, "", &detail, None));
    }
    let was_open = old.state == Some(PrStage::Opened);
    let own = |user: &str| if user == me { Some(true) } else { None };
    if was_open && pr.state == PrStage::Merged {
        let merged = event(EventKind::Merged, pr, &pr.merge_user, "merged", None);
        events.push(Event {
            own: own(&pr.merge_user),
            ..merged
        });
    }
    if was_open && pr.state == PrStage::Closed {
        let closed = event(EventKind::Closed, pr, &pr.close_user, "closed", None);
        events.push(Event {
            own: own(&pr.close_user),
            ..closed
        });
    }
    if let (Some(old_head), Some(new_head)) = (&old.head, &new.head)
        && new_head != old_head
    {
        let short_head: String = new_head.chars().take(8).collect();
        let pushed = event(EventKind::Pushed, pr, "", &format!("pushed {short_head}"), None);
        events.push(Event {
            old_base: Some(old.base.clone()),
            old_head: Some(old.head.clone()),
            new_base: Some(new.base.clone()),
            new_head: Some(new.head.clone()),
            ..pushed
        });
    }
    if new.no_ci_head != old.no_ci_head
        && let Some(MissingCi { detail, url }) = &pr.missing_ci
    {
        let missing = event(EventKind::NoCi, pr, "", detail, url.as_deref());
        let missing = Event {
            new_head: Some(new.no_ci_head.clone()),
            ..missing
        };
        events.push(with_item(missing, format!("no-ci:{}", pr.number)));
    }
    for thread in pr.resolved_mine.iter().filter(|thread| thread.by != me) {
        if old.resolved.as_ref().is_some_and(|ids| ids.contains(&thread.id)) {
            continue;
        }
        let first = &thread.first;
        let resolved = event(
            EventKind::Resolved,
            pr,
            &thread.by,
            &short(&first.body),
            Some(&first.url),
        );
        events.push(at(resolved, &first.position));
    }
    events
}

fn ci_failed(pr: &PrState) -> bool {
    pr.ci.as_ref().is_some_and(|ci| ci.status == CiStatus::Failed)
}

/// The state before the first check of a PR: the same as now, except failed CI and a
/// conflict, so that the first check reports only these two.
fn before_first_check(new: &PrState) -> PrState {
    PrState {
        ci: new.ci.clone().filter(|_| !ci_failed(new)),
        conflicts: None,
        ..new.clone()
    }
}

/// `author`: the first check of an open PR reports failed CI and a conflict. The author
/// can start a watch after the problem began, and no later change would wake the agent.
/// `time`: the time of the check, as Unix time.
pub fn prs_compare(
    now: &[NormPr],
    old: Option<&PrsState>,
    me: &str,
    author: bool,
    time: i64,
) -> (PrsState, Vec<Event>) {
    let fallback = PrState::default();
    let mut prs = BTreeMap::new();
    let mut events = Vec::new();
    let stacked = |pr: &NormPr| {
        now.iter()
            .any(|below| below.state == PrStage::Opened && below.branch == pr.target_branch)
    };
    for pr in now {
        let key = pr.number.to_string();
        let old_pr = old.and_then(|old| old.prs.get(&key));
        let mut new = new_state(pr, old_pr.unwrap_or(&fallback), me, time);
        // The forge checks the merge into the target branch only, but the PR below must merge first.
        if stacked(pr) && new.merge_status == Some(MergeStatus::Mergeable) {
            new.merge_status = Some(MergeStatus::Stacked);
            new.mergeable = Some(false);
        }
        match old_pr {
            Some(old_pr) => events.extend(pr_events(pr, old_pr, &new, me)),
            None if author && pr.state == PrStage::Opened => {
                events.extend(pr_events(pr, &before_first_check(&new), &new, me));
            }
            None => {}
        }
        prs.insert(key, new);
    }
    let open: Vec<(&NormPr, &PrState)> = now
        .iter()
        .filter(|pr| pr.state == PrStage::Opened)
        .map(|pr| (pr, &prs[&pr.number.to_string()]))
        .collect();
    let conflict = |s: &PrState| matches!(s.merge_status, Some(MergeStatus::Conflict | MergeStatus::NeedsRebase));
    let mut status = Vec::new();
    for (pr, s) in &open {
        let checks = [
            (WorktreeStatus::CiFailed, ci_failed(s)),
            (WorktreeStatus::Conflict, conflict(s)),
            (WorktreeStatus::Unaddressed, !pr.unaddressed.is_empty()),
            (
                WorktreeStatus::UnaddressedToYou,
                pr.unaddressed.iter().any(|thread| thread.you_commented),
            ),
            (
                WorktreeStatus::ChangesRequested,
                s.merge_status == Some(MergeStatus::ChangesRequested),
            ),
            (WorktreeStatus::NewCommits, s.head.is_some() && s.head != s.seen_head),
            (
                WorktreeStatus::Mergeable,
                s.merge_status == Some(MergeStatus::Mergeable),
            ),
            (WorktreeStatus::Draft, s.draft == Some(true)),
        ];
        for (value, _) in checks.into_iter().filter(|(_, holds)| *holds) {
            if !status.contains(&value) {
                status.push(value);
            }
        }
    }
    let mut present = Vec::new();
    for (pr, s) in &open {
        present.extend(pr.unaddressed.iter().map(|thread| format!("thread:{}", thread.thread)));
        // The CI of the head can run again for another reason, while the failure stays.
        let failure_stays = pr.ci.as_ref().is_some_and(|ci| ci.is_reported)
            && s.reported_ci.as_ref().is_some_and(|ci| ci.status == CiStatus::Failed);
        if ci_failed(s) || failure_stays {
            present.push(format!("ci:{}", pr.number));
        }
        if conflict(s) {
            present.push(format!("conflict:{}", pr.number));
        }
        if pr.missing_ci.is_some() || (pr.required_ci_missing && s.no_ci_head.is_some()) {
            present.push(format!("no-ci:{}", pr.number));
        }
    }
    if !events.is_empty() {
        for pr in now {
            for thread in &pr.unaddressed {
                let last = &thread.last;
                let line = event(
                    EventKind::Unaddressed,
                    pr,
                    &last.author,
                    &short(&last.body),
                    Some(&last.url),
                );
                let line = Event {
                    you_commented: Some(thread.you_commented),
                    ..line
                };
                events.push(with_item(
                    at(line, &thread.position),
                    format!("thread:{}", thread.thread),
                ));
            }
        }
    }
    (PrsState { prs, status, present }, events)
}
