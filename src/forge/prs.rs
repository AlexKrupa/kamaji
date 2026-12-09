use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::event::{Event, EventKind, short};
use super::state::{self, PipelineState, PrState, PrsState, WorktreeStatus};
use super::summary::PrSummary;
use super::{CheckContext, ForgeError, PrCache, SummaryRound, add_jobs, all_ok, api_json, api_pages};
use crate::glab::{self, Task, permission_for};
use crate::interval::is_network_error;
use crate::persist;
use crate::platform::{now_seconds, utc_seconds};

macro_rules! mr_base_fields {
    () => {
        "iid title webUrl sourceBranch targetBranch state draft
    mergeUser { username }
    headPipeline { id status sha mergeRequestEventType }
    approvedBy { nodes { username } }
    detailedMergeStatus conflicts mergeable
    mergeabilityChecks { identifier status }"
    };
}
pub(crate) use mr_base_fields;

const MR_QUERY: &str = concat!(
    "query($path: ID!, $iid: String!) {
  currentUser { username }
  project(fullPath: $path) { mergeRequest(iid: $iid) {
    ",
    mr_base_fields!(),
    "
  } }
}"
);

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Username {
    pub username: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Nodes<T> {
    pub nodes: Vec<T>,
}

/// Also the format of a PR cache file. With a fine-grained token, GraphQL gives no discussions,
/// diff refs, or reactions, and no error, thus they come from REST.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MrData {
    pub current_user: Username,
    pub project: MrProject,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MrProject {
    pub merge_request: GqlMr,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GqlMr {
    #[serde(flatten)]
    pub base: GqlMrBase,
    pub description: String,
    pub labels: Vec<String>,
    pub diff_refs: Option<DiffRefs>,
    pub award_emoji: Nodes<GqlEmoji>,
    pub discussions: Nodes<GqlDiscussion>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GqlMrBase {
    pub iid: String,
    pub title: String,
    pub web_url: String,
    pub source_branch: String,
    #[serde(default)]
    pub target_branch: String,
    pub state: String,
    pub draft: bool,
    pub merge_user: Option<Username>,
    pub head_pipeline: Option<GqlPipeline>,
    pub approved_by: Nodes<Username>,
    pub detailed_merge_status: Option<String>,
    pub conflicts: Option<bool>,
    pub mergeable: Option<bool>,
    #[serde(default)]
    pub mergeability_checks: Vec<MergeabilityCheck>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MergeabilityCheck {
    pub identifier: String,
    pub status: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GqlPipeline {
    pub id: String,
    pub status: String,
    #[serde(default)]
    pub sha: Option<String>,
    #[serde(default, rename = "mergeRequestEventType")]
    pub event_type: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffRefs {
    pub base_sha: Option<String>,
    pub head_sha: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct GqlEmoji {
    pub name: String,
    pub user: Username,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GqlDiscussion {
    pub id: String,
    pub resolvable: bool,
    pub resolved: bool,
    pub resolved_by: Option<OptionalUser>,
    pub notes: Nodes<GqlNote>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct OptionalUser {
    pub username: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GqlNote {
    pub id: String,
    pub body: String,
    pub system: bool,
    pub url: String,
    pub author: Username,
    pub position: Option<Position>,
    pub award_emoji: Nodes<GqlEmoji>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Position {
    pub new_path: Option<String>,
    pub new_line: Option<u64>,
}

#[derive(Deserialize)]
struct GqlResponse {
    data: Option<GqlResponseData>,
    errors: Option<serde_json::Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlResponseData {
    current_user: Option<Username>,
    project: Option<GqlResponseProject>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlResponseProject {
    merge_request: Option<GqlMrBase>,
}

#[derive(Deserialize)]
struct RestMr {
    description: Option<String>,
    labels: Option<Vec<String>>,
    diff_refs: Option<RestDiffRefs>,
    user_notes_count: Option<u64>,
    updated_at: Option<String>,
}

#[derive(Deserialize)]
struct RestDiffRefs {
    base_sha: Option<String>,
    head_sha: Option<String>,
}

#[derive(Deserialize)]
struct RestDiscussion {
    id: String,
    notes: Vec<RestNote>,
}

#[derive(Deserialize)]
struct RestNote {
    id: u64,
    body: String,
    system: Option<bool>,
    author: Username,
    position: Option<RestPosition>,
    resolvable: Option<bool>,
    resolved: Option<bool>,
    resolved_by: Option<OptionalUser>,
}

#[derive(Deserialize)]
struct RestPosition {
    new_path: Option<String>,
    new_line: Option<u64>,
}

/// The PR detail: the REST data of a PR. In GraphQL mode, also the format of a detail cache file,
/// with the `updatedAt` and `userNotesCount` of the summary at the fetch.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct PrDetail {
    updated_at: String,
    user_notes_count: u64,
    description: String,
    labels: Vec<String>,
    diff_refs: Option<DiffRefs>,
    award_emoji: Nodes<GqlEmoji>,
    discussions: Nodes<GqlDiscussion>,
}

/// The REST calls of the PR detail, before the note URLs are known.
struct RestDetail {
    mr: RestMr,
    discussions: Vec<RestDiscussion>,
    pr_emoji: Vec<GqlEmoji>,
    emoji_by_note: BTreeMap<u64, Vec<GqlEmoji>>,
}

impl RestDetail {
    /// `url` is the URL of the PR. `updated_at` and `user_notes_count` are the summary values of
    /// a detail cache file.
    fn into_detail(self, url: &str, updated_at: String, user_notes_count: u64) -> PrDetail {
        PrDetail {
            updated_at,
            user_notes_count,
            description: self.mr.description.unwrap_or_default(),
            labels: self.mr.labels.unwrap_or_default(),
            diff_refs: self.mr.diff_refs.map(|refs| DiffRefs {
                base_sha: refs.base_sha,
                head_sha: refs.head_sha,
            }),
            award_emoji: Nodes { nodes: self.pr_emoji },
            discussions: Nodes {
                nodes: self
                    .discussions
                    .into_iter()
                    .map(|discussion| gql_discussion(discussion, url, &self.emoji_by_note))
                    .collect(),
            },
        }
    }
}

fn mr_data(me: String, base: GqlMrBase, detail: PrDetail) -> MrData {
    MrData {
        current_user: Username { username: me },
        project: MrProject {
            merge_request: GqlMr {
                base,
                description: detail.description,
                labels: detail.labels,
                diff_refs: detail.diff_refs,
                award_emoji: detail.award_emoji,
                discussions: detail.discussions,
            },
        },
    }
}

pub async fn fetch_pr(ctx: &CheckContext, iid: u64) -> Result<MrData, ForgeError> {
    let name = format!("{}-{iid}.json", ctx.project_ref);
    let _fetch = match &ctx.cache {
        Some(cache) => Some(cache.lock(&name).await),
        None => None,
    };
    let cached = ctx.cache.as_ref().map(|cache| cache.dir.join(&name));
    if let Some(file) = &cached
        && let Ok(text) = std::fs::read_to_string(file)
    {
        return serde_json::from_str(&text).map_err(|error| ForgeError::Other(format!("{}: {error}", file.display())));
    }
    let summary = ctx.cache.as_deref().and_then(|cache| {
        let round = cache.round.as_ref()?;
        Some((cache, round, round.summary.prs.get(&iid)?))
    });
    let data = match summary {
        Some((cache, round, pr)) => summary_pr(ctx, iid, cache, round, pr, &name).await?,
        None => rest_pr(ctx, iid).await?,
    };
    if let Some(file) = &cached {
        persist::write_json(file, &data).map_err(|error| ForgeError::Other(format!("{}: {error}", file.display())))?;
    }
    Ok(data)
}

/// GraphQL mode: the PR fields come from the summary, and the PR detail from the detail cache
/// unless the PR changed or the round is full.
async fn summary_pr(
    ctx: &CheckContext,
    iid: u64,
    cache: &PrCache,
    round: &SummaryRound,
    pr: &PrSummary,
    name: &str,
) -> Result<MrData, ForgeError> {
    let file = round.details.join(name);
    let saved = std::fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str::<PrDetail>(&text).ok())
        .filter(|detail| detail.updated_at == pr.updated_at && detail.user_notes_count == pr.user_notes_count);
    let detail = match saved {
        Some(detail) if !round.full => detail,
        _ => {
            let rest = rest_detail(ctx, iid, rest_fetch(ctx, iid).await).await?;
            // A note between the summary and the REST call changes both counts and `updated_at`.
            let rest_seconds = rest.mr.updated_at.as_deref().and_then(utc_seconds);
            let same_time = rest_seconds.is_some() && rest_seconds == utc_seconds(&pr.updated_at);
            if same_time && rest.mr.user_notes_count.unwrap_or(0) != pr.user_notes_count {
                cache.record_mismatch(format!("notes count differs from REST on !{iid}"));
            }
            let detail = rest.into_detail(&pr.base.web_url, pr.updated_at.clone(), pr.user_notes_count);
            // The cache only saves calls: a failed write costs a REST fetch in the next round.
            let _ = std::fs::create_dir_all(&round.details);
            let _ = persist::write_json(&file, &detail);
            detail
        }
    };
    Ok(mr_data(round.summary.me.clone(), pr.base.clone(), detail))
}

async fn rest_pr(ctx: &CheckContext, iid: u64) -> Result<MrData, ForgeError> {
    let query = format!("query={MR_QUERY}");
    let path = format!("path={}", ctx.project);
    let iid_field = format!("iid={iid}");
    let graphql_args = ["api", "graphql", "-f", &query, "-f", &path, "-f", &iid_field];
    let (graphql, fetched) = tokio::join!(glab::run(&ctx.repo, &graphql_args), rest_fetch(ctx, iid));
    let (me, base) = graphql_pr(graphql, ctx, iid)?;
    let detail = rest_detail(ctx, iid, fetched)
        .await?
        .into_detail(&base.web_url, String::new(), 0);
    Ok(mr_data(me, base, detail))
}

type RestFetch = (
    Result<RestMr, ForgeError>,
    Result<Vec<RestDiscussion>, ForgeError>,
    Result<Vec<GqlEmoji>, ForgeError>,
);

async fn rest_fetch(ctx: &CheckContext, iid: u64) -> RestFetch {
    let mr_path = format!("projects/{}/merge_requests/{iid}", ctx.project_ref);
    tokio::join!(
        api_json::<RestMr>(ctx.call(&[&mr_path])),
        api_pages::<RestDiscussion>(ctx.call(&[&format!("{mr_path}/discussions?per_page=100"), "--paginate"])),
        api_pages::<GqlEmoji>(ctx.call(&[&format!("{mr_path}/award_emoji?per_page=100")])),
    )
}

/// The first error of `fetched` in call order wins. With no error, the note emoji calls follow.
async fn rest_detail(ctx: &CheckContext, iid: u64, fetched: RestFetch) -> Result<RestDetail, ForgeError> {
    let mr_path = format!("projects/{}/merge_requests/{iid}", ctx.project_ref);
    let (mr, discussions, pr_emoji) = fetched;
    let (mr, discussions) = (mr?, discussions?);
    let count = mr.user_notes_count.unwrap_or(0);
    let all_system = discussions
        .iter()
        .flat_map(|d| &d.notes)
        .all(|note| note.system == Some(true));
    if count > 0 && all_system {
        return Err(ForgeError::Permanent(format!(
            "PR !{iid} has {count} comment(s), but {mr_path}/discussions?per_page=100 gave none. \
             The token needs the Read permission for {}.",
            permission_for(&format!("{mr_path}/discussions"))
        )));
    }
    let pr_emoji = pr_emoji?;
    let comment_ids: Vec<u64> = discussions
        .iter()
        .flat_map(|discussion| &discussion.notes)
        .filter(|note| note.system != Some(true))
        .map(|note| note.id)
        .collect();
    let calls: Vec<Task<_>> = comment_ids
        .iter()
        .map(|id| {
            let call = ctx.call(&[&format!("{mr_path}/notes/{id}/award_emoji?per_page=100")]);
            Box::pin(api_pages::<GqlEmoji>(call)) as Task<_>
        })
        .collect();
    let emoji_by_note: BTreeMap<u64, Vec<GqlEmoji>> = comment_ids
        .into_iter()
        .zip(all_ok(glab::parallel(calls).await)?)
        .collect();
    Ok(RestDetail {
        mr,
        discussions,
        pr_emoji,
        emoji_by_note,
    })
}

/// On a GraphQL error, `glab` exits 1 with the body on stdout. A new try gives the same error, but not for a
/// server fault.
fn graphql_pr(
    output: std::io::Result<std::process::Output>,
    ctx: &CheckContext,
    iid: u64,
) -> Result<(String, GqlMrBase), ForgeError> {
    let output = output.map_err(|error| ForgeError::Other(format!("graphql: {error}")))?;
    let responses: Vec<GqlResponse> = serde_json::Deserializer::from_slice(&output.stdout)
        .into_iter::<GqlResponse>()
        .collect::<Result<_, _>>()
        .unwrap_or_default();
    let truthy = |value: &serde_json::Value| !matches!(value, serde_json::Value::Null | serde_json::Value::Bool(false));
    let errors: Vec<&serde_json::Value> = responses
        .iter()
        .filter_map(|response| response.errors.as_ref())
        .filter(|e| truthy(e))
        .collect();
    if !errors.is_empty() {
        let messages: Vec<&str> = errors
            .iter()
            .filter_map(|errors| errors.as_array())
            .flatten()
            .filter_map(|error| error["message"].as_str())
            .collect();
        let message = format!("graphql: {}", messages.join("; "));
        return Err(match is_network_error(&String::from_utf8_lossy(&output.stderr)) {
            true => ForgeError::Network(message),
            false => ForgeError::Permanent(message),
        });
    }
    if !output.status.success() {
        return Err(glab::classify("graphql", &output.stderr).into());
    }
    let data = responses.into_iter().next().and_then(|response| response.data);
    let me = data
        .as_ref()
        .and_then(|data| data.current_user.as_ref())
        .map(|user| user.username.clone());
    let pr = data
        .and_then(|data| data.project)
        .and_then(|project| project.merge_request);
    match pr {
        Some(pr) => Ok((me.unwrap_or_default(), pr)),
        None => Err(ForgeError::Permanent(format!("PR !{iid} not found in {}", ctx.project))),
    }
}

fn gql_discussion(
    discussion: RestDiscussion,
    url: &str,
    emoji_by_note: &BTreeMap<u64, Vec<GqlEmoji>>,
) -> GqlDiscussion {
    let resolvable: Vec<&RestNote> = discussion
        .notes
        .iter()
        .filter(|note| note.resolvable == Some(true))
        .collect();
    let resolved = !resolvable.is_empty() && resolvable.iter().all(|note| note.resolved == Some(true));
    let resolved_by = resolvable.first().and_then(|note| note.resolved_by.clone());
    GqlDiscussion {
        id: discussion.id,
        resolvable: !resolvable.is_empty(),
        resolved,
        resolved_by,
        notes: Nodes {
            nodes: discussion
                .notes
                .iter()
                .map(|note| GqlNote {
                    id: note.id.to_string(),
                    body: note.body.clone(),
                    system: note.system == Some(true),
                    url: format!("{url}#note_{}", note.id),
                    author: note.author.clone(),
                    position: note.position.as_ref().map(|position| Position {
                        new_path: position.new_path.clone(),
                        new_line: position.new_line,
                    }),
                    award_emoji: Nodes {
                        nodes: emoji_by_note.get(&note.id).into_iter().flatten().cloned().collect(),
                    },
                })
                .collect(),
        },
    }
}

#[derive(Clone, Debug)]
pub struct NormNote {
    pub id: u64,
    pub body: String,
    pub url: String,
    pub author: String,
    pub position: Option<Position>,
    pub discussion: String,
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
    pub first: NormNote,
}

#[derive(Clone, Debug)]
pub struct Unaddressed {
    pub last: NormNote,
    pub position: Option<Position>,
    pub discussion: String,
    pub you_commented: bool,
}

#[derive(Clone, Debug)]
pub struct NormPr {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub branch: String,
    pub target_branch: String,
    pub state: String,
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
    pub pipeline: Option<PipelineState>,
    pub pipeline_of_head: bool,
    pub approved_by: Vec<String>,
    pub merge_status: String,
    pub conflicts: Option<bool>,
    pub mergeable: Option<bool>,
    pub threads_block_merge: bool,
    pub notes: Vec<NormNote>,
    pub reactions: Vec<NormReaction>,
    pub open_threads: usize,
    pub unaddressed: Vec<Unaddressed>,
}

fn num(id: &str) -> u64 {
    id.rsplit('/').next().unwrap_or(id).parse().unwrap_or(0)
}

fn at_end(rest: &str) -> bool {
    rest.is_empty() || rest == "\n"
}

pub fn is_labels_note(body: &str) -> bool {
    let Some(rest) = body.strip_prefix("added ~").or_else(|| body.strip_prefix("removed ~")) else {
        return false;
    };
    let line = rest.split('\n').next().unwrap_or_default();
    line.match_indices(" label").any(|(index, _)| {
        let after = &rest[index + " label".len()..];
        let after = after.strip_prefix('s').unwrap_or(after);
        at_end(after) || after.starts_with(' ')
    })
}

enum Action {
    Draft,
    Close,
    Title,
    Description,
    Labels,
}

impl Action {
    fn matches(&self, body: &str) -> bool {
        match self {
            Action::Draft => {
                body.starts_with("marked this merge request as **draft**")
                    || body.starts_with("marked this merge request as **ready**")
            }
            Action::Close => body == "closed" || body == "closed\n",
            Action::Title => body.starts_with("changed title "),
            Action::Description => body.starts_with("changed the description"),
            Action::Labels => is_labels_note(body),
        }
    }
}

fn actor(pr: &GqlMr, action: Action) -> String {
    pr.discussions
        .nodes
        .iter()
        .flat_map(|discussion| &discussion.notes.nodes)
        .filter(|note| note.system && action.matches(&note.body))
        .max_by_key(|note| num(&note.id))
        .map(|note| note.author.username.clone())
        .unwrap_or_default()
}

pub fn normalize(data: &MrData, me: &str) -> NormPr {
    let pr = &data.project.merge_request;
    let discussions: Vec<(&GqlDiscussion, Vec<NormNote>)> = pr
        .discussions
        .nodes
        .iter()
        .map(|discussion| {
            let notes = discussion
                .notes
                .nodes
                .iter()
                .filter(|note| !note.system)
                .map(|note| NormNote {
                    id: num(&note.id),
                    body: note.body.clone(),
                    url: note.url.clone(),
                    author: note.author.username.clone(),
                    position: note.position.clone(),
                    discussion: discussion.id.clone(),
                })
                .collect();
            (discussion, notes)
        })
        .collect();
    let open = |discussion: &GqlDiscussion| discussion.resolvable && !discussion.resolved;
    let mut labels = pr.labels.clone();
    labels.sort();
    let mut reactions: Vec<NormReaction> = pr
        .award_emoji
        .nodes
        .iter()
        .map(|emoji| NormReaction {
            key: format!("pr:{}:{}", emoji.name, emoji.user.username),
            name: emoji.name.clone(),
            user: emoji.user.username.clone(),
            on: None,
            url: None,
            position: None,
        })
        .collect();
    for discussion in &pr.discussions.nodes {
        for note in discussion.notes.nodes.iter().filter(|note| !note.system) {
            reactions.extend(note.award_emoji.nodes.iter().map(|emoji| NormReaction {
                key: format!("{}:{}:{}", num(&note.id), emoji.name, emoji.user.username),
                name: emoji.name.clone(),
                user: emoji.user.username.clone(),
                on: Some(note.author.username.clone()),
                url: Some(note.url.clone()),
                position: note.position.clone(),
            }));
        }
    }
    // `detailedMergeStatus` gives one failed check only. A PR that only the project rule "All
    // threads must be resolved" blocks is ready, because the author resolves the threads.
    let failed: Vec<&str> = pr
        .base
        .mergeability_checks
        .iter()
        .filter(|check| !matches!(check.status.as_str(), "SUCCESS" | "INACTIVE" | "WARNING"))
        .map(|check| check.identifier.as_str())
        .collect();
    let threads_block_merge = failed == ["DISCUSSIONS_NOT_RESOLVED"];
    NormPr {
        number: pr.base.iid.parse().unwrap_or(0),
        title: pr.base.title.clone(),
        url: pr.base.web_url.clone(),
        branch: pr.base.source_branch.clone(),
        target_branch: pr.base.target_branch.clone(),
        state: pr.base.state.clone(),
        merge_user: pr
            .base
            .merge_user
            .as_ref()
            .map(|user| user.username.clone())
            .unwrap_or_default(),
        draft: pr.base.draft,
        draft_user: actor(pr, Action::Draft),
        close_user: actor(pr, Action::Close),
        description: pr.description.clone(),
        labels,
        title_user: actor(pr, Action::Title),
        description_user: actor(pr, Action::Description),
        labels_user: actor(pr, Action::Labels),
        base: pr.diff_refs.as_ref().and_then(|refs| refs.base_sha.clone()),
        head: pr.diff_refs.as_ref().and_then(|refs| refs.head_sha.clone()),
        resolved_mine: discussions
            .iter()
            .filter(|(discussion, _)| discussion.resolvable && discussion.resolved)
            .filter_map(|(discussion, notes)| {
                let first = notes.first().filter(|first| first.author == me)?;
                Some(ResolvedThread {
                    id: discussion.id.clone(),
                    by: discussion
                        .resolved_by
                        .as_ref()
                        .and_then(|user| user.username.clone())
                        .unwrap_or_default(),
                    first: first.clone(),
                })
            })
            .collect(),
        pipeline: pr.base.head_pipeline.as_ref().map(|pipeline| PipelineState {
            id: num(&pipeline.id),
            status: pipeline.status.to_lowercase(),
        }),
        // A merged results pipeline runs on a temporary merge commit, not on the head.
        pipeline_of_head: pr.base.head_pipeline.as_ref().is_some_and(|pipeline| {
            matches!(pipeline.event_type.as_deref(), Some("MERGED_RESULT" | "MERGE_TRAIN"))
                || pipeline.sha.is_some()
                    && pipeline.sha == pr.diff_refs.as_ref().and_then(|refs| refs.head_sha.clone())
        }),
        approved_by: pr
            .base
            .approved_by
            .nodes
            .iter()
            .map(|user| user.username.clone())
            .collect(),
        merge_status: match threads_block_merge {
            true => "mergeable".to_string(),
            false => pr.base.detailed_merge_status.clone().unwrap_or_default().to_lowercase(),
        },
        conflicts: pr.base.conflicts,
        mergeable: match threads_block_merge {
            true => Some(true),
            false => pr.base.mergeable,
        },
        threads_block_merge,
        notes: discussions.iter().flat_map(|(_, notes)| notes.clone()).collect(),
        reactions,
        open_threads: discussions.iter().filter(|(discussion, _)| open(discussion)).count(),
        unaddressed: discussions
            .iter()
            .filter(|(discussion, _)| open(discussion))
            .filter_map(|(discussion, notes)| {
                let last = notes.last().filter(|last| last.author != me)?;
                let reacted = discussion
                    .notes
                    .nodes
                    .iter()
                    .filter(|note| num(&note.id) == last.id)
                    .flat_map(|note| &note.award_emoji.nodes)
                    .any(|emoji| emoji.user.username == me);
                if reacted {
                    return None;
                }
                Some(Unaddressed {
                    last: last.clone(),
                    position: notes[0].position.clone(),
                    discussion: discussion.id.clone(),
                    you_commented: notes.iter().any(|note| note.author == me),
                })
            })
            .collect(),
    }
}

/// GitLab computes the merge status async, thus a transient status keeps the last stable values.
fn transient(status: &str) -> bool {
    matches!(status, "checking" | "unchecked" | "preparing" | "approvals_syncing")
}

fn at(event: Event, position: &Option<Position>) -> Event {
    match position.as_ref().and_then(|position| position.new_path.clone()) {
        Some(path) => Event {
            path: Some(path),
            line: Some(position.as_ref().and_then(|position| position.new_line)),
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

/// A manual, skipped, or canceled pipeline counts as missing only while the merge needs a pipeline,
/// because the CI configuration can stop it on purpose.
fn missing_pipeline(pr: &NormPr) -> Option<String> {
    let head = pr.head.as_ref().filter(|_| pr.state == "opened")?;
    let pipeline = pr.pipeline.as_ref().filter(|_| pr.pipeline_of_head);
    match pipeline {
        None => Some(format!("no pipeline for {}", head.chars().take(8).collect::<String>())),
        Some(pipeline) => {
            let stopped = matches!(pipeline.status.as_str(), "manual" | "skipped" | "canceled");
            (stopped && pr.merge_status == "ci_must_pass")
                .then(|| format!("pipeline {} {}", pipeline.id, pipeline.status))
        }
    }
}

fn new_state(pr: &NormPr, old: &PrState, me: &str, now: i64) -> PrState {
    let transient = transient(&pr.merge_status);
    let old_approved = old.approved_by.clone().unwrap_or_default();
    let seen = old.seen_head.is_none()
        || pr
            .notes
            .iter()
            .any(|note| note.id > old.last_note_id && note.author == me)
        || (pr.approved_by.iter().any(|user| user == me) && !old_approved.iter().any(|user| user == me));
    let same_text = old.title.as_ref() == Some(&pr.title) && old.description.as_ref() == Some(&pr.description);
    PrState {
        state: Some(pr.state.clone()),
        draft: Some(pr.draft),
        pipeline: pr.pipeline.clone(),
        approved_by: Some(pr.approved_by.clone()),
        title: Some(pr.title.clone()),
        description: Some(pr.description.clone()),
        labels: Some(pr.labels.clone()),
        conflicts: if transient { old.conflicts } else { pr.conflicts },
        mergeable: if transient { old.mergeable } else { pr.mergeable },
        merge_status: if transient {
            old.merge_status.clone()
        } else {
            Some(pr.merge_status.clone())
        },
        seen_head: if seen { pr.head.clone() } else { old.seen_head.clone() },
        last_note_id: pr
            .notes
            .iter()
            .map(|note| note.id)
            .chain([old.last_note_id])
            .max()
            .unwrap_or(0),
        reactions: Some(pr.reactions.iter().map(|reaction| reaction.key.clone()).collect()),
        base: pr.base.clone(),
        head: pr.head.clone(),
        resolved: Some(pr.resolved_mine.iter().map(|thread| thread.id.clone()).collect()),
        url: Some(pr.url.clone()),
        // A state from before this field gets the time of its next check.
        text_changed_at: if same_text {
            old.text_changed_at.or(Some(now))
        } else {
            Some(now)
        },
        // A push gets one check interval, because GitLab creates its pipeline after the push.
        no_pipeline_head: if missing_pipeline(pr).is_some() && old.head == pr.head {
            pr.head.clone()
        } else {
            old.no_pipeline_head.clone()
        },
    }
}

fn pr_events(pr: &NormPr, old: &PrState, new: &PrState, me: &str) -> Vec<Event> {
    let mut events = Vec::new();
    for note in pr.notes.iter().filter(|note| note.id > old.last_note_id) {
        let kind = if note.author == me {
            EventKind::OwnComment
        } else {
            EventKind::Comment
        };
        let comment = at(
            Event {
                body: Some(note.body.clone()),
                ..event(kind, pr, &note.author, &short(&note.body), Some(&note.url))
            },
            &note.position,
        );
        let unaddressed = pr.unaddressed.iter().any(|thread| thread.discussion == note.discussion);
        events.push(match unaddressed {
            true => with_item(comment, format!("thread:{}", note.discussion)),
            false => comment,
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
    if let Some(pipeline) = &new.pipeline
        && new.pipeline != old.pipeline
    {
        let detail = |result: &str| format!("pipeline {} {result}", pipeline.id);
        match pipeline.status.as_str() {
            "failed" => events.push(with_item(
                event(EventKind::Pipeline, pr, "", &detail("failed"), None),
                format!("pipeline:{}", pr.number),
            )),
            "success" => events.push(event(EventKind::Pipeline, pr, "", &detail("passed"), None)),
            _ => {}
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
    let was_open = old.state.as_deref() == Some("opened");
    let own = |user: &str| if user == me { Some(true) } else { None };
    if was_open && pr.state == "merged" {
        let merged = event(EventKind::Merged, pr, &pr.merge_user, "merged", None);
        events.push(Event {
            own: own(&pr.merge_user),
            ..merged
        });
    }
    if was_open && pr.state == "closed" {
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
    if new.no_pipeline_head != old.no_pipeline_head
        && let Some(detail) = missing_pipeline(pr)
    {
        let missing = event(EventKind::NoPipeline, pr, "", &detail, None);
        let missing = Event {
            new_head: Some(new.no_pipeline_head.clone()),
            ..missing
        };
        events.push(with_item(missing, format!("no-pipeline:{}", pr.number)));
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

/// The state before the first check of a PR: the same as now, except a failed pipeline and a
/// conflict, so that the first check reports only these two.
fn before_first_check(new: &PrState) -> PrState {
    let failed = new
        .pipeline
        .as_ref()
        .is_some_and(|pipeline| pipeline.status == "failed");
    PrState {
        pipeline: if failed { None } else { new.pipeline.clone() },
        conflicts: None,
        ..new.clone()
    }
}

/// `author`: the first check of an open PR reports a failed pipeline and a conflict. The author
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
            .any(|below| below.state == "opened" && below.branch == pr.target_branch)
    };
    for pr in now {
        let key = pr.number.to_string();
        let old_pr = old.and_then(|old| old.prs.get(&key));
        let mut new = new_state(pr, old_pr.unwrap_or(&fallback), me, time);
        // GitLab checks the merge into the target branch only, but the PR below must merge first.
        if stacked(pr) && new.merge_status.as_deref() == Some("mergeable") {
            new.merge_status = Some("stacked".to_string());
            new.mergeable = Some(false);
        }
        match old_pr {
            Some(old_pr) => events.extend(pr_events(pr, old_pr, &new, me)),
            None if author && pr.state == "opened" => {
                events.extend(pr_events(pr, &before_first_check(&new), &new, me));
            }
            None => {}
        }
        prs.insert(key, new);
    }
    let open: Vec<(&NormPr, &PrState)> = now
        .iter()
        .filter(|pr| pr.state == "opened")
        .map(|pr| (pr, &prs[&pr.number.to_string()]))
        .collect();
    let failed = |s: &PrState| s.pipeline.as_ref().is_some_and(|p| p.status == "failed");
    let conflict = |s: &PrState| matches!(s.merge_status.as_deref(), Some("conflict" | "need_rebase"));
    let mut status = Vec::new();
    for (pr, s) in &open {
        let checks = [
            (WorktreeStatus::PipelineFailed, failed(s)),
            (WorktreeStatus::Conflict, conflict(s)),
            (WorktreeStatus::Unaddressed, !pr.unaddressed.is_empty()),
            (
                WorktreeStatus::UnaddressedToYou,
                pr.unaddressed.iter().any(|thread| thread.you_commented),
            ),
            (
                WorktreeStatus::ChangesRequested,
                s.merge_status.as_deref() == Some("requested_changes"),
            ),
            (WorktreeStatus::NewCommits, s.head.is_some() && s.head != s.seen_head),
            (
                WorktreeStatus::Mergeable,
                s.merge_status.as_deref() == Some("mergeable"),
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
        present.extend(
            pr.unaddressed
                .iter()
                .map(|thread| format!("thread:{}", thread.discussion)),
        );
        if failed(s) {
            present.push(format!("pipeline:{}", pr.number));
        }
        if conflict(s) {
            present.push(format!("conflict:{}", pr.number));
        }
        if missing_pipeline(pr).is_some() {
            present.push(format!("no-pipeline:{}", pr.number));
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
                    format!("thread:{}", thread.discussion),
                ));
            }
        }
    }
    (PrsState { prs, status, present }, events)
}

pub async fn check_prs(ctx: &CheckContext) -> Result<Vec<Event>, ForgeError> {
    let old: Option<PrsState> = state::load(&ctx.state)?;
    let fetches: Vec<Task<_>> = ctx
        .args
        .prs
        .iter()
        .map(|number| {
            let (ctx, number) = (ctx.clone(), *number);
            Box::pin(async move { fetch_pr(&ctx, number).await }) as Task<_>
        })
        .collect();
    let data: Vec<MrData> = all_ok(glab::parallel(fetches).await)?;
    let me = data
        .first()
        .map(|data| data.current_user.username.clone())
        .unwrap_or_default();
    let now: Vec<NormPr> = data.iter().map(|data| normalize(data, &me)).collect();
    let (new_state, events) = prs_compare(&now, old.as_ref(), &me, !ctx.args.review, now_seconds());
    let events = add_jobs(ctx, &ctx.project_ref, events).await?;
    state::save(&ctx.state, &new_state)?;
    Ok(events)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::forge::summary::{PrSummary, Summary};
    use crate::forge::{CheckArgs, CheckContext, PrCache};
    use serde_json::{Value, json};
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, OnceLock};

    fn pr(patch: impl FnOnce(&mut Value)) -> MrData {
        let mut data = json!({"currentUser": {"username": "me"}, "project": {"mergeRequest": {
            "iid": "5", "title": "T", "webUrl": "u", "sourceBranch": "b", "state": "opened",
            "draft": false, "mergeUser": null, "headPipeline": null, "approvedBy": {"nodes": []},
            "detailedMergeStatus": "NOT_APPROVED", "conflicts": false, "mergeable": false,
            "description": "", "labels": [], "diffRefs": null, "awardEmoji": {"nodes": []},
            "discussions": {"nodes": []}}}});
        patch(&mut data["project"]["mergeRequest"]);
        serde_json::from_value(data).unwrap()
    }

    fn note(id: u64, author: &str, body: &str, position: Value) -> Value {
        json!({"id": id.to_string(), "body": body, "system": false, "url": format!("u#note_{id}"),
               "author": {"username": author}, "position": position, "awardEmoji": {"nodes": []}})
    }

    fn system_note(id: u64, author: &str, body: &str) -> Value {
        json!({"id": format!("s{id}"), "resolvable": false, "resolved": false, "resolvedBy": null,
               "notes": {"nodes": [{"id": id.to_string(), "body": body, "system": true,
                   "url": format!("u#note_{id}"), "author": {"username": author}, "position": null,
                   "awardEmoji": {"nodes": []}}]}})
    }

    fn thread(id: &str, resolved_by: Option<&str>, notes: Vec<Value>) -> Value {
        json!({"id": id, "resolvable": true, "resolved": resolved_by.is_some(),
               "resolvedBy": resolved_by.map(|user| json!({"username": user})),
               "notes": {"nodes": notes}})
    }

    fn compare(data: &MrData, old: Option<&PrsState>) -> (PrsState, Vec<Event>) {
        prs_compare(&[normalize(data, "me")], old, "me", true, 0)
    }

    fn lines(events: &[Event]) -> Vec<String> {
        events
            .iter()
            .map(|event| serde_json::to_string(event).unwrap())
            .collect()
    }

    #[test]
    fn check_saves_the_pr_url() {
        let (state, _) = compare(&pr(|_| {}), None);

        assert_eq!(state.prs["5"].url.as_deref(), Some("u"));
    }

    #[test]
    fn gitlab_iid_gives_the_number_of_the_events() {
        let data = pr(|m| {
            m["iid"] = json!("7");
            m["conflicts"] = json!(true);
        });

        let (state, events) = compare(&data, None);

        assert_eq!(
            lines(&events),
            [
                r#"{"kind":"conflict","number":7,"title":"T","url":"u","actor":"","detail":"merge conflict","branch":"b","item":"conflict:7"}"#
            ]
        );
        assert!(state.prs.contains_key("7"), "{:?}", state.prs.keys());
    }

    fn broken(state: &str, pipeline: &str) -> MrData {
        pr(|m| {
            m["state"] = json!(state);
            m["headPipeline"] = json!({"id": "gid://gitlab/Ci::Pipeline/7", "status": pipeline});
            m["conflicts"] = json!(true);
            m["detailedMergeStatus"] = json!("CONFLICT");
            m["awardEmoji"]["nodes"] = json!([{"name": "eyes", "user": {"username": "anna"}}]);
            m["discussions"]["nodes"] = json!([thread("d1", None, vec![note(1, "anna", "Nit", Value::Null)])]);
        })
    }

    #[test]
    fn first_author_check_reports_a_failed_pipeline_and_a_conflict() {
        let (_, events) = compare(&broken("opened", "FAILED"), None);

        assert_eq!(
            lines(&events),
            vec![
                r#"{"kind":"pipeline","number":5,"title":"T","url":"u","actor":"","detail":"pipeline 7 failed","branch":"b","item":"pipeline:5"}"#,
                r#"{"kind":"conflict","number":5,"title":"T","url":"u","actor":"","detail":"merge conflict","branch":"b","item":"conflict:5"}"#,
                r#"{"kind":"unaddressed","number":5,"title":"T","url":"u#note_1","actor":"anna","detail":"Nit","branch":"b","item":"thread:d1","you_commented":false}"#,
            ]
        );
    }

    #[test]
    fn first_check_reports_no_passed_pipeline_ended_pr_or_review() {
        let (_, passed) = compare(&broken("opened", "SUCCESS"), None);
        let (_, merged) = compare(&broken("merged", "FAILED"), None);
        let (_, review) = prs_compare(&[normalize(&broken("opened", "FAILED"), "me")], None, "me", false, 0);

        assert_eq!(lines(&passed).len(), 2, "{passed:?}");
        assert_eq!(passed[0].kind, EventKind::Conflict);
        assert!(merged.is_empty(), "{merged:?}");
        assert!(review.is_empty(), "{review:?}");
    }

    #[test]
    fn transient_merge_status_keeps_the_last_stable_values() {
        let (old, _) = compare(
            &pr(|m| {
                m["conflicts"] = json!(true);
                m["detailedMergeStatus"] = json!("CONFLICT");
            }),
            None,
        );
        let checking = pr(|m| m["detailedMergeStatus"] = json!("CHECKING"));
        let (state, events) = compare(&checking, Some(&old));
        assert!(events.is_empty());
        assert_eq!(state.prs["5"].conflicts, Some(true));
        assert_eq!(state.prs["5"].merge_status.as_deref(), Some("conflict"));
        assert_eq!(state.status, vec![WorktreeStatus::Conflict]);
    }

    #[test]
    fn stacked_pr_is_not_ready_until_the_pr_below_is_merged() {
        let below = |state: &str| {
            normalize(
                &pr(|m| {
                    m["iid"] = json!("4");
                    m["sourceBranch"] = json!("a");
                    m["targetBranch"] = json!("main");
                    m["state"] = json!(state);
                }),
                "me",
            )
        };
        let above = |target: &str| {
            normalize(
                &pr(|m| {
                    m["targetBranch"] = json!(target);
                    m["detailedMergeStatus"] = json!("MERGEABLE");
                    m["mergeable"] = json!(true);
                }),
                "me",
            )
        };
        let (first, _) = prs_compare(&[below("opened"), normalize(&pr(|_| {}), "me")], None, "me", true, 0);

        let (stacked, stacked_events) = prs_compare(&[below("opened"), above("a")], Some(&first), "me", true, 0);
        let (retargeted, retargeted_events) =
            prs_compare(&[below("merged"), above("main")], Some(&stacked), "me", true, 0);

        assert!(stacked_events.is_empty(), "{stacked_events:?}");
        assert!(
            !stacked.status.contains(&WorktreeStatus::Mergeable),
            "{:?}",
            stacked.status
        );
        assert_ne!(stacked.prs["5"].merge_status.as_deref(), Some("mergeable"));
        let kinds: Vec<EventKind> = retargeted_events.iter().map(|event| event.kind).collect();
        assert!(kinds.contains(&EventKind::Mergeable), "{kinds:?}");
        assert_eq!(retargeted.status, vec![WorktreeStatus::Mergeable]);
    }

    fn blocked_by_threads(approval: &str) -> MrData {
        pr(|m| {
            m["detailedMergeStatus"] = json!("DISCUSSIONS_NOT_RESOLVED");
            m["mergeabilityChecks"] = json!([
                {"identifier": "NOT_APPROVED", "status": approval},
                {"identifier": "CI_MUST_PASS", "status": "SUCCESS"},
                {"identifier": "DRAFT_STATUS", "status": "INACTIVE"},
                {"identifier": "DISCUSSIONS_NOT_RESOLVED", "status": "FAILED"},
            ]);
            m["discussions"]["nodes"] = json!([thread("d1", None, vec![note(1, "anna", "Nit", Value::Null)])]);
        })
    }

    #[test]
    fn pr_blocked_only_by_open_threads_is_ready_with_a_note() {
        let (old, _) = compare(&pr(|_| {}), None);

        let (state, events) = compare(&blocked_by_threads("SUCCESS"), Some(&old));

        let mergeable: Vec<&str> = events
            .iter()
            .filter(|event| event.kind == EventKind::Mergeable)
            .map(|event| event.detail.as_str())
            .collect();
        assert_eq!(mergeable, vec!["resolve 1 open thread first"]);
        assert!(state.status.contains(&WorktreeStatus::Mergeable), "{:?}", state.status);
    }

    #[test]
    fn pr_with_open_threads_and_another_failed_check_is_not_ready() {
        let (old, _) = compare(&pr(|_| {}), None);

        let (state, events) = compare(&blocked_by_threads("FAILED"), Some(&old));

        assert!(
            events.iter().all(|event| event.kind != EventKind::Mergeable),
            "{events:?}"
        );
        assert!(!state.status.contains(&WorktreeStatus::Mergeable), "{:?}", state.status);
    }

    #[test]
    fn comment_event_has_the_full_body() {
        let (old, _) = compare(&pr(|_| {}), None);
        let body = "y".repeat(300);
        let comment = thread("d1", None, vec![note(1, "anna", &body, Value::Null)]);

        let (_, events) = compare(&pr(|m| m["discussions"]["nodes"] = json!([comment])), Some(&old));

        assert_eq!(events[0].body.as_deref(), Some(body.as_str()));
        assert_eq!(events[0].detail.chars().count(), 100);
    }

    #[test]
    fn comment_on_unaddressed_thread_has_path_line_and_item_in_order() {
        let first = note(1, "anna", "Old", Value::Null);
        let (old, _) = compare(
            &pr(|m| m["discussions"]["nodes"] = json!([thread("d1", None, vec![first.clone()])])),
            None,
        );
        let second = note(2, "anna", "Why?", json!({"newPath": "a.kt", "newLine": 3}));
        let (_, events) = compare(
            &pr(|m| m["discussions"]["nodes"] = json!([thread("d1", None, vec![first, second])])),
            Some(&old),
        );
        assert_eq!(
            lines(&events)[0],
            r#"{"kind":"comment","number":5,"title":"T","url":"u#note_2","actor":"anna","detail":"Why?","branch":"b","path":"a.kt","line":3,"item":"thread:d1","body":"Why?"}"#
        );
    }

    #[test]
    fn unaddressed_lines_follow_only_when_there_are_other_events() {
        let open = json!([thread("d1", None, vec![note(1, "anna", "Nit", Value::Null)])]);
        let (old, _) = compare(&pr(|m| m["discussions"]["nodes"] = open.clone()), None);
        let unchanged = pr(|m| m["discussions"]["nodes"] = open.clone());
        let (old, events) = compare(&unchanged, Some(&old));
        assert!(events.is_empty());
        let approved = pr(|m| {
            m["discussions"]["nodes"] = open.clone();
            m["approvedBy"]["nodes"] = json!([{"username": "bob"}]);
        });
        let (_, events) = compare(&approved, Some(&old));
        let kinds: Vec<_> = events.iter().map(|event| event.kind).collect();
        assert_eq!(kinds, vec![EventKind::Approved, EventKind::Unaddressed]);
    }

    #[test]
    fn own_reaction_to_the_last_comment_addresses_the_thread_until_a_new_comment() {
        let mut first = note(1, "anna", "Nit", Value::Null);
        first["awardEmoji"]["nodes"] = json!([{"name": "thumbsup", "user": {"username": "me"}}]);
        let reacted = pr(|m| m["discussions"]["nodes"] = json!([thread("d1", None, vec![first.clone()])]));
        let (old, _) = compare(&reacted, None);
        assert!(old.present.is_empty());
        assert!(old.status.is_empty());

        let second = note(2, "anna", "Also this", Value::Null);
        let replied = pr(|m| m["discussions"]["nodes"] = json!([thread("d1", None, vec![first, second])]));
        let (state, _) = compare(&replied, Some(&old));
        assert_eq!(state.present, vec!["thread:d1"]);
    }

    #[test]
    fn text_changed_at_moves_on_a_title_or_description_change_only() {
        let at = |data: &MrData, old: Option<&PrsState>, time: i64| {
            let (state, _) = prs_compare(&[normalize(data, "me")], old, "me", true, time);
            let changed_at = state.prs["5"].text_changed_at;
            (state, changed_at)
        };

        let (first, first_at) = at(&pr(|_| {}), None, 10);
        let (same, same_at) = at(&pr(|pr| pr["draft"] = json!(true)), Some(&first), 20);
        let (_, title_at) = at(&pr(|pr| pr["title"] = json!("New")), Some(&same), 30);
        let (_, description_at) = at(&pr(|pr| pr["description"] = json!("New")), Some(&same), 40);

        assert_eq!(
            (first_at, same_at, title_at, description_at),
            (Some(10), Some(10), Some(30), Some(40))
        );
    }

    #[test]
    fn prs_compare_gives_pushed_and_resolved() {
        let mine = note(1, "me", "Rename", json!({"newPath": "a.kt", "newLine": 4}));
        let (old, _) = compare(
            &pr(|m| {
                m["diffRefs"] = json!({"baseSha": "b1", "headSha": "h1"});
                m["discussions"]["nodes"] = json!([thread("d1", None, vec![mine.clone()])]);
            }),
            None,
        );
        let (_, events) = compare(
            &pr(|m| {
                m["diffRefs"] = json!({"baseSha": "b1", "headSha": "h2345678901"});
                m["discussions"]["nodes"] = json!([thread("d1", Some("bob"), vec![mine.clone()])]);
            }),
            Some(&old),
        );
        assert_eq!(
            lines(&events),
            vec![
                r#"{"kind":"pushed","number":5,"title":"T","url":"u","actor":"","detail":"pushed h2345678","branch":"b","old_base":"b1","old_head":"h1","new_base":"b1","new_head":"h2345678901"}"#,
                r#"{"kind":"resolved","number":5,"title":"T","url":"u#note_1","actor":"bob","detail":"Rename","branch":"b","path":"a.kt","line":4}"#,
            ]
        );
    }

    fn at_head(head: &str, pipeline: Value, merge_status: &str) -> MrData {
        pr(|m| {
            m["diffRefs"] = json!({"baseSha": "b1", "headSha": head});
            m["headPipeline"] = pipeline;
            m["detailedMergeStatus"] = json!(merge_status);
        })
    }

    fn pipeline(sha: &str, status: &str) -> Value {
        json!({"id": "gid://gitlab/Ci::Pipeline/7", "status": status, "sha": sha})
    }

    fn second_check(data: &MrData) -> Vec<Event> {
        let (old, _) = compare(data, None);
        compare(data, Some(&old)).1
    }

    fn no_pipeline_count(events: &[Event]) -> usize {
        events
            .iter()
            .filter(|event| event.kind == EventKind::NoPipeline)
            .count()
    }

    #[test]
    fn no_pipeline_comes_one_check_after_a_push_and_once_for_each_head() {
        let pushed = at_head("h2345678901", Value::Null, "CI_MUST_PASS");
        let (first, _) = compare(&at_head("h1", pipeline("h1", "SUCCESS"), "MERGEABLE"), None);

        let (after_push, push_events) = compare(&pushed, Some(&first));
        let (next, next_events) = compare(&pushed, Some(&after_push));
        let (_, later_events) = compare(&pushed, Some(&next));

        assert_eq!(no_pipeline_count(&push_events), 0, "{push_events:?}");
        assert_eq!(
            lines(&next_events),
            vec![
                r#"{"kind":"no-pipeline","number":5,"title":"T","url":"u","actor":"","detail":"no pipeline for h2345678","branch":"b","new_head":"h2345678901","item":"no-pipeline:5"}"#
            ]
        );
        assert!(next.present.contains(&"no-pipeline:5".to_string()));
        assert!(later_events.is_empty(), "{later_events:?}");
    }

    #[test]
    fn pipeline_of_an_older_head_is_missing() {
        let events = second_check(&at_head("h2", pipeline("h1", "SUCCESS"), "MERGEABLE"));

        assert_eq!(no_pipeline_count(&events), 1, "{events:?}");
    }

    #[test]
    fn merged_results_pipeline_is_the_pipeline_of_the_head() {
        let mut merged = pipeline("m1", "SUCCESS");
        merged["mergeRequestEventType"] = json!("MERGED_RESULT");

        let events = second_check(&at_head("h1", merged, "CI_MUST_PASS"));

        assert_eq!(no_pipeline_count(&events), 0, "{events:?}");
    }

    #[test]
    fn head_pipeline_that_runs_passed_or_failed_is_not_missing() {
        for status in ["CREATED", "RUNNING", "SUCCESS", "FAILED"] {
            let data = at_head("h1", pipeline("h1", status), "CI_MUST_PASS");

            let (state, _) = compare(&data, None);
            let events = compare(&data, Some(&state)).1;

            assert_eq!(no_pipeline_count(&events), 0, "{status}: {events:?}");
            assert!(!state.present.contains(&"no-pipeline:5".to_string()), "{status}");
        }
    }

    #[test]
    fn manual_pipeline_is_missing_only_when_the_merge_needs_a_pipeline() {
        let needed = second_check(&at_head("h1", pipeline("h1", "MANUAL"), "CI_MUST_PASS"));
        let optional = second_check(&at_head("h1", pipeline("h1", "MANUAL"), "NOT_APPROVED"));

        assert_eq!(
            lines(&needed),
            vec![
                r#"{"kind":"no-pipeline","number":5,"title":"T","url":"u","actor":"","detail":"pipeline 7 manual","branch":"b","new_head":"h1","item":"no-pipeline:5"}"#
            ]
        );
        assert_eq!(no_pipeline_count(&optional), 0, "{optional:?}");
    }

    #[test]
    fn status_has_unaddressed_and_unaddressed_to_you() {
        let with = |authors: &[&str]| {
            let notes = authors
                .iter()
                .enumerate()
                .map(|(index, author)| note(index as u64 + 1, author, "Why?", Value::Null))
                .collect();
            pr(|m| m["discussions"]["nodes"] = json!([thread("d1", None, notes)]))
        };
        assert_eq!(
            compare(&with(&["me", "anna"]), None).0.status,
            vec![WorktreeStatus::Unaddressed, WorktreeStatus::UnaddressedToYou]
        );
        assert_eq!(
            compare(&with(&["anna"]), None).0.status,
            vec![WorktreeStatus::Unaddressed]
        );
    }

    #[test]
    fn unaddressed_has_you_commented() {
        let (old, _) = compare(&pr(|_| {}), None);
        let threads = pr(|m| {
            m["discussions"]["nodes"] = json!([
                thread(
                    "d1",
                    None,
                    vec![
                        note(1, "me", "Why?", Value::Null),
                        note(2, "anna", "Because", Value::Null)
                    ]
                ),
                thread("d2", None, vec![note(3, "anna", "Nit", Value::Null)]),
            ])
        });

        let (_, events) = compare(&threads, Some(&old));

        let unaddressed: Vec<Event> = events
            .into_iter()
            .filter(|event| event.kind == EventKind::Unaddressed)
            .collect();
        assert_eq!(
            lines(&unaddressed),
            vec![
                r#"{"kind":"unaddressed","number":5,"title":"T","url":"u#note_2","actor":"anna","detail":"Because","branch":"b","item":"thread:d1","you_commented":true}"#,
                r#"{"kind":"unaddressed","number":5,"title":"T","url":"u#note_3","actor":"anna","detail":"Nit","branch":"b","item":"thread:d2","you_commented":false}"#,
            ]
        );
    }

    #[test]
    fn labels_actor_matches_added_or_removed_label_notes() {
        let data = pr(|m| {
            m["discussions"]["nodes"] = json!([
                system_note(2, "bob", "added ~7 label and removed ~8 label"),
                system_note(3, "anna", "changed title from **a** to **b**"),
                system_note(4, "carl", "added ~7 labelsx"),
            ])
        });
        let norm = normalize(&data, "me");
        assert_eq!(norm.labels_user, "bob");
        assert_eq!(norm.title_user, "anna");
        assert!(is_labels_note("removed ~7 ~9 labels"));
        assert!(is_labels_note("added ~7 label\n"));
        assert!(!is_labels_note("added ~7\nlabel"));
        assert!(!is_labels_note("changed ~7 label"));
    }

    /// For a call with the files `<name>.out` or `<name>.err` in the folder of its project, where
    /// `<name>` is `graphql` or `rest`, the fake prints them, and with `.err` it exits 1. A REST
    /// call with the file `<route>.json`, where `<route>` is the path with no query and `_` for
    /// `/`, prints that file first.
    pub(in crate::forge) fn fake_glab() -> &'static Path {
        static DIR: OnceLock<PathBuf> = OnceLock::new();
        DIR.get_or_init(|| {
            let dir = std::env::temp_dir().join(format!("watchd-glab-{}", std::process::id()));
            std::fs::create_dir_all(dir.join("bin")).unwrap();
            let script = r#"#!/bin/sh
base=BASE
tag=; iid=
for a; do case $a in path=*) tag=${a#path=} ;; iid=*) iid=${a#iid=} ;; esac; done
case "$2" in projects/*) tag=$(echo "$2" | cut -d/ -f2) ;; esac
mkdir -p "$base/$tag/live"
pwd -P >"$base/$tag/cwd"
echo $$ >"$base/$tag/live/$$"
ls "$base/$tag/live" | wc -l >>"$base/$tag/counts"
if [ "$tag" = slow ]; then exec sleep 30; fi
sleep 0.2
rm -f "$base/$tag/live/$$"
printf '%s\n' "$@" >>"$base/$tag/args"
name=rest; [ "$2" = graphql ] && name=graphql
route=$(printf '%s' "$2" | cut -d'?' -f1 | tr / _)
if [ -f "$base/$tag/$route.json" ]; then cat "$base/$tag/$route.json"; exit 0; fi
if [ -f "$base/$tag/$name.out" ] || [ -f "$base/$tag/$name.err" ]; then
  cat "$base/$tag/$name.out" 2>/dev/null
  [ -f "$base/$tag/$name.err" ] || exit 0
  cat "$base/$tag/$name.err" >&2
  exit 1
fi
case "$2" in
  graphql) printf '{"data":{"currentUser":{"username":"me"},"project":{"mergeRequest":{"iid":"%s","title":"T","webUrl":"u","sourceBranch":"b","state":"opened","draft":false,"mergeUser":null,"headPipeline":null,"approvedBy":{"nodes":[]},"detailedMergeStatus":"MERGEABLE","conflicts":false,"mergeable":true}}}}\n' "$iid" ;;
  */discussions*|*/award_emoji*|*\?*) echo '[]' ;;
  user) echo '{"id":1,"username":"me"}' ;;
  *) echo '{}' ;;
esac
"#
            .replace("BASE", &dir.display().to_string());
            let glab = dir.join("bin/glab");
            std::fs::write(&glab, script).unwrap();
            std::fs::set_permissions(&glab, std::fs::Permissions::from_mode(0o755)).unwrap();
            let path = format!("{}:{}", dir.join("bin").display(), std::env::var("PATH").unwrap());
            // SAFETY: this runs once, before the first fake call, and the other tests only read PATH.
            unsafe { std::env::set_var("PATH", path) };
            dir
        })
    }

    fn context(project: &str, prs: Vec<u64>) -> CheckContext {
        let dir = fake_glab().join(project);
        std::fs::create_dir_all(&dir).unwrap();
        CheckContext {
            args: CheckArgs {
                prs,
                ..CheckArgs::default()
            },
            repo: dir.clone(),
            state: dir.join("state.json"),
            project: project.to_string(),
            project_ref: project.to_string(),
            cache: None,
        }
    }

    fn serve(project: &str, route: &str, body: Value) {
        let dir = fake_glab().join(project);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{}.json", route.replace('/', "_"))), body.to_string()).unwrap();
    }

    fn summary(updated_at: &str, notes: u64, pipeline: Value) -> Summary {
        let base = json!({"iid": "5", "title": "T", "webUrl": "u", "sourceBranch": "b",
            "state": "opened", "draft": false, "mergeUser": null, "headPipeline": pipeline,
            "approvedBy": {"nodes": []}, "detailedMergeStatus": "MERGEABLE", "conflicts": false,
            "mergeable": true});
        let pr = PrSummary {
            base: serde_json::from_value(base).unwrap(),
            updated_at: updated_at.to_string(),
            user_notes_count: notes,
        };
        Summary {
            me: "me".to_string(),
            prs: BTreeMap::from([(5, pr)]),
            ..Summary::default()
        }
    }

    /// One check of PR 5 with a summary, in a new round. It gives the events, the round cache, and
    /// the `glab` calls of the check.
    async fn summary_check(project: &str, summary: Summary, full: bool) -> (Vec<Event>, Arc<PrCache>, String) {
        let mut ctx = context(project, vec![5]);
        let round = ctx.repo.join("round");
        let _ = std::fs::remove_dir_all(&round);
        std::fs::create_dir_all(&round).unwrap();
        let calls = ctx.repo.join("args");
        let _ = std::fs::remove_file(&calls);
        let cache = Arc::new(PrCache::with_summary(round, summary, full, ctx.repo.join("details")));
        ctx.cache = Some(cache.clone());
        let events = check_prs(&ctx).await.unwrap();
        (events, cache, std::fs::read_to_string(calls).unwrap_or_default())
    }

    fn rest_comment() -> Value {
        json!([{"id": "d1", "notes": [{"id": 11, "body": "Hi", "system": false,
            "author": {"username": "anna"}, "position": null, "resolvable": false}]}])
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn unchanged_pr_makes_no_rest_detail_call() {
        summary_check("unchanged", summary("t1", 0, Value::Null), false).await;

        let (_, _, calls) = summary_check("unchanged", summary("t1", 0, Value::Null), false).await;

        assert!(!calls.contains("discussions"), "{calls}");
        assert!(!calls.contains("graphql"), "{calls}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn new_updated_at_fetches_the_detail_again() {
        summary_check("updated", summary("t1", 0, Value::Null), false).await;

        let (_, _, calls) = summary_check("updated", summary("t2", 0, Value::Null), false).await;

        assert!(calls.contains("discussions"), "{calls}");
        assert!(!calls.contains("graphql"), "{calls}");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn new_notes_count_fetches_the_detail_again() {
        summary_check("notes", summary("t1", 0, Value::Null), false).await;
        serve(
            "notes",
            "projects/notes/merge_requests/5",
            json!({"user_notes_count": 1}),
        );
        serve("notes", "projects/notes/merge_requests/5/discussions", rest_comment());

        let (events, cache, calls) = summary_check("notes", summary("t1", 1, Value::Null), false).await;

        assert!(calls.contains("discussions"), "{calls}");
        assert_eq!(events[0].kind, EventKind::Comment, "{events:?}");
        assert_eq!(cache.mismatch(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn full_round_fetches_the_detail_again() {
        summary_check("full", summary("t1", 0, Value::Null), false).await;
        let reaction = json!([{"name": "tada", "user": {"username": "anna"}}]);
        serve("full", "projects/full/merge_requests/5/award_emoji", reaction);

        let (events, _, _) = summary_check("full", summary("t1", 0, Value::Null), true).await;

        let kinds: Vec<EventKind> = events.iter().map(|event| event.kind).collect();
        assert_eq!(kinds, vec![EventKind::Reaction]);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn pipeline_change_uses_the_summary() {
        summary_check("pipeline", summary("t1", 0, Value::Null), false).await;
        let failed = json!({"id": "gid://gitlab/Ci::Pipeline/7", "status": "FAILED"});

        let (events, _, calls) = summary_check("pipeline", summary("t1", 0, failed), false).await;

        let kinds: Vec<EventKind> = events.iter().map(|event| event.kind).collect();
        assert_eq!(kinds, vec![EventKind::Pipeline]);
        assert!(!calls.contains("discussions"), "{calls}");
    }

    /// The second check of PR 5: the summary has 2 notes, and the REST PR has 3 notes and
    /// `rest_updated_at`.
    async fn notes_count_check(project: &str, rest_updated_at: &str) -> (Vec<Event>, Arc<PrCache>) {
        let summary_updated_at = "2026-12-01T10:00:00Z";
        summary_check(project, summary(summary_updated_at, 0, Value::Null), false).await;
        serve(
            project,
            &format!("projects/{project}/merge_requests/5"),
            json!({"user_notes_count": 3, "updated_at": rest_updated_at}),
        );
        serve(
            project,
            &format!("projects/{project}/merge_requests/5/discussions"),
            rest_comment(),
        );
        let (events, cache, _) = summary_check(project, summary(summary_updated_at, 2, Value::Null), false).await;
        (events, cache)
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn rest_notes_count_mismatch_is_recorded() {
        let (events, cache) = notes_count_check("mismatch", "2026-12-01T10:00:00.123Z").await;

        let kinds: Vec<EventKind> = events.iter().map(|event| event.kind).collect();
        assert_eq!(kinds, vec![EventKind::Comment]);
        assert_eq!(cache.mismatch().as_deref(), Some("notes count differs from REST on !5"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn notes_count_of_a_newer_rest_pr_is_no_mismatch() {
        let (_, cache) = notes_count_check("mismatch-newer", "2026-12-01T10:00:07.000Z").await;

        assert_eq!(cache.mismatch(), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn check_of_20_prs_runs_at_most_8_glab_calls_at_once() {
        let ctx = context("parallel", (1..=20).collect());
        check_prs(&ctx).await.unwrap();
        let counts = std::fs::read_to_string(fake_glab().join("parallel/counts")).unwrap();
        let most = counts
            .lines()
            .filter_map(|line| line.trim().parse::<u32>().ok())
            .max()
            .unwrap();
        assert!((2..=8).contains(&most), "most live calls: {most}");
        let saved = std::fs::read_to_string(&ctx.state).unwrap();
        let state: PrsState = serde_json::from_str(&saved).unwrap();
        assert_eq!(state.prs.len(), 20);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn glab_runs_in_the_repo_folder() {
        let ctx = context("folder", vec![1]);
        check_prs(&ctx).await.unwrap();
        let cwd = std::fs::read_to_string(fake_glab().join("folder/cwd")).unwrap();
        assert_eq!(cwd.trim(), ctx.repo.canonicalize().unwrap().display().to_string());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn cancelled_check_leaves_no_glab_process() {
        let ctx = context("slow", vec![1, 2, 3]);
        let live = fake_glab().join("slow/live");
        let live_pids = || -> Vec<u32> {
            std::fs::read_dir(&live)
                .map(|entries| {
                    entries
                        .map(|entry| entry.unwrap().file_name().to_string_lossy().parse().unwrap())
                        .collect()
                })
                .unwrap_or_default()
        };
        let check = tokio::spawn(async move { check_prs(&ctx).await });
        // On a busy machine, the first glab call can start late.
        for _ in 0..100 {
            if !live_pids().is_empty() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        check.abort();
        assert!(
            check.await.is_err_and(|error| error.is_cancelled()),
            "the slow check must be cancelled"
        );
        let pids = live_pids();
        assert!(!pids.is_empty());
        for _ in 0..50 {
            if !pids.iter().any(|pid| crate::platform::process_alive(*pid)) {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("glab processes still alive: {pids:?}");
    }
}
