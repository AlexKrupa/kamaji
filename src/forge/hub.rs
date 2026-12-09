use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::event::{Event, EventKind, short};
use super::prs::{GqlEmoji, Username};
use super::state::{self, ENDED_KEEP_SECONDS, HubPrState, HubState, OwnPr, PipelineState, WorktreeStatus};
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
    pub opened: Vec<RestMr>,
    /// The PRs that the user commented on.
    pub watched: Vec<RestMr>,
    /// Only the PRs with a changed `updated_at` have notes.
    pub notes: Vec<(u64, Vec<RestNote>)>,
    pub reactions: Vec<NoteReactions>,
    /// The reactions to the open notes of the last check.
    pub open_reactions: Vec<NoteReactions>,
    /// The newest finished pipelines of the trunk, the newest id first.
    pub trunk_pipelines: Vec<RestPipeline>,
    /// The open PRs of the user.
    pub own: Vec<RestMr>,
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
    let (user, project) = tokio::join!(
        api_json::<CurrentUser>(ctx.call(&["user"])),
        api_json::<Project>(ctx.call(&[&format!("projects/{}", ctx.project_ref)]))
    );
    let (user, project) = (user?, project?);
    let me = user.username;
    let pid = project.id;
    let old: Option<HubState> = state::load(&ctx.state)?;
    let since = utc_date(now_seconds() - 14 * 86400);
    let summary_opened = ctx
        .cache
        .as_ref()
        .and_then(|cache| cache.round.as_ref())
        .and_then(|round| round.summary.opened.clone());
    let (todos, opened, events, trunk_pipelines, own) = tokio::join!(
        api_pages::<Todo>(ctx.call(&[&format!(
            "todos?project_id={pid}&type=MergeRequest&state=pending&per_page=100"
        )])),
        // A PR older than the newest 100 is not new.
        async {
            match summary_opened {
                Some(opened) => Ok(opened),
                None => {
                    api_pages::<RestMr>(ctx.call(&[&format!(
                        "projects/{pid}/merge_requests?state=opened&order_by=created_at&sort=desc&per_page=100"
                    )]))
                    .await
                }
            }
        },
        api_pages::<UserEvent>(ctx.call(&[
            &format!("users/{}/events?target_type=note&after={since}&per_page=100", user.id),
            "--paginate",
        ])),
        api_pages::<RestPipeline>(ctx.call(&[&format!(
            "projects/{pid}/pipelines?ref={}&scope=finished&per_page={TRUNK_WINDOW}",
            uri_encode(&project.default_branch)
        )])),
        api_pages::<RestMr>(ctx.call(&[&format!(
            "projects/{pid}/merge_requests?author_username={}&state=opened&per_page=100",
            uri_encode(&me)
        )])),
    );
    let (todos, opened, events, own) = (todos?, opened?, events?, own?);

    let commented: Vec<u64> = events
        .iter()
        .filter_map(|event| event.pr_note(pid))
        .map(|(number, _)| number)
        .collect();
    let mut numbers: Vec<u64> = commented.iter().chain(&ctx.args.item_prs).copied().collect();
    numbers.sort_unstable();
    numbers.dedup();
    // 100 PRs is the size of one page.
    let pages: Vec<Task<_>> = numbers
        .chunks(100)
        .map(|chunk| {
            let filter: Vec<String> = chunk.iter().map(|number| format!("iids[]={number}")).collect();
            let call = ctx.call(&[&format!(
                "projects/{pid}/merge_requests?state=all&{}&per_page=100",
                filter.join("&")
            )]);
            Box::pin(api_pages::<RestMr>(call)) as Task<_>
        })
        .collect();
    let fetched: Vec<RestMr> = all_ok(glab::parallel(pages).await)?.into_iter().flatten().collect();
    let of =
        |numbers: &[u64]| -> Vec<RestMr> { fetched.iter().filter(|pr| numbers.contains(&pr.iid)).cloned().collect() };
    let (watched, item_prs) = (of(&commented), of(&ctx.args.item_prs));

    // A new note changes `updated_at`.
    let changed: Vec<u64> = watched
        .iter()
        .filter(|pr| {
            let saved = old.as_ref().and_then(|old| old.prs.get(&pr.iid.to_string()));
            saved.and_then(|saved| saved.updated_at.as_ref()) != pr.updated_at.as_ref() || saved.is_none()
        })
        .map(|pr| pr.iid)
        .collect();
    let notes_calls: Vec<Task<_>> = changed
        .iter()
        .map(|number| {
            let call = ctx.call(&[&format!(
                "projects/{pid}/merge_requests/{number}/notes?sort=desc&order_by=created_at&per_page=50"
            )]);
            Box::pin(api_pages::<RestNote>(call)) as Task<_>
        })
        .collect();
    // GraphQL gives no reactions to a fine-grained token, thus each comment of the user gets one
    // REST call.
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
    let emoji_calls = |notes: &[(u64, u64)]| -> Vec<Task<_>> {
        notes
            .iter()
            .map(|(number, id)| {
                let call = ctx.call(&[&format!(
                    "projects/{pid}/merge_requests/{number}/notes/{id}/award_emoji?per_page=100"
                )]);
                Box::pin(api_pages::<GqlEmoji>(call)) as Task<_>
            })
            .collect()
    };
    let (notes, emoji, open_emoji) = tokio::join!(
        glab::parallel(notes_calls),
        glab::parallel(emoji_calls(&own_notes)),
        glab::parallel(emoji_calls(&open_notes))
    );
    let notes = changed.into_iter().zip(all_ok(notes)?).collect();
    let note_reactions = |notes: Vec<(u64, u64)>, emoji| -> Result<Vec<NoteReactions>, ForgeError> {
        Ok(notes
            .into_iter()
            .zip(all_ok(emoji)?)
            .map(|((number, id), emoji)| NoteReactions { number, id, emoji })
            .collect())
    };
    let reactions = note_reactions(own_notes, emoji)?;
    let open_reactions = note_reactions(open_notes, open_emoji)?;
    let input = HubInput {
        me,
        trunk: project.default_branch,
        todos,
        opened,
        watched,
        notes,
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
        };
        prs.insert(pr.iid.to_string(), state);
    }

    let others_todos: Vec<&Todo> = input.todos.iter().filter(|todo| !todo.on_own_pr(me)).collect();
    let mut status = Vec::new();
    if !others_todos.is_empty() {
        status.push(WorktreeStatus::Todo);
    }
    if trunk_failed {
        status.push(WorktreeStatus::TrunkFailed);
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
    for pr in by.iter().filter(|pr| kept(pr)) {
        let open_notes = &prs[&pr.iid.to_string()].open_notes;
        present.extend(open_notes.iter().map(|id| format!("note:{id}")));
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
        todos: input.todos.iter().map(|todo| todo.id).collect(),
        opened: Some(opened.iter().map(|pr| pr.iid).collect()),
        prs,
        trunk_pipeline: Some(trunk_pipeline),
        trunk_seen: Some(trunk_seen(input, old)),
        status,
        present,
        own_prs: input.own.iter().map(|pr| OwnPr { number: pr.iid }).collect(),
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
    for todo in input.todos.iter().filter(|todo| !todo.on_own_pr(me)) {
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

    /// One hub check with a summary that has the open-MR list. It gives the events and the
    /// `glab` calls of the project lists.
    async fn summary_check(opened: serde_json::Value) -> (Vec<Event>, String) {
        let dir = fake_glab().join("hubsummary");
        std::fs::create_dir_all(dir.join("round")).unwrap();
        let project = json!({"id": 9105, "default_branch": "main"});
        std::fs::write(dir.join("projects_hubsummary.json"), project.to_string()).unwrap();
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
            cache: Some(Arc::new(PrCache::with_summary(
                dir.join("round"),
                summary,
                false,
                dir.join("details"),
            ))),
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
