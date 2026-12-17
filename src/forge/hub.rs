use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::event::{Event, EventKind, short};
use super::prs::{GqlEmoji, Nodes, Username, num};
use super::state::{self, ENDED_KEEP_SECONDS, HubPrState, HubState, OwnPr, PipelineState, WorktreeStatus};
use super::summary::{OpenedMr, graphql};
use super::{CheckContext, ForgeError, add_jobs, all_ok, api_json, api_pages, uri_encode};
use crate::glab::{self, Task};
use crate::platform::{now_seconds, utc_date, utc_seconds};

#[derive(Clone, Debug, Deserialize)]
pub struct Todo {
    pub id: u64,
    pub action_name: String,
    pub author: Username,
    pub target: TodoTarget,
    pub target_url: String,
}

#[derive(Clone, Debug, Deserialize)]
pub struct TodoTarget {
    pub iid: u64,
    pub title: String,
    pub source_branch: String,
    pub author: Option<Username>,
    #[serde(default)]
    pub draft: bool,
}

/// Complexity score 54 of the limit 250. To measure it again, add `queryComplexity { score limit }`
/// and run the query with a token that is not fine-grained: a fine-grained token gets `null`.
/// GitLab creates no to-do item when users request their own review, so the MRs that wait for the
/// review of the user come from `reviewRequestedMergeRequests`.
const TODOS_QUERY: &str = "query HubTodos($pid: ID!, $path: String!) {
  currentUser {
    todos(state: [pending], type: [MERGEREQUEST], projectId: [$pid], first: 100) { nodes {
      id action targetUrl author { username }
      targetEntity { ... on MergeRequest { iid title sourceBranch draft author { username } } }
    } }
    reviewRequestedMergeRequests(projectPath: $path, state: opened, reviewStates: [UNREVIEWED], first: 100) {
      nodes { iid title sourceBranch draft webUrl author { username } }
    }
  }
}";

/// The to-do id of a review request with no to-do item is this value plus the MR number. GitLab
/// to-do ids are Postgres `bigint` values, so they stay below it.
const REVIEW_ID_BASE: u64 = 1 << 63;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TodosData {
    current_user: Option<TodosUser>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TodosUser {
    todos: Nodes<GqlTodo>,
    review_requested_merge_requests: Nodes<GqlReviewMr>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlReviewMr {
    iid: String,
    title: String,
    source_branch: String,
    draft: bool,
    web_url: String,
    author: Option<Username>,
}

impl GqlReviewMr {
    /// The requester is unknown. GitLab gives a to-do item to each other requester, so it is
    /// usually the user.
    fn into_todo(self, me: &str) -> Todo {
        let iid = num(&self.iid);
        Todo {
            id: REVIEW_ID_BASE + iid,
            action_name: "review_requested".to_string(),
            author: Username {
                username: me.to_string(),
            },
            target: TodoTarget {
                iid,
                title: self.title,
                source_branch: self.source_branch,
                author: self.author,
                draft: self.draft,
            },
            target_url: self.web_url,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlTodo {
    id: String,
    action: String,
    target_url: String,
    author: Username,
    target_entity: Option<GqlTodoTarget>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct GqlTodoTarget {
    iid: String,
    title: String,
    source_branch: String,
    draft: bool,
    author: Option<Username>,
}

impl GqlTodo {
    /// A todo of a deleted MR has no target.
    fn into_todo(self) -> Option<Todo> {
        let target = self.target_entity?;
        Some(Todo {
            id: num(&self.id),
            action_name: self.action,
            author: self.author,
            target: TodoTarget {
                iid: num(&target.iid),
                title: target.title,
                source_branch: target.source_branch,
                author: target.author,
                draft: target.draft,
            },
            target_url: self.target_url,
        })
    }
}

/// The pending to-do items, and the review requests of the MRs that wait for the review of `me`.
async fn fetch_todos(ctx: &CheckContext, project_id: u64, me: &str) -> Result<(Vec<Todo>, Vec<Todo>), ForgeError> {
    let pid = format!("pid={project_id}");
    let path = format!("path={}", ctx.project);
    let data: TodosData = graphql(&ctx.repo, TODOS_QUERY, &["-f", &pid, "-f", &path]).await?;
    let Some(user) = data.current_user else {
        return Ok((Vec::new(), Vec::new()));
    };
    let todos = user.todos.nodes.into_iter().filter_map(GqlTodo::into_todo).collect();
    let reviews = user
        .review_requested_merge_requests
        .nodes
        .into_iter()
        .map(|mr| mr.into_todo(me))
        .collect();
    Ok((todos, reviews))
}

/// Complexity score 192 of the limit 250, for the first query of a check with 100 iids. `$withItems`
/// skips `items` with no iids, because an empty `iids` list gives all MRs. `$withOwn` is only
/// for the first query. To measure the score again, add `queryComplexity { score limit }` and run
/// the query with a token that is not fine-grained: a fine-grained token gets `null`.
const MRS_QUERY: &str =
    "query HubMrs($path: ID!, $me: String!, $iids: [String!], $withItems: Boolean!, $withOwn: Boolean!) {
  project(fullPath: $path) {
    items: mergeRequests(iids: $iids, first: 100) @include(if: $withItems) { nodes {
      iid title state updatedAt sourceBranch webUrl author { username } labels { nodes { title } }
      mergedAt closedAt userNotesCount resolvedDiscussionsCount
    } }
    own: mergeRequests(authorUsername: $me, state: opened, first: 100) @include(if: $withOwn) { nodes { iid } }
  }
}";

const MRS_PER_QUERY: usize = 100;

#[derive(Deserialize)]
struct MrsData {
    project: Option<MrsProject>,
}

#[derive(Deserialize)]
struct MrsProject {
    items: Option<Nodes<Option<OpenedMr>>>,
    own: Option<Nodes<OwnMr>>,
}

#[derive(Deserialize)]
struct OwnMr {
    iid: String,
}

/// The MRs of `iids`, and the numbers of the open MRs of the user.
async fn fetch_hub_mrs(ctx: &CheckContext, me: &str, iids: &[u64]) -> Result<(Vec<RestMr>, Vec<u64>), ForgeError> {
    let pages: Vec<&[u64]> = match iids.is_empty() {
        true => vec![&[]],
        false => iids.chunks(MRS_PER_QUERY).collect(),
    };
    let tasks: Vec<Task<Result<MrsData, ForgeError>>> = pages
        .into_iter()
        .enumerate()
        .map(|(index, page)| {
            let repo = ctx.repo.clone();
            let variables = [
                "-f".to_string(),
                format!("path={}", ctx.project),
                "-f".to_string(),
                format!("me={me}"),
                "-F".to_string(),
                format!("iids={}", iid_texts(page)),
                "-F".to_string(),
                format!("withItems={}", !page.is_empty()),
                "-F".to_string(),
                format!("withOwn={}", index == 0),
            ];
            Box::pin(async move {
                let variables: Vec<&str> = variables.iter().map(String::as_str).collect();
                graphql::<MrsData>(&repo, MRS_QUERY, &variables).await
            }) as Task<_>
        })
        .collect();
    let mut items = Vec::new();
    let mut own = Vec::new();
    for (index, data) in all_ok(glab::parallel(tasks).await)?.into_iter().enumerate() {
        let Some(project) = data.project else {
            continue;
        };
        let nodes = project.items.into_iter().flat_map(|items| items.nodes).flatten();
        items.extend(nodes.filter_map(OpenedMr::into_rest));
        if index == 0 {
            own = project
                .own
                .into_iter()
                .flat_map(|own| own.nodes)
                .map(|mr| num(&mr.iid))
                .collect();
        }
    }
    Ok((items, own))
}

pub(super) fn iid_texts(iids: &[u64]) -> String {
    let texts: Vec<String> = iids.iter().map(u64::to_string).collect();
    serde_json::to_string(&texts).expect("strings serialize")
}

/// Complexity score 100 of the limit 250, for 100 iids. To measure the score again, add
/// `queryComplexity { score limit }` and run the query with a token that is not fine-grained: a
/// fine-grained token gets `null`.
const NOTES_QUERY: &str = "query HubNotes($path: ID!, $iids: [String!]) {
  project(fullPath: $path) { mergeRequests(iids: $iids, first: 100) { nodes {
    iid notes(last: 50) { nodes { id system body author { username } resolved } }
  } } }
}";

#[derive(Deserialize)]
struct NotesData {
    project: Option<NotesProject>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NotesProject {
    merge_requests: Nodes<Option<NotesMr>>,
}

#[derive(Deserialize)]
struct NotesMr {
    iid: String,
    notes: Nodes<GqlNote>,
}

#[derive(Deserialize)]
struct GqlNote {
    id: String,
    system: bool,
    body: String,
    author: Option<Username>,
    resolved: Option<bool>,
}

impl GqlNote {
    /// A note with no author is not in the list.
    fn into_rest(self) -> Option<RestNote> {
        Some(RestNote {
            id: num(&self.id),
            system: Some(self.system),
            body: self.body,
            author: self.author?,
            resolved: self.resolved,
        })
    }
}

/// The newest 50 notes of each MR, in the order of the answer.
async fn fetch_notes(ctx: &CheckContext, iids: &[u64]) -> Result<Vec<(u64, Vec<RestNote>)>, ForgeError> {
    let tasks: Vec<Task<Result<NotesData, ForgeError>>> = iids
        .chunks(MRS_PER_QUERY)
        .map(|page| {
            let repo = ctx.repo.clone();
            let variables = [
                "-f".to_string(),
                format!("path={}", ctx.project),
                "-F".to_string(),
                format!("iids={}", iid_texts(page)),
            ];
            Box::pin(async move {
                let variables: Vec<&str> = variables.iter().map(String::as_str).collect();
                graphql::<NotesData>(&repo, NOTES_QUERY, &variables).await
            }) as Task<_>
        })
        .collect();
    let notes = all_ok(glab::parallel(tasks).await)?
        .into_iter()
        .filter_map(|data| data.project)
        .flat_map(|project| project.merge_requests.nodes)
        .flatten()
        .map(|mr| {
            (
                num(&mr.iid),
                mr.notes.nodes.into_iter().filter_map(GqlNote::into_rest).collect(),
            )
        })
        .collect();
    Ok(notes)
}

/// The notes of the changed MRs, and the MRs with unread notes. An MR with `userNotesCount > 0` and
/// no notes in the answer means that the token cannot read the notes: it is unread and gives a
/// notice.
async fn changed_notes(
    ctx: &CheckContext,
    changed: &[&RestMr],
) -> Result<(Vec<(u64, Vec<RestNote>)>, Vec<u64>), ForgeError> {
    let iids: Vec<u64> = changed.iter().map(|pr| pr.iid).collect();
    let mut fetched = fetch_notes(ctx, &iids).await?;
    let mut notes = Vec::new();
    let mut unread = Vec::new();
    for pr in changed {
        let position = fetched.iter().position(|(iid, _)| *iid == pr.iid);
        let found = position
            .map(|position| fetched.swap_remove(position).1)
            .unwrap_or_default();
        match found.is_empty() && pr.user_notes_count > Some(0) {
            true => {
                ctx.notice(format!(
                    "GraphQL gives no notes on !{}. The token needs the Work Item Read permission.",
                    pr.iid
                ));
                unread.push(pr.iid);
            }
            false => notes.push((pr.iid, found)),
        }
    }
    Ok((notes, unread))
}

/// The notes that one `HubEmoji` query takes. Each note is an alias of about 6 of the complexity
/// limit 250. To measure the score again, add `queryComplexity { score limit }` and run the query
/// with a token that is not fine-grained: a fine-grained token gets `null`.
const NOTES_PER_EMOJI_QUERY: usize = 30;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NoteEmoji {
    award_emoji: Nodes<GqlEmoji>,
}

/// The notes of one answer, by alias.
type EmojiPage = BTreeMap<String, Option<NoteEmoji>>;

/// One `NoteReactions` for each pair of MR number and note id, in the order of `notes`. A deleted
/// note is `null` and has no emoji.
async fn fetch_note_emoji(ctx: &CheckContext, notes: &[(u64, u64)]) -> Result<Vec<NoteReactions>, ForgeError> {
    let mut ids: Vec<u64> = notes.iter().map(|(_, id)| *id).collect();
    ids.sort_unstable();
    ids.dedup();
    let tasks: Vec<Task<Result<EmojiPage, ForgeError>>> = ids
        .chunks(NOTES_PER_EMOJI_QUERY)
        .map(|page| {
            let repo = ctx.repo.clone();
            let query = emoji_query(page);
            Box::pin(async move { graphql(&repo, &query, &[]).await }) as Task<_>
        })
        .collect();
    let mut by_alias = BTreeMap::new();
    for page in all_ok(glab::parallel(tasks).await)? {
        by_alias.extend(page);
    }
    Ok(notes
        .iter()
        .map(|(number, id)| NoteReactions {
            number: *number,
            id: *id,
            emoji: by_alias
                .get(&format!("n{id}"))
                .into_iter()
                .flatten()
                .flat_map(|note| note.award_emoji.nodes.clone())
                .collect(),
        })
        .collect())
}

fn emoji_query(ids: &[u64]) -> String {
    let aliases: String = ids
        .iter()
        .map(|id| {
            format!(
                "  n{id}: note(id: \"gid://gitlab/Note/{id}\") {{ awardEmoji {{ nodes {{ name user {{ username }} }} }} }}\n"
            )
        })
        .collect();
    format!("query HubEmoji {{\n{aliases}}}")
}

/// A new note changes `userNotesCount`, and a resolve changes `resolvedDiscussionsCount`. A resolve
/// does not change `updated_at`, thus it is no trigger. A state with no counts gives `true` once.
fn notes_changed(pr: &RestMr, saved: Option<&HubPrState>) -> bool {
    let Some(saved) = saved else {
        return true;
    };
    saved.user_notes_count != pr.user_notes_count || saved.resolved_discussions_count != pr.resolved_discussions_count
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RestMr {
    pub iid: u64,
    pub title: String,
    pub state: String,
    pub updated_at: Option<String>,
    pub source_branch: String,
    pub web_url: String,
    pub author: Username,
    #[serde(default)]
    pub labels: Vec<String>,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
    #[serde(default)]
    pub user_notes_count: Option<u64>,
    #[serde(default)]
    pub resolved_discussions_count: Option<u64>,
}

impl RestMr {
    fn ended_at(&self) -> Option<i64> {
        let time = match self.state.as_str() {
            "merged" => self.merged_at.as_deref(),
            "closed" => self.closed_at.as_deref(),
            _ => None,
        };
        time.and_then(utc_seconds)
    }
}

#[derive(Clone, Debug, Deserialize)]
pub struct RestNote {
    pub id: u64,
    pub system: Option<bool>,
    pub body: String,
    pub author: Username,
    pub resolved: Option<bool>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct RestPipeline {
    pub id: u64,
    pub status: String,
    pub web_url: String,
}

#[derive(Clone, Debug)]
pub struct NoteReactions {
    pub number: u64,
    pub id: u64,
    pub emoji: Vec<GqlEmoji>,
}

#[derive(Clone, Debug, Default)]
pub struct HubInput {
    pub me: String,
    pub trunk: String,
    pub todos: Vec<Todo>,
    /// A review request for each MR that waits for the review of the user, also with a to-do item.
    pub reviews: Vec<Todo>,
    pub opened: Vec<RestMr>,
    /// The PRs that the user commented on.
    pub watched: Vec<RestMr>,
    /// Only the PRs of other authors with changed counts have notes.
    pub notes: Vec<(u64, Vec<RestNote>)>,
    /// The PRs whose notes the token cannot read. Their saved state stays, so that the next check
    /// fetches the notes again and a first readable fetch gives no events for old notes.
    pub unread: Vec<u64>,
    pub reactions: Vec<NoteReactions>,
    /// The reactions to the open notes of the last check.
    pub open_reactions: Vec<NoteReactions>,
    /// The newest finished pipelines of the trunk, the newest id first.
    pub trunk_pipelines: Vec<RestPipeline>,
    /// The numbers of the open PRs of the user.
    pub own: Vec<u64>,
    /// The PRs of the pending items of the hub, for the end time of the merged or closed PRs.
    pub item_prs: Vec<RestMr>,
    /// The MR labels of the custom routes.
    pub route_labels: Vec<String>,
    pub now: i64,
}

struct Reaction {
    key: String,
    name: String,
    user: String,
    url: String,
}

impl RestNote {
    fn is_system(&self) -> bool {
        self.system == Some(true)
    }
}

impl HubInput {
    /// The to-do items on the PRs of other authors, and the review requests with no to-do item.
    fn requests(&self) -> Vec<&Todo> {
        let todos = self.todos.iter();
        let reviews = self.reviews.iter().filter(|review| {
            !self
                .todos
                .iter()
                .any(|todo| todo.is_review_request() && todo.target.iid == review.target.iid)
        });
        todos.chain(reviews).filter(|todo| !todo.on_own_pr(&self.me)).collect()
    }
}

impl Todo {
    fn on_own_pr(&self, me: &str) -> bool {
        self.target.author.as_ref().is_some_and(|author| author.username == me)
    }

    fn is_review_request(&self) -> bool {
        self.action_name == "review_requested"
    }
}

#[derive(Deserialize)]
struct CurrentUser {
    id: u64,
    username: String,
}

#[derive(Deserialize)]
struct Project {
    id: u64,
    default_branch: String,
}

#[derive(Deserialize)]
struct UserEvent {
    project_id: Option<u64>,
    note: Option<EventNote>,
}

#[derive(Deserialize)]
struct EventNote {
    id: Option<u64>,
    noteable_type: Option<String>,
    noteable_iid: Option<u64>,
}

impl UserEvent {
    fn pr_note(&self, project: u64) -> Option<(u64, Option<u64>)> {
        let note = self.note.as_ref()?;
        match self.project_id == Some(project) && note.noteable_type.as_deref() == Some("MergeRequest") {
            true => Some((note.noteable_iid?, note.id)),
            false => None,
        }
    }
}

/// The first error in the order of the calls wins, so that the error text does not depend on the
/// timing.
pub async fn check_hub(ctx: &CheckContext) -> Result<Vec<Event>, ForgeError> {
    // A PR older than the newest 100 is not new.
    let opened = ctx.cache.summary()?.opened.clone().unwrap_or_default();
    let (user, project) = tokio::join!(
        api_json::<CurrentUser>(ctx.call(&["user"])),
        api_json::<Project>(ctx.call(&[&format!("projects/{}", ctx.project_ref)]))
    );
    let (user, project) = (user?, project?);
    let me = user.username;
    let pid = project.id;
    let old: Option<HubState> = state::load(&ctx.state)?;
    let since = utc_date(now_seconds() - 14 * 86400);
    let (todos, events, trunk_pipelines) = tokio::join!(
        fetch_todos(ctx, pid, &me),
        api_pages::<UserEvent>(ctx.call(&[
            &format!("users/{}/events?target_type=note&after={since}&per_page=100", user.id),
            "--paginate",
        ])),
        api_pages::<RestPipeline>(ctx.call(&[&format!(
            "projects/{pid}/pipelines?ref={}&scope=finished&per_page={TRUNK_WINDOW}",
            uri_encode(&project.default_branch)
        )])),
    );
    let ((todos, reviews), events) = (todos?, events?);

    let commented: Vec<u64> = events
        .iter()
        .filter_map(|event| event.pr_note(pid))
        .map(|(number, _)| number)
        .collect();
    let mut numbers: Vec<u64> = commented.iter().chain(&ctx.args.item_prs).copied().collect();
    numbers.sort_unstable();
    numbers.dedup();
    let (fetched, own) = fetch_hub_mrs(ctx, &me, &numbers).await?;
    let of =
        |numbers: &[u64]| -> Vec<RestMr> { fetched.iter().filter(|pr| numbers.contains(&pr.iid)).cloned().collect() };
    let (watched, item_prs) = (of(&commented), of(&ctx.args.item_prs));

    let changed: Vec<&RestMr> = watched
        .iter()
        .filter(|pr| pr.author.username != me)
        .filter(|pr| notes_changed(pr, old.as_ref().and_then(|old| old.prs.get(&pr.iid.to_string()))))
        .collect();
    let others: Vec<u64> = watched
        .iter()
        .filter(|pr| pr.author.username != me)
        .map(|pr| pr.iid)
        .collect();
    let own_notes: Vec<(u64, u64)> = events
        .iter()
        .filter_map(|event| event.pr_note(pid))
        .filter(|(number, _)| others.contains(number))
        .filter_map(|(number, id)| Some((number, id?)))
        .collect();
    let open_notes: Vec<(u64, u64)> = old
        .iter()
        .flat_map(|old| &old.prs)
        .filter_map(|(number, pr)| Some((number.parse().ok()?, pr)))
        .filter(|(number, _)| others.contains(number))
        .flat_map(|(number, pr)| pr.open_notes.iter().map(move |id| (number, *id)))
        .collect();
    let (notes, own_reactions, open_reactions) = tokio::join!(
        changed_notes(ctx, &changed),
        fetch_note_emoji(ctx, &own_notes),
        fetch_note_emoji(ctx, &open_notes)
    );
    let (notes, unread) = notes?;
    let (reactions, open_reactions) = (own_reactions?, open_reactions?);
    let input = HubInput {
        me,
        trunk: project.default_branch,
        todos,
        reviews,
        opened,
        watched,
        notes,
        unread,
        reactions,
        open_reactions,
        trunk_pipelines: trunk_pipelines?,
        own,
        item_prs,
        route_labels: ctx.args.route_labels.clone(),
        now: now_seconds(),
    };
    let (new_state, events) = hub_compare(&input, old.as_ref(), &ctx.args.skip_prs);
    let events = add_jobs(ctx, &pid.to_string(), events).await?;
    state::save(&ctx.state, &new_state)?;
    Ok(events)
}

pub fn hub_compare(input: &HubInput, old: Option<&HubState>, reviewed: &[u64]) -> (HubState, Vec<Event>) {
    let me = input.me.as_str();
    let mut by: Vec<&RestMr> = Vec::new();
    for pr in input.watched.iter().filter(|pr| pr.author.username != me) {
        match by.iter_mut().find(|known| known.iid == pr.iid) {
            Some(known) => *known = pr,
            None => by.push(pr),
        }
    }
    let notes_by: BTreeMap<u64, &[RestNote]> = input
        .notes
        .iter()
        .map(|(number, notes)| (*number, notes.as_slice()))
        .collect();
    let mut reactions_by: BTreeMap<u64, Vec<Reaction>> = BTreeMap::new();
    for note in &input.reactions {
        let url = by
            .iter()
            .find(|pr| pr.iid == note.number)
            .map_or("null", |pr| &pr.web_url);
        for emoji in note.emoji.iter().filter(|emoji| emoji.user.username != me) {
            reactions_by.entry(note.number).or_default().push(Reaction {
                key: format!("{}:{}:{}", note.id, emoji.name, emoji.user.username),
                name: emoji.name.clone(),
                user: emoji.user.username.clone(),
                url: format!("{url}#note_{}", note.id),
            });
        }
    }
    let opened: Vec<&RestMr> = input.opened.iter().filter(|pr| pr.author.username != me).collect();
    let new_pipeline = input.trunk_pipelines.first().map(|pipeline| PipelineState {
        id: pipeline.id,
        status: pipeline.status.clone(),
    });
    let saved_pipeline = old.and_then(|old| old.trunk_pipeline.clone()).flatten();
    let trunk_pipeline = match saved_pipeline {
        Some(saved) if saved.id > new_pipeline.as_ref().map_or(0, |new| new.id) => Some(saved),
        _ => new_pipeline,
    };
    let trunk_failed = trunk_pipeline
        .as_ref()
        .is_some_and(|pipeline| pipeline.status == "failed");

    let mut prs = BTreeMap::new();
    for pr in &by {
        let old_pr = old.and_then(|old| old.prs.get(&pr.iid.to_string()));
        if input.unread.contains(&pr.iid) {
            if let Some(old_pr) = old_pr {
                prs.insert(pr.iid.to_string(), old_pr.clone());
            }
            continue;
        }
        let fetched = notes_by.get(&pr.iid).copied().unwrap_or_default();
        let fallback = HubPrState::default();
        let saved = old_pr.unwrap_or(&fallback);
        let own = fetched
            .iter()
            .filter(|note| note.author.username == me)
            .map(|note| note.id)
            .chain([saved.last_own_note_id])
            .max()
            .unwrap_or_default();
        let new_notes = fetched.iter().filter(|note| {
            old_pr.is_some() && note.id > saved.last_note_id && !note.is_system() && note.author.username != me
        });
        let mut open_notes: Vec<u64> = saved
            .open_notes
            .iter()
            .copied()
            .chain(new_notes.map(|note| note.id))
            .collect();
        open_notes.sort_unstable();
        open_notes.dedup();
        let reacted = |id: &u64| {
            input
                .open_reactions
                .iter()
                .filter(|note| note.number == pr.iid && note.id == *id)
                .flat_map(|note| &note.emoji)
                .any(|emoji| emoji.user.username == me)
        };
        open_notes.retain(|id| {
            *id > own && !reacted(id) && !fetched.iter().any(|note| note.id == *id && note.resolved == Some(true))
        });
        let state = HubPrState {
            updated_at: pr.updated_at.clone(),
            last_note_id: fetched
                .iter()
                .map(|note| note.id)
                .chain([saved.last_note_id])
                .max()
                .unwrap_or_default(),
            last_own_note_id: own,
            open_notes,
            reactions: Some(
                reactions_by
                    .get(&pr.iid)
                    .into_iter()
                    .flatten()
                    .map(|r| r.key.clone())
                    .collect(),
            ),
            user_notes_count: pr.user_notes_count,
            resolved_discussions_count: pr.resolved_discussions_count,
        };
        prs.insert(pr.iid.to_string(), state);
    }

    let others_todos = input.requests();
    let mut status = Vec::new();
    if !others_todos.is_empty() {
        status.push(WorktreeStatus::Todo);
    }
    if trunk_failed {
        status.push(WorktreeStatus::PipelineFailed);
    }
    let ended: BTreeMap<u64, i64> = by
        .iter()
        .copied()
        .chain(&input.item_prs)
        .filter_map(|pr| Some((pr.iid, pr.ended_at()?)))
        .collect();
    let mut present: Vec<String> = others_todos.iter().map(|todo| format!("todo:{}", todo.id)).collect();
    let kept = |pr: &RestMr| match ended.get(&pr.iid) {
        Some(at) => input.now - at < ENDED_KEEP_SECONDS,
        None => pr.state == "opened",
    };
    for state in by
        .iter()
        .filter(|pr| kept(pr))
        .filter_map(|pr| prs.get(&pr.iid.to_string()))
    {
        present.extend(state.open_notes.iter().map(|id| format!("note:{id}")));
    }
    if trunk_failed {
        present.push(format!("trunk-failed:{}", input.trunk));
    }
    let waiting = match old {
        Some(old) => others_todos
            .iter()
            .filter(|todo| match old.waiting.contains(&todo.id) {
                true => todo.target.draft,
                false => todo.is_review_request() && !old.todos.contains(&todo.id),
            })
            .map(|todo| todo.id)
            .collect(),
        None => Vec::new(),
    };
    let labels: BTreeMap<String, Vec<String>> = input
        .opened
        .iter()
        .map(|pr| (pr.iid.to_string(), route_labels_of(pr, &input.route_labels)))
        .collect();
    let label_events = old.map_or_else(Vec::new, |old| {
        let known = old.route_labels.as_deref().unwrap_or(&input.route_labels);
        labels_events(input, old.labels.as_ref(), known, &labels)
    });
    let state = HubState {
        todos: input.todos.iter().chain(&input.reviews).map(|todo| todo.id).collect(),
        opened: Some(opened.iter().map(|pr| pr.iid).collect()),
        prs,
        trunk_pipeline: Some(trunk_pipeline),
        trunk_seen: Some(trunk_seen(input, old)),
        status,
        present,
        own_prs: input.own.iter().map(|number| OwnPr { number: *number }).collect(),
        waiting,
        ended,
        labels: Some(labels),
        route_labels: Some(input.route_labels.clone()),
    };
    let events = match old {
        Some(old) => hub_events(input, old, &by, &notes_by, &reactions_by, &opened)
            .into_iter()
            .chain(label_events)
            .filter(|event| match event.kind {
                EventKind::Opened | EventKind::TrunkFailed | EventKind::Labels => true,
                EventKind::Todo if event.detail == "review_requested" => true,
                _ => !event.number.is_some_and(|number| reviewed.contains(&number)),
            })
            .collect(),
        None => Vec::new(),
    };
    (state, events)
}

/// A trunk pipeline that finishes after this count of newer pipelines gives no event.
const TRUNK_WINDOW: usize = 20;

/// The known trunk pipeline ids and the lowest id that can give an event. `None` for a first check.
fn old_trunk_seen(old: &HubState) -> Option<(Vec<u64>, u64)> {
    match (&old.trunk_seen, &old.trunk_pipeline) {
        (Some(seen), _) => Some((seen.clone(), seen.iter().min().copied().unwrap_or(0))),
        // A state from before `trunk_seen`: the saved pipeline id is the lower limit.
        (None, Some(saved)) => {
            let id = saved.as_ref().map_or(0, |saved| saved.id);
            Some((vec![id], id))
        }
        (None, None) => None,
    }
}

/// A retried pipeline leaves the fetch while it runs. It stays known until the window passes it,
/// so that its second failure gives no event.
fn trunk_seen(input: &HubInput, old: Option<&HubState>) -> Vec<u64> {
    let known = old.and_then(old_trunk_seen).map(|(seen, _)| seen).unwrap_or_default();
    let window = input.trunk_pipelines.iter().map(|pipeline| pipeline.id);
    let Some(lowest) = window.clone().min() else {
        return known;
    };
    let mut seen: Vec<u64> = known.into_iter().chain(window).filter(|id| *id >= lowest).collect();
    seen.sort_unstable();
    seen.dedup();
    seen
}

fn hub_events(
    input: &HubInput,
    old: &HubState,
    by: &[&RestMr],
    notes_by: &BTreeMap<u64, &[RestNote]>,
    reactions_by: &BTreeMap<u64, Vec<Reaction>>,
    opened: &[&RestMr],
) -> Vec<Event> {
    let me = input.me.as_str();
    let mut events = Vec::new();
    for todo in input.requests() {
        if !old.todos.contains(&todo.id) {
            events.push(todo_event(todo));
        } else if old.waiting.contains(&todo.id) && !todo.target.draft {
            events.push(Event {
                waited: Some(true),
                ..todo_event(todo)
            });
        }
    }
    if let Some(old_opened) = &old.opened {
        for pr in opened.iter().filter(|pr| !old_opened.contains(&pr.iid)) {
            events.push(Event {
                author: Some(pr.author.username.clone()),
                ..Event::new(
                    EventKind::Opened,
                    Some(pr.iid),
                    Some(&pr.title),
                    &pr.web_url,
                    &pr.author.username,
                    "opened",
                    &pr.source_branch,
                )
            });
        }
    }
    if let Some((seen, lowest)) = old_trunk_seen(old) {
        let saved = old.trunk_pipeline.clone().flatten();
        let failed = input.trunk_pipelines.iter().enumerate().rev().filter(|(_, pipeline)| {
            pipeline.status == "failed" && pipeline.id >= lowest && !seen.contains(&pipeline.id)
        });
        for (index, pipeline) in failed {
            let previous = match input.trunk_pipelines.get(index + 1) {
                Some(lower) => Some(lower.status.clone()),
                None => saved.as_ref().map(|saved| saved.status.clone()),
            };
            events.push(Event {
                previous: Some(previous),
                item: Some(format!("trunk-failed:{}", input.trunk)),
                ..Event::new(
                    EventKind::TrunkFailed,
                    None,
                    None,
                    &pipeline.web_url,
                    "",
                    &format!("pipeline {} failed", pipeline.id),
                    &input.trunk,
                )
            });
        }
    }
    for pr in by {
        let Some(old_pr) = old.prs.get(&pr.iid.to_string()) else {
            continue;
        };
        let fetched = notes_by.get(&pr.iid).copied().unwrap_or_default();
        for note in fetched {
            if note.id > old_pr.last_note_id && !note.is_system() && note.author.username != me {
                events.push(Event {
                    item: Some(format!("note:{}", note.id)),
                    body: Some(note.body.clone()),
                    ..Event::new(
                        EventKind::Note,
                        Some(pr.iid),
                        Some(&pr.title),
                        &format!("{}#note_{}", pr.web_url, note.id),
                        &note.author.username,
                        &short(&note.body),
                        &pr.source_branch,
                    )
                });
            }
        }
    }
    for pr in by {
        let Some(old_reactions) = old.prs.get(&pr.iid.to_string()).and_then(|o| o.reactions.as_ref()) else {
            continue;
        };
        for reaction in reactions_by.get(&pr.iid).into_iter().flatten() {
            if old_reactions.contains(&reaction.key) {
                continue;
            }
            events.push(Event::new(
                EventKind::Reaction,
                Some(pr.iid),
                Some(&pr.title),
                &reaction.url,
                &reaction.user,
                &format!(":{}: on your comment", reaction.name),
                &pr.source_branch,
            ));
        }
    }
    events
}

fn route_labels_of(pr: &RestMr, route_labels: &[String]) -> Vec<String> {
    pr.labels
        .iter()
        .filter(|label| route_labels.contains(label))
        .cloned()
        .collect()
}

/// No saved labels, no events: the first check only saves. A label that is not in `known`, the
/// route labels of the last check, also only saves.
fn labels_events(
    input: &HubInput,
    old: Option<&BTreeMap<String, Vec<String>>>,
    known: &[String],
    new: &BTreeMap<String, Vec<String>>,
) -> Vec<Event> {
    let Some(old) = old else {
        return Vec::new();
    };
    input
        .opened
        .iter()
        .flat_map(|pr| {
            let saved = old.get(&pr.iid.to_string());
            new[&pr.iid.to_string()]
                .iter()
                .filter(move |label| known.contains(label) && !saved.is_some_and(|saved| saved.contains(label)))
                .map(move |label| {
                    Event::new(
                        EventKind::Labels,
                        Some(pr.iid),
                        Some(&pr.title),
                        &pr.web_url,
                        &pr.author.username,
                        &format!("+{label}"),
                        &pr.source_branch,
                    )
                })
        })
        .collect()
}

fn todo_event(todo: &Todo) -> Event {
    Event {
        item: Some(format!("todo:{}", todo.id)),
        author: todo.target.author.as_ref().map(|author| author.username.clone()),
        draft: todo.is_review_request().then_some(todo.target.draft),
        ..Event::new(
            EventKind::Todo,
            Some(todo.target.iid),
            Some(&todo.target.title),
            &todo.target_url,
            &todo.author.username,
            &todo.action_name,
            &todo.target.source_branch,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::prs::tests::fake_glab;
    use crate::forge::summary::Summary;
    use crate::forge::{CheckArgs, PrCache};
    use crate::platform::utc_timestamp;
    use serde_json::json;
    use std::sync::Arc;

    const URL: &str = "https://gitlab.example.com/group/sub/app/-/merge_requests";

    fn todo(id: u64, action: &str, number: u64) -> serde_json::Value {
        json!({"id": id, "action_name": action, "author": {"username": "anna"},
               "target": {"iid": number, "title": "Add foo", "source_branch": "ABC-1/foo",
                          "author": {"username": "bob"}},
               "target_url": format!("{URL}/{number}")})
    }

    fn review_todo(id: u64, number: u64, draft: bool) -> serde_json::Value {
        let mut todo = todo(id, "review_requested", number);
        todo["target"]["draft"] = json!(draft);
        todo
    }

    fn input(todos: serde_json::Value) -> HubInput {
        HubInput {
            me: "me".to_string(),
            trunk: "main".to_string(),
            todos: serde_json::from_value(todos).unwrap(),
            ..HubInput::default()
        }
    }

    fn lines(events: &[Event]) -> Vec<String> {
        events
            .iter()
            .map(|event| serde_json::to_string(event).unwrap())
            .collect()
    }

    /// One hub check with a summary that has the open-PR list. It gives the events and the
    /// `glab` calls of the project lists.
    async fn summary_check(opened: serde_json::Value) -> (Vec<Event>, String) {
        let dir = fake_glab().join("hubsummary");
        std::fs::create_dir_all(dir.join("round")).unwrap();
        let project = json!({"id": 9105, "default_branch": "main"});
        std::fs::write(dir.join("projects_hubsummary.json"), project.to_string()).unwrap();
        let todos =
            json!({"data": {"currentUser": {"todos": {"nodes": []}, "reviewRequestedMergeRequests": {"nodes": []}}}});
        std::fs::create_dir_all(fake_glab().join("9105")).unwrap();
        std::fs::write(fake_glab().join("9105/graphql.out"), todos.to_string()).unwrap();
        let mrs = json!({"data": {"project": {"own": {"nodes": []}}}});
        std::fs::write(dir.join("graphql.out"), mrs.to_string()).unwrap();
        let calls = fake_glab().join("9105/args");
        let _ = std::fs::remove_file(&calls);
        let summary = Summary {
            opened: Some(serde_json::from_value(opened).unwrap()),
            ..Summary::default()
        };
        let ctx = CheckContext {
            args: CheckArgs::default(),
            repo: dir.clone(),
            state: dir.join("state.json"),
            project: "hubsummary".to_string(),
            project_ref: "hubsummary".to_string(),
            cache: Arc::new(PrCache::with_summary(
                dir.join("round"),
                Ok(summary),
                false,
                dir.join("details"),
            )),
        };
        let events = check_hub(&ctx).await.unwrap();
        (events, std::fs::read_to_string(calls).unwrap_or_default())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn check_hub_reads_the_open_list_from_the_summary() {
        summary_check(json!([])).await;
        let opened = json!([{"iid": 8, "title": "Add", "state": "opened", "updated_at": null,
            "source_branch": "b8", "web_url": "u8", "author": {"username": "anna"},
            "merged_at": null, "closed_at": null}]);

        let (events, calls) = summary_check(opened).await;

        let kinds: Vec<EventKind> = events.iter().map(|event| event.kind).collect();
        assert_eq!(kinds, vec![EventKind::Opened]);
        assert!(!calls.contains("merge_requests?state=opened"), "{calls}");
    }

    fn counted_mr(notes: u64, resolved: u64) -> RestMr {
        serde_json::from_value(
            json!({"iid": 9, "title": "Fix bar", "state": "opened", "updated_at": "t1",
            "source_branch": "ABC-2/bar", "web_url": format!("{URL}/9"), "author": {"username": "bob"},
            "user_notes_count": notes, "resolved_discussions_count": resolved}),
        )
        .unwrap()
    }

    fn saved_counts(notes: Option<u64>, resolved: Option<u64>) -> HubPrState {
        HubPrState {
            user_notes_count: notes,
            resolved_discussions_count: resolved,
            ..HubPrState::default()
        }
    }

    fn notes_context(project: &str) -> CheckContext {
        let dir = fake_glab().join(project);
        std::fs::create_dir_all(dir.join("round")).unwrap();
        let no_notes = json!({"data": {"project": {"mergeRequests": {"nodes": []}}}});
        std::fs::write(dir.join("graphql.out"), no_notes.to_string()).unwrap();
        CheckContext {
            args: CheckArgs::default(),
            repo: dir.clone(),
            state: dir.join("state.json"),
            project: project.to_string(),
            project_ref: project.to_string(),
            cache: Arc::new(PrCache::with_summary(
                dir.join("round"),
                Ok(Summary::default()),
                false,
                dir.join("details"),
            )),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn notes_count_with_no_notes_records_a_notice() {
        let ctx = notes_context("hubnotice");

        let (notes, unread) = changed_notes(&ctx, &[&counted_mr(3, 0)]).await.unwrap();

        assert!(notes.is_empty());
        assert_eq!(unread, vec![9]);
        assert_eq!(
            ctx.cache.notice().as_deref(),
            Some("GraphQL gives no notes on !9. The token needs the Work Item Read permission.")
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn zero_notes_count_with_no_notes_records_no_notice() {
        let ctx = notes_context("hubnonotice");

        changed_notes(&ctx, &[&counted_mr(0, 1)]).await.unwrap();

        assert_eq!(ctx.cache.notice(), None);
    }

    fn unread_input() -> HubInput {
        HubInput {
            watched: vec![counted_mr(3, 1)],
            unread: vec![9],
            ..input(json!([]))
        }
    }

    #[test]
    fn unread_pr_keeps_its_saved_state() {
        let saved = HubPrState {
            last_note_id: 40,
            ..saved_counts(Some(2), Some(1))
        };
        let old = HubState {
            prs: BTreeMap::from([("9".to_string(), saved)]),
            ..HubState::default()
        };

        let (state, _) = hub_compare(&unread_input(), Some(&old), &[]);

        let kept = &state.prs["9"];
        assert_eq!((kept.user_notes_count, kept.last_note_id), (Some(2), 40));
    }

    #[test]
    fn unread_pr_with_no_saved_state_gets_no_state() {
        let (state, _) = hub_compare(&unread_input(), Some(&HubState::default()), &[]);

        assert!(state.prs.is_empty(), "{:?}", state.prs);
    }

    #[test]
    fn notes_changed_is_true_with_no_saved_state() {
        assert!(notes_changed(&counted_mr(2, 0), None));
    }

    #[test]
    fn notes_changed_is_false_for_the_same_counts() {
        assert!(!notes_changed(&counted_mr(2, 1), Some(&saved_counts(Some(2), Some(1)))));
    }

    #[test]
    fn notes_changed_is_true_for_a_different_notes_count() {
        assert!(notes_changed(&counted_mr(3, 1), Some(&saved_counts(Some(2), Some(1)))));
    }

    #[test]
    fn notes_changed_is_true_for_a_different_resolved_count() {
        assert!(notes_changed(&counted_mr(2, 2), Some(&saved_counts(Some(2), Some(1)))));
    }

    #[test]
    fn notes_changed_is_true_for_a_state_with_no_counts() {
        assert!(notes_changed(&counted_mr(0, 0), Some(&saved_counts(None, None))));
    }

    #[test]
    fn hub_first_check_saves_state_and_gives_no_events() {
        let (state, events) = hub_compare(&input(json!([todo(11, "mentioned", 5)])), None, &[]);
        assert!(events.is_empty());
        assert_eq!(state.todos, vec![11]);
        assert_eq!(state.present, vec!["todo:11"]);
    }

    #[test]
    fn hub_new_todo_gives_todo_event_with_item() {
        let old = HubState::default();
        let (_, events) = hub_compare(&input(json!([todo(11, "review_requested", 5)])), Some(&old), &[]);
        assert_eq!(
            lines(&events),
            vec![format!(
                r#"{{"kind":"todo","number":5,"title":"Add foo","url":"{URL}/5","actor":"anna","detail":"review_requested","branch":"ABC-1/foo","item":"todo:11","author":"bob","draft":false}}"#
            )]
        );
    }

    #[test]
    fn hub_new_review_request_is_held_with_its_draft_state() {
        let old = HubState::default();
        let (state, events) = hub_compare(&input(json!([review_todo(11, 5, true)])), Some(&old), &[]);
        assert_eq!(state.waiting, vec![11]);
        assert_eq!(events.len(), 1);
        assert_eq!((events[0].draft, events[0].waited), (Some(true), None));
    }

    #[test]
    fn hub_held_request_of_a_draft_pr_stays_held() {
        let old = HubState {
            todos: vec![11],
            waiting: vec![11],
            ..HubState::default()
        };
        let (state, events) = hub_compare(&input(json!([review_todo(11, 5, true)])), Some(&old), &[]);
        assert!(events.is_empty());
        assert_eq!(state.waiting, vec![11]);
    }

    #[test]
    fn hub_held_request_of_a_ready_pr_is_released() {
        let old = HubState {
            todos: vec![11],
            waiting: vec![11],
            ..HubState::default()
        };
        let (state, events) = hub_compare(&input(json!([review_todo(11, 5, false)])), Some(&old), &[]);
        assert!(state.waiting.is_empty());
        assert_eq!(
            lines(&events),
            vec![format!(
                r#"{{"kind":"todo","number":5,"title":"Add foo","url":"{URL}/5","actor":"anna","detail":"review_requested","branch":"ABC-1/foo","item":"todo:11","author":"bob","draft":false,"waited":true}}"#
            )]
        );
    }

    #[test]
    fn hub_held_request_that_is_no_longer_pending_is_dropped() {
        let old = HubState {
            todos: vec![11],
            waiting: vec![11],
            ..HubState::default()
        };
        let (state, events) = hub_compare(&input(json!([])), Some(&old), &[]);
        assert!(events.is_empty());
        assert!(state.waiting.is_empty());
    }

    #[test]
    fn hub_first_check_holds_no_request() {
        let (state, _) = hub_compare(&input(json!([review_todo(11, 5, false)])), None, &[]);
        assert!(state.waiting.is_empty());
    }

    #[test]
    fn hub_review_request_on_an_own_pr_is_not_held() {
        let mut todo = review_todo(11, 5, false);
        todo["target"]["author"]["username"] = json!("me");
        let old = HubState::default();
        let (state, events) = hub_compare(&input(json!([todo])), Some(&old), &[]);
        assert!(events.is_empty());
        assert!(state.waiting.is_empty());
    }

    fn reviewer_mr(number: u64) -> Todo {
        let mr = json!({"iid": number.to_string(), "title": "Add foo", "sourceBranch": "ABC-1/foo",
                        "draft": false, "webUrl": format!("{URL}/{number}"), "author": {"username": "bob"}});
        serde_json::from_value::<GqlReviewMr>(mr).unwrap().into_todo("me")
    }

    #[test]
    fn hub_reviewer_mr_with_no_todo_gives_a_review_request() {
        let input = HubInput {
            reviews: vec![reviewer_mr(5)],
            ..input(json!([]))
        };

        let (state, events) = hub_compare(&input, Some(&HubState::default()), &[]);

        let item = format!("todo:{}", REVIEW_ID_BASE + 5);
        assert_eq!(
            lines(&events),
            vec![format!(
                r#"{{"kind":"todo","number":5,"title":"Add foo","url":"{URL}/5","actor":"me","detail":"review_requested","branch":"ABC-1/foo","item":"{item}","author":"bob","draft":false}}"#
            )]
        );
        assert_eq!(state.present, vec![item]);
    }

    #[test]
    fn hub_reviewer_mr_with_a_review_todo_gives_only_the_todo_event() {
        let input = HubInput {
            reviews: vec![reviewer_mr(5)],
            ..input(json!([review_todo(11, 5, false)]))
        };

        let (state, events) = hub_compare(&input, Some(&HubState::default()), &[]);

        let items: Vec<_> = events.iter().map(|event| event.item.clone()).collect();
        assert_eq!(items, vec![Some("todo:11".to_string())]);
        assert_eq!(state.present, vec!["todo:11"]);
        assert_eq!(state.todos, vec![11, REVIEW_ID_BASE + 5]);
    }

    #[test]
    fn hub_reviewer_mr_gives_no_event_after_its_todo_ends() {
        let old = HubState {
            todos: vec![11, REVIEW_ID_BASE + 5],
            ..HubState::default()
        };
        let input = HubInput {
            reviews: vec![reviewer_mr(5)],
            ..input(json!([]))
        };

        let (state, events) = hub_compare(&input, Some(&old), &[]);

        assert!(events.is_empty());
        assert_eq!(state.present, vec![format!("todo:{}", REVIEW_ID_BASE + 5)]);
    }

    #[test]
    fn hub_state_with_no_waiting_field_loads() {
        let state: HubState = serde_json::from_value(json!({"todos": [11]})).unwrap();
        assert!(state.waiting.is_empty());
    }

    #[test]
    fn hub_skip_pr_keeps_only_review_requested_todo_and_opened() {
        let old: HubState = serde_json::from_value(json!({"todos": [], "opened": [],
            "prs": {"9": {"updated_at": "t1", "last_note_id": 300, "last_own_note_id": 0,
                          "open_notes": [], "reactions": []}}}))
        .unwrap();
        let mut input = input(json!([todo(21, "mentioned", 9), todo(22, "review_requested", 9)]));
        let pr = json!({"iid": 9, "title": "Fix bar", "state": "opened", "updated_at": "t2",
                        "source_branch": "ABC-2/bar", "web_url": format!("{URL}/9"),
                        "author": {"username": "bob"}});
        input.watched = serde_json::from_value(json!([pr])).unwrap();
        input.opened = serde_json::from_value(json!([
            {"iid": 30, "title": "Bump", "state": "opened", "updated_at": "t1",
             "source_branch": "renovate/x", "web_url": format!("{URL}/30"),
             "author": {"username": "renovate-bot"}}]))
        .unwrap();
        input.notes = vec![(
            9,
            serde_json::from_value(json!([
            {"id": 301, "system": false, "body": "Odd", "author": {"username": "anna"}}]))
            .unwrap(),
        )];
        let (_, events) = hub_compare(&input, Some(&old), &[9]);
        let kinds: Vec<_> = events
            .iter()
            .map(|event| (event.kind, event.item.clone(), event.author.clone()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (EventKind::Todo, Some("todo:22".to_string()), Some("bob".to_string())),
                (EventKind::Opened, None, Some("renovate-bot".to_string()))
            ]
        );
    }

    #[test]
    fn hub_own_reaction_closes_the_open_note() {
        let old: HubState = serde_json::from_value(json!({"todos": [], "opened": [],
            "prs": {"9": {"updated_at": "t1", "last_note_id": 302, "last_own_note_id": 0,
                          "open_notes": [301, 302], "reactions": []}}}))
        .unwrap();
        let mut input = input(json!([]));
        let pr = json!({"iid": 9, "title": "Fix bar", "state": "opened", "updated_at": "t1",
                        "source_branch": "ABC-2/bar", "web_url": format!("{URL}/9"),
                        "author": {"username": "bob"}});
        input.watched = serde_json::from_value(json!([pr])).unwrap();
        input.open_reactions = vec![
            NoteReactions {
                number: 9,
                id: 301,
                emoji: serde_json::from_value(json!([{"name": "thumbsup", "user": {"username": "me"}}])).unwrap(),
            },
            NoteReactions {
                number: 9,
                id: 302,
                emoji: serde_json::from_value(json!([{"name": "eyes", "user": {"username": "anna"}}])).unwrap(),
            },
        ];

        let (state, events) = hub_compare(&input, Some(&old), &[]);

        assert!(events.is_empty());
        assert_eq!(state.present, vec!["note:302"]);
    }

    fn ended_pr(number: u64, state: &str, at: i64) -> serde_json::Value {
        json!({"iid": number, "title": "T", "state": state, "updated_at": "t1",
               "merged_at": (state == "merged").then(|| utc_timestamp(at)),
               "closed_at": (state == "closed").then(|| utc_timestamp(at)),
               "source_branch": "b", "web_url": format!("{URL}/{number}"),
               "author": {"username": "bob"}})
    }

    #[test]
    fn hub_saves_the_end_time_of_merged_and_closed_prs() {
        let now = 1_793_000_000;
        let mut input = input(json!([]));
        input.now = now;
        input.watched = serde_json::from_value(json!([ended_pr(9, "merged", now - 60)])).unwrap();
        input.item_prs =
            serde_json::from_value(json!([ended_pr(12, "closed", now - 120), ended_pr(13, "opened", now),])).unwrap();

        let (state, _) = hub_compare(&input, None, &[]);

        assert_eq!(state.ended, BTreeMap::from([(9, now - 60), (12, now - 120)]));
    }

    #[test]
    fn hub_keeps_the_open_notes_of_a_pr_for_a_day_after_its_merge() {
        let now = 1_793_000_000;
        let old: HubState = serde_json::from_value(json!({"todos": [], "opened": [],
            "prs": {"9": {"updated_at": "t1", "last_note_id": 301, "open_notes": [301]},
                    "10": {"updated_at": "t1", "last_note_id": 401, "open_notes": [401]}}}))
        .unwrap();
        let mut input = input(json!([]));
        input.now = now;
        input.watched = serde_json::from_value(json!([
            ended_pr(9, "merged", now - 3600),
            ended_pr(10, "merged", now - 86400),
        ]))
        .unwrap();

        let (state, _) = hub_compare(&input, Some(&old), &[]);

        assert_eq!(state.present, vec!["note:301"]);
    }

    fn labeled_pr(number: u64, labels: &[&str]) -> serde_json::Value {
        json!({"iid": number, "title": "Fix bar", "state": "opened", "updated_at": "t1",
               "source_branch": "ABC-2/bar", "web_url": format!("{URL}/{number}"),
               "author": {"username": "bob"}, "labels": labels})
    }

    fn labels_input(route_labels: &[&str], prs: Vec<serde_json::Value>) -> HubInput {
        let mut input = input(json!([]));
        input.route_labels = route_labels.iter().map(|label| label.to_string()).collect();
        input.opened = serde_json::from_value(json!(prs)).unwrap();
        input
    }

    fn saved_labels(labels: serde_json::Value) -> HubState {
        serde_json::from_value(json!({"todos": [], "labels": labels})).unwrap()
    }

    #[test]
    fn comment_event_has_the_full_body() {
        let body = "x".repeat(300);
        let old: HubState = serde_json::from_value(json!({"todos": [], "opened": [],
            "prs": {"9": {"updated_at": "t1", "last_note_id": 300, "open_notes": []}}}))
        .unwrap();
        let mut input = input(json!([]));
        let pr = json!({"iid": 9, "title": "Fix bar", "state": "opened", "updated_at": "t2",
                        "source_branch": "ABC-2/bar", "web_url": format!("{URL}/9"),
                        "author": {"username": "bob"}});
        input.watched = serde_json::from_value(json!([pr])).unwrap();
        input.notes = vec![(
            9,
            serde_json::from_value(json!([
            {"id": 301, "system": false, "body": body, "author": {"username": "anna"}}]))
            .unwrap(),
        )];

        let (_, events) = hub_compare(&input, Some(&old), &[]);

        assert_eq!(events[0].body.as_deref(), Some(body.as_str()));
        assert_eq!(events[0].detail.chars().count(), 100);
    }

    #[test]
    fn hub_gives_a_labels_event_for_a_new_route_label() {
        let old = saved_labels(json!({"9": []}));
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me", "other"])]);

        let (state, events) = hub_compare(&input, Some(&old), &[]);

        assert_eq!(
            lines(&events),
            vec![format!(
                r#"{{"kind":"labels","number":9,"title":"Fix bar","url":"{URL}/9","actor":"bob","detail":"+fix-me","branch":"ABC-2/bar"}}"#
            )]
        );
        assert_eq!(
            state.labels,
            Some(BTreeMap::from([(9.to_string(), vec!["fix-me".to_string()])]))
        );
    }

    #[test]
    fn hub_gives_no_labels_event_for_a_label_that_joins_the_routes() {
        let old: HubState =
            serde_json::from_value(json!({"todos": [], "labels": {"9": []}, "route_labels": []})).unwrap();
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me"])]);

        let (state, events) = hub_compare(&input, Some(&old), &[]);
        let readded = labels_input(&["fix-me"], vec![labeled_pr(9, &[])]);
        let (state, _) = hub_compare(&readded, Some(&state), &[]);
        let (_, later) = hub_compare(&input, Some(&state), &[]);

        assert!(events.is_empty());
        assert_eq!(later.len(), 1);
    }

    #[test]
    fn hub_gives_a_labels_event_for_a_skipped_mr() {
        let old = saved_labels(json!({"9": []}));
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me"])]);

        let (_, events) = hub_compare(&input, Some(&old), &[9]);

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].detail, "+fix-me");
    }

    #[test]
    fn hub_gives_no_labels_event_for_a_label_that_stays() {
        let old = saved_labels(json!({"9": ["fix-me"]}));
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me"])]);

        let (_, events) = hub_compare(&input, Some(&old), &[]);

        assert!(events.is_empty());
    }

    #[test]
    fn hub_gives_a_labels_event_for_a_route_label_added_again() {
        let old = saved_labels(json!({"9": ["fix-me"]}));
        let removed = labels_input(&["fix-me"], vec![labeled_pr(9, &[])]);
        let (state, events) = hub_compare(&removed, Some(&old), &[]);
        assert!(events.is_empty());

        let added = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me"])]);
        let (_, events) = hub_compare(&added, Some(&state), &[]);

        assert_eq!(events.len(), 1);
        assert_eq!(events[0].detail, "+fix-me");
    }

    #[test]
    fn hub_first_check_gives_no_labels_event() {
        let old = HubState::default();
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["fix-me"])]);

        let (state, events) = hub_compare(&input, Some(&old), &[]);

        assert!(events.is_empty());
        assert_eq!(
            state.labels,
            Some(BTreeMap::from([(9.to_string(), vec!["fix-me".to_string()])]))
        );
    }

    #[test]
    fn hub_ignores_labels_with_no_route() {
        let old = saved_labels(json!({"9": []}));
        let input = labels_input(&["fix-me"], vec![labeled_pr(9, &["other"])]);

        let (state, events) = hub_compare(&input, Some(&old), &[]);

        assert!(events.is_empty());
        assert_eq!(state.labels, Some(BTreeMap::from([(9.to_string(), Vec::new())])));
    }

    /// The pipelines in the order of GitLab: the newest id first.
    fn pipelines_input(pipelines: &[(u64, &str)]) -> HubInput {
        let mut input = input(json!([]));
        input.trunk_pipelines = pipelines
            .iter()
            .map(|(id, status)| RestPipeline {
                id: *id,
                status: status.to_string(),
                web_url: format!("https://p/{id}"),
            })
            .collect();
        input
    }

    fn trunk_details(events: &[Event]) -> Vec<(String, Option<Option<String>>)> {
        events
            .iter()
            .filter(|event| event.kind == EventKind::TrunkFailed)
            .map(|event| (event.detail.clone(), event.previous.clone()))
            .collect()
    }

    fn previous(status: &str) -> Option<Option<String>> {
        Some(Some(status.to_string()))
    }

    #[test]
    fn hub_two_failed_trunk_pipelines_in_one_check_give_two_events() {
        let (state, _) = hub_compare(&pipelines_input(&[(70, "success")]), Some(&HubState::default()), &[]);

        let input = pipelines_input(&[(73, "failed"), (72, "success"), (71, "failed"), (70, "success")]);
        let (_, events) = hub_compare(&input, Some(&state), &[]);

        assert_eq!(
            trunk_details(&events),
            vec![
                ("pipeline 71 failed".to_string(), previous("success")),
                ("pipeline 73 failed".to_string(), previous("success")),
            ]
        );
    }

    #[test]
    fn hub_trunk_pipeline_that_finishes_after_a_higher_id_gives_an_event() {
        let (state, _) = hub_compare(
            &pipelines_input(&[(71, "success"), (69, "success")]),
            Some(&HubState::default()),
            &[],
        );

        let input = pipelines_input(&[(71, "success"), (70, "failed"), (69, "success")]);
        let (state, events) = hub_compare(&input, Some(&state), &[]);

        assert_eq!(
            trunk_details(&events),
            vec![("pipeline 70 failed".to_string(), previous("success"))]
        );
        assert_eq!(
            state.trunk_pipeline,
            Some(Some(PipelineState {
                id: 71,
                status: "success".to_string()
            }))
        );
    }

    #[test]
    fn hub_retried_trunk_pipeline_that_fails_again_gives_no_event() {
        let first = pipelines_input(&[(72, "failed"), (71, "success")]);
        let (state, _) = hub_compare(&first, Some(&HubState::default()), &[]);
        let (state, _) = hub_compare(&pipelines_input(&[(71, "success")]), Some(&state), &[]);

        let (_, events) = hub_compare(&pipelines_input(&[(72, "failed"), (71, "success")]), Some(&state), &[]);

        assert!(trunk_details(&events).is_empty());
    }

    #[test]
    fn hub_trunk_state_of_the_older_format_reports_the_ids_above_the_saved_id() {
        let old: HubState =
            serde_json::from_value(json!({"todos": [], "trunk_pipeline": {"id": 72, "status": "success"}})).unwrap();

        let input = pipelines_input(&[(74, "failed"), (73, "failed"), (72, "success"), (71, "failed")]);
        let (_, events) = hub_compare(&input, Some(&old), &[]);

        assert_eq!(
            trunk_details(&events),
            vec![
                ("pipeline 73 failed".to_string(), previous("success")),
                ("pipeline 74 failed".to_string(), previous("failed")),
            ]
        );
    }

    #[test]
    fn hub_first_trunk_check_gives_no_event() {
        let (state, events) = hub_compare(&pipelines_input(&[(71, "failed")]), Some(&HubState::default()), &[]);

        assert!(trunk_details(&events).is_empty());
        assert_eq!(state.trunk_seen, Some(vec![71]));
    }

    #[test]
    fn hub_trunk_pipeline_below_saved_id_gives_no_event() {
        let old: HubState =
            serde_json::from_value(json!({"todos": [], "trunk_pipeline": {"id": 72, "status": "success"}})).unwrap();
        let input = pipelines_input(&[(69, "failed")]);
        let (state, events) = hub_compare(&input, Some(&old), &[]);
        assert!(events.is_empty());
        assert_eq!(
            serde_json::to_string(&state.trunk_pipeline).unwrap(),
            r#"{"id":72,"status":"success"}"#
        );
    }
}
