//! The hub check: the to-dos, the comments, and the trunk CI of a repo.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::json;

use super::prs::{PrDetail, cached_detail, stage};
use super::summary::{Activity, Label, PrAnswers, PrQuery, fetch_prs};
use super::trunk::{add_jobs, fetch_trunk};
use super::{CheckContext, Login, Nodes, Project, login, todos};
use crate::forge::ForgeError;
use crate::forge::event::Event;
use crate::forge::hub::{
    CommentReactions, HubComment, HubComments, HubInput, HubPr, HubReaction, WINDOW_SECONDS, hub_compare,
};
use crate::forge::state::{self, HubState, PrStage};
use crate::gh::Gh;
use crate::parallel::{Task, parallel};
use crate::platform::{now_seconds, utc_date, utc_seconds};

/// The searches give only numbers: one call for all of them costs 1 point.
const HUB_QUERY: &str = "query Hub($owner: String!, $repo: String!, $own: String!, $commented: String!,
    $requested: String!, $assigned: String!, $mentioned: String!) {
  viewer { login }
  repository(owner: $owner, name: $repo) { nameWithOwner defaultBranchRef { name }
    pullRequests(states: OPEN, first: 100, orderBy: {field: CREATED_AT, direction: DESC}) { nodes {
      number title url headRefName author { login } labels(first: 100) { nodes { name } } } } }
  own: search(type: ISSUE, first: 100, query: $own) { ...Numbers }
  commented: search(type: ISSUE, first: 100, query: $commented) { ...Numbers }
  requested: search(type: ISSUE, first: 100, query: $requested) { ...Numbers }
  assigned: search(type: ISSUE, first: 100, query: $assigned) { ...Numbers }
  mentioned: search(type: ISSUE, first: 100, query: $mentioned) { ...Numbers }
}
fragment Numbers on SearchResultItemConnection { nodes { ... on PullRequest { number } } }";

const HUB_PR: PrQuery = PrQuery {
    name: "HubPr",
    fields: "number title url state isDraft body createdAt mergedAt closedAt headRefName
  author { login } assignees(first: 20) { nodes { login } }
  reviewRequests(first: 50) { nodes { requestedReviewer { __typename ... on User { login } } } }
  timelineItems(last: 100, itemTypes: [REVIEW_REQUESTED_EVENT, ASSIGNED_EVENT]) { nodes { __typename
    ... on ReviewRequestedEvent { actor { login }
      requestedReviewer { __typename ... on User { login } } }
    ... on AssignedEvent { createdAt actor { login } assignee { ... on User { login } } } } }
  updatedAt totalCommentsCount reviews { totalCount } reviewThreads(first: 100) { nodes { id isResolved } }",
    prs_per_call: 50,
};

#[derive(Clone, Debug)]
pub struct HubSummary {
    me: String,
    /// None for a repo with no commit.
    trunk: Option<String>,
    /// The newest 100 open PRs.
    opened: Vec<HubPr>,
    own: Vec<u64>,
    /// The PRs of other authors that the user commented on, and that changed in the window. Also the
    /// merged and closed ones.
    commented: Vec<u64>,
    /// The open PRs of other authors, for each kind of to-do.
    requested: Vec<u64>,
    assigned: Vec<u64>,
    mentioned: Vec<u64>,
}

impl HubSummary {
    pub(super) fn with_detail(&self) -> BTreeSet<u64> {
        let lists = [&self.commented, &self.assigned, &self.mentioned];
        lists.into_iter().flatten().copied().collect()
    }
}

#[derive(Deserialize)]
struct Numbered {
    number: u64,
}

fn window_start(now: i64) -> i64 {
    now - WINDOW_SECONDS
}

pub(super) async fn fetch_hub_summary(gh: &Gh, project: &Project) -> Result<HubSummary, ForgeError> {
    #[derive(Deserialize)]
    struct Answer {
        viewer: Login,
        repository: Repository,
        own: Nodes<Numbered>,
        commented: Nodes<Numbered>,
        requested: Nodes<Numbered>,
        assigned: Nodes<Numbered>,
        mentioned: Nodes<Numbered>,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Repository {
        name_with_owner: String,
        default_branch_ref: Option<Branch>,
        pull_requests: Nodes<OpenPr>,
    }
    #[derive(Deserialize)]
    struct Branch {
        name: String,
    }
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct OpenPr {
        number: u64,
        title: String,
        url: String,
        head_ref_name: String,
        author: Option<Login>,
        labels: Option<Nodes<Label>>,
    }
    let since = utc_date(window_start(now_seconds()));
    let variables_of = |repo: &str| {
        let search = |filter: &str| json!(format!("repo:{repo} is:pr {filter} sort:updated-desc"));
        let mut variables = project.variables();
        variables["own"] = search("is:open author:@me");
        variables["commented"] = search(&format!("-author:@me commenter:@me updated:>={since}"));
        variables["requested"] = search("is:open -author:@me review-requested:@me");
        variables["assigned"] = search("is:open -author:@me assignee:@me");
        variables["mentioned"] = search(&format!("is:open -author:@me mentions:@me updated:>={since}"));
        variables
    };
    let known_name = format!("{}/{}", project.owner, project.name);
    let mut answer: Answer = gh.graphql(HUB_QUERY, variables_of(&known_name)).await?;
    // A search finds nothing with the old name of a renamed repo. Other calls follow the new name.
    let name = &answer.repository.name_with_owner;
    if !name.eq_ignore_ascii_case(&known_name) {
        answer = gh.graphql(HUB_QUERY, variables_of(name)).await?;
    }
    let numbers = |list: Nodes<Numbered>| list.nodes.into_iter().map(|pr| pr.number).collect();
    let opened = answer.repository.pull_requests.nodes.into_iter().map(|pr| HubPr {
        number: pr.number,
        title: pr.title,
        state: PrStage::Opened,
        branch: pr.head_ref_name,
        url: pr.url,
        author: login(&pr.author),
        labels: pr
            .labels
            .into_iter()
            .flat_map(|labels| labels.nodes)
            .map(|label| label.name)
            .collect(),
        ended_at: None,
        comments_key: String::new(),
    });
    Ok(HubSummary {
        me: answer.viewer.login,
        trunk: answer.repository.default_branch_ref.map(|branch| branch.name),
        opened: opened.collect(),
        own: numbers(answer.own),
        commented: numbers(answer.commented),
        requested: numbers(answer.requested),
        assigned: numbers(answer.assigned),
        mentioned: numbers(answer.mentioned),
    })
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct HubBase {
    pub number: u64,
    pub title: String,
    pub url: String,
    state: String,
    pub is_draft: bool,
    pub body: String,
    pub created_at: String,
    merged_at: Option<String>,
    closed_at: Option<String>,
    pub head_ref_name: String,
    pub author: Option<Login>,
    pub assignees: Nodes<Login>,
    pub review_requests: Option<Nodes<ReviewRequest>>,
    pub timeline_items: Nodes<Request>,
    #[serde(flatten)]
    activity: Activity,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReviewRequest {
    pub requested_reviewer: Option<Reviewer>,
}

/// A team shows only to its members, else the reviewer is null.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Reviewer {
    #[serde(rename = "__typename")]
    pub kind: String,
    pub login: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "__typename")]
pub(super) enum Request {
    #[serde(rename = "ReviewRequestedEvent", rename_all = "camelCase")]
    Review {
        actor: Option<Login>,
        requested_reviewer: Option<Reviewer>,
    },
    #[serde(rename = "AssignedEvent", rename_all = "camelCase")]
    Assignment {
        created_at: String,
        actor: Option<Login>,
        assignee: Option<Assignee>,
    },
}

/// Empty for a user of another type, for example a bot.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Assignee {
    pub login: Option<String>,
}

impl HubBase {
    fn stage(&self) -> PrStage {
        stage(&self.state)
    }
}

impl From<&HubBase> for HubPr {
    fn from(pr: &HubBase) -> HubPr {
        // A merged PR has both times.
        let ended_at = pr.merged_at.as_ref().or(pr.closed_at.as_ref());
        HubPr {
            number: pr.number,
            title: pr.title.clone(),
            state: pr.stage(),
            branch: pr.head_ref_name.clone(),
            url: pr.url.clone(),
            author: login(&pr.author),
            labels: Vec::new(),
            ended_at: ended_at.and_then(|time| utc_seconds(time)),
            comments_key: String::new(),
        }
    }
}

struct HubDetail {
    pr: HubBase,
    detail: PrDetail,
}

impl HubDetail {
    /// `since_ms` is the start of the window.
    fn is_watched(&self, me: &str, since_ms: i64) -> bool {
        let comments = self.detail.shown_comments();
        let mut comments = comments.iter().map(|shown| &shown.comment);
        comments.any(|comment| comment.author == me && comment.order >= since_ms)
    }

    fn comments(&self, me: &str) -> HubComments {
        let comments = self.detail.shown_comments().into_iter().map(|shown| HubComment {
            id: shown.comment.id,
            order: shown.comment.order,
            author: shown.comment.author,
            body: shown.comment.body,
            url: shown.comment.url,
            resolved: shown.is_resolved,
        });
        HubComments {
            number: self.pr.number,
            comments: comments.collect(),
            last_own_order: self.detail.last_comment_ms(me),
        }
    }

    /// Of the comments for which `filter` gives true for the author and the time.
    fn reactions(&self, filter: impl Fn(&str, i64) -> bool) -> Vec<CommentReactions> {
        let comments = self.detail.shown_comments().into_iter();
        let comments = comments.filter(|shown| filter(&shown.comment.author, shown.comment.order));
        comments
            .map(|shown| CommentReactions {
                number: self.pr.number,
                id: shown.comment.id,
                url: shown.comment.url,
                reactions: shown
                    .reactions
                    .iter()
                    .map(|reaction| HubReaction {
                        name: reaction.name(),
                        user: reaction.user(),
                    })
                    .collect(),
            })
            .collect()
    }
}

/// The PRs `numbers`, and the detail of the ones in `with_detail`.
async fn fetch_hub_prs(
    context: &Arc<CheckContext>,
    numbers: &[u64],
    with_detail: &BTreeSet<u64>,
) -> Result<(Vec<HubBase>, Vec<HubDetail>), ForgeError> {
    let (_, prs): PrAnswers<HubBase> = fetch_prs(&context.gh, &context.project, &HUB_PR, numbers).await?;
    let fetches = prs
        .values()
        .filter(|pr| with_detail.contains(&pr.number))
        .map(|pr| {
            let (context, pr) = (context.clone(), pr.clone());
            Box::pin(async move {
                // Only a reaction changes no activity. For a PR that ended, it is not worth the points.
                let can_reuse = !context.cache.is_full() || pr.stage() != PrStage::Opened;
                let detail = cached_detail(&context, pr.number, &pr.activity, can_reuse).await?;
                Ok(HubDetail { pr, detail })
            }) as Task<_>
        })
        .collect();
    let details = parallel(fetches).await.into_iter().collect::<Result<_, ForgeError>>()?;
    Ok((prs.into_values().collect(), details))
}

pub(super) async fn check_hub(context: &Arc<CheckContext>) -> Result<Vec<Event>, ForgeError> {
    let summary = context.summary()?.hub.as_ref();
    let hub = summary.ok_or_else(|| ForgeError::Other("the round has no hub summary".to_string()))?;
    let old: Option<HubState> = match context.args.reset {
        true => None,
        false => state::load(&context.state)?,
    };
    let me = hub.me.as_str();
    let now = now_seconds();
    let since_ms = window_start(now) * 1000;
    let with_detail = hub.with_detail();
    let numbers: BTreeSet<u64> = with_detail
        .iter()
        .chain(&hub.requested)
        .chain(&context.args.item_prs)
        .copied()
        .collect();
    let numbers: Vec<u64> = numbers.into_iter().collect();
    let (prs, trunk) = tokio::join!(
        fetch_hub_prs(context, &numbers, &with_detail),
        fetch_trunk(&context.gh, &context.project, hub.trunk.as_deref())
    );
    let ((prs, details), trunk) = (prs?, trunk?);
    let is_open = |pr: &HubBase| pr.stage() == PrStage::Opened;
    let requests = prs
        .iter()
        .filter(|pr| is_open(pr) && hub.requested.contains(&pr.number))
        .filter_map(|pr| todos::review_request(pr, me));
    let open = || details.iter().filter(|known| is_open(&known.pr));
    let assignments = open()
        .filter(|known| hub.assigned.contains(&known.pr.number))
        .filter_map(|known| todos::assignment(&known.pr, &known.detail, me));
    let mentions = open()
        .filter(|known| hub.mentioned.contains(&known.pr.number))
        .filter_map(|known| todos::mention(&known.pr, &known.detail, me, since_ms));
    let watched: Vec<&HubDetail> = details
        .iter()
        .filter(|known| hub.commented.contains(&known.pr.number) && known.is_watched(me, since_ms))
        .collect();
    let input = HubInput {
        me: me.to_string(),
        trunk: hub.trunk.clone().unwrap_or_default(),
        todos: requests.chain(assignments).chain(mentions).collect(),
        reviews: Vec::new(),
        opened: hub.opened.clone(),
        watched: watched.iter().map(|known| HubPr::from(&known.pr)).collect(),
        comments: watched.iter().map(|known| known.comments(me)).collect(),
        unread: Vec::new(),
        reactions: watched
            .iter()
            .flat_map(|known| known.reactions(|author, time| author == me && time >= since_ms))
            .collect(),
        open_reactions: watched
            .iter()
            .flat_map(|known| known.reactions(|author, _| author != me))
            .collect(),
        trunk_ci: trunk.ci.clone(),
        own: hub.own.clone(),
        item_prs: prs
            .iter()
            .filter(|pr| context.args.item_prs.contains(&pr.number))
            .map(HubPr::from)
            .collect(),
        route_labels: context.args.route_labels.clone(),
        now,
    };
    let (new_state, mut events) = hub_compare(&input, old.as_ref(), &context.args.skip_prs);
    add_jobs(&context.gh, &context.project, &trunk, &mut events).await?;
    state::save(&context.state, &new_state)?;
    Ok(events)
}
