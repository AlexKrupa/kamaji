//! The detail of a PR, and the map of a PR to the neutral type.

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::ci::{CommitCi, FailedCheck, Failures, JobFailure};
use super::summary::{Activity, Base, PrSummary, Summary, fetch_failures};
use super::{CheckContext, Login, Nodes, Page, Project, login};
use crate::forge::ForgeError;
use crate::forge::ci::CiStatus;
use crate::forge::event::{Event, EventKind, FailedJob};
use crate::forge::prs::{
    MissingCi, NoCiRepeat, NormCi, NormComment, NormPr, NormReaction, Position, ResolvedThread, Unaddressed,
    prs_compare,
};
use crate::forge::state::{self, MergeStatus, PrStage, PrState, PrsState};
use crate::gh::Gh;
use crate::parallel::{Task, parallel};
use crate::platform::{now_seconds, utc_milliseconds};

macro_rules! reactions {
    ($count:literal) => {
        concat!(
            "reactions(last: ",
            $count,
            ") { nodes { content createdAt user { login } } }"
        )
    };
}

macro_rules! comment_fields {
    () => {
        concat!(
            "fullDatabaseId url body createdAt publishedAt author { login } ",
            reactions!(20)
        )
    };
}

macro_rules! review_fields {
    () => {
        concat!("state submittedAt ", comment_fields!())
    };
}

/// Only a few comments of each thread, because GitHub counts the points for all of them.
macro_rules! thread_fields {
    () => {
        concat!(
            "id isResolved path line originalLine resolvedBy { login }
      comments(last: 10) { pageInfo { hasPreviousPage startCursor } nodes { state ",
            comment_fields!(),
            " } }"
        )
    };
}

const DETAIL_QUERY: &str = concat!(
    "query Detail($owner: String!, $repo: String!, $number: Int!) {
  repository(owner: $owner, name: $repo) { pullRequest(number: $number) {
    userContentEdits(first: 1) { nodes { editor { login } } }
    ",
    reactions!(100),
    "
    comments(last: 100) { pageInfo { hasPreviousPage startCursor } nodes { ",
    comment_fields!(),
    " } }
    reviews(last: 100) { pageInfo { hasPreviousPage startCursor } nodes { ",
    review_fields!(),
    " } }
    reviewThreads(last: 50) { pageInfo { hasPreviousPage startCursor } nodes { ",
    thread_fields!(),
    " } }
    timelineItems(last: 100, itemTypes: [RENAMED_TITLE_EVENT, LABELED_EVENT, UNLABELED_EVENT,
      CONVERT_TO_DRAFT_EVENT, READY_FOR_REVIEW_EVENT, CLOSED_EVENT]) { nodes { __typename
      ... on RenamedTitleEvent { actor { login } } ... on LabeledEvent { actor { login } }
      ... on UnlabeledEvent { actor { login } } ... on ConvertToDraftEvent { actor { login } }
      ... on ReadyForReviewEvent { actor { login } } ... on ClosedEvent { actor { login } } } }
  } }
}"
);

/// The page before `$before` of one list of a PR.
macro_rules! page_query {
    ($list:literal, $count:literal, $fields:expr) => {
        concat!(
            "query Page($owner: String!, $repo: String!, $number: Int!, $before: String!) {
  repository(owner: $owner, name: $repo) { pullRequest(number: $number) { list: ",
            $list,
            "(last: ",
            $count,
            ", before: $before) { pageInfo { hasPreviousPage startCursor } nodes { ",
            $fields,
            " } } } }
}"
        )
    };
}

const COMMENTS_PAGE: &str = page_query!("comments", 100, comment_fields!());
const REVIEWS_PAGE: &str = page_query!("reviews", 100, review_fields!());
const THREADS_PAGE: &str = page_query!("reviewThreads", 50, thread_fields!());

const THREAD_COMMENTS_PAGE: &str = concat!(
    "query ThreadPage($id: ID!, $before: String!) {
  node(id: $id) { ... on PullRequestReviewThread { list: comments(last: 100, before: $before) {
    pageInfo { hasPreviousPage startCursor } nodes { state ",
    comment_fields!(),
    " } } } }
}"
);

#[derive(Deserialize)]
struct Answer<T> {
    repository: Repository<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Repository<T> {
    pull_request: T,
}

#[derive(Deserialize)]
struct ListPage<T> {
    list: Page<T>,
}

#[derive(Deserialize)]
struct ThreadAnswer {
    node: ListPage<Comment>,
}

impl<T> From<Answer<ListPage<T>>> for Page<T> {
    fn from(answer: Answer<ListPage<T>>) -> Page<T> {
        answer.repository.pull_request.list
    }
}

impl From<ThreadAnswer> for Page<Comment> {
    fn from(answer: ThreadAnswer) -> Page<Comment> {
        answer.node.list
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DetailAnswer {
    user_content_edits: Option<Nodes<Edit>>,
    reactions: Nodes<Reaction>,
    comments: Page<Comment>,
    reviews: Page<Comment>,
    review_threads: Page<Thread>,
    timeline_items: Nodes<TimelineItem>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Edit {
    editor: Option<Login>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Reaction {
    content: String,
    created_at: String,
    user: Option<Login>,
}

impl Reaction {
    pub fn name(&self) -> String {
        reaction_name(&self.content)
    }

    pub fn user(&self) -> String {
        login(&self.user)
    }

    fn time_ms(&self) -> i64 {
        utc_milliseconds(&self.created_at).unwrap_or_default()
    }
}

/// An issue comment, a review, or a comment of a review thread. Only the last two have a state.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Comment {
    #[serde(default)]
    state: Option<String>,
    full_database_id: String,
    url: String,
    body: String,
    created_at: String,
    published_at: Option<String>,
    #[serde(default)]
    submitted_at: Option<String>,
    author: Option<Login>,
    reactions: Nodes<Reaction>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    id: String,
    is_resolved: bool,
    path: String,
    /// None for an outdated thread.
    line: Option<u64>,
    original_line: Option<u64>,
    resolved_by: Option<Login>,
    comments: Page<Comment>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct TimelineItem {
    #[serde(rename = "__typename")]
    kind: String,
    actor: Option<Login>,
}

/// The values of the summary that change with the detail. A resolved thread and a new review do not
/// always change `updated_at` at once. A reaction changes none of them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct DetailKey {
    updated_at: String,
    comment_count: Option<u64>,
    review_count: Option<u64>,
    resolved_threads: Vec<String>,
}

impl DetailKey {
    fn of(activity: &Activity) -> DetailKey {
        let resolved = activity.review_threads.nodes.iter().filter(|thread| thread.is_resolved);
        DetailKey {
            updated_at: activity.updated_at.clone(),
            comment_count: activity.total_comments_count,
            review_count: activity.reviews.as_ref().map(|reviews| reviews.total_count),
            resolved_threads: resolved.map(|thread| thread.id.clone()).collect(),
        }
    }
}

/// Also the format of a detail cache file.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct PrDetail {
    key: DetailKey,
    body_editor: Option<Login>,
    reactions: Vec<Reaction>,
    comments: Vec<Comment>,
    reviews: Vec<Comment>,
    threads: Vec<Thread>,
    timeline: Vec<TimelineItem>,
}

/// A comment, or a review with a text.
pub(super) struct ShownComment<'a> {
    pub comment: NormComment,
    pub is_resolved: bool,
    pub reactions: &'a [Reaction],
}

impl PrDetail {
    fn norm_threads(&self) -> Vec<NormThread<'_>> {
        self.threads.iter().filter_map(norm_thread).collect()
    }

    fn submitted_reviews(&self) -> impl Iterator<Item = (&Comment, NormComment)> {
        let submitted = self.reviews.iter().filter(|review| !is_pending(review));
        submitted.map(|review| (review, norm_comment("review", review, "", None)))
    }

    /// The oldest first.
    fn norm_comments<'a>(&'a self, threads: &[NormThread<'a>]) -> Vec<(&'a Comment, NormComment)> {
        // A comment on a line also makes a review with no text.
        let reviews = self.submitted_reviews().filter(|(review, _)| !review.body.is_empty());
        let mut comments: Vec<(&Comment, NormComment)> = self
            .comments
            .iter()
            .map(|comment| (comment, norm_comment("comment", comment, "", None)))
            .chain(reviews)
            .chain(threads.iter().flat_map(|thread| thread.comments.iter().cloned()))
            .collect();
        comments.sort_by_key(|(_, comment)| comment.order);
        comments
    }

    /// The oldest first.
    pub fn shown_comments(&self) -> Vec<ShownComment<'_>> {
        let is_resolved = |thread: &str| self.threads.iter().any(|known| known.is_resolved && known.id == thread);
        self.norm_comments(&self.norm_threads())
            .into_iter()
            .map(|(comment, norm)| ShownComment {
                is_resolved: is_resolved(&norm.thread),
                reactions: &comment.reactions.nodes,
                comment: norm,
            })
            .collect()
    }

    /// The time of the last comment or review of the user, also of an approval with no text.
    pub fn last_comment_ms(&self, me: &str) -> Option<i64> {
        let reviews = self.submitted_reviews().map(|(_, review)| review);
        let comments = self.shown_comments().into_iter().map(|shown| shown.comment);
        let own = reviews.chain(comments).filter(|comment| comment.author == me);
        own.map(|comment| comment.order).max()
    }

    /// As `last_comment_ms`, also with the reactions of the user.
    pub fn last_activity_ms(&self, me: &str) -> Option<i64> {
        let on_comments = self.shown_comments().into_iter().flat_map(|shown| shown.reactions);
        let reactions = self.reactions.iter().chain(on_comments);
        let own = reactions.filter(|reaction| reaction.user() == me);
        own.map(Reaction::time_ms).max().max(self.last_comment_ms(me))
    }
}

/// The items of all pages, the oldest first.
async fn all_pages<A: DeserializeOwned + Into<Page<T>>, T>(
    gh: &Gh,
    query: &str,
    mut variables: Value,
    last: Page<T>,
) -> Result<Vec<T>, ForgeError> {
    let Page {
        mut page_info,
        mut nodes,
    } = last;
    while page_info.has_previous_page {
        variables["before"] = json!(page_info.start_cursor);
        let page: Page<T> = gh.graphql::<A>(query, variables.clone()).await?.into();
        page_info = page.page_info;
        nodes.splice(0..0, page.nodes);
    }
    Ok(nodes)
}

async fn fetch_detail(gh: &Gh, project: &Project, number: u64, key: DetailKey) -> Result<PrDetail, ForgeError> {
    let mut variables = project.variables();
    variables["number"] = json!(number);
    let answer: Answer<DetailAnswer> = gh.graphql(DETAIL_QUERY, variables.clone()).await?;
    let detail = answer.repository.pull_request;
    let (comments, reviews, threads) = tokio::join!(
        all_pages::<Answer<_>, _>(gh, COMMENTS_PAGE, variables.clone(), detail.comments),
        all_pages::<Answer<_>, _>(gh, REVIEWS_PAGE, variables.clone(), detail.reviews),
        all_pages::<Answer<_>, _>(gh, THREADS_PAGE, variables.clone(), detail.review_threads),
    );
    let mut threads = threads?;
    for thread in &mut threads {
        let last = std::mem::take(&mut thread.comments);
        thread.comments.nodes =
            all_pages::<ThreadAnswer, _>(gh, THREAD_COMMENTS_PAGE, json!({"id": thread.id}), last).await?;
    }
    let edits = detail.user_content_edits.map(|edits| edits.nodes).unwrap_or_default();
    Ok(PrDetail {
        key,
        // GitHub gives the newest edit first.
        body_editor: edits.into_iter().next().and_then(|edit| edit.editor),
        reactions: detail.reactions.nodes,
        comments: comments?,
        reviews: reviews?,
        threads,
        timeline: detail.timeline_items.nodes,
    })
}

pub(super) fn stage(state: &str) -> PrStage {
    match state {
        "MERGED" => PrStage::Merged,
        "CLOSED" => PrStage::Closed,
        _ => PrStage::Opened,
    }
}

/// None while GitHub computes it.
fn merge_status(pr: &PrSummary) -> Option<MergeStatus> {
    let changes_requested = || opinions(&pr.base, "CHANGES_REQUESTED").next().is_some();
    if pr.base.mergeable == "CONFLICTING" {
        return Some(MergeStatus::Conflict);
    }
    match pr.merge_state.as_str() {
        "UNKNOWN" => None,
        "DIRTY" => Some(MergeStatus::Conflict),
        "BEHIND" => Some(MergeStatus::NeedsRebase),
        "DRAFT" => Some(MergeStatus::Draft),
        // GitHub allows the merge of a draft in some repos, but the author does not want it.
        _ if pr.base.is_draft => Some(MergeStatus::Draft),
        "CLEAN" | "HAS_HOOKS" | "UNSTABLE" => Some(MergeStatus::Mergeable),
        // GitHub gives no reason of `BLOCKED`.
        _ if changes_requested() => Some(MergeStatus::ChangesRequested),
        _ => Some(MergeStatus::Blocked),
    }
}

/// The users whose last opinion on the PR is `state`.
fn opinions(base: &Base, state: &str) -> impl Iterator<Item = String> {
    base.latest_opinionated_reviews
        .iter()
        .flat_map(|reviews| &reviews.nodes)
        .filter(move |review| review.state == state)
        .map(|review| login(&review.author))
}

/// Most repos with no CI must give no event.
fn missing_ci(pr: &PrSummary, status: Option<MergeStatus>, old: Option<&PrState>) -> Option<MissingCi> {
    let has_conflict = match status {
        Some(status) => status == MergeStatus::Conflict,
        None => old.is_some_and(|old| old.conflicts == Some(true)),
    };
    if stage(&pr.base.state) != PrStage::Opened || has_conflict {
        return None;
    }
    let missing = |detail: String| Some(MissingCi { detail, url: None });
    let status = pr.ci.as_ref().map(|ci| ci.status);
    // Some apps give the result of a required check only after all other CI ended.
    let ended_before = status == old.and_then(|old| old.ci.as_ref()).map(|ci| ci.status);
    match status {
        // The `ci` event of a failure already wakes the agent.
        Some(CiStatus::Running | CiStatus::Failed) => None,
        Some(CiStatus::Held) => Some(MissingCi {
            detail: "a CI run waits for approval".to_string(),
            url: pr.ci.as_ref().and_then(|ci| ci.held_url.clone()),
        }),
        _ if !pr.missing_checks.is_empty() && ended_before => missing(format!(
            "no result of the required checks: {}",
            pr.missing_checks.join(", ")
        )),
        Some(CiStatus::Canceled) if pr.canceled_required_check => missing("a required check is canceled".to_string()),
        Some(CiStatus::Canceled | CiStatus::Passed | CiStatus::Skipped) => None,
        None => match old.is_some_and(|old| old.had_ci) {
            true => missing(format!("no CI for {}", pr.head.chars().take(8).collect::<String>())),
            false => None,
        },
    }
}

/// A label or a review can start more CI of the same head after the event of its result.
fn is_reported(ci: &CommitCi, old: Option<&PrState>) -> bool {
    let reported = old.and_then(|old| old.reported_ci.as_ref());
    reported.is_some_and(|reported| match reported.status {
        CiStatus::Failed => ci.failure_id.as_ref() == Some(&reported.id),
        _ => ci.status == reported.status && ci.id == reported.id,
    })
}

/// GitHub has 8 reactions. The names are the ones of GitLab.
fn reaction_name(content: &str) -> String {
    match content {
        "THUMBS_UP" => "thumbsup".to_string(),
        "THUMBS_DOWN" => "thumbsdown".to_string(),
        "LAUGH" => "laughing".to_string(),
        "HOORAY" => "tada".to_string(),
        other => other.to_lowercase(),
    }
}

/// The comments of a person's review that is not submitted show only to that person.
fn is_pending(comment: &Comment) -> bool {
    comment.state.as_deref() == Some("PENDING")
}

/// `space`: the ids of the three kinds of comments are separate.
fn norm_comment(space: &str, comment: &Comment, thread: &str, position: Option<&Position>) -> NormComment {
    let time = comment
        .submitted_at
        .as_ref()
        .or(comment.published_at.as_ref())
        .unwrap_or(&comment.created_at);
    NormComment {
        id: format!("{space}-{}", comment.full_database_id),
        order: utc_milliseconds(time).unwrap_or_default(),
        body: comment.body.clone(),
        url: comment.url.clone(),
        author: login(&comment.author),
        position: position.cloned(),
        thread: thread.to_string(),
    }
}

struct NormThread<'a> {
    thread: &'a Thread,
    comments: Vec<(&'a Comment, NormComment)>,
}

fn norm_thread(thread: &Thread) -> Option<NormThread<'_>> {
    let position = Position {
        path: thread.path.clone(),
        line: thread.line.or(thread.original_line),
    };
    let comments: Vec<(&Comment, NormComment)> = thread
        .comments
        .nodes
        .iter()
        .filter(|comment| !is_pending(comment))
        .map(|comment| (comment, norm_comment("thread", comment, &thread.id, Some(&position))))
        .collect();
    (!comments.is_empty()).then_some(NormThread { thread, comments })
}

fn unaddressed(thread: &NormThread, me: &str) -> Option<Unaddressed> {
    let (comment, last) = thread.comments.last()?;
    let reacted = comment.reactions.nodes.iter().any(|reaction| reaction.user() == me);
    (!thread.thread.is_resolved && last.author != me && !reacted).then(|| Unaddressed {
        last: last.clone(),
        position: last.position.clone(),
        thread: thread.thread.id.clone(),
        you_commented: thread.comments.iter().any(|(_, comment)| comment.author == me),
    })
}

fn resolved_by_other(thread: &NormThread, me: &str) -> Option<ResolvedThread> {
    let (_, first) = thread.comments.first()?;
    (thread.thread.is_resolved && first.author == me).then(|| ResolvedThread {
        id: thread.thread.id.clone(),
        by: login(&thread.thread.resolved_by),
        first: first.clone(),
    })
}

/// `old` is the state of the last check.
fn normalize(pr: &PrSummary, detail: &PrDetail, me: &str, old: Option<&PrState>) -> NormPr {
    let base = &pr.base;
    let threads = detail.norm_threads();
    let comments = detail.norm_comments(&threads);
    let on_pr = detail.reactions.iter().map(|reaction| {
        let (name, user) = (reaction.name(), reaction.user());
        NormReaction {
            key: format!("pr:{name}:{user}"),
            name,
            user,
            on: None,
            url: None,
            position: None,
        }
    });
    let on_comments = comments.iter().flat_map(|(comment, norm)| {
        comment.reactions.nodes.iter().map(|reaction| {
            let (name, user) = (reaction.name(), reaction.user());
            NormReaction {
                key: format!("{}:{name}:{user}", norm.id),
                name,
                user,
                on: Some(norm.author.clone()),
                url: Some(norm.url.clone()),
                position: norm.position.clone(),
            }
        })
    });
    let reactions = on_pr.chain(on_comments).collect();
    let actor = |kinds: &[&str]| {
        let item = detail.timeline.iter().rfind(|item| kinds.contains(&item.kind.as_str()));
        item.map(|item| login(&item.actor)).unwrap_or_default()
    };
    let names = |users: &[Login]| users.iter().map(|user| user.login.clone()).collect();
    let mut labels: Vec<String> = base
        .labels
        .iter()
        .flat_map(|labels| &labels.nodes)
        .map(|label| label.name.clone())
        .collect();
    labels.sort();
    let status = merge_status(pr);
    NormPr {
        number: base.number,
        assignees: names(&base.assignees.nodes),
        title: base.title.clone(),
        url: base.url.clone(),
        branch: base.head_ref_name.clone(),
        target_branch: base.base_ref_name.clone(),
        state: stage(&base.state),
        merge_user: base
            .merged_by
            .as_ref()
            .map(|user| user.login.clone())
            .unwrap_or_default(),
        draft: base.is_draft,
        draft_user: actor(&["ConvertToDraftEvent", "ReadyForReviewEvent"]),
        close_user: actor(&["ClosedEvent"]),
        description: base.body.clone(),
        labels,
        title_user: actor(&["RenamedTitleEvent"]),
        description_user: detail
            .body_editor
            .as_ref()
            .map(|user| user.login.clone())
            .unwrap_or_default(),
        labels_user: actor(&["LabeledEvent", "UnlabeledEvent"]),
        base: Some(base.base_ref_oid.clone()),
        head: Some(pr.head.clone()),
        resolved_mine: threads
            .iter()
            .filter_map(|thread| resolved_by_other(thread, me))
            .collect(),
        ci: pr.ci.as_ref().map(|ci| NormCi {
            id: ci.id.clone(),
            status: ci.status,
            is_reported: is_reported(ci, old),
            logs: pr.head.clone(),
            url: ci.held_url.clone().unwrap_or_else(|| format!("{}/checks", base.url)),
        }),
        missing_ci: missing_ci(pr, status, old),
        required_ci_missing: !pr.missing_checks.is_empty(),
        no_ci_repeat: NoCiRepeat::AfterFinishedCi,
        approved_by: opinions(base, "APPROVED").collect(),
        merge_status: status,
        conflicts: status.map(|status| status == MergeStatus::Conflict),
        mergeable: status.map(|status| status == MergeStatus::Mergeable),
        threads_block_merge: false,
        comments: comments.into_iter().map(|(_, comment)| comment).collect(),
        reactions,
        open_threads: threads.iter().filter(|thread| !thread.thread.is_resolved).count(),
        unaddressed: threads.iter().filter_map(|thread| unaddressed(thread, me)).collect(),
    }
}

async fn fetch_pr(context: &CheckContext, summary: &Summary, number: u64) -> Result<PrDetail, ForgeError> {
    let pr = summary
        .prs
        .get(&number)
        .ok_or_else(|| ForgeError::Permanent(format!("PR #{number}: not found, or no access")))?;
    cached_detail(context, number, &pr.base.activity, !context.cache.is_full()).await
}

/// `can_reuse`: the detail of an earlier round with the same activity is good enough.
pub(super) async fn cached_detail(
    context: &CheckContext,
    number: u64,
    activity: &Activity,
    can_reuse: bool,
) -> Result<PrDetail, ForgeError> {
    let key = DetailKey::of(activity);
    let name = format!("{}-{number}.json", context.project.detail_prefix());
    let is_current = |detail: &PrDetail| can_reuse && detail.key == key;
    let fetch = fetch_detail(&context.gh, &context.project, number, key.clone());
    context.cache.detail(&name, is_current, fetch).await
}

/// Adds the failed jobs to the events of failed CI. Call this before the state is saved, so that a
/// failed call gives the events again.
async fn add_jobs(gh: &Gh, summary: &Summary, events: &mut [Event]) -> Result<(), ForgeError> {
    for event in events
        .iter_mut()
        .filter(|event| event.kind == EventKind::Ci && event.jobs.is_some())
    {
        let ci = event.number.and_then(|number| summary.prs.get(&number)?.ci.as_ref());
        let checks = ci.map(|ci| ci.failed.as_slice()).unwrap_or_default();
        let failures = fetch_failures(gh, &job_nodes(checks)).await?;
        set_failed_checks(event, checks, failures);
    }
    Ok(())
}

pub(super) fn job_nodes(checks: &[FailedCheck]) -> Vec<String> {
    let jobs = checks.iter().filter_map(|check| check.job.as_ref());
    jobs.map(|job| job.node_id.clone()).collect()
}

pub(super) fn set_failed_checks(event: &mut Event, checks: &[FailedCheck], mut failures: Failures) {
    let failed = checks.iter().filter_map(|check| {
        let job = check.job.as_ref()?;
        let JobFailure { class, reason } = failures.remove(&job.node_id).unwrap_or_default();
        Some(FailedJob {
            id: job.id,
            name: check.name.clone(),
            failure_class: class,
            failure_reason: reason,
            run_id: Some(job.run_id),
        })
    });
    event.failed = Some(failed.collect());
    let mut names: Vec<String> = checks.iter().map(|check| check.name.clone()).collect();
    names.sort();
    names.dedup();
    event.jobs = Some(names);
}

pub(super) async fn check_prs(context: &Arc<CheckContext>) -> Result<Vec<Event>, ForgeError> {
    let summary = context.summary()?;
    let old: Option<PrsState> = match context.args.reset {
        true => None,
        false => state::load(&context.state)?,
    };
    let fetches: Vec<Task<_>> = context
        .args
        .prs
        .iter()
        .map(|number| {
            let (context, number) = (context.clone(), *number);
            Box::pin(async move { fetch_pr(&context, context.summary()?, number).await }) as Task<_>
        })
        .collect();
    let details: Vec<PrDetail> = parallel(fetches).await.into_iter().collect::<Result<_, _>>()?;
    let now: Vec<NormPr> = std::iter::zip(&context.args.prs, &details)
        .map(|(number, detail)| {
            let old = old.as_ref().and_then(|old| old.prs.get(&number.to_string()));
            normalize(&summary.prs[number], detail, &summary.me, old)
        })
        .collect();
    let author = !context.args.review;
    let (new_state, mut events) = prs_compare(&now, old.as_ref(), &summary.me, author, now_seconds());
    add_jobs(&context.gh, summary, &mut events).await?;
    state::save(&context.state, &new_state)?;
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::ci::{CiId, CiResult};

    /// The held PR has no CI result, a review, and a base branch with rules.
    fn summary(change: impl FnOnce(&mut Value)) -> PrSummary {
        let text = include_str!("../../../tests/fixtures/github/held.json");
        let mut base = serde_json::from_str::<Value>(text).unwrap()["Base"].take();
        change(&mut base);
        PrSummary {
            base: serde_json::from_value(base).unwrap(),
            head: "0123456789".to_string(),
            merge_state: "CLEAN".to_string(),
            ci: None,
            missing_checks: Vec::new(),
            canceled_required_check: false,
        }
    }

    #[test]
    fn each_value_that_can_change_with_the_detail_changes_its_key() {
        type Change = fn(&mut Value);
        let changes: [(&str, Change); 4] = [
            ("time", |base| base["updatedAt"] = json!("2030-01-01T00:00:00Z")),
            ("comments", |base| base["totalCommentsCount"] = json!(99)),
            ("reviews", |base| base["reviews"] = json!({"totalCount": 99})),
            ("threads", |base| {
                base["reviewThreads"] = json!({"nodes": [{"id": "T", "isResolved": true}]});
            }),
        ];
        let known = DetailKey::of(&summary(|_| {}).base.activity);

        for (name, change) in changes {
            assert_ne!(DetailKey::of(&summary(change).base.activity), known, "{name}");
        }
        assert_eq!(DetailKey::of(&summary(|_| {}).base.activity), known);
    }

    #[test]
    fn github_values_give_the_merge_status() {
        use MergeStatus::{Blocked, ChangesRequested, Conflict, Draft, Mergeable, NeedsRebase};
        let changes = json!({"nodes": [{"state": "CHANGES_REQUESTED", "author": null}]});
        let status = |mergeable: &str, state: &str, is_draft: bool, reviews: &Value| {
            let mut pr = summary(|base| {
                base["mergeable"] = json!(mergeable);
                base["isDraft"] = json!(is_draft);
                base["latestOpinionatedReviews"] = reviews.clone();
            });
            pr.merge_state = state.to_string();
            merge_status(&pr)
        };

        for (mergeable, state, is_draft, reviews, expected) in [
            ("MERGEABLE", "CLEAN", false, &Value::Null, Some(Mergeable)),
            ("MERGEABLE", "HAS_HOOKS", false, &Value::Null, Some(Mergeable)),
            ("MERGEABLE", "UNSTABLE", false, &Value::Null, Some(Mergeable)),
            ("MERGEABLE", "CLEAN", false, &changes, Some(Mergeable)),
            ("CONFLICTING", "UNKNOWN", false, &Value::Null, Some(Conflict)),
            ("CONFLICTING", "DIRTY", true, &Value::Null, Some(Conflict)),
            ("MERGEABLE", "BEHIND", false, &Value::Null, Some(NeedsRebase)),
            ("MERGEABLE", "BLOCKED", false, &Value::Null, Some(Blocked)),
            ("MERGEABLE", "BLOCKED", false, &changes, Some(ChangesRequested)),
            ("MERGEABLE", "DRAFT", true, &Value::Null, Some(Draft)),
            ("MERGEABLE", "UNSTABLE", true, &Value::Null, Some(Draft)),
            ("UNKNOWN", "UNKNOWN", false, &Value::Null, None),
        ] {
            let status = status(mergeable, state, is_draft, reviews);
            assert_eq!(status, expected, "{mergeable} {state} draft: {is_draft}");
        }
    }

    #[test]
    fn the_ci_and_the_rules_give_the_missing_ci() {
        let detail = |status: Option<CiStatus>, missing: &[&str], canceled: bool| {
            let mut pr = summary(|_| {});
            pr.ci = status.map(|status| CommitCi {
                id: CiId::new("1"),
                status,
                failure_id: None,
                held_url: None,
                failed: Vec::new(),
            });
            pr.missing_checks = missing.iter().map(|name| name.to_string()).collect();
            pr.canceled_required_check = canceled;
            let old = PrState {
                ci: status.map(|status| CiResult {
                    id: CiId::new("1"),
                    status,
                }),
                ..PrState::default()
            };
            missing_ci(&pr, Some(MergeStatus::Blocked), Some(&old)).map(|missing| missing.detail)
        };
        let required = Some("no result of the required checks: a, b".to_string());

        assert_eq!(detail(None, &[], false), None);
        assert_eq!(detail(None, &["a", "b"], false), required);
        assert_eq!(detail(Some(CiStatus::Passed), &["a", "b"], false), required);
        assert_eq!(detail(Some(CiStatus::Running), &["a", "b"], false), None);
        assert_eq!(detail(Some(CiStatus::Failed), &["a", "b"], false), None);
        assert_eq!(detail(Some(CiStatus::Canceled), &[], false), None);
        assert_eq!(
            detail(Some(CiStatus::Canceled), &[], true),
            Some("a required check is canceled".to_string())
        );
        assert_eq!(
            detail(Some(CiStatus::Held), &["a"], false),
            Some("a CI run waits for approval".to_string())
        );
    }
}
