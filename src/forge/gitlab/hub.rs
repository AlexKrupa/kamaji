use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::prs::{GqlEmoji, Nodes, Username, num, stage};
use super::summary::{OpenedMr, graphql};
use super::{CheckContext, add_jobs, all_ok, api_json, api_pages, ci_status, uri_encode};
use crate::forge::ForgeError;
use crate::forge::ci::CiId;
use crate::forge::event::{Event, TodoReason};
use crate::forge::hub::{
    CommentReactions, HubCi, HubComment, HubComments, HubInput, HubPr, HubReaction, Todo, TodoPr, WINDOW_SECONDS,
    hub_compare,
};
use crate::forge::state::{self, HubPrState, HubState};
use crate::parallel::{Task, parallel};
use crate::platform::{now_seconds, utc_date, utc_milliseconds, utc_seconds};

/// Complexity score 54 of the limit 250. To measure it again, add `queryComplexity { score limit }`
/// and run the query with a token that is not fine-grained: a fine-grained token gets `null`.
/// GitLab creates no to-do item when users request their own review. `reviewRequestedMergeRequests`
/// gives these requests.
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
    /// The query gives no requester. It is usually the user, because a request from another user
    /// also gives a to-do item. The prefix keeps the MR number apart from the ids of to-do items.
    fn into_todo(self, me: &str) -> Todo {
        let iid = num(&self.iid);
        Todo {
            id: format!("review-{iid}"),
            reason: TodoReason::ReviewRequested,
            actor: me.to_string(),
            pr: TodoPr {
                number: iid,
                title: self.title,
                branch: self.source_branch,
                author: self.author.map(|author| author.username),
                draft: self.draft,
            },
            url: self.web_url,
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
            id: num(&self.id).to_string(),
            reason: todo_reason(&self.action),
            actor: self.author.username,
            pr: TodoPr {
                number: num(&target.iid),
                title: target.title,
                branch: target.source_branch,
                author: target.author.map(|author| author.username),
                draft: target.draft,
            },
            url: self.target_url,
        })
    }
}

fn todo_reason(action: &str) -> TodoReason {
    match action {
        "directly_addressed" => TodoReason::Mentioned,
        same => TodoReason::from(same),
    }
}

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

/// Complexity score 192 of the limit 250, for the first query of a check with 100 iids (to measure
/// it: see `TODOS_QUERY`). `$withItems` skips `items` with no iids, because an empty `iids` list
/// gives all MRs. `$withOwn` is only for the first query.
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
    for (index, data) in all_ok(parallel(tasks).await)?.into_iter().enumerate() {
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

/// Complexity score 100 of the limit 250, for 100 iids (to measure it: see `TODOS_QUERY`).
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

fn hub_comments(number: u64, notes: Vec<GqlNote>, pr_url: &str, me: &str) -> HubComments {
    let by_me = |note: &&GqlNote| note.author.as_ref().is_some_and(|author| author.username == me);
    HubComments {
        number,
        // The system notes of the user also count as activity.
        last_own_order: notes.iter().filter(by_me).map(|note| num(&note.id) as i64).max(),
        comments: notes
            .into_iter()
            .filter(|note| !note.system)
            .filter_map(|note| {
                let id = num(&note.id);
                Some(HubComment {
                    id: id.to_string(),
                    order: id as i64,
                    author: note.author?.username,
                    body: note.body,
                    url: format!("{pr_url}#note_{id}"),
                    resolved: note.resolved == Some(true),
                })
            })
            .collect(),
    }
}

async fn fetch_notes(ctx: &CheckContext, iids: &[u64]) -> Result<Vec<(u64, Vec<GqlNote>)>, ForgeError> {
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
    let notes = all_ok(parallel(tasks).await)?
        .into_iter()
        .filter_map(|data| data.project)
        .flat_map(|project| project.merge_requests.nodes)
        .flatten()
        .map(|mr| (num(&mr.iid), mr.notes.nodes))
        .collect();
    Ok(notes)
}

/// The notes of the changed MRs, and the MRs with unread notes. An MR with `userNotesCount > 0` and
/// no notes in the answer means that the token cannot read the notes: it is unread and gives a
/// notice.
async fn changed_notes(
    ctx: &CheckContext,
    changed: &[&RestMr],
    me: &str,
) -> Result<(Vec<HubComments>, Vec<u64>), ForgeError> {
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
            false => notes.push(hub_comments(pr.iid, found, &pr.web_url, me)),
        }
    }
    Ok((notes, unread))
}

/// Each note is an alias of about 6 of the complexity limit 250 (to measure it: see `TODOS_QUERY`).
const NOTES_PER_EMOJI_QUERY: usize = 30;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NoteEmoji {
    award_emoji: Nodes<GqlEmoji>,
}

type EmojiPage = BTreeMap<String, Option<NoteEmoji>>;

/// One `CommentReactions` for each pair of MR number and note id, in the order of `notes`. A deleted
/// note is `null` and has no emoji.
async fn fetch_note_emoji(
    ctx: &CheckContext,
    notes: &[(u64, u64)],
    prs: &[RestMr],
) -> Result<Vec<CommentReactions>, ForgeError> {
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
    for page in all_ok(parallel(tasks).await)? {
        by_alias.extend(page);
    }
    Ok(notes
        .iter()
        .map(|(number, id)| CommentReactions {
            number: *number,
            id: id.to_string(),
            url: prs
                .iter()
                .find(|pr| pr.iid == *number)
                .map(|pr| format!("{}#note_{id}", pr.web_url))
                .unwrap_or_default(),
            reactions: by_alias
                .get(&format!("n{id}"))
                .into_iter()
                .flatten()
                .flat_map(|note| &note.award_emoji.nodes)
                .map(|emoji| HubReaction {
                    name: emoji.name.clone(),
                    user: emoji.user.username.clone(),
                })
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
    saved.is_none_or(|saved| saved.comments_key != Some(pr.comments_key()))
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

    fn comments_key(&self) -> String {
        let text = |count: Option<u64>| count.map_or("none".to_string(), |count| count.to_string());
        format!(
            "{}:{}",
            text(self.user_notes_count),
            text(self.resolved_discussions_count)
        )
    }
}

impl From<RestMr> for HubPr {
    fn from(mr: RestMr) -> HubPr {
        HubPr {
            number: mr.iid,
            state: stage(&mr.state),
            ended_at: mr.ended_at(),
            comments_key: mr.comments_key(),
            title: mr.title,
            branch: mr.source_branch,
            url: mr.web_url,
            author: mr.author.username,
            labels: mr.labels,
        }
    }
}

#[derive(Deserialize)]
struct RestPipeline {
    id: u64,
    status: String,
    created_at: String,
    web_url: String,
}

impl From<RestPipeline> for HubCi {
    fn from(pipeline: RestPipeline) -> HubCi {
        HubCi {
            id: CiId::new(pipeline.id),
            status: ci_status(&pipeline.status),
            time_ms: utc_milliseconds(&pipeline.created_at).unwrap_or_default(),
            logs: pipeline.id.to_string(),
            url: pipeline.web_url,
            trigger: None,
        }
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

/// A trunk pipeline that finishes after this count of newer pipelines gives no event.
const TRUNK_WINDOW: usize = 20;

/// The first error in the order of the calls wins, so that the error text does not depend on the
/// timing.
pub(super) async fn check_hub(ctx: &CheckContext) -> Result<Vec<Event>, ForgeError> {
    // A PR older than the newest 100 is not new.
    let opened = ctx.summary()?.opened.clone().unwrap_or_default();
    let (user, project) = tokio::join!(
        api_json::<CurrentUser>(ctx.call(&["user"])),
        api_json::<Project>(ctx.call(&[&format!("projects/{}", ctx.project_ref)]))
    );
    let (user, project) = (user?, project?);
    let me = user.username;
    let pid = project.id;
    let old: Option<HubState> = state::load(&ctx.state)?;
    let since = utc_date(now_seconds() - WINDOW_SECONDS);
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
        .flat_map(|(number, pr)| pr.open_comments.keys().map(move |id| (number, num(id))))
        .collect();
    let (notes, own_reactions, open_reactions) = tokio::join!(
        changed_notes(ctx, &changed, &me),
        fetch_note_emoji(ctx, &own_notes, &watched),
        fetch_note_emoji(ctx, &open_notes, &watched)
    );
    let (notes, unread) = notes?;
    let (reactions, open_reactions) = (own_reactions?, open_reactions?);
    let hub_prs = |mrs: Vec<RestMr>| mrs.into_iter().map(HubPr::from).collect();
    let input = HubInput {
        me,
        trunk: project.default_branch,
        todos,
        reviews,
        opened: hub_prs(opened),
        watched: hub_prs(watched),
        comments: notes,
        unread,
        reactions,
        open_reactions,
        trunk_ci: trunk_pipelines?.into_iter().map(HubCi::from).collect(),
        own,
        item_prs: hub_prs(item_prs),
        route_labels: ctx.args.route_labels.clone(),
        now: now_seconds(),
    };
    let (new_state, events) = hub_compare(&input, old.as_ref(), &ctx.args.skip_prs);
    let events = add_jobs(ctx, &pid.to_string(), events).await?;
    state::save(&ctx.state, &new_state)?;
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::event::EventKind;
    use crate::forge::gitlab::prs::tests::fake_glab;
    use crate::forge::gitlab::summary::Summary;
    use crate::forge::state::PrStage;
    use crate::forge::{CheckArgs, PrCache};
    use serde_json::json;
    use std::sync::Arc;

    const URL: &str = "https://gitlab.example.com/group/sub/app/-/merge_requests";

    /// Gives the events and the `glab` calls of the project lists.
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
                Ok(crate::forge::Summary::Gitlab(summary)),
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

    fn saved_counts(notes: u64, resolved: u64) -> HubPrState {
        HubPrState {
            comments_key: Some(counted_mr(notes, resolved).comments_key()),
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
                Ok(crate::forge::Summary::default()),
                false,
                dir.join("details"),
            )),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn notes_count_with_no_notes_records_a_notice() {
        let ctx = notes_context("hubnotice");

        let (notes, unread) = changed_notes(&ctx, &[&counted_mr(3, 0)], "me").await.unwrap();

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

        changed_notes(&ctx, &[&counted_mr(0, 1)], "me").await.unwrap();

        assert_eq!(ctx.cache.notice(), None);
    }

    #[test]
    fn notes_changed_is_true_with_no_saved_state() {
        assert!(notes_changed(&counted_mr(2, 0), None));
    }

    #[test]
    fn notes_changed_is_false_for_the_same_counts() {
        assert!(!notes_changed(&counted_mr(2, 1), Some(&saved_counts(2, 1))));
    }

    #[test]
    fn notes_changed_is_true_for_a_different_notes_count() {
        assert!(notes_changed(&counted_mr(3, 1), Some(&saved_counts(2, 1))));
    }

    #[test]
    fn notes_changed_is_true_for_a_different_resolved_count() {
        assert!(notes_changed(&counted_mr(2, 2), Some(&saved_counts(2, 1))));
    }

    #[test]
    fn notes_changed_is_true_for_a_state_with_no_counts() {
        assert!(notes_changed(&counted_mr(0, 0), Some(&HubPrState::default())));
    }

    #[test]
    fn gitlab_action_gives_the_todo_reason() {
        for (action, expected) in [
            ("review_requested", TodoReason::ReviewRequested),
            ("mentioned", TodoReason::Mentioned),
            ("directly_addressed", TodoReason::Mentioned),
            ("assigned", TodoReason::Assigned),
            ("approval_required", TodoReason::ApprovalRequired),
            ("build_failed", TodoReason::Other("build_failed".to_string())),
        ] {
            assert_eq!(todo_reason(action), expected, "{action}");
        }
    }

    #[test]
    fn merge_request_that_waits_for_the_user_is_a_review_request() {
        let number = 5;
        let mr = json!({"iid": number.to_string(), "title": "Add foo", "sourceBranch": "ABC-1/foo",
                        "draft": false, "webUrl": format!("{URL}/{number}"), "author": {"username": "bob"}});

        let todo = serde_json::from_value::<GqlReviewMr>(mr).unwrap().into_todo("me");

        assert_eq!(todo.id, "review-5");
        assert_eq!(todo.reason, TodoReason::ReviewRequested);
        assert_eq!(
            (todo.actor.as_str(), todo.url.as_str()),
            ("me", format!("{URL}/5").as_str())
        );
        assert_eq!((todo.pr.number, todo.pr.author.as_deref()), (5, Some("bob")));
    }

    #[test]
    fn missing_count_does_not_hide_a_change_of_the_other_count() {
        let with_notes = |notes: u64| RestMr {
            resolved_discussions_count: None,
            ..counted_mr(notes, 0)
        };
        let saved = HubPrState {
            comments_key: Some(with_notes(1).comments_key()),
            ..HubPrState::default()
        };

        assert!(!notes_changed(&with_notes(1), Some(&saved)));
        assert!(notes_changed(&with_notes(2), Some(&saved)));
    }

    #[test]
    fn merged_or_closed_mr_has_its_own_end_time() {
        let hub_pr = |state: &str| {
            HubPr::from(RestMr {
                state: state.to_string(),
                merged_at: Some("2026-10-26T07:33:20.123Z".to_string()),
                closed_at: Some("2026-10-26T07:33:30Z".to_string()),
                ..counted_mr(0, 0)
            })
        };

        for (state, stage, ended_at) in [
            ("merged", PrStage::Merged, Some(1_793_000_000)),
            ("closed", PrStage::Closed, Some(1_793_000_010)),
            ("opened", PrStage::Opened, None),
        ] {
            let pr = hub_pr(state);
            assert_eq!((pr.state, pr.ended_at), (stage, ended_at), "{state}");
        }
    }

    #[test]
    fn retried_trunk_pipeline_stays_the_newest_of_two_that_start_in_one_second() {
        let pipeline = |id: u64, status: &str, millisecond: u64| {
            let created_at = format!("2026-10-26T07:33:20.{millisecond}Z");
            let value = json!({"id": id, "status": status, "created_at": created_at, "web_url": "u"});
            HubCi::from(serde_json::from_value::<RestPipeline>(value).unwrap())
        };
        let input = |trunk_ci: Vec<HubCi>| HubInput {
            trunk: "main".to_string(),
            trunk_ci,
            ..HubInput::default()
        };
        let both = input(vec![pipeline(101, "failed", 400), pipeline(100, "success", 300)]);
        let (state, _) = hub_compare(&both, None, &[]);

        let (during_retry, _) = hub_compare(&input(vec![pipeline(100, "success", 300)]), Some(&state), &[]);

        assert_eq!(during_retry.present, ["trunk-failed:main"]);
    }

    fn gql_note(id: u64, author: &str, system: bool) -> GqlNote {
        let note = json!({"id": format!("gid://gitlab/Note/{id}"), "system": system, "body": "Odd",
            "author": {"username": author}, "resolved": null});
        serde_json::from_value(note).unwrap()
    }

    #[test]
    fn system_note_is_no_comment_but_an_activity_of_the_user() {
        let notes = vec![gql_note(301, "anna", false), gql_note(302, "me", true)];

        let read = hub_comments(9, notes, "u/9", "me");

        assert_eq!(read.last_own_order, Some(302));
        let comments: Vec<_> = read
            .comments
            .iter()
            .map(|comment| (comment.id.as_str(), comment.order, comment.url.as_str()))
            .collect();
        assert_eq!(comments, [("301", 301, "u/9#note_301")]);
    }
}
